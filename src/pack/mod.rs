//! Per-input packing: give repeated text a short alias, list the aliases in a
//! legend at the top, and keep the result only if a real tokenizer says it is
//! smaller. [`unpack`] restores the original byte for byte.
//!
#![cfg_attr(feature = "o200k", doc = "```")]
#![cfg_attr(not(feature = "o200k"), doc = "```ignore")]
//! use steno::pack::{pack, unpack, PackOptions};
//!
//! let listing: String = (0..40)
//!     .map(|i| format!("/home/user/project/src/components/file{i}.tsx\n"))
//!     .collect();
//! let packed = pack(&listing, &PackOptions::default());
//! assert!(packed.changed);
//! let tokens = packed.tokens.unwrap();
//! assert!(tokens.after < tokens.before);
//! assert_eq!(unpack(&packed.text).unwrap(), listing);
//! ```
//!
//! Four promises hold for every input:
//!
//! 1. **Exact.** `unpack(pack(x).text) == x`. The packer checks this itself
//!    before it returns anything other than the input.
//! 2. **Never worse.** If the packed form does not beat the original by the
//!    configured margin, counted with the tokenizer, the input comes back
//!    unchanged. (One exception, needed for promise 1: input that itself
//!    begins with a steno header gets a short `raw` header in front.)
//! 3. **Stable.** The same input and options always give the same output.
//! 4. **No surprises.** No network, no files, no state between calls.

mod format;
mod mine;
mod tokens;

pub use format::{unpack, unpack_with_limit, UnpackError, MAGIC, MARKERS, UNPACK_LIMIT};
#[cfg(feature = "o200k")]
pub use tokens::O200k;
pub use tokens::TokenCounter;

use format::Seg;
use std::cmp::Reverse;
use std::collections::BinaryHeap;

/// Tokens one reference costs in the body: the marker and the number.
const REF_TOKENS: i64 = 2;
/// Tokens a legend line costs on top of its value: marker, number, `=`, line break.
const LEGEND_TOKENS: i64 = 3;
/// An alias value must be at least this many tokens long.
const MIN_VALUE_TOKENS: usize = 4;
/// Upper bound on tokenizer work spent checking aliases, in bytes of text.
/// A fixed amount of work, not a time limit, so the output stays the same on
/// a slow machine.
const WORK_BUDGET: usize = 6 << 20;
/// Upper bound on how many candidates are looked at.
const MAX_EVALUATIONS: usize = 4000;
/// Upper bound on how many candidates are scored with the tokenizer. When
/// mining finds more, the ones with the largest possible saving are kept.
const MAX_SCORED: usize = 8192;
/// Upper bound on the text searched for candidates while choosing aliases, in
/// bytes. Like [`WORK_BUDGET`] it is an amount of work, not a time limit.
const SCAN_BUDGET: usize = 192 << 20;

/// Settings for [`pack`]. The defaults are meant for text a model will read.
///
/// Start from [`PackOptions::default`] and change the fields you need; more
/// settings may be added later.
///
/// ```
/// let mut options = steno::pack::PackOptions::default();
/// options.checksum = true;
/// ```
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct PackOptions {
    /// Most aliases a legend may have.
    pub max_aliases: usize,
    /// Inputs shorter than this many bytes are returned unchanged.
    pub min_input_bytes: usize,
    /// Inputs longer than this many bytes are returned unchanged.
    pub max_input_bytes: usize,
    /// The packed form must be at least this many tokens smaller.
    pub min_saving_tokens: usize,
    /// The packed form must be at least this many thousandths smaller
    /// (50 means 5%).
    pub min_saving_permille: usize,
    /// Each alias must save at least this many tokens after paying for its
    /// legend line.
    pub min_alias_gain: usize,
    /// Number of the first alias. Leave it at 1 for a text that stands alone.
    /// A caller that packs many texts for the same reader can continue the
    /// numbering from text to text, so that a number seen outside its text
    /// still points to one value.
    pub first_alias: usize,
    /// Add a one-sentence explanation for the reader to the header line.
    pub note: bool,
    /// Put a checksum of the original in the header so damage is detected on
    /// unpack. Costs a few tokens; meant for files, not for text shown to a model.
    pub checksum: bool,
}

