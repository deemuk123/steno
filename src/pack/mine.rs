//! Finds text that repeats within one input and is worth giving an alias.
//!
//! The input is cut into units: a word, or a run of one punctuation character,
//! together with the spaces in front of it. A candidate is a run of units inside
//! one line that occurs at least twice. Counting goes level by level (runs of
//! one unit, then two, and so on) and a run is only extended while it still
//! repeats, so the work stays close to the amount of repeated text.

use std::collections::HashMap;

/// A repeated piece of the input.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Candidate<'a> {
    pub text: &'a str,
    /// How often it was seen while mining. An estimate: the packer recounts.
    pub count: u32,
}

/// Longest run, in units, that is mined as a phrase. Longer repeats are still
/// found when they are whole lines.
const MAX_UNITS: usize = 40;
/// Shortest candidate worth a legend line, in bytes.
const MIN_BYTES: usize = 8;
/// Longest candidate, in bytes. Keeps legend lines readable.
const MAX_BYTES: usize = 400;
/// Most stray brackets or quotes taken off the ends of one candidate.
const MAX_PASSES: usize = 8;
/// Upper bound on mining work for each byte of input: runs looked at, summed
/// over all lengths, with each shaping check counted by its size. A fixed
/// amount of work, so the result does not depend on the machine.
const STEPS_PER_BYTE: usize = 16;

/// A map whose keys are already hashes, so they are used as they are.
type Hashed<V> = HashMap<u64, V, AsIs>;

#[derive(Clone, Copy, Default)]
struct AsIs;

impl std::hash::BuildHasher for AsIs {
    type Hasher = AsIsHasher;
    fn build_hasher(&self) -> AsIsHasher {
        AsIsHasher(0)
    }
}

struct AsIsHasher(u64);

impl std::hash::Hasher for AsIsHasher {
    fn finish(&self) -> u64 {
        // The map picks a slot by the low bits; fold the high ones in.
        self.0 ^ (self.0 >> 32)
    }
    fn write(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            self.0 = (self.0 << 8) | u64::from(byte);
        }
    }
    fn write_u64(&mut self, value: u64) {
        self.0 = value;
    }
}

pub(crate) fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

#[derive(Clone, Copy)]
struct Unit {
    /// Start of the spaces in front of the unit.
    full_start: u32,
    /// Start of the word or punctuation run itself.
    core_start: u32,
    end: u32,
    /// Index one past the last unit of this unit's line.
    line_end: u32,
}

