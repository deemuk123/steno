//! The packed text format, version 3.
//!
//! ```text
//! [steno:3 §] Each §N below stands for the text listed after §N= here.
//! §1=/home/user/project/src
//! §2=node_modules/.pnpm
//!
//! §1/main.rs
//! §1/lib.rs
//! ```
//!
//! * Line 1 is the header: the format version, the marker character, optional
//!   `key=value` fields, a closing `]`, then a free-text note the decoder ignores.
//! * The legend follows, one alias per line, with numbers that increase from
//!   line to line. They usually start at 1; a caller that packs many texts
//!   for one reader can continue the numbering so that no two texts share a
//!   number. A value never contains a line break.
//! * One empty line ends the legend. Everything after it is the body.
//! * In the body, the marker followed by a number stands for that legend value.
//!   If the original text continues with a digit, a `;` or an `=`, the encoder
//!   writes a `;` after the number and the decoder drops it. (The `=` case is
//!   for the reader: without it, a body line could look like a legend line.)
//!
//! The marker is chosen per input: a character that occurs nowhere in the
//! original, so the body needs no escaping. `[steno:3 raw]` is a header with
//! no legend and a body that is the original text as it is; it exists so that
//! text which itself begins with a steno header can still be restored.

use sha2::{Digest, Sha256};
use std::borrow::Cow;
use std::fmt;

/// Every packed text begins with this.
pub const MAGIC: &str = "[steno:3 ";

/// Marker characters in order of preference. Each costs one token in front of
/// a number in `o200k_base`, and all are rare in code, logs and prose.
pub const MARKERS: &[char] = &['§', '¶', '¿', '¡', '¦', '¤', '†', '‡', '¬', '※'];

/// The most text [`unpack`] restores: 64 MiB. A packed file is small and its
/// legend can make it grow without bound, so there has to be a ceiling.
pub const UNPACK_LIMIT: usize = 64 << 20;

/// A byte-order mark, which some Windows programs put in front of a text file.
const BOM: char = '\u{feff}';

/// True if [`unpack`] would read `text` as packed text.
pub(crate) fn looks_packed(text: &str) -> bool {
    text.strip_prefix(BOM).unwrap_or(text).starts_with(MAGIC)
}

const NOTE_PLAIN: &str = "below stands for the text listed after";
const NOTE_TERMINATOR: &str = "A \";\" right after the number only ends the number.";

/// One piece of a body line: original text or a reference to a legend entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Seg<'a> {
    Text(&'a str),
    /// The alias number, as written in the legend.
    Ref(usize),
}

/// Why packed text could not be restored.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum UnpackError {
    /// The first line is not a valid version 3 header.
    BadHeader(String),
    /// A legend line is malformed. Lines are counted from 1, the header being line 1.
    BadLegend { line: usize },
    /// The body refers to an alias the legend does not define.
    UnknownAlias(usize),
    /// The body has a marker that is not followed by a number.
    DanglingMarker,
    /// The restored text does not match the checksum in the header.
    ChecksumMismatch { expected: String, found: String },
    /// The restored text would be longer than the limit, in bytes.
    TooLarge { limit: usize },
}

impl fmt::Display for UnpackError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            UnpackError::BadHeader(why) => write!(f, "not a valid steno 3 header: {why}"),
            UnpackError::BadLegend { line } => write!(f, "malformed legend on line {line}"),
            UnpackError::UnknownAlias(n) => write!(f, "the text uses alias {n}, which the legend does not define"),
            UnpackError::DanglingMarker => write!(f, "the text has a marker that is not followed by a number"),
            UnpackError::TooLarge { limit } => write!(f, "the restored text would be larger than the limit of {limit} bytes"),
            UnpackError::ChecksumMismatch { expected, found } => write!(
                f,
                "the restored text does not match its checksum (header says {expected}, text gives {found}); the packed text was changed after it was written"
            ),
        }
    }
}

impl std::error::Error for UnpackError {}

/// First 8 hex digits of the SHA-256 of `text`.
pub(crate) fn checksum(text: &str) -> String {
    let digest = Sha256::digest(text.as_bytes());
    hex::encode(&digest[..4])
}

fn push_ref(out: &mut String, marker: char, number: usize) {
    out.push(marker);
    out.push_str(&number.to_string());
}

/// Whether a reference must be closed with `;` when the body continues with
/// `next`. A digit or a `;` would otherwise be read as part of the reference.
/// An `=` would restore correctly, but `§1=x` in the body would look exactly
/// like a legend line to a reader, so it is written `§1;=x`.
fn needs_terminator(next: Option<char>) -> bool {
    matches!(next, Some(c) if c.is_ascii_digit() || c == ';' || c == '=')
}

