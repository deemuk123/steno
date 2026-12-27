//! Per-input packing: give repeated text a short alias, list the aliases in a
//! legend at the top, and keep the result only if a real tokenizer says it is
//! smaller. [`unpack`] restores the original byte for byte.
//!
//! ```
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

pub use format::{unpack, UnpackError, MAGIC, MARKERS};
pub use tokens::{O200k, TokenCounter};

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

/// Settings for [`pack`]. The defaults are meant for text a model will read.
#[derive(Debug, Clone)]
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
            min_alias_gain: 4,
            first_alias: 1,
            note: true,
            checksum: false,
        }
    }
}

/// Why an input came back unchanged.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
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
}

/// One legend entry of a packed text.
#[derive(Debug, Clone, PartialEq, Eq)]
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

/// What [`pack`] returns.
#[derive(Debug, Clone)]
pub struct Packed {
    /// The text to use: the packed form, or the input as it was.
    pub text: String,
    /// True if `text` differs from the input.
    pub changed: bool,
    /// Token counts, when the packer got far enough to count. Inputs that
    /// are skipped early are not counted, so that skipping costs no time.
    pub tokens: Option<Tokens>,
    /// Legend entries, in order. Empty when nothing was aliased.
    pub aliases: Vec<Alias>,
    /// Set when the input was left alone, with the reason.
    pub skipped: Option<Skipped>,
}

/// Packs `input`, counting tokens with `o200k_base`.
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
        Err((reason, tokens)) => unchanged(input, options, reason, tokens),
    }
}

/// The result for input that is not packed. Text that already begins with a
/// steno header is wrapped, because returned as it is it would be taken for
/// packed text on the way back.
fn unchanged(
    input: &str,
    options: &PackOptions,
    reason: Skipped,
    counted: Option<usize>,
) -> Packed {
    if input.starts_with(MAGIC) {
        let sum = options.checksum.then(|| format::checksum(input));
        return Packed {
            text: format::render_raw(input, sum.as_deref()),
            changed: true,
            tokens: None,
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
const AFTER: &str = "/\\\"')]}>=:,;|`";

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
    let min_gain = options.min_alias_gain as i64;
    let candidates: Vec<mine::Candidate<'_>> = mine::mine(input)
        .into_iter()
        .filter(|c| estimate(i64::from(c.count), generous_tokens(c.text)) >= min_gain)
        .collect();
    let best_case: i64 = candidates
        .iter()
        .map(|c| estimate(i64::from(c.count), generous_tokens(c.text)))
        .sum();
    if best_case < options.min_saving_tokens as i64 {
        return Err((Skipped::NothingToAlias, None));
    }

    // Score candidates by the tokens they would save if every mined
    // occurrence were replaced. The estimate only decides the order in which
    // candidates are tried; acceptance below uses real counts.
    let mut scored: Vec<Scored<'_>> = Vec::new();
    let mut heap: BinaryHeap<(i64, Reverse<usize>)> = BinaryHeap::new();
    for candidate in candidates {
        let tokens = counter.count(candidate.text);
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
    let mut evaluations = 0usize;
    let mut scratch = String::new();

    while let Some((claimed, Reverse(index))) = heap.pop() {
        if legend.len() >= options.max_aliases
            || work > WORK_BUDGET
            || evaluations >= MAX_EVALUATIONS
        {
            break;
        }
        evaluations += 1;
        let candidate = &scored[index];

        // Earlier aliases may have taken some of this candidate's occurrences.
        let occurrences: usize = lines
            .iter()
            .map(|line| count_in(&line.segs, candidate))
            .sum();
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
        if legend.iter().any(|value| look_alike(value, candidate.text)) {
            continue;
        }

        // Real cost: re-count every line the alias would change.
        let alias = first_alias + legend.len();
        let mut delta = 0i64;
        let mut changed: Vec<(usize, Vec<Seg<'_>>, usize)> = Vec::new();
        for (at, line) in lines.iter_mut().enumerate() {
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
        if delta + legend_cost > -min_gain {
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
    let needed = options
        .min_saving_tokens
        .max((tokens_before * options.min_saving_permille).div_ceil(1000));
    if tokens_after + needed > tokens_before {
        return Err((Skipped::NotSmallerEnough, Some(tokens_before)));
    }

    // The promise is exactness, so check it on this very output.
    let restored = unpack(&text);
    if restored.as_deref() != Ok(input) {
        debug_assert!(
            false,
            "pack produced text that does not restore: {restored:?}"
        );
        return Err((Skipped::NotSmallerEnough, Some(tokens_before)));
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
            if clear_before && clear_after {
                from = end;
                return Some(at);
            }
            from = at + text[at..].chars().next().map_or(1, char::len_utf8);
        }
        None
    })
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
/// a single character, or only in a stretch of digits and punctuation (two
/// versions, two dates or two ids of the same thing). Only the first of such a
/// pair gets an alias.
fn look_alike(a: &str, b: &str) -> bool {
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
    window <= 1 || (window <= 16 && no_letters)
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
        assert!(!look_alike("/srv/releases/a1/app", "/srv/releases/b2/app"));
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