impl Default for PackOptions {
    fn default() -> Self {
        PackOptions {
            max_aliases: 32,
            min_input_bytes: 256,
            max_input_bytes: 1 << 20,
            min_saving_tokens: 16,
            min_saving_permille: 50,
            min_alias_gain: 12,
            first_alias: 1,
            note: true,
            checksum: false,
        }
    }
}

/// Why nothing was aliased.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Skipped {
    /// Shorter than [`PackOptions::min_input_bytes`].
    TooSmall,
    /// Longer than [`PackOptions::max_input_bytes`].
    TooLarge,
    /// Every marker character already occurs in the text.
    NoFreeMarker,
    /// Nothing repeats often enough to pay for a legend line.
    NothingToAlias,
    /// A packed form was built but did not beat the original by the margin.
    NotSmallerEnough,
    /// A packed form was built but did not restore to the input, so it was
    /// thrown away. This is a bug in steno; the input is still returned intact.
    SelfCheckFailed,
}

/// One legend entry of a packed text.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Alias {
    /// Its number in the legend.
    pub number: usize,
    /// The text the alias stands for.
    pub value: String,
    /// How many times the body uses it.
    pub uses: usize,
}

/// Token counts of an input and of what [`pack`] returned for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Tokens {
    /// Tokens in the input.
    pub before: usize,
    /// Tokens in the returned text.
    pub after: usize,
}

/// What [`pack`] returns. One of three things happened:
///
/// - The text was packed: `changed` is true and `skipped` is `None`.
/// - The text was left alone: `changed` is false and `skipped` says why.
/// - The text itself begins with a steno header, so it was wrapped in a `raw`
///   header to keep it restorable: `changed` is true, `skipped` says why
///   nothing was aliased, and `text` is a few tokens larger than the input.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct Packed {
    /// The text to use: the packed form, the wrapped form, or the input as it was.
    pub text: String,
    /// True if `text` differs from the input. Then [`unpack`] is needed to get
    /// the input back.
    pub changed: bool,
    /// Token counts, when the packer got far enough to count. Inputs that
    /// are skipped early are not counted, so that skipping costs no time.
    pub tokens: Option<Tokens>,
    /// Legend entries, in order. Empty when nothing was aliased.
    pub aliases: Vec<Alias>,
    /// Set when nothing was aliased, with the reason.
    pub skipped: Option<Skipped>,
}

/// Packs `input`, counting tokens with `o200k_base`.
#[cfg(feature = "o200k")]
pub fn pack(input: &str, options: &PackOptions) -> Packed {
    pack_with(input, options, &O200k)
}

/// Packs `input`, counting tokens with `counter`.
pub fn pack_with(input: &str, options: &PackOptions, counter: &dyn TokenCounter) -> Packed {
    let attempt = if input.len() < options.min_input_bytes {
        Err((Skipped::TooSmall, None))
    } else if input.len() > options.max_input_bytes {
        Err((Skipped::TooLarge, None))
    } else {
        build(input, options, counter)
    };

    match attempt {
        Ok(packed) => packed,
        Err((reason, tokens)) => unchanged(input, options, counter, reason, tokens),
    }
}

/// The result for input that is not packed. Text that already begins with a
/// steno header is wrapped, because returned as it is it would be taken for
/// packed text on the way back.
fn unchanged(
    input: &str,
    options: &PackOptions,
    counter: &dyn TokenCounter,
    reason: Skipped,
    counted: Option<usize>,
) -> Packed {
    if format::looks_packed(input) {
        let sum = options.checksum.then(|| format::checksum(input));
        let text = format::render_raw(input, sum.as_deref());
        let tokens = Tokens {
            before: counted.unwrap_or_else(|| counter.count(input)),
            after: counter.count(&text),
        };
        return Packed {
            text,
            changed: true,
            tokens: Some(tokens),
            aliases: Vec::new(),
            skipped: Some(reason),
        };
    }
    Packed {
        text: input.to_string(),
        changed: false,
        tokens: counted.map(|before| Tokens {
            before,
            after: before,
        }),
        aliases: Vec::new(),
        skipped: Some(reason),
    }
}

struct Line<'a> {
    /// Bytes of the original line.
    len: usize,
    segs: Vec<Seg<'a>>,
    /// Tokens of the rendered line with its line break; counted on first use.
    tokens: Option<usize>,
}