fn fnv(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in bytes {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

fn combine(left: u64, right: u64) -> u64 {
    (left.rotate_left(23) ^ right).wrapping_mul(0x9e37_79b9_7f4a_7c15)
}

fn units_of(input: &str) -> Vec<Unit> {
    let mut units: Vec<Unit> = Vec::new();
    let mut line_first = 0usize;
    let mut pending_space: Option<usize> = None;
    let mut chars = input.char_indices().peekable();

    while let Some((at, c)) = chars.next() {
        if c == '\n' {
            let end = units.len() as u32;
            for unit in &mut units[line_first..] {
                unit.line_end = end;
            }
            line_first = units.len();
            pending_space = None;
            continue;
        }
        if c.is_whitespace() {
            pending_space.get_or_insert(at);
            continue;
        }
        let mut end = at + c.len_utf8();
        if is_word(c) {
            while let Some(&(next_at, next)) = chars.peek() {
                if !is_word(next) {
                    break;
                }
                end = next_at + next.len_utf8();
                chars.next();
            }
        } else {
            while let Some(&(next_at, next)) = chars.peek() {
                if next != c {
                    break;
                }
                end = next_at + next.len_utf8();
                chars.next();
            }
        }
        units.push(Unit {
            full_start: pending_space.take().unwrap_or(at) as u32,
            core_start: at as u32,
            end: end as u32,
            line_end: 0,
        });
    }
    let end = units.len() as u32;
    for unit in &mut units[line_first..] {
        unit.line_end = end;
    }
    units
}

struct Run {
    start: u32,
    count: u32,
}

/// Every repeated run of units that is not just a part of a longer run
/// repeating equally often, plus whole lines that repeat.
pub(crate) fn mine(input: &str) -> Vec<Candidate<'_>> {
    let units = units_of(input);
    let bytes = input.as_bytes();
    let full_hash: Vec<u64> = units
        .iter()
        .map(|u| fnv(&bytes[u.full_start as usize..u.end as usize]))
        .collect();

    let mut current: Vec<u64> = units
        .iter()
        .map(|u| fnv(&bytes[u.core_start as usize..u.end as usize]))
        .collect();
    let mut previous: Vec<u64> = Vec::new();
    let mut alive: Vec<u32> = (0..units.len() as u32).collect();
    let mut pending: Hashed<Run> = Hashed::default();
    let mut found: HashMap<&str, u32> = HashMap::new();
    let mut usable_runs: Hashed<bool> = Hashed::default();

    let text_of = |start: u32, len: usize| -> &str {
        let first = units[start as usize];
        let last = units[start as usize + len - 1];
        &input[first.core_start as usize..last.end as usize]
    };

    let mut steps = 0usize;
    let max_steps = input.len().saturating_mul(STEPS_PER_BYTE);
    for level in 1..=MAX_UNITS {
        if alive.is_empty() {
            break;
        }
        steps += alive.len();
        let mut counts: Hashed<Run> = Hashed::with_capacity_and_hasher(alive.len(), AsIs);
        for &start in &alive {
            counts
                .entry(current[start as usize])
                .or_insert(Run { start, count: 0 })
                .count += 1;
        }

        // A run of the previous level is dropped when a run one unit longer
        // repeats just as often: the longer one says the same and saves more.
        if level > 1 {
            for &start in &alive {
                let key = current[start as usize];
                let count = counts[&key].count;
                if count < 2 {
                    continue;
                }
                // Only a run that gives a legend value can stand in for its
                // parts. Under a run with a hash, a column gap or an unclosed
                // bracket in the middle, the parts stay candidates.
                let usable = *usable_runs.entry(key).or_insert_with(|| {
                    let text = text_of(start, level);
                    steps += 16 + text.len() / 4;
                    tidy(text).is_some()
                });
                if !usable {
                    continue;
                }
                for shorter in [start as usize, start as usize + 1] {
                    let key = previous[shorter];
                    if pending.get(&key).is_some_and(|run| run.count == count) {
                        pending.remove(&key);
                    }
                }
            }
        }
        for run in pending.values() {
            keep(&mut found, text_of(run.start, level - 1), run.count);
        }

        pending = Hashed::default();
        let mut next_alive = Vec::with_capacity(alive.len());
        for &start in &alive {
            let run = &counts[&current[start as usize]];
            if run.count < 2 {
                continue;
            }
            pending.entry(current[start as usize]).or_insert(Run {
                start: run.start,
                count: run.count,
            });
            if start as usize + level < units[start as usize].line_end as usize {
                next_alive.push(start);
            }
        }
        previous.clone_from(&current);
        for &start in &next_alive {
            let i = start as usize;
            current[i] = combine(current[i], full_hash[i + level]);
        }
        // Long repeated lines keep every run alive to the last level, so the
        // work is capped; what has been found so far is kept.
        if steps > max_steps {
            next_alive.clear();
        }
        if next_alive.is_empty() || level == MAX_UNITS {
            for run in pending.values() {
                keep(&mut found, text_of(run.start, level), run.count);
            }
            pending.clear();
        }
        alive = next_alive;
    }

    // Whole lines, so that repeats longer than MAX_UNITS are not missed.
    let mut lines: HashMap<&str, u32> = HashMap::new();
    for line in input.split('\n') {
        let line = line.trim();
        if line.len() >= MIN_BYTES {
            *lines.entry(line).or_insert(0) += 1;
        }
    }
    for (line, count) in lines {
        if count >= 2 {
            keep(&mut found, line, count);
        }
    }

    let mut out: Vec<Candidate<'_>> = found
        .into_iter()
        .map(|(text, count)| Candidate { text, count })
        .collect();
    out.sort_unstable_by(|a, b| a.text.cmp(b.text));
    out
}

fn keep<'a>(found: &mut HashMap<&'a str, u32>, text: &'a str, count: u32) {
    let Some(text) = tidy(text) else {
        return;
    };
    let mut note = |text: &'a str| {
        let entry = found.entry(text).or_insert(0);
        *entry = (*entry).max(count);
    };
    note(text);
    // A run that ends in the shared start of what follows it
    // (".../segments/seg" before "-100.log", "NAME=region" before "-1")
    // cannot be used where it stands, but the part up to its last separator
    // can.
    let cut = text.rfind(|c: char| c.is_whitespace() || "/\\=:,;|#?".contains(c));
    if let Some(shorter) = cut.and_then(|cut| tidy(&text[..cut])) {
        note(shorter);
    }
}

