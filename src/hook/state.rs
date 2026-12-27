//! What the hook remembers about one assistant session: which alias numbers
//! it has handed out and what each stands for.
//!
//! This is the only thing steno writes to disk on its own. It is needed so
//! that every alias in a session has a number of its own, and so that an
//! alias the model copies into a command can be written out in full again.
//! The file lives in the config folder under `sessions/` and holds the alias
//! values, which are pieces of the session's tool output (mostly paths).

use crate::pack::Alias;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

/// Most aliases one session file holds. A number is never handed out twice in
/// a session, so that an alias the model copies late in a long session cannot
/// be written out as something else. Past this many, the oldest are forgotten
/// and are then left as the model wrote them.
const REMEMBERED: usize = 5000;
/// Session files untouched for this long are removed.
const KEEP_FOR: Duration = Duration::from_secs(14 * 24 * 60 * 60);
/// How long to wait for another hook call of the same session.
const LOCK_WAIT: Duration = Duration::from_secs(3);

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionState {
    /// Number the next alias gets. Zero in a new state means 1.
    #[serde(default)]
    next: usize,
    /// How many aliases in tool inputs were written out in full so far.
    #[serde(default)]
    expansions: u64,
    #[serde(default)]
    aliases: Vec<Remembered>,
    #[serde(skip)]
    dirty: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Remembered {
    marker: char,
    number: usize,
    value: String,
}

impl SessionState {
    /// The number the next packed text should start its aliases at.
    pub fn next_alias(&self) -> usize {
        self.next.max(1)
    }

    /// Records the aliases of a text that was just packed with `marker`.
    pub fn remember(&mut self, marker: char, aliases: &[Alias]) {
        for alias in aliases {
            self.aliases.retain(|known| known.number != alias.number);
            self.aliases.push(Remembered {
                marker,
                number: alias.number,
                value: alias.value.clone(),
            });
        }
        if let Some(last) = aliases.last() {
            // Only ever upward, also when the numbers passed in are old ones.
            self.next = self.next.max(last.number + 1);
            self.dirty = true;
        }
        if self.aliases.len() > REMEMBERED {
            let extra = self.aliases.len() - REMEMBERED;
            self.aliases.drain(..extra);
        }
    }

    /// What `marker` followed by `number` stands for in this session.
    pub fn value(&self, marker: char, number: usize) -> Option<&str> {
        self.aliases
            .iter()
            .find(|known| known.number == number && known.marker == marker)
            .map(|known| known.value.as_str())
    }

    /// True if any alias of this session was written with `marker`.
    pub fn uses_marker(&self, marker: char) -> bool {
        self.aliases.iter().any(|known| known.marker == marker)
    }

    /// Every marker character the session's aliases were written with.
    pub fn markers(&self) -> Vec<char> {
        let mut markers: Vec<char> = Vec::new();
        for known in &self.aliases {
            if !markers.contains(&known.marker) {
                markers.push(known.marker);
            }
        }
        markers
    }

    pub fn is_empty(&self) -> bool {
        self.aliases.is_empty()
    }

    /// Adds to the count of aliases written out in tool inputs.
    pub fn count_expansions(&mut self, count: usize) {
        self.expansions += count as u64;
        self.dirty = true;
    }

    /// Aliases written out in tool inputs so far. A model that reads packed
    /// text well rarely copies an alias, so this number is worth watching.
    pub fn expansions(&self) -> u64 {
        self.expansions
    }

    /// How many aliases the session knows.
    pub fn len(&self) -> usize {
        self.aliases.len()
    }
}

/// The folder session files are kept in.
pub fn sessions_dir() -> PathBuf {
    crate::config::config_dir().join("sessions")
}

/// A session id is used as a file name, so only plain ones are accepted.
fn file_for(dir: &Path, session_id: &str) -> Option<PathBuf> {
    let plain = !session_id.is_empty()
        && session_id.len() <= 128
        && session_id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
    plain.then(|| dir.join(format!("{session_id}.json")))
}

/// Runs `work` with the state of `session_id`, loaded from `dir` and saved
/// back if it changed. Calls for the same session wait for each other.
///
/// Returns `None`, without running `work`, when the state cannot be used:
/// an unusable session id, a folder that cannot be written, or another call
/// that holds the file for too long.
pub fn with_session<T>(
    dir: &Path,
    session_id: &str,
    work: impl FnOnce(&mut SessionState) -> T,
) -> Option<T> {
    let path = file_for(dir, session_id)?;
    std::fs::create_dir_all(dir).ok()?;
    let is_new = !path.exists();
    let mut file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&path)
        .ok()?;
    lock(&file)?;
    if is_new {
        remove_old(dir);
    }

    let mut text = String::new();
    file.read_to_string(&mut text).ok()?;
    // A file that cannot be read as state (cut off by a crash, say) starts over.
    let mut state: SessionState = serde_json::from_str(&text).unwrap_or_default();
    let result = work(&mut state);
    if state.dirty {
        let json = serde_json::to_string(&state).ok()?;
        file.seek(SeekFrom::Start(0)).ok()?;
        file.set_len(0).ok()?;
        file.write_all(json.as_bytes()).ok()?;
        file.flush().ok()?;
    }
    let _ = file.unlock();
    Some(result)
}