struct Scored<'a> {
    text: &'a str,
    tokens: i64,
    /// The value begins with a path separator, which is a boundary in itself.
    starts_at_separator: bool,
}

/// Characters an alias may directly follow.
const BEFORE: &str = "/\\\"'([{<=:,;|`";
/// Characters that may directly follow an alias.
const AFTER: &str = "/\\\"')]}>=:,;|`#?";

/// Builds the packed form, or says why not, with the input's token count if
/// it was needed along the way.
fn build(
    input: &str,
    options: &PackOptions,
    counter: &dyn TokenCounter,
) -> Result<Packed, (Skipped, Option<usize>)> {
    let marker = MARKERS
        .iter()
        .copied()
        .find(|&m| !input.contains(m))
        .ok_or((Skipped::NoFreeMarker, None))?;

    // Before the tokenizer is touched (loading it takes tens of milliseconds),
    // drop what cannot pay even if every three bytes were a token, and stop if
    // what is left could not reach the required saving. Most inputs end here.
    let min_gain = i64::try_from(options.min_alias_gain).unwrap_or(i64::MAX);
    let min_saving = i64::try_from(options.min_saving_tokens).unwrap_or(i64::MAX);
    let at_best = |c: &mine::Candidate<'_>| estimate(i64::from(c.count), generous_tokens(c.text));
    let mut candidates: Vec<mine::Candidate<'_>> = mine::mine(input)
        .into_iter()
        .filter(|c| at_best(c) >= min_gain)
        .collect();
    let best_case: i64 = candidates
        .iter()
        .map(at_best)
        .fold(0i64, i64::saturating_add);
    if best_case < min_saving {
        return Err((Skipped::NothingToAlias, None));
    }
    if candidates.len() > MAX_SCORED {
        candidates.sort_by(|a, b| at_best(b).cmp(&at_best(a)).then(a.text.cmp(b.text)));
        candidates.truncate(MAX_SCORED);
    }

    // Score candidates by the tokens they would save if every mined
    // occurrence were replaced. The estimate only decides the order in which
    // candidates are tried; acceptance below uses real counts.
    let mut scored: Vec<Scored<'_>> = Vec::new();
    let mut heap: BinaryHeap<(i64, Reverse<usize>)> = BinaryHeap::new();
    for candidate in candidates {
        // Count the value the way it stands in the text: a word after a space
        // is often one token where the bare word is two.
        let at = candidate.text.as_ptr() as usize - input.as_ptr() as usize;
        let in_place = match at.checked_sub(1) {
            Some(before) if input.as_bytes()[before] == b' ' => {
                &input[before..at + candidate.text.len()]
            }
            _ => candidate.text,
        };
        let tokens = counter.count(in_place);
        if tokens < MIN_VALUE_TOKENS {
            continue;
        }
        let tokens = tokens as i64;
        let gain = estimate(i64::from(candidate.count), tokens);
        if gain < min_gain {
            continue;
        }
        heap.push((gain, Reverse(scored.len())));
        scored.push(Scored {
            text: candidate.text,
            tokens,
            starts_at_separator: candidate.text.starts_with(['/', '\\']),
        });
    }
    if heap.is_empty() {
        return Err((Skipped::NothingToAlias, None));
    }

    let mut lines: Vec<Line<'_>> = input
        .split('\n')
        .map(|line| Line {
            len: line.len(),
            segs: if line.is_empty() {
                Vec::new()
            } else {
                vec![Seg::Text(line)]
            },
            tokens: None,
        })
        .collect();
    let first_alias = options.first_alias.max(1);
    let mut legend: Vec<&str> = Vec::new();
    let mut uses: Vec<usize> = Vec::new();
    let mut work = 0usize;
    let mut scanned = 0usize;
    let mut evaluations = 0usize;
    let mut scratch = String::new();
    // Where each line starts in the input, and for each candidate that has
    // been looked at, the lines it occurs in.
    let line_starts: Vec<usize> = std::iter::once(0)
        .chain(input.match_indices('\n').map(|(at, _)| at + 1))
        .collect();
    let mut found_in: Vec<Option<Vec<u32>>> = vec![None; scored.len()];

    while let Some((claimed, Reverse(index))) = heap.pop() {
        if legend.len() >= options.max_aliases
            || work > WORK_BUDGET
            || scanned > SCAN_BUDGET
            || evaluations >= MAX_EVALUATIONS
        {
            break;
        }
        evaluations += 1;
        let candidate = &scored[index];
        if legend.iter().any(|value| look_alike(value, candidate.text)) {
            continue;
        }

        let in_lines = found_in[index].get_or_insert_with(|| {
            scanned += input.len();
            let mut in_lines: Vec<u32> = Vec::new();
            for (at, _) in input.match_indices(candidate.text) {
                let line = (line_starts.partition_point(|&start| start <= at) - 1) as u32;
                if in_lines.last() != Some(&line) {
                    in_lines.push(line);
                }
            }
            in_lines
        });

        // Earlier aliases may have taken some of this candidate's occurrences.
        let mut occurrences = 0usize;
        for &at in in_lines.iter() {
            let line = &lines[at as usize];
            scanned += line.len;
            occurrences += count_in(&line.segs, candidate);
        }
        if occurrences < 2 {
            continue;
        }
        let gain = estimate(occurrences as i64, candidate.tokens);
        if gain < min_gain {
            continue;
        }
        if gain < claimed && heap.peek().is_some_and(|&(next, _)| next > gain) {
            heap.push((gain, Reverse(index)));
            continue;
        }

        // Real cost: re-count every line the alias would change.
        let alias = first_alias + legend.len();
        let mut delta = 0i64;
        let mut changed: Vec<(usize, Vec<Seg<'_>>, usize)> = Vec::new();
        for &at in in_lines.iter() {
            let at = at as usize;
            let line = &mut lines[at];
            if count_in(&line.segs, candidate) == 0 {
                continue;
            }
            let before = match line.tokens {
                Some(tokens) => tokens,
                None => {
                    let tokens = count_line(&line.segs, marker, counter, &mut scratch, &mut work);
                    line.tokens = Some(tokens);
                    tokens
                }
            };
            let segs = replace_in(&line.segs, candidate, alias);
            let after = count_line(&segs, marker, counter, &mut scratch, &mut work);
            delta += after as i64 - before as i64;
            changed.push((at, segs, after));
        }
        scratch.clear();
        format::render_legend_line(&mut scratch, marker, alias, candidate.text);
        let legend_cost = counter.count(&scratch) as i64;
        if (delta + legend_cost).saturating_add(min_gain) > 0 {
            continue;
        }

        for (at, segs, tokens) in changed {
            lines[at].segs = segs;
            lines[at].tokens = Some(tokens);
        }
        legend.push(candidate.text);
        uses.push(occurrences);
    }

    if legend.is_empty() {
        return Err((Skipped::NothingToAlias, None));
    }

    let sum = options.checksum.then(|| format::checksum(input));
    let body: Vec<Vec<Seg<'_>>> = lines.into_iter().map(|line| line.segs).collect();
    let text = format::render(
        marker,
        first_alias,
        &legend,
        &body,
        options.note,
        sum.as_deref(),
    );

    let tokens_before = counter.count(input);
    let tokens_after = counter.count(&text);
    let needed = options.min_saving_tokens.max(
        tokens_before
            .saturating_mul(options.min_saving_permille)
            .div_ceil(1000),
    );
    if tokens_after.saturating_add(needed) > tokens_before {
        return Err((Skipped::NotSmallerEnough, Some(tokens_before)));
    }

    // The promise is exactness, so check it on this very output.
    let restored = unpack_with_limit(&text, input.len());
    if restored.as_deref() != Ok(input) {
        debug_assert!(
            false,
            "pack produced text that does not restore: {restored:?}"
        );
        return Err((Skipped::SelfCheckFailed, Some(tokens_before)));
    }

    Ok(Packed {
        text,
        changed: true,
        tokens: Some(Tokens {
            before: tokens_before,
            after: tokens_after,
        }),
        aliases: legend
            .iter()
            .zip(uses)
            .enumerate()
            .map(|(index, (value, uses))| Alias {
                number: first_alias + index,
                value: value.to_string(),
                uses,
            })
            .collect(),
        skipped: None,
    })
}

/// An upper bound on the tokens of ordinary text: one per three bytes. Real
/// paths, words and phrases come to four or five bytes per token.
fn generous_tokens(text: &str) -> i64 {
    (text.len() as i64 + 2) / 3
}

/// Tokens saved by aliasing a value of `tokens` tokens that occurs `count` times.
fn estimate(count: i64, tokens: i64) -> i64 {
    count * (tokens - REF_TOKENS) - (tokens + LEGEND_TOKENS)
}

fn count_line(
    segs: &[Seg<'_>],
    marker: char,
    counter: &dyn TokenCounter,
    scratch: &mut String,
    work: &mut usize,
) -> usize {
    scratch.clear();
    format::render_line(scratch, segs, marker);
    scratch.push('\n');
    *work += scratch.len();
    counter.count(scratch)
}

/// Positions of `candidate` in `text`, left to right without overlap.
///
/// An occurrence only counts where the value stands as a whole unit: after the
/// start of the line, a space, a path separator, a quote, an opening bracket
/// or one of `= : , ; |`, and before the matching set on the other side. So an
/// alias never swallows part of a word, a dotted name or a version number.
/// It also never cuts through digits joined by `:`, `,` or `/`, so a time, a
/// date, a grouped number or a hardware address stays in one piece.
fn occurrences<'t>(text: &'t str, candidate: &'t Scored<'_>) -> impl Iterator<Item = usize> + 't {
    let pattern = candidate.text;
    let mut from = 0usize;
    std::iter::from_fn(move || {
        while let Some(found) = text[from..].find(pattern) {
            let at = from + found;
            let end = at + pattern.len();
            let clear_before = candidate.starts_at_separator
                || text[..at]
                    .chars()
                    .next_back()
                    .is_none_or(|c| c.is_whitespace() || BEFORE.contains(c));
            let clear_after = text[end..]
                .chars()
                .next()
                .is_none_or(|c| c.is_whitespace() || AFTER.contains(c));
            if clear_before && clear_after && !cuts_a_number(text, at, end) {
                from = end;
                return Some(at);
            }
            from = at + text[at..].chars().next().map_or(1, char::len_utf8);
        }
        None
    })
}