/// Shapes a candidate into something that reads as a unit, or rejects it.
///
/// A legend value starts and ends on a word or a bracket or quote that closes
/// inside it, never spans a column gap, and is not one of the kinds of text
/// that must stay in the body (see [`is_fragile`] and [`has_bare_version`]).
fn tidy(text: &str) -> Option<&str> {
    // Shaping only takes a little off the ends, so text far over the limit
    // cannot come out under it; and each pass below reads the whole text.
    if text.len() > 2 * MAX_BYTES {
        return None;
    }
    let mut text = text;
    let mut passes = 0;
    loop {
        text = trim_numbers(trim_ends(text));
        match unbalanced_end(text) {
            Balance::Even => break,
            Balance::StrayFirst(len) => text = &text[len..],
            Balance::StrayLast(len) => text = &text[..text.len() - len],
            Balance::Hopeless => return None,
        }
        passes += 1;
        if passes > MAX_PASSES {
            return None;
        }
    }
    if text.len() < MIN_BYTES || text.len() > MAX_BYTES {
        return None;
    }
    is_usable(text).then_some(text)
}

/// The content rules for a legend value: no control characters, no column
/// gap, and none of the kinds of text that must stay in the body.
fn is_usable(text: &str) -> bool {
    // The only white space a value may hold is the plain space: a tab would
    // not show, and U+2028 would break the line in some readers.
    !(text
        .chars()
        .any(|c| c.is_control() || (c.is_whitespace() && c != ' '))
        || text.contains("  ")
        || is_fragile(text)
        || has_bare_version(text))
}

fn is_opener(c: char) -> bool {
    matches!(c, '(' | '[' | '{')
}

fn is_closer(c: char) -> bool {
    matches!(c, ')' | ']' | '}')
}

fn is_quote(c: char) -> bool {
    matches!(c, '"' | '`')
}

fn trim_ends(text: &str) -> &str {
    let starts = |c: char| is_word(c) || is_opener(c) || is_quote(c) || "/\\.~@$#-*'<".contains(c);
    let mut text = text.trim_start_matches(|c: char| !starts(c));
    while let Some(rest) = text.strip_prefix("->") {
        text = rest.trim_start_matches(|c: char| !starts(c));
    }
    let mut text = text.trim_end_matches(|c: char| {
        !(is_word(c) || is_closer(c) || is_quote(c) || c == '\'' || c == '>')
    });
    // A ">" may close "Vec<String>" but not end an arrow such as "->" or "=>".
    while let Some(rest) = text.strip_suffix('>') {
        if rest.ends_with(|c: char| is_word(c) || c == '>' || is_closer(c)) {
            break;
        }
        text = rest
            .trim_end_matches(|c: char| !(is_word(c) || is_closer(c) || is_quote(c) || c == '\''));
    }
    text
}

/// Takes stand-alone numbers off both ends ("3 | static int", "Installed: 1"),
/// an unfinished character entity off the end ("... Contribution.&#34") and a
/// single quote that has no partner inside the value.
/// A number at the edge of a value usually belongs to what stands next to it
/// in the text: a column, a time, a longer number.
fn trim_numbers(text: &str) -> &str {
    let mut text = text;
    loop {
        let before = text.len();
        if let Some((first, rest)) = text.split_once(char::is_whitespace) {
            if is_number(first) {
                text = trim_ends(rest);
            }
        }
        if let Some((rest, last)) = text.rsplit_once(char::is_whitespace) {
            if is_number(last) {
                text = trim_ends(rest);
            }
        }
        if let Some(at) = text.rfind('&') {
            let name = &text[at + 1..];
            let name = name.strip_prefix('#').unwrap_or(name);
            if !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric()) {
                text = trim_ends(&text[..at]);
            }
        }
        // A single quote that opens at one edge and closes outside the value,
        // as in "No such file: '/nonexistent" before "/a.zip'".
        if text.matches('\'').count() % 2 == 1 {
            if let Some(rest) = text.strip_suffix('\'') {
                text = trim_ends(rest);
            } else if let Some(rest) = text.strip_prefix('\'') {
                text = trim_ends(rest);
            }
        }
        if text.len() == before {
            return text;
        }
    }
}

