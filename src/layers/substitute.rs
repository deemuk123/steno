//! Lossless phrase substitution.
//!
//! Text is read as tokens, each starting at the beginning of the text or right
//! after whitespace. Codes are only recognised at the start of a token, so
//! they are never expanded inside a word. Two marks keep the result reversible:
//!
//! - `^` before a code: the phrase started with a capital letter.
//! - `~` before a token: the original text already looked like a code (or a
//!   marked code), so leave it alone when restoring.

use std::collections::HashSet;

use crate::dictionary::DictionarySet;

const CAPITAL: char = '^';
const LITERAL: char = '~';

/// Replace verbose phrases with short codes. `desubstitute` with the same
/// dictionary returns exactly `text`.
///
/// Only whole phrases match, longest first, written as in the dictionary or
/// with a capital first letter. Any other capitalisation is left as it is.
pub fn substitute(text: &str, dict: &DictionarySet) -> String {
    let table = Table::new(dict);
    let mut out = String::with_capacity(text.len());
    let mut rest = text;

    while !rest.is_empty() {
        if let Some((phrase_len, code, capital)) = table.match_phrase(rest) {
            if capital {
                out.push(CAPITAL);
            }
            out.push_str(code);
            rest = &rest[phrase_len..];
        } else if table.looks_encoded(rest) {
            out.push(LITERAL);
        }
        rest = copy_to_next_token(rest, &mut out);
    }
    out
}

/// Reverse `substitute`.
pub fn desubstitute(text: &str, dict: &DictionarySet) -> String {
    let table = Table::new(dict);
    let mut out = String::with_capacity(text.len());
    let mut rest = text;

    while !rest.is_empty() {
        let body = rest.trim_start_matches(is_mark);
        let marks = &rest[..rest.len() - body.len()];
        if let Some((phrase, code)) = table.match_code(body) {
            if marks.starts_with(LITERAL) {
                rest = &rest[LITERAL.len_utf8()..];
            } else if marks.is_empty() {
                out.push_str(phrase);
                rest = &body[code.len()..];
            } else if let ("^", Some(capitalized)) = (marks, capitalize(phrase)) {
                out.push_str(&capitalized);
                rest = &body[code.len()..];
            }
        }
        rest = copy_to_next_token(rest, &mut out);
    }
    out
}

/// The dictionary entries that can be reversed without ambiguity.
struct Table<'a> {
    /// (phrase, code), longest phrase first.
    by_phrase: Vec<(&'a str, &'a str)>,
    /// (phrase, code), longest code first.
    by_code: Vec<(&'a str, &'a str)>,
}

impl<'a> Table<'a> {
    fn new(dict: &'a DictionarySet) -> Self {
        let mut entries: Vec<(&str, &str)> = dict
            .entries
            .iter()
            .map(|(phrase, code)| (phrase.as_str(), code.as_str()))
            .filter(|(phrase, code)| {
                !code.is_empty()
                    && code.len() < phrase.len()
                    && !code.contains(is_space)
                    && !code.starts_with(is_mark)
                    && !phrase.starts_with(is_space)
            })
            .collect();
        // HashMap order is random. Sort so that both directions keep the same
        // entry when two phrases share a code.
        entries.sort_unstable();
        let mut seen = HashSet::new();
        entries.retain(|(_, code)| seen.insert(*code));

        let mut by_code = entries.clone();
        by_code.sort_by_key(|(_, code)| std::cmp::Reverse(code.len()));
        entries.sort_by_key(|(phrase, _)| std::cmp::Reverse(phrase.len()));
        Self {
            by_phrase: entries,
            by_code,
        }
    }

    /// Match a phrase at the start of `rest`: its length, its code, and whether
    /// it needs the capital mark.
    fn match_phrase(&self, rest: &str) -> Option<(usize, &'a str, bool)> {
        self.by_phrase.iter().find_map(|&(phrase, code)| {
            let capital = match rest.strip_prefix(phrase) {
                Some(_) => false,
                None if starts_with_capitalized(rest, phrase) => true,
                None => return None,
            };
            let after = &rest[phrase.len()..];
            let saves = code.len() + usize::from(capital) < phrase.len();
            // The text after the phrase could join up with the code to form a
            // longer code. Only substitute if it will be read back as `code`.
            (saves && at_boundary(after) && self.reads_back_as(code, after)).then_some((
                phrase.len(),
                code,
                capital,
            ))
        })
    }

    fn reads_back_as(&self, code: &str, after: &str) -> bool {
        let tail = &after[..after.find(is_space).unwrap_or(after.len())];
        let token = format!("{code}{tail}");
        self.match_code(&token)
            .is_some_and(|(_, found)| found == code)
    }

    /// Match the longest code at the start of `rest`.
    fn match_code(&self, rest: &str) -> Option<(&'a str, &'a str)> {
        self.by_code
            .iter()
            .copied()
            .find(|(_, code)| rest.strip_prefix(code).is_some_and(at_boundary))
    }

    fn looks_encoded(&self, rest: &str) -> bool {
        self.match_code(rest.trim_start_matches(is_mark)).is_some()
    }
}

fn is_mark(c: char) -> bool {
    c == CAPITAL || c == LITERAL
}

fn is_space(c: char) -> bool {
    matches!(c, ' ' | '\n' | '\t' | '\r')
}

fn at_boundary(after: &str) -> bool {
    after
        .chars()
        .next()
        .is_none_or(|c| is_space(c) || matches!(c, '.' | ',' | ':'))
}

/// Copy the rest of the current token and the whitespace after it.
fn copy_to_next_token<'t>(rest: &'t str, out: &mut String) -> &'t str {
    let token_end = rest.find(is_space).unwrap_or(rest.len());
    let next = rest[token_end..]
        .find(|c| !is_space(c))
        .map_or(rest.len(), |i| token_end + i);
    out.push_str(&rest[..next]);
    &rest[next..]
}

/// `phrase` with its first letter in upper case, if that is an ASCII change.
fn capitalize(phrase: &str) -> Option<String> {
    let first = phrase.chars().next().filter(char::is_ascii_lowercase)?;
    Some(format!("{}{}", first.to_ascii_uppercase(), &phrase[1..]))
}

fn starts_with_capitalized(rest: &str, phrase: &str) -> bool {
    let (rest, phrase) = (rest.as_bytes(), phrase.as_bytes());
    rest.len() >= phrase.len()
        && phrase[0].is_ascii_lowercase()
        && rest[0] == phrase[0].to_ascii_uppercase()
        && rest[1..phrase.len()] == phrase[1..]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dictionary::load_core;

    #[test]
    fn test_substitutes_known_phrase() {
        let dict = load_core();
        let result = substitute("in order to succeed", &dict);
        assert!(result.contains("→"), "expected → but got: {}", result);
    }

    #[test]
    fn test_no_change_on_unknown() {
        let dict = load_core();
        let input = "completely unknown phrase xyz";
        assert_eq!(substitute(input, &dict), input);
    }

    #[test]
    fn test_roundtrip() {
        let dict = load_core();
        let original = "for example this is in order to demonstrate";
        let compressed = substitute(original, &dict);
        let restored = desubstitute(&compressed, &dict);
        assert_eq!(restored, original);
    }

    #[test]
    fn test_empty_dict_passthrough() {
        let dict = DictionarySet::new();
        let input = "in order to test";
        assert_eq!(substitute(input, &dict), input);
    }
}