/// True if taking `text[at..end]` out would split digits that a `:`, `,` or
/// `/` joins, as in `10:42:02`, `1,048,576` or `12/26/2026`.
fn cuts_a_number(text: &str, at: usize, end: usize) -> bool {
    let joins = |c: u8| matches!(c, b':' | b',' | b'/');
    let bytes = text.as_bytes();
    let digit = |i: usize| bytes.get(i).is_some_and(u8::is_ascii_digit);
    let join = |i: usize| bytes.get(i).is_some_and(|&c| joins(c));
    // "10:" + "42 ..." or "10" + ":42 ..."
    let at_start = (at >= 2 && digit(at - 2) && join(at - 1) && digit(at))
        || (at >= 1 && digit(at - 1) && join(at) && digit(at + 1));
    // "... 10" + ":42"
    let at_end = end >= 1 && digit(end - 1) && join(end) && digit(end + 1);
    at_start || at_end
}

fn count_in(segs: &[Seg<'_>], candidate: &Scored<'_>) -> usize {
    segs.iter()
        .map(|seg| match seg {
            Seg::Text(text) => occurrences(text, candidate).count(),
            Seg::Ref(_) => 0,
        })
        .sum()
}

fn replace_in<'a>(segs: &[Seg<'a>], candidate: &Scored<'_>, alias: usize) -> Vec<Seg<'a>> {
    let mut out = Vec::with_capacity(segs.len() + 2);
    for seg in segs {
        let Seg::Text(text) = *seg else {
            out.push(*seg);
            continue;
        };
        let mut from = 0usize;
        let starts: Vec<usize> = occurrences(text, candidate).collect();
        for at in starts {
            if at > from {
                out.push(Seg::Text(&text[from..at]));
            }
            out.push(Seg::Ref(alias));
            from = at + candidate.text.len();
        }
        if from < text.len() {
            out.push(Seg::Text(&text[from..]));
        }
    }
    out
}