fn is_number(word: &str) -> bool {
    word.bytes().any(|b| b.is_ascii_digit())
        && word
            .bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'.' | b',' | b':' | b'-' | b'/' | b'%'))
}

enum Balance {
    Even,
    /// The first character opens something that never closes; its byte length.
    StrayFirst(usize),
    /// The last character closes something that never opened; its byte length.
    StrayLast(usize),
    Hopeless,
}

fn unbalanced_end(text: &str) -> Balance {
    let mut stack: Vec<char> = Vec::new();
    let mut even = true;
    // For each kind of quote: is one open right now?
    let mut open = [false; 2];
    let mut before: Option<char> = None;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '(' | '[' | '{' => stack.push(c),
            ')' | ']' | '}' => {
                let opener = match c {
                    ')' => '(',
                    ']' => '[',
                    _ => '{',
                };
                if stack.pop() != Some(opener) {
                    even = false;
                }
            }
            '"' | '`' => {
                let kind = usize::from(c == '`');
                // An opening quote does not follow a word and a closing quote
                // is not followed by one; `url": "x` pairs up by count only.
                let glued = if open[kind] {
                    chars.peek().copied().is_some_and(is_word)
                } else {
                    before.is_some_and(is_word)
                };
                if glued {
                    even = false;
                }
                open[kind] = !open[kind];
            }
            _ => {}
        }
        before = Some(c);
    }
    if even && stack.is_empty() && !open[0] && !open[1] {
        return Balance::Even;
    }
    let (first, last) = (text.chars().next(), text.chars().next_back());
    match (first, last) {
        (Some(c), _) if is_opener(c) || is_quote(c) => Balance::StrayFirst(c.len_utf8()),
        (_, Some(c)) if is_closer(c) || is_quote(c) => Balance::StrayLast(c.len_utf8()),
        _ => Balance::Hopeless,
    }
}

/// True if a version number stands on its own somewhere in the text, as in
/// `version = "1.0.1"` or `serde 1.0.230`. A version inside a path segment,
/// as in `/usr/lib/python3.11/site-packages`, does not count: there it is
/// part of a name.
pub(crate) fn has_bare_version(text: &str) -> bool {
    text.split(|c: char| c.is_whitespace() || "\"'`=,;:()[]{}<>|".contains(c))
        .any(|piece| {
            // "name@1.2.3" names a version too, unless a path goes on after it
            // ("node_modules/react@18.2.0/index.js").
            let after_at = piece.rsplit_once('@').map(|(_, version)| version);
            starts_with_version(piece).is_some_and(|rest| !rest.starts_with(['/', '\\']))
                || after_at
                    .and_then(starts_with_version)
                    .is_some_and(|rest| !rest.starts_with(['/', '\\']))
        })
}

/// If `piece` begins with a version number, optionally after `^`, `~` or `v`,
/// returns what follows the version.
fn starts_with_version(piece: &str) -> Option<&str> {
    let piece = piece.trim_start_matches(['^', '~']);
    let piece = piece.strip_prefix(['v', 'V']).unwrap_or(piece);
    let digits = piece.bytes().take_while(u8::is_ascii_digit).count();
    let rest = &piece.as_bytes()[digits..];
    if digits == 0 || rest.len() < 2 || rest[0] != b'.' || !rest[1].is_ascii_digit() {
        return None;
    }
    let version = piece
        .bytes()
        .take_while(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'+' | b'_'))
        .count();
    Some(&piece[version..])
}

/// Text where a single wrong character changes the meaning and nothing in the
/// context would reveal it: hashes (seven or more hexadecimal characters with
/// a digit and a letter among them), long identifiers, numbers of six digits
/// or more with or without `,` or `_` between groups, anything mostly digits.
/// Such text stays in the body as it is.
pub(crate) fn is_fragile(text: &str) -> bool {
    let mut letters = 0usize;
    let mut digits = 0usize;
    let mut run = 0usize;
    let mut run_digits = 0usize;
    let mut run_hex = true;
    let mut long_code = false;
    let mut close_run = |run: usize, run_digits: usize, run_hex: bool| {
        let mixed = run_digits > 0 && run_digits < run;
        let hash = run_hex && ((run >= 7 && mixed) || (run >= 12 && run_digits > 0));
        if hash || (run >= 20 && mixed) {
            long_code = true;
        }
    };

    for c in text.chars() {
        if c.is_alphanumeric() {
            if c.is_ascii_digit() {
                digits += 1;
                run_digits += 1;
            } else {
                letters += 1;
            }
            run += 1;
            run_hex &= c.is_ascii_hexdigit();
        } else {
            close_run(run, run_digits, run_hex);
            run = 0;
            run_digits = 0;
            run_hex = true;
        }
    }
    close_run(run, run_digits, run_hex);

    letters + digits == 0
        || digits > letters
        || long_code
        || has_long_number(text)
        || has_clock_time(text)
}