/// Appends one body line (without its line break). Returns true if any
/// reference needed a `;` terminator.
pub(crate) fn render_line(out: &mut String, segs: &[Seg<'_>], marker: char) -> bool {
    let mut terminated = false;
    for (i, seg) in segs.iter().enumerate() {
        match *seg {
            Seg::Text(text) => out.push_str(text),
            Seg::Ref(number) => {
                push_ref(out, marker, number);
                let next = match segs.get(i + 1) {
                    Some(Seg::Text(text)) => text.chars().next(),
                    _ => None,
                };
                if needs_terminator(next) {
                    out.push(';');
                    terminated = true;
                }
            }
        }
    }
    terminated
}

/// Appends one legend line, including its line break.
pub(crate) fn render_legend_line(out: &mut String, marker: char, number: usize, value: &str) {
    push_ref(out, marker, number);
    out.push('=');
    out.push_str(value);
    out.push('\n');
}

fn push_header(out: &mut String, marker: &str, sum: Option<&str>, note: Option<bool>) {
    out.push_str(MAGIC);
    out.push_str(marker);
    if let Some(sum) = sum {
        out.push_str(" sum=");
        out.push_str(sum);
    }
    out.push(']');
    if let Some(terminated) = note {
        // "Each §N below stands for the text listed after §N= here."
        out.push_str(" Each ");
        out.push_str(marker);
        out.push_str("N ");
        out.push_str(NOTE_PLAIN);
        out.push(' ');
        out.push_str(marker);
        out.push_str("N= here.");
        if terminated {
            out.push(' ');
            out.push_str(NOTE_TERMINATOR);
        }
    }
    out.push('\n');
}

/// Builds the whole packed text from a legend and body lines.
pub(crate) fn render(
    marker: char,
    first: usize,
    legend: &[&str],
    lines: &[Vec<Seg<'_>>],
    note: bool,
    sum: Option<&str>,
) -> String {
    let mut body = String::new();
    let mut terminated = false;
    for (i, segs) in lines.iter().enumerate() {
        if i > 0 {
            body.push('\n');
        }
        terminated |= render_line(&mut body, segs, marker);
    }

    let mut out = String::with_capacity(body.len() + 128);
    let mut buf = [0u8; 4];
    push_header(
        &mut out,
        marker.encode_utf8(&mut buf),
        sum,
        note.then_some(terminated),
    );
    for (index, value) in legend.iter().enumerate() {
        render_legend_line(&mut out, marker, first + index, value);
    }
    out.push('\n');
    out.push_str(&body);
    out
}

/// Wraps `text` unchanged under a `raw` header.
pub(crate) fn render_raw(text: &str, sum: Option<&str>) -> String {
    let mut out = String::with_capacity(text.len() + 32);
    push_header(&mut out, "raw", sum, None);
    out.push('\n');
    out.push_str(text);
    out
}

enum Marker {
    Raw,
    Char(char),
}

struct Header {
    marker: Marker,
    sum: Option<String>,
}

fn bad(why: &str) -> UnpackError {
    UnpackError::BadHeader(why.to_string())
}

fn parse_header(line: &str) -> Result<Header, UnpackError> {
    let rest = line
        .strip_prefix(MAGIC)
        .ok_or_else(|| bad("missing \"[steno:3 \""))?;
    let close = rest.find(']').ok_or_else(|| bad("missing \"]\""))?;
    let mut fields = rest[..close].split(' ');

    let marker = match fields.next() {
        Some("raw") => Marker::Raw,
        Some(field) => {
            let mut chars = field.chars();
            match (chars.next(), chars.next()) {
                (Some(c), None)
                    if !c.is_ascii_alphanumeric() && !c.is_whitespace() && c != ';' && c != '=' =>
                {
                    Marker::Char(c)
                }
                _ => return Err(bad("the marker must be a single symbol")),
            }
        }
        None => return Err(bad("missing marker")),
    };

    let mut sum = None;
    for field in fields {
        match field.strip_prefix("sum=") {
            Some(value)
                if value.len() == 8
                    && value.bytes().all(|b| b.is_ascii_hexdigit())
                    && sum.is_none() =>
            {
                sum = Some(value.to_ascii_lowercase());
            }
            _ => return Err(bad("unknown field")),
        }
    }
    Ok(Header { marker, sum })
}

/// Restores the original text from packed text.
///
/// Text that does not begin with a steno 3 header is returned as it is, because
/// the packer leaves text alone when packing would not make it smaller. So
/// packed text whose header line was cut off or damaged is also returned as it
/// is; a caller that knows the text was packed can check for [`MAGIC`] first.
///
/// A byte-order mark in front of the header is ignored: it was put there by
/// whatever saved the packed text.
///
/// Restores at most [`UNPACK_LIMIT`] bytes; see [`unpack_with_limit`].
pub fn unpack(packed: &str) -> Result<Cow<'_, str>, UnpackError> {
    unpack_with_limit(packed, UNPACK_LIMIT)
}

/// Like [`unpack`], but stops with [`UnpackError::TooLarge`] if the restored
/// text would be longer than `limit` bytes. Use it with a small limit for
/// packed text from someone you do not trust, or with a large one for text
/// that was packed with a raised [`PackOptions::max_input_bytes`](crate::pack::PackOptions::max_input_bytes).
pub fn unpack_with_limit(packed: &str, limit: usize) -> Result<Cow<'_, str>, UnpackError> {
    if !looks_packed(packed) {
        return Ok(Cow::Borrowed(packed));
    }
    let packed = packed.strip_prefix(BOM).unwrap_or(packed);
    let (header_line, mut rest) = packed
        .split_once('\n')
        .ok_or_else(|| bad("the header line does not end"))?;
    let header = parse_header(header_line)?;

    let mut legend: Vec<(usize, &str)> = Vec::new();
    let mut line_no = 1;
    loop {
        line_no += 1;
        let (line, after) = rest
            .split_once('\n')
            .ok_or(UnpackError::BadLegend { line: line_no })?;
        rest = after;
        if line.is_empty() {
            break;
        }
        let Marker::Char(marker) = header.marker else {
            return Err(UnpackError::BadLegend { line: line_no });
        };
        let entry = line
            .strip_prefix(marker)
            .and_then(|l| l.split_once('='))
            .and_then(|(digits, value)| Some((alias_number(digits)?, value)))
            .filter(|&(number, value)| {
                !value.is_empty() && legend.last().is_none_or(|&(last, _)| number > last)
            })
            .ok_or(UnpackError::BadLegend { line: line_no })?;
        legend.push(entry);
    }

    let restored: Cow<'_, str> = match header.marker {
        Marker::Raw if rest.len() > limit => return Err(UnpackError::TooLarge { limit }),
        Marker::Raw => Cow::Borrowed(rest),
        Marker::Char(marker) => Cow::Owned(expand(rest, marker, &legend, limit)?),
    };

    if let Some(expected) = header.sum {
        let found = checksum(&restored);
        if found != expected {
            return Err(UnpackError::ChecksumMismatch { expected, found });
        }
    }
    Ok(restored)
}

