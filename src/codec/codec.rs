use crate::codec::header::{add_header, dict_hash, is_old_format, parse_header, strip_header};
use crate::dictionary::DictionarySet;
use crate::layers::substitute::{desubstitute, substitute};

#[derive(Debug)]
pub struct CompressedOutput {
    pub text: String,
    pub original_len: usize,
    pub compressed_len: usize,
}

impl CompressedOutput {
    /// Bytes saved as a percentage of the original. Negative when the output
    /// is larger than the input. This counts bytes, not LLM tokens.
    pub fn ratio(&self) -> f32 {
        if self.original_len == 0 {
            return 0.0;
        }
        let saved = self.original_len as f64 - self.compressed_len as f64;
        (saved / self.original_len as f64 * 100.0) as f32
    }

    /// Bytes saved. Negative when the output is larger than the input.
    pub fn bytes_saved(&self) -> i64 {
        let saved = self.original_len as i128 - self.compressed_len as i128;
        saved.clamp(i64::MIN as i128, i64::MAX as i128) as i64
    }

    /// The saving as text for reports, for example `-25 bytes (-500.0%), counted
    /// in bytes, not tokens`. An empty input has no percentage.
    pub fn saved_text(&self) -> String {
        if self.original_len == 0 {
            format!("{} bytes, counted in bytes, not tokens", self.bytes_saved())
        } else {
            format!(
                "{} bytes ({:.1}%), counted in bytes, not tokens",
                self.bytes_saved(),
                self.ratio()
            )
        }
    }
}

#[derive(Debug)]
pub enum StenoError {
    DictionaryMismatch {
        expected: String,
        got: String,
    },
    AlreadyCompressed,
    /// Compressed by version 1.x, whose format cannot be restored exactly.
    OldFormat,
    /// The text has no steno header, so there is nothing to decompress.
    NotCompressed,
}

impl std::fmt::Display for StenoError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            StenoError::DictionaryMismatch { expected, got } => write!(
                f,
                "Dictionary mismatch: text was compressed with dict={}, current dict={}. \
                 Install the same dictionary packs that were used to compress it.",
                expected, got
            ),
            StenoError::AlreadyCompressed => {
                write!(f, "Text is already compressed by steno. Skipping.")
            }
            StenoError::OldFormat => write!(
                f,
                "This text was compressed by version 1.x, which uses an older format. \
                 Decompress it with the 1.x version that wrote it (1.0.0 or 1.1.0) \
                 and the dictionaries it had. See the README, Known limitations."
            ),
            StenoError::NotCompressed => write!(
                f,
                "No steno header found. This text was not compressed by steno, \
                 or its first line was changed."
            ),
        }
    }
}

pub struct Codec {
    pub core_dict: DictionarySet,
    pub domain_dict: DictionarySet,
}

impl Codec {
    pub fn new(core_dict: DictionarySet, domain_dict: DictionarySet) -> Self {
        Self {
            core_dict,
            domain_dict,
        }
    }

    /// Core and domain entries merged. Domain entries win for the same phrase.
    fn combined_dict(&self) -> DictionarySet {
        let mut combined = self.core_dict.clone();
        for (k, v) in &self.domain_dict.entries {
            combined.entries.insert(k.clone(), v.clone());
            combined.reverse.insert(v.clone(), k.clone());
        }
        combined
    }

    /// Compress text. `decompress` with the same dictionaries returns exactly `text`.
    pub fn compress(&self, text: &str) -> Result<CompressedOutput, StenoError> {
        if parse_header(text).is_some() || is_old_format(text) {
            return Err(StenoError::AlreadyCompressed);
        }

        let combined = self.combined_dict();
        let with_header = add_header(&substitute(text, &combined), &combined);

        Ok(CompressedOutput {
            original_len: text.len(),
            compressed_len: with_header.len(),
            text: with_header,
        })
    }

    /// Decompress text. Fails loud if the dictionaries don't match.
    pub fn decompress(&self, text: &str) -> Result<String, StenoError> {
        if is_old_format(text) {
            return Err(StenoError::OldFormat);
        }
        let stored_hash = parse_header(text).ok_or(StenoError::NotCompressed)?;

        // Verify hash matches current dict state
        let combined = self.combined_dict();
        let current_hash = dict_hash(&combined);

        if stored_hash != current_hash {
            return Err(StenoError::DictionaryMismatch {
                expected: stored_hash.to_string(),
                got: current_hash,
            });
        }

        Ok(desubstitute(strip_header(text), &combined))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dictionary::load_core;

    fn make_codec() -> Codec {
        Codec::new(load_core(), DictionarySet::new())
    }

    #[test]
    fn test_compress_produces_shorter_output() {
        let codec = make_codec();
        let text = "in order to understand this, for example, it is important to note that the following steps are required.";
        let result = codec.compress(text).unwrap();
        assert!(
            result.compressed_len < result.original_len,
            "compressed ({}) should be shorter than original ({})",
            result.compressed_len,
            result.original_len
        );
    }

    #[test]
    fn test_full_roundtrip() {
        let codec = make_codec();
        let original = "in order to succeed, for example, we must act. it is important to note that the following matters.";
        let compressed = codec.compress(original).unwrap();
        let restored = codec.decompress(&compressed.text).unwrap();
        assert_eq!(restored, original);
    }

    #[test]
    fn test_already_compressed_returns_error() {
        let codec = make_codec();
        let text = "some text";
        let compressed = codec.compress(text).unwrap();
        let result = codec.compress(&compressed.text);
        assert!(matches!(result, Err(StenoError::AlreadyCompressed)));
    }

    #[test]
    fn test_ratio_is_positive_for_verbose_text() {
        let codec = make_codec();
        let text = "in order to understand this concept, for example, it is important to note that the following applies.";
        let result = codec.compress(text).unwrap();
        assert!(result.ratio() > 0.0, "ratio should be positive");
    }

    #[test]
    fn test_ratio_is_negative_when_output_grows() {
        let codec = make_codec();
        // Nothing to shorten, so the header makes the output longer.
        let result = codec.compress("hello").unwrap();
        assert!(result.compressed_len > result.original_len);
        assert!(result.ratio() < 0.0, "growth must not be reported as 0%");
    }

    #[test]
    fn test_saved_text_shows_growth_and_skips_the_percentage_for_empty_input() {
        let codec = make_codec();
        let grown = codec.compress("hello").unwrap();
        assert!(grown.bytes_saved() < 0);
        assert!(grown
            .saved_text()
            .starts_with(&format!("{} bytes (-", grown.bytes_saved())));
        let empty = codec.compress("").unwrap();
        assert!(empty.bytes_saved() < 0);
        assert!(!empty.saved_text().contains('%'));
    }

    #[test]
    fn test_empty_text_roundtrip_with_and_without_trailing_newline() {
        let codec = make_codec();
        let compressed = codec.compress("").unwrap();
        assert_eq!(codec.decompress(&compressed.text).unwrap(), "");
        // A header whose trailing newline was trimmed used to crash.
        assert_eq!(codec.decompress(compressed.text.trim_end()).unwrap(), "");
    }

    #[test]
    fn test_text_without_header_is_not_compressed() {
        let codec = make_codec();
        assert!(matches!(
            codec.decompress("plain text"),
            Err(StenoError::NotCompressed)
        ));
    }

    #[test]
    fn test_plain_text_roundtrip() {
        let codec = make_codec();
        let original = "hello world this has no matches";
        let compressed = codec.compress(original).unwrap();
        let restored = codec.decompress(&compressed.text).unwrap();
        assert_eq!(restored, original);
    }
}