/// True if the text has a time of day in it, as in `02:09:33` or `13:57`.
fn has_clock_time(text: &str) -> bool {
    let bytes = text.as_bytes();
    let digit = |i: usize| bytes.get(i).is_some_and(u8::is_ascii_digit);
    bytes
        .iter()
        .enumerate()
        .any(|(at, &b)| b == b':' && at > 0 && digit(at - 1) && digit(at + 1) && digit(at + 2))
}

/// True if the text has a number of six digits or more, counting through the
/// `,` or `_` that some programs put between groups of digits.
fn has_long_number(text: &str) -> bool {
    let bytes = text.as_bytes();
    let mut digits = 0usize;
    for (at, &byte) in bytes.iter().enumerate() {
        if byte.is_ascii_digit() {
            digits += 1;
            if digits >= 6 {
                return true;
            }
        } else {
            let groups = matches!(byte, b',' | b'_')
                && at > 0
                && bytes[at - 1].is_ascii_digit()
                && bytes.get(at + 1).is_some_and(u8::is_ascii_digit);
            if !groups {
                digits = 0;
            }
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(input: &str) -> Vec<(&str, u32)> {
        mine(input).into_iter().map(|c| (c.text, c.count)).collect()
    }

    #[test]
    fn finds_a_shared_path_prefix_without_its_trailing_slash() {
        let input = "/home/user/project/src/a.rs\n/home/user/project/src/b.rs\n/home/user/project/src/c.rs\n";
        let found = texts(input);
        assert!(found.contains(&("/home/user/project/src", 3)), "{found:?}");
        // Parts of the prefix that repeat exactly as often are not listed
        // separately, except the folder above, which is the fallback.
        assert_eq!(
            found,
            [("/home/user/project", 3), ("/home/user/project/src", 3)]
        );
    }

    #[test]
    fn falls_back_to_the_parts_when_the_longest_run_cannot_be_used() {
        // A column gap, a time and an unclosed bracket in the middle.
        let gap: String = (0..5)
            .map(|i| format!("WARN  [db-pool] connection acquire slow; retrying, attempt {i}\n"))
            .collect();
        let found = texts(&gap);
        assert!(
            found.contains(&("[db-pool] connection acquire slow; retrying, attempt", 5)),
            "{found:?}"
        );

        let sql: String = (0..5)
            .map(|i| {
                format!("INSERT INTO audit_events (tenant, action) VALUES ('acme', 'login', 'user{i}@example.com');\n")
            })
            .collect();
        let found = texts(&sql);
        assert!(
            found.contains(&("INSERT INTO audit_events (tenant, action) VALUES", 5)),
            "{found:?}"
        );

        let ragged: String = (100..105)
            .map(|i| format!("/srv/cluster/volumes/segments/seg-{i}.log\n"))
            .collect();
        let found = texts(&ragged);
        assert!(
            found.contains(&("/srv/cluster/volumes/segments", 5)),
            "{found:?}"
        );
    }

    #[test]
    fn numbers_and_entities_at_the_edges_are_left_out() {
        assert_eq!(
            tidy("3 | static int unused_helper"),
            Some("static int unused_helper")
        );
        assert_eq!(tidy("Installed version: 1"), Some("Installed version"));
        assert_eq!(
            tidy("as &#34;Not a Contribution.&#34"),
            Some("as &#34;Not a Contribution")
        );
        assert_eq!(tidy("Sun Dec 27 02:09:32 2026 kworker"), None);
        assert_eq!(
            tidy("drwxr-xr-x 2 root root"),
            Some("drwxr-xr-x 2 root root")
        );
    }

    #[test]
    fn versions_after_a_name_count_unless_a_path_goes_on() {
        assert!(has_bare_version("\"req\": \"^1.0.0\""));
        assert!(has_bare_version("requires lodash ~4.17.21 from registry"));
        assert!(has_bare_version("typescript@5.4.5 deduped"));
        assert!(has_bare_version("crates.io-index#proc-macro2@1.0.107"));
        assert!(!has_bare_version(
            "node_modules/.pnpm/react@18.2.0/node_modules/react"
        ));
        assert!(!has_bare_version("/usr/lib/python3.11/site-packages"));
    }

    #[test]
    fn keeps_the_parts_around_a_hash() {
        let input: String = (0..5)
            .map(|i| format!("/tmp/work/78af181a-888a-5120-962f-18c8432b77ed/scratch/project/src/file{i}.rs\n"))
            .collect();
        let found = texts(&input);
        assert!(found.contains(&("/scratch/project/src", 5)), "{found:?}");
        assert!(
            found.iter().all(|(t, _)| !t.contains("18c8432b77ed")),
            "{found:?}"
        );
    }

    #[test]
    fn keeps_a_shorter_prefix_when_it_repeats_more_often() {
        let input = "/srv/app/web/static/a\n/srv/app/web/static/b\n/srv/app/web/logs/c\n/srv/app/web/logs/d\n";
        let found = texts(input);
        assert!(found.contains(&("/srv/app/web/static", 2)), "{found:?}");
        assert!(found.contains(&("/srv/app/web", 4)), "{found:?}");
    }

    #[test]
    fn finds_repeated_whole_lines_longer_than_the_phrase_limit() {
        let line = (0..25)
            .map(|i| format!("word{i}x"))
            .collect::<Vec<_>>()
            .join(" + ");
        let input = format!("{line}\nother\n{line}\n");
        let found = mine(&input);
        assert!(found.iter().any(|c| c.text == line && c.count == 2));
    }

    #[test]
    fn does_not_cross_lines() {
        let input = "alpha beta\ngamma delta\nalpha beta\ngamma delta\n";
        assert!(mine(input).iter().all(|c| !c.text.contains('\n')));
    }

    #[test]
    fn leaves_hashes_and_digit_strings_alone() {
        assert!(is_fragile("9f86d081884c7d659a2feaa0c55ad015"));
        assert!(is_fragile("2026-12-26 10:15:02"));
        assert!(is_fragile("sha512-Zx3kQm9Lw2Tn8Vb4Rc7Yd1Fg6Hj0"));
        assert!(is_fragile("--------"));
        assert!(is_fragile("avatars.githubusercontent.com/u/19864447"));
        assert!(!is_fragile("/usr/lib/python3.11/site-packages"));
        assert!(!is_fragile("https://registry.npmjs.org"));
        assert!(!is_fragile("error: cannot find module"));
    }

    #[test]
    fn a_version_on_its_own_is_never_a_candidate() {
        assert!(has_bare_version("version = \"1.0.1\""));
        assert!(has_bare_version("serde v1.0.230"));
        assert!(has_bare_version("\"windows-link 0.2.1\""));
        assert!(!has_bare_version("/usr/lib/python3.11/site-packages"));
        assert!(!has_bare_version(
            "node_modules/.pnpm/react@18.2.0/node_modules/react"
        ));
    }

    #[test]
    fn candidates_are_shaped_into_whole_units() {
        assert_eq!(tidy("/home/user/project/"), Some("/home/user/project"));
        assert_eq!(tidy(": src/codec/header.rs:"), Some("src/codec/header.rs"));
        assert_eq!(tidy("\"wasm-bindgen"), Some("wasm-bindgen"));
        assert_eq!(tidy("(&self) -> String {"), Some("(&self) -> String"));
        assert_eq!(tidy("-> Option<String>"), Some("Option<String>"));
        assert_eq!(tidy("\"type\": \"string\""), Some("\"type\": \"string\""));
        assert_eq!(tidy("amd64        GNU C compiler"), None);
        assert_eq!(tidy("a) and (b long text"), None);
        assert_eq!(tidy("html_url\": \"https://github.com"), None);
    }

    #[test]
    fn same_input_gives_the_same_candidates_in_the_same_order() {
        let input = "a/b/c/d one\na/b/c/d two\nx y z w v\nx y z w v\n".repeat(3);
        assert_eq!(mine(&input), mine(&input));
    }

    #[test]
    fn handles_text_without_repeats_or_content() {
        assert!(mine("").is_empty());
        assert!(mine("\n\n\n").is_empty());
        assert!(mine("one two three four five six").is_empty());
    }
}
