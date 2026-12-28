#![forbid(unsafe_code)]

//! Bounded, read-only CHD v5 inspection and verification.
//!
//! This crate is a media layer, not an emulator or an external executable
//! adapter. It performs no directory discovery and has no machine/ROM database.

mod digest;
mod error;
mod header;
mod media_file;
mod metadata;
mod reader;
mod verify;

pub use digest::{DigestParseError, Sha1Digest, Sha256Digest};
pub use error::{ChdMediaError, ChdMediaResult};
pub use header::{
    ChdV5Header, ChdVerificationLimits, CHD_V5_HEADER_BYTES, DEFAULT_MAX_CHD_FILE_BYTES,
    DEFAULT_MAX_DECODED_BYTES, DEFAULT_MAX_HUNKS, DEFAULT_MAX_HUNK_BYTES,
    DEFAULT_MAX_LOGICAL_BYTES, DEFAULT_MAX_MAP_BYTES, DEFAULT_MAX_METADATA_BYTES,
    DEFAULT_MAX_METADATA_ENTRIES, DEFAULT_MAX_PARENT_DEPTH,
};
pub use metadata::ChdMetadataProof;
pub use reader::VerifiedChd;
pub use verify::{
    inspect_chd_v5, open_verified_chd_v5, open_verified_chd_v5_with_admission_and_control,
    open_verified_chd_v5_with_control, verify_chd_v5, verify_chd_v5_against,
    verify_chd_v5_with_control, ChdMediaInspection, ChdPhysicalProof, ChdVerificationReport,
    VerificationPhase, VerificationProgress,
};
