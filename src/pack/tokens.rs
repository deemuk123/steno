//! Token counting. The packer keeps a change only if a real tokenizer says the
//! text got smaller, so it needs one that runs offline.

/// Counts the tokens a model would see for a piece of text.
///
/// Implement this to gate packing on a tokenizer other than the built-in one.
pub trait TokenCounter {
    /// Number of tokens in `text`.
    fn count(&self, text: &str) -> usize;
    /// Short name printed next to every number, for example `o200k_base`.
    fn name(&self) -> &str;
}

/// OpenAI's public `o200k_base` tokenizer.
///
/// Other model families split text differently and may count more or fewer
/// tokens, so for them this is a guide and the safety margin in
/// [`PackOptions`](crate::pack::PackOptions) matters.
///
/// Needs the `o200k` cargo feature, which is on by default. It adds a 32 MB
/// dictionary to the program; a library user who brings their own
/// [`TokenCounter`] can turn it off.
#[cfg(feature = "o200k")]
#[derive(Debug, Clone, Copy, Default)]
pub struct O200k;

#[cfg(feature = "o200k")]
impl TokenCounter for O200k {
    fn count(&self, text: &str) -> usize {
        bpe_openai::o200k_base().count(text)
    }

    fn name(&self) -> &str {
        "o200k_base"
    }
}
