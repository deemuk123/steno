//! steno: shorten repetitive text before it goes into an LLM, and restore it
//! exactly.
//!
//! [`pack`] is the part to use. It gives text that repeats within one input a
//! short alias, keeps the result only if it has fewer tokens, and
//! [`pack::unpack`] restores the original byte for byte.
//!
//! The other modules are the older fixed phrase dictionary. It restores
//! exactly too, but measured in tokens it does not make text smaller. See the
//! README for measured results.
pub mod codec;
pub mod config;
pub mod dictionary;
pub mod gain;
#[cfg(feature = "o200k")]
pub mod hook;
pub mod layers;
pub mod learn;
pub mod mcp;
pub mod pack;

pub use codec::{build_codec, Codec, CompressedOutput, StenoError};
pub use dictionary::DictionarySet;