/// Reads an alias number as the encoder writes it: plain decimal digits, at
/// least 1, no leading zero.
fn alias_number(digits: &str) -> Option<usize> {
    if digits.is_empty() || digits.starts_with('0') || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    digits.parse().ok()
}

fn expand(
    body: &str,
    marker: char,
    legend: &[(usize, &str)],
    limit: usize,
) -> Result<String, UnpackError> {
    let mut out = String::with_capacity(body.len().saturating_mul(2).min(limit));
    let too_large = |out: &String, more: usize| out.len().saturating_add(more) > limit;
    let mut rest = body;
    while let Some(at) = rest.find(marker) {
        if too_large(&out, at) {
            return Err(UnpackError::TooLarge { limit });
        }
        out.push_str(&rest[..at]);
        rest = &rest[at + marker.len_utf8()..];
        let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
        if digits == 0 {
            return Err(UnpackError::DanglingMarker);
        }
        let number = alias_number(&rest[..digits]).ok_or_else(|| {
            // A number too large to hold, or written with a leading zero.
            UnpackError::UnknownAlias(rest[..digits].parse().unwrap_or(usize::MAX))
        })?;
        let value = legend
            .binary_search_by_key(&number, |&(n, _)| n)
            .map(|at| legend[at].1)
            .map_err(|_| UnpackError::UnknownAlias(number))?;
        if too_large(&out, value.len()) {
            return Err(UnpackError::TooLarge { limit });
        }
        out.push_str(value);
        rest = &rest[digits..];
        if let Some(after) = rest.strip_prefix(';') {
            rest = after;
        }
    }
    if too_large(&out, rest.len()) {
        return Err(UnpackError::TooLarge { limit });
    }
    out.push_str(rest);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_text_passes_through() {
        assert_eq!(unpack("hello\nworld").unwrap(), "hello\nworld");
        assert_eq!(unpack("").unwrap(), "");
    }

    #[test]
    fn expands_aliases_and_drops_terminators() {
        let packed = "[steno:3 §] note\n§1=/a/b\n§2=x y\n\n§1/c §2;7 §1;; §2§1\n";
        assert_eq!(unpack(packed).unwrap(), "/a/b/c x y7 /a/b; x y/a/b\n");
    }

    #[test]
    fn alias_numbers_need_not_start_at_one() {
        let packed = "[steno:3 §]\n§12=/a/b\n§40=x y\n\n§12/c §40 §12;0\n";
        assert_eq!(unpack(packed).unwrap(), "/a/b/c x y /a/b0\n");
        assert_eq!(
            unpack("[steno:3 §]\n§12=/a/b\n\n§1/c"),
            Err(UnpackError::UnknownAlias(1))
        );
    }

    #[test]
    fn raw_header_returns_the_body_as_it_is() {
        let body = "[steno:3 §]\n§1=x\n\n§1 and § alone";
        let packed = render_raw(body, None);
        assert_eq!(unpack(&packed).unwrap(), body);
    }

    #[test]
    fn rejects_broken_input() {
        assert!(matches!(
            unpack("[steno:3 §]"),
            Err(UnpackError::BadHeader(_))
        ));
        assert!(matches!(
            unpack("[steno:3 ab]\n\n"),
            Err(UnpackError::BadHeader(_))
        ));
        assert!(matches!(
            unpack("[steno:3 § x=1]\n\n"),
            Err(UnpackError::BadHeader(_))
        ));
        assert_eq!(
            unpack("[steno:3 §]\n§2=a\n§2=b\n\n"),
            Err(UnpackError::BadLegend { line: 3 })
        );
        assert_eq!(
            unpack("[steno:3 §]\n§3=a\n§2=b\n\n"),
            Err(UnpackError::BadLegend { line: 3 })
        );
        for legend_line in ["§0=a", "§01=a", "§=a", "§1a=a", "§1=", "1=a", "§1"] {
            assert_eq!(
                unpack(&format!("[steno:3 §]\n{legend_line}\n\nbody")),
                Err(UnpackError::BadLegend { line: 2 }),
                "{legend_line}"
            );
        }
        assert_eq!(
            unpack("[steno:3 §]\n§1=a\n\n§01"),
            Err(UnpackError::UnknownAlias(1))
        );
        assert_eq!(
            unpack("[steno:3 §]\n§1=a\n\n§99999999999999999999999999"),
            Err(UnpackError::UnknownAlias(usize::MAX))
        );
        assert_eq!(
            unpack("[steno:3 §]\n§1=a\n"),
            Err(UnpackError::BadLegend { line: 3 })
        );
        assert_eq!(
            unpack("[steno:3 raw]\n§1=a\n\n"),
            Err(UnpackError::BadLegend { line: 2 })
        );
        assert_eq!(
            unpack("[steno:3 §]\n§1=a\n\n§2"),
            Err(UnpackError::UnknownAlias(2))
        );
        assert_eq!(
            unpack("[steno:3 §]\n§1=a\n\n§0"),
            Err(UnpackError::UnknownAlias(0))
        );
        assert_eq!(
            unpack("[steno:3 §]\n§1=a\n\n§x"),
            Err(UnpackError::DanglingMarker)
        );
    }

    #[test]
    fn checksum_catches_a_changed_body() {
        let sum = checksum("/a/b/c\n");
        let good = format!("[steno:3 § sum={sum}]\n§1=/a/b\n\n§1/c\n");
        assert_eq!(unpack(&good).unwrap(), "/a/b/c\n");
        let changed = good.replace("/c", "/d");
        assert!(matches!(
            unpack(&changed),
            Err(UnpackError::ChecksumMismatch { .. })
        ));
    }

    #[test]
    fn render_writes_terminators_only_where_needed() {
        let lines = vec![
            vec![Seg::Ref(7), Seg::Text("/x")],
            vec![Seg::Ref(7), Seg::Text("9")],
            vec![Seg::Text("a "), Seg::Ref(8), Seg::Ref(7), Seg::Text(";")],
            vec![Seg::Ref(8), Seg::Text("=1")],
            vec![],
        ];
        let packed = render('§', 7, &["/a/b", "k"], &lines, false, None);
        assert_eq!(
            packed,
            "[steno:3 §]\n§7=/a/b\n§8=k\n\n§7/x\n§7;9\na §8§7;;\n§8;=1\n"
        );
        assert_eq!(unpack(&packed).unwrap(), "/a/b/x\n/a/b9\na k/a/b;\nk=1\n");
    }
}
