//! What the hook remembers about one assistant session: which alias numbers
//! it has handed out and what each stands for.
//!
//! This is the only thing steno writes to disk on its own. It is needed so
//! that every alias in a session has a number of its own, and so that the
//! model can be told what an alias stands for when it copies one into a tool
//! call. The file lives in the config folder under `sessions/` and holds the
//! alias values, which are pieces of the session's tool output (mostly paths).

use crate::pack::Alias;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs::{File, OpenOptions};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

/// Most aliases one session file holds. A number is never handed out twice in
/// a session, so that an alias the model copies late in a long session cannot
/// be taken for another one. Past this many, the oldest are forgotten and a
/// call that holds one of them runs as the model wrote it.
const REMEMBERED: usize = 5000;
/// Most stopped calls a session remembers, to let each through when it comes
/// again unchanged.
const CALLS_REMEMBERED: usize = 64;
/// Session files untouched for this long are removed.
const KEEP_FOR: Duration = Duration::from_secs(45 * 24 * 60 * 60);
/// How long to wait for another hook call of the same session.
const LOCK_WAIT: Duration = Duration::from_secs(3);

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionState {
    /// Number the next alias gets. Zero in a new state means 1.
    #[serde(default)]
    next: usize,
    /// How many tool calls were stopped because of an alias in their input.
    #[serde(default)]
    stops: u64,
    /// The newest stopped calls, each as a short fingerprint.
    #[serde(default)]
    stopped: Vec<String>,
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

    /// Decides whether the call with this fingerprint is stopped. True the
    /// first time a call is seen, and the call is then remembered; false when
    /// the same call comes again, which lets it run as it is.
    pub fn stop_once(&mut self, call: &str) -> bool {
        if self.stopped.iter().any(|known| known == call) {
            return false;
        }
        self.stopped.push(call.to_string());
        if self.stopped.len() > CALLS_REMEMBERED {
            let extra = self.stopped.len() - CALLS_REMEMBERED;
            self.stopped.drain(..extra);
        }
        self.stops += 1;
        self.dirty = true;
        true
    }

    /// Tool calls stopped so far because of an alias in their input. A model
    /// that reads packed text well rarely copies an alias, so this number is
    /// worth watching.
    pub fn stops(&self) -> u64 {
        self.stops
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
/// an unusable session id, a folder that cannot be written, another call
/// that holds the session for too long, or a state file that cannot be
/// read. In the last case nothing is started over: numbers that began again
/// at 1 would give an alias the model still has in front of it a second
/// meaning.
///
/// The state is saved through a file of another name that then takes the
/// place of the old one, so a save that fails halfway leaves the old state.
pub fn with_session<T>(
    dir: &Path,
    session_id: &str,
    work: impl FnOnce(&mut SessionState) -> T,
) -> Option<T> {
    let path = file_for(dir, session_id)?;
    std::fs::create_dir_all(dir).ok()?;
    // The lock is a file of its own, because the state file is replaced.
    let lock_file = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(path.with_extension("lock"))
        .ok()?;
    lock(&lock_file)?;
    // The date of the lock says when the session was last used.
    let _ = lock_file.set_modified(SystemTime::now());

    let mut state = match std::fs::read_to_string(&path) {
        Ok(text) => serde_json::from_str::<SessionState>(&text).ok()?,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            remove_old(dir);
            SessionState::default()
        }
        Err(_) => return None,
    };
    let result = work(&mut state);
    if state.dirty {
        let json = serde_json::to_string(&state).ok()?;
        let new = path.with_extension("new");
        let saved = std::fs::write(&new, json).and_then(|()| std::fs::rename(&new, &path));
        if saved.is_err() {
            let _ = std::fs::remove_file(&new);
            return None;
        }
    }
    let _ = lock_file.unlock();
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

/// Removes the files of sessions nobody has used for a long time. A session
/// is as old as its lock file, whose date every call renews, and its files
/// go only while nobody holds that lock.
fn remove_old(dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let now = SystemTime::now();
    let old = |path: &Path| {
        path.metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|modified| now.duration_since(modified).ok())
            .is_some_and(|age| age > KEEP_FOR)
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.extension().is_some_and(|e| e == "lock") || !old(&path) {
            continue;
        }
        let Ok(lock_file) = OpenOptions::new().write(true).open(&path) else {
            continue;
        };
        if lock_file.try_lock().is_err() {
            continue;
        }
        let _ = std::fs::remove_file(path.with_extension("json"));
        let _ = std::fs::remove_file(path.with_extension("new"));
        drop(lock_file);
        let _ = std::fs::remove_file(&path);
    }
}

/// Totals over every session file in `dir`: sessions, aliases, stopped calls.
pub fn totals(dir: &Path) -> BTreeMap<&'static str, u64> {
    let mut totals = BTreeMap::from([("sessions", 0), ("aliases", 0), ("stops", 0)]);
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
        *totals.get_mut("stops").unwrap() += state.stops;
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
            assert!(s.stop_once("call-a"));
            assert!(!s.stop_once("call-a"));
            assert!(s.stop_once("call-b"));
        })
        .unwrap();
        assert_eq!(with_session(&dir, "s-1", |s| s.stops()), Some(2));
        assert_eq!(
            with_session(&dir, "s-1", |s| s.stop_once("call-a")),
            Some(false)
        );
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
        // A state file that cannot be read is not started over at 1: the
        // session gets no state at all, and the file stays for a person to
        // look at.
        std::fs::create_dir_all(&dir).unwrap();
        for broken in ["{ not json", ""] {
            std::fs::write(dir.join("broken.json"), broken).unwrap();
            assert_eq!(with_session(&dir, "broken", |s| s.next_alias()), None);
            assert_eq!(
                std::fs::read_to_string(dir.join("broken.json")).unwrap(),
                broken
            );
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_save_that_cannot_finish_leaves_the_old_state() {
        let dir = temp_dir("halfway");
        with_session(&dir, "s", |s| s.remember('§', &[alias(1, "/a/b")])).unwrap();
        let before = std::fs::read_to_string(dir.join("s.json")).unwrap();
        // The place the new state is written to first is taken by a folder,
        // as a stand-in for a full disk.
        std::fs::create_dir(dir.join("s.new")).unwrap();
        assert_eq!(
            with_session(&dir, "s", |s| s.remember('§', &[alias(2, "/c/d")])),
            None
        );
        assert_eq!(std::fs::read_to_string(dir.join("s.json")).unwrap(), before);
        std::fs::remove_dir(dir.join("s.new")).unwrap();
        assert_eq!(with_session(&dir, "s", |s| s.next_alias()), Some(2));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_session_is_as_old_as_its_last_use() {
        let dir = temp_dir("old");
        let long_ago = SystemTime::now() - KEEP_FOR - Duration::from_secs(3600);
        let dated = |name: &str| {
            OpenOptions::new()
                .write(true)
                .open(dir.join(name))
                .unwrap()
                .set_modified(long_ago)
                .unwrap();
        };
        for id in ["gone", "used", "held"] {
            with_session(&dir, id, |s| s.remember('§', &[alias(1, "/a/b")])).unwrap();
            dated(&format!("{id}.json"));
        }
        // Not ours to remove, however old.
        std::fs::write(dir.join("notes.json"), "{}").unwrap();
        dated("notes.json");
        // Old state, but the session was used since: every call renews the
        // date of its lock.
        dated("gone.lock");
        dated("held.lock");
        let held = OpenOptions::new()
            .write(true)
            .open(dir.join("held.lock"))
            .unwrap();
        held.lock().unwrap();

        // A session's first call clears out the old ones.
        with_session(&dir, "new", |_| ()).unwrap();
        assert!(!dir.join("gone.json").exists() && !dir.join("gone.lock").exists());
        for kept in [
            "used.json",
            "used.lock",
            "held.json",
            "held.lock",
            "notes.json",
        ] {
            assert!(dir.join(kept).exists(), "{kept}");
        }
        held.unlock().unwrap();
        assert_eq!(with_session(&dir, "used", |s| s.next_alias()), Some(2));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_newest_stopped_calls_are_remembered() {
        let mut state = SessionState::default();
        for n in 0..CALLS_REMEMBERED + 5 {
            assert!(state.stop_once(&format!("call-{n}")));
        }
        assert!(!state.stop_once(&format!("call-{}", CALLS_REMEMBERED + 4)));
        // The oldest are forgotten, so such a call is asked about once more.
        assert!(state.stop_once("call-0"));
        assert_eq!(state.stops(), CALLS_REMEMBERED as u64 + 6);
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
