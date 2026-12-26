pub mod builder;
// Kept under this path so `steno::codec::codec::Codec` keeps working.
#[allow(clippy::module_inception)]
pub mod codec;
pub mod header;
pub use builder::build_codec;
pub use codec::{Codec, CompressedOutput, StenoError};
