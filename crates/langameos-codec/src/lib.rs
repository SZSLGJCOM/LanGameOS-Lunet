//! Project-owned bounded binary encoding for wire DTOs and persisted artifacts.
//!
//! Native-schema consumers only need this crate as a dependency:
//!
//! ```
//! use langameos_codec::native;
//! use langameos_codec::__wincode::{SchemaRead, SchemaWrite};
//!
//! #[derive(Debug, PartialEq, SchemaWrite, SchemaRead)]
//! #[wincode(crate = "langameos_codec::__wincode")]
//! struct Message {
//!     id: u32,
//!     payload: Vec<u8>,
//! }
//!
//! #[derive(Debug, PartialEq, SchemaWrite, SchemaRead)]
//! #[wincode(crate = "langameos_codec::__wincode", tag_encoding = "u8")]
//! enum MessageKind {
//!     #[wincode(tag = 1)]
//!     Request,
//!     #[wincode(tag = 2)]
//!     Response,
//! }
//!
//! let message = Message { id: 7, payload: vec![1, 2, 3] };
//! let encoded = native::encode_bounded::<64, _>(&message, 64)?;
//! let decoded = native::decode_exact_bounded::<64, Message>(&encoded, 64)?;
//! assert_eq!(decoded, message);
//! # Ok::<(), langameos_codec::CodecError>(())
//! ```

mod envelope;
mod error;
pub mod native;
pub mod serde_array;
pub mod serde_bounded;
pub mod serde_bridge;

pub use envelope::{ARTIFACT_HEADER_LEN, ArtifactFormat, ENVELOPE_VERSION, WINCODE_CODEC_ID};
pub use error::CodecError;
pub use wincode::{SchemaRead, SchemaWrite};

#[doc(hidden)]
pub use wincode as __wincode;

#[doc(hidden)]
pub type __CodecConfig<const PREALLOCATION_LIMIT_BYTES: usize> =
    wincode::config::Configuration<true, PREALLOCATION_LIMIT_BYTES>;

pub(crate) const fn codec_config<const PREALLOCATION_LIMIT_BYTES: usize>()
-> __CodecConfig<PREALLOCATION_LIMIT_BYTES> {
    wincode::config::Configuration::default()
        .with_little_endian()
        .with_fixint_encoding()
        .with_preallocation_size_limit::<PREALLOCATION_LIMIT_BYTES>()
}

#[cfg(test)]
mod tests;