/// True if two legend values are easy to mix up when reading: they differ in
/// a single character, or only in their digits, or only in a stretch of
/// digits and punctuation (two versions, two dates or two ids of the same
/// thing). Only the first of such a pair gets an alias.
fn look_alike(a: &str, b: &str) -> bool {
    // The same once the numbers are taken out, or one such form is the start
    // of the other ("/releases/v1.2.3/public/assets", "/releases/v1.2.4/public").
    let (plain_a, plain_b): (String, String) =
        (without_digits(a).collect(), without_digits(b).collect());
    let nested = a.starts_with(b) || b.starts_with(a);
    if !nested && (plain_a.starts_with(&plain_b) || plain_b.starts_with(&plain_a)) {
        return true;
    }
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    let shorter = a.len().min(b.len());
    let prefix = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
    let suffix = a
        .iter()
        .rev()
        .zip(b.iter().rev())
        .take(shorter - prefix)
        .take_while(|(x, y)| x == y)
        .count();
    let (middle_a, middle_b) = (&a[prefix..a.len() - suffix], &b[prefix..b.len() - suffix]);
    let window = middle_a.len().max(middle_b.len());
    let no_letters = middle_a.iter().chain(middle_b).all(|c| !c.is_alphabetic());
    // The same letter swapped in two places, as in "GetHi|GetLo" and "SetHi|SetLo".
    let two_swaps = a.len() == b.len() && a.iter().zip(&b).filter(|(x, y)| x != y).count() <= 2;
    window <= 1 || (window <= 16 && no_letters) || two_swaps
}

