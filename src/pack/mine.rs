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
    let mut pending: HashMap<u64, Run> = HashMap::new();
    let mut found: HashMap<&str, u32> = HashMap::new();
    let mut usable_runs: HashMap<u64, bool> = HashMap::new();

    let text_of = |start: u32, len: usize| -> &str {
        let first = units[start as usize];
        let last = units[start as usize + len - 1];
        &input[first.core_start as usize..last.end as usize]
    };

    for level in 1..=MAX_UNITS {
        if alive.is_empty() {
            break;
        }
        let mut counts: HashMap<u64, Run> = HashMap::with_capacity(alive.len());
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
                // Only a run that may itself be aliased can stand in for its
                // parts. Under a run with a hash in it, the parts around the
                // hash stay candidates.
                let usable = *usable_runs
                    .entry(key)
                    .or_insert_with(|| is_usable(text_of(start, level)));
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

        pending = HashMap::new();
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
    if let Some(text) = tidy(text) {
        let entry = found.entry(text).or_insert(0);
        *entry = (*entry).max(count);
    }
}

/// Shapes a candidate into something that reads as a unit, or rejects it.
///
/// A legend value starts and ends on a word or a bracket or quote that closes
/// inside it, never spans a column gap, and is not one of the kinds of text
/// that must stay in the body (see [`is_fragile`] and [`has_bare_version`]).
fn tidy(text: &str) -> Option<&str> {
    let mut text = text;
    loop {
        text = trim_ends(text);
        match unbalanced_end(text) {
            Balance::Even => break,
            Balance::StrayFirst(len) => text = &text[len..],
            Balance::StrayLast(len) => text = &text[..text.len() - len],
            Balance::Hopeless => return None,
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
    !(text.chars().any(char::is_control)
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
            let piece = piece.strip_prefix(['v', 'V']).unwrap_or(piece);
            let digits = piece.bytes().take_while(u8::is_ascii_digit).count();
            let rest = &piece.as_bytes()[digits..];
            digits > 0 && rest.len() >= 2 && rest[0] == b'.' && rest[1].is_ascii_digit()
        })
}

/// Text where a single wrong character changes the meaning and nothing in the
/// context would reveal it: hashes, long identifiers, numbers of six digits or
/// more, anything mostly digits.
/// Such text stays in the body as it is.
pub(crate) fn is_fragile(text: &str) -> bool {
    let mut letters = 0usize;
    let mut digits = 0usize;
    let mut run = 0usize;
    let mut run_digits = 0usize;
    let mut run_hex = true;
    let mut long_code = false;
    let mut long_number = false;

    let mut digit_run = 0usize;
    let mut close_run = |run: usize, run_digits: usize, run_hex: bool| {
        let mixed = run_digits > 0 && run_digits < run;
        if (run >= 12 && run_hex && run_digits > 0) || (run >= 20 && mixed) {
            long_code = true;
        }
    };

    for c in text.chars() {
        if c.is_alphanumeric() {
            if c.is_ascii_digit() {
                digits += 1;
                run_digits += 1;
                digit_run += 1;
                long_number |= digit_run >= 6;
            } else {
                letters += 1;
                digit_run = 0;
            }
            run += 1;
            run_hex &= c.is_ascii_hexdigit();
        } else {
            close_run(run, run_digits, run_hex);
            run = 0;
            run_digits = 0;
            run_hex = true;
            digit_run = 0;
        }
    }
    close_run(run, run_digits, run_hex);

    letters + digits == 0 || digits > letters || long_code || long_number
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
        // Parts of the prefix that repeat exactly as often are not listed separately.
        assert!(
            !found.iter().any(|(t, _)| *t == "/home/user/project"),
            "{found:?}"
        );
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