fn lock(file: &File) -> Option<()> {
    let started = SystemTime::now();
    loop {
        match file.try_lock() {
            Ok(()) => return Some(()),
            Err(std::fs::TryLockError::WouldBlock) => {
                if started.elapsed().map_or(true, |waited| waited > LOCK_WAIT) {
                    return None;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(std::fs::TryLockError::Error(_)) => return None,
        }
    }
}

fn remove_old(dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let now = SystemTime::now();
    for entry in entries.flatten() {
        let path = entry.path();
        let old = entry
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|modified| now.duration_since(modified).ok())
            .is_some_and(|age| age > KEEP_FOR);
        if old && path.extension().is_some_and(|e| e == "json") {
            let _ = std::fs::remove_file(path);
        }
    }
}

/// Totals over every session file in `dir`: sessions, aliases, expansions.
pub fn totals(dir: &Path) -> BTreeMap<&'static str, u64> {
    let mut totals = BTreeMap::from([("sessions", 0), ("aliases", 0), ("expansions", 0)]);
    let Ok(entries) = std::fs::read_dir(dir) else {
        return totals;
    };
    for entry in entries.flatten() {
        let Ok(text) = std::fs::read_to_string(entry.path()) else {
            continue;
        };
        let Ok(state) = serde_json::from_str::<SessionState>(&text) else {
            continue;
        };
        *totals.get_mut("sessions").unwrap() += 1;
        *totals.get_mut("aliases").unwrap() += state.aliases.len() as u64;
        *totals.get_mut("expansions").unwrap() += state.expansions;
    }
    totals
}

#[cfg(test)]
mod tests {
    use super::*;

    fn alias(number: usize, value: &str) -> Alias {
        Alias {
            number,
            value: value.to_string(),
            uses: 2,
        }
    }

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("steno-state-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn numbers_only_go_up_and_no_number_is_handed_out_twice() {
        let mut state = SessionState::default();
        assert_eq!(state.next_alias(), 1);
        state.remember('§', &[alias(1, "a"), alias(2, "b")]);
        assert_eq!(state.next_alias(), 3);
        state.remember('§', &[alias(999, "y"), alias(1000, "z")]);
        assert_eq!(state.next_alias(), 1001);
        assert_eq!(state.value('§', 1), Some("a"));
        assert_eq!(state.value('§', 1000), Some("z"));
        state.remember('¶', &[alias(1001, "other marker")]);
        assert_eq!(state.value('¶', 1001), Some("other marker"));
        assert_eq!(state.value('§', 1001), None);
        assert!(state.uses_marker('¶') && state.uses_marker('§') && !state.uses_marker('¿'));
        assert_eq!(state.markers(), ['§', '¶']);

        // A very long session forgets its oldest aliases and reuses nothing.
        let mut state = SessionState::default();
        for number in 1..=REMEMBERED + 10 {
            state.remember('§', &[alias(number, "v")]);
        }
        assert_eq!(state.len(), REMEMBERED);
        assert_eq!(state.next_alias(), REMEMBERED + 11);
        assert_eq!(state.value('§', 10), None);
        assert_eq!(state.value('§', 11), Some("v"));
    }

    #[test]
    fn state_survives_from_one_call_to_the_next() {
        let dir = temp_dir("survives");
        assert_eq!(with_session(&dir, "s-1", |s| s.next_alias()), Some(1));
        with_session(&dir, "s-1", |s| s.remember('§', &[alias(1, "/a/b")])).unwrap();
        with_session(&dir, "s-1", |s| {
            assert_eq!(s.next_alias(), 2);
            assert_eq!(s.value('§', 1), Some("/a/b"));
            s.count_expansions(3);
        })
        .unwrap();
        assert_eq!(with_session(&dir, "s-1", |s| s.expansions()), Some(3));
        // Another session starts fresh.
        assert_eq!(with_session(&dir, "s-2", |s| s.is_empty()), Some(true));
        assert_eq!(totals(&dir)["aliases"], 1);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn odd_session_ids_and_broken_files_do_no_harm() {
        let dir = temp_dir("odd");
        for id in ["", "../escape", "a/b", "a b", "x.json"] {
            assert_eq!(with_session(&dir, id, |_| ()), None, "{id:?}");
        }
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("broken.json"), "{ not json").unwrap();
        assert_eq!(with_session(&dir, "broken", |s| s.next_alias()), Some(1));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn calls_of_one_session_do_not_lose_each_others_numbers() {
        let dir = temp_dir("parallel");
        let threads: Vec<_> = (0..8)
            .map(|_| {
                let dir = dir.clone();
                std::thread::spawn(move || {
                    for _ in 0..10 {
                        with_session(&dir, "shared", |s| {
                            let n = s.next_alias();
                            s.remember('§', &[alias(n, "value")]);
                        })
                        .unwrap();
                    }
                })
            })
            .collect();
        for thread in threads {
            thread.join().unwrap();
        }
        assert_eq!(
            with_session(&dir, "shared", |s| (s.next_alias(), s.len())),
            Some((81, 80))
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