/// The text with every run of digits replaced by one `0`.
fn without_digits(text: &str) -> impl Iterator<Item = char> + '_ {
    let mut in_digits = false;
    text.chars().filter_map(move |c| {
        let digit = c.is_ascii_digit();
        let keep = !(digit && in_digits);
        in_digits = digit;
        keep.then_some(if digit { '0' } else { c })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn look_alike_flags_near_twins_only() {
        assert!(look_alike(
            "/srv/releases/v1.2.3/app",
            "/srv/releases/v1.4.5/app"
        ));
        assert!(look_alike("logs/2026-12-01/web", "logs/2026-12-02/web"));
        assert!(look_alike(
            "avatars/u/19864447?v=4",
            "avatars/u/86843534?v=4"
        ));
        assert!(look_alike("packages/react@18.2.0", "packages/react@18.3.0"));
        assert!(look_alike("/home/user/src", "/home/user/srcs"));
        assert!(!look_alike("/home/user/src", "/home/user/src/components"));
        assert!(!look_alike("packages/ui/src", "packages/api/src"));
        assert!(!look_alike("/srv/releases/a1/app", "/srv/releases/b2x/app"));
        assert!(look_alike("- go: \"GetHi|GetLo\"", "- go: \"SetHi|SetLo\""));
        assert!(look_alike(
            "/srv/app/releases/v1.2.3/public/assets",
            "/srv/app/releases/v1.2.4/public"
        ));
        assert!(!look_alike(
            "/srv/app1/releases",
            "/srv/app1/releases/current"
        ));
        assert!(look_alike(
            "/var/data/shard1/replica1/segments",
            "/var/data/shard2/replica12/segments"
        ));
    }

    #[test]
    fn an_alias_never_cuts_through_joined_digits() {
        let found = |value: &str, text: &str| {
            let candidate = Scored {
                text: value,
                tokens: 4,
                starts_at_separator: value.starts_with('/'),
            };
            occurrences(text, &candidate).count()
        };
        assert_eq!(found("finished at 10", "backup finished at 10:42:02 ok"), 0);
        assert_eq!(found("finished at 10", "backup finished at 10: ok"), 1);
        assert_eq!(
            found("memory available 1", "memory available 1,048,576 kB"),
            0
        );
        assert_eq!(found("run on 12/26", "last run on 12/26/2026 by cron"), 0);
        assert_eq!(found("/2026 by cron", "last run on 12/26/2026 by cron"), 0);
        assert_eq!(
            found("42:02 without errors", "at 10:42:02 without errors"),
            0
        );
        assert_eq!(found("/srv/app", "ls /srv/app/2026 /srv/app"), 2);
    }

    #[test]
    fn an_alias_never_swallows_part_of_a_word() {
        let candidate = Scored {
            text: "src/codec",
            tokens: 4,
            starts_at_separator: false,
        };
        let text = "mysrc/codec x src/codecs y src/codec.rs z src/codec/a.rs \"src/codec\" src/codec-2 a.src/codec";
        assert_eq!(
            occurrences(text, &candidate).collect::<Vec<_>>(),
            vec![42, 58]
        );
    }
}
