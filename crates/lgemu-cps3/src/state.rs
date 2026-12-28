//! Versioned, bounded state files. ROM storage remains outside this format.

use std::fmt;

/// Includes the artifact header. Covers all eight program lanes, 32 graphics lanes, 8 MiB
/// character RAM, remaining board RAM and published outputs even when every flash sector is owned.
pub const CPS3_MAX_STATE_BYTES: usize = 96 * 1024 * 1024;
pub(crate) const CPS3_MAX_STATE_PAYLOAD_BYTES: usize =
    CPS3_MAX_STATE_BYTES - langameos_codec::ARTIFACT_HEADER_LEN;
pub(crate) const STATE_FORMAT: langameos_codec::ArtifactFormat =
    langameos_codec::ArtifactFormat::new(*b"LGCPS3ST", 1, CPS3_MAX_STATE_PAYLOAD_BYTES);
/// Version of the presentation-free room-digest image (`LGCPS3R1`); the signed room state schema
/// `langameos.cps3.room-state.v{version}` names it.
pub const CPS3_ROOM_STATE_SCHEMA_VERSION: u32 = 1;
pub(crate) const ROOM_STATE_FORMAT: langameos_codec::ArtifactFormat =
    langameos_codec::ArtifactFormat::new(
        *b"LGCPS3R1",
        CPS3_ROOM_STATE_SCHEMA_VERSION,
        CPS3_MAX_STATE_PAYLOAD_BYTES,
    );

#[derive(Debug)]
pub enum Cps3StateError {
    Codec(langameos_codec::CodecError),
    Invalid(&'static str),
}

impl fmt::Display for Cps3StateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Codec(error) => write!(f, "CPS-3 state encoding: {error}"),
            Self::Invalid(reason) => write!(f, "invalid CPS-3 state: {reason}"),
        }
    }
}
impl std::error::Error for Cps3StateError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Codec(error) => Some(error),
            Self::Invalid(_) => None,
        }
    }
}

pub(crate) fn require(valid: bool, reason: &'static str) -> Result<(), Cps3StateError> {
    if valid {
        Ok(())
    } else {
        Err(Cps3StateError::Invalid(reason))
    }
}
