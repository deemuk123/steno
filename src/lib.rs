//! steno: shorten text with a phrase dictionary and restore it exactly.
//!
//! Experimental. See the README for what it does and does not save.
pub mod codec;
pub mod config;
pub mod dictionary;
pub mod gain;
pub mod layers;
pub mod learn;
pub mod mcp;

pub use codec::{build_codec, Codec, CompressedOutput, StenoError};
pub use dictionary::DictionarySet;
