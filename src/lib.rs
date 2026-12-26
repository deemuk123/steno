// steno — compress anything going into your LLM
pub mod codec;
pub mod config;
pub mod dictionary;
pub mod gain;
pub mod layers;
pub mod learn;
pub mod mcp;

pub use codec::{build_codec, Codec, CompressedOutput, StenoError};
pub use dictionary::DictionarySet;
