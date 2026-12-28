use thiserror::Error;

#[derive(Debug, Error)]
pub enum CodecError {
    #[error("binary codec input is empty")]
    EmptyInput,

    #[error("binary codec produced empty output")]
    EmptyOutput,

    #[error("binary codec preallocation limit {requested} must be between 1 and {max} bytes")]
    InvalidPreallocationLimit { requested: usize, max: usize },

    #[error("binary codec input length {actual} exceeds limit {max}")]
    InputLimitExceeded { actual: usize, max: usize },

    #[error("binary codec output length {actual} exceeds limit {max}")]
    OutputLimitExceeded { actual: usize, max: usize },

    #[error("binary encoding failed")]
    Encode(#[source] wincode::WriteError),

    #[error("binary decoding failed")]
    Decode(#[source] wincode::ReadError),

    #[error("binary input contains {remaining} trailing bytes")]
    TrailingBytes { remaining: usize },

    #[error("artifact header is truncated: expected {expected} bytes, got {actual}")]
    TruncatedHeader { actual: usize, expected: usize },

    #[error("artifact magic does not match the expected format")]
    MagicMismatch { expected: [u8; 8], actual: [u8; 8] },

    #[error("unsupported artifact envelope version {actual}")]
    UnsupportedEnvelopeVersion { actual: u16 },

    #[error("unsupported artifact codec {actual}")]
    UnsupportedCodec { actual: u16 },

    #[error("artifact schema version mismatch: expected {expected}, got {actual}")]
    SchemaVersionMismatch { expected: u32, actual: u32 },

    #[error("artifact payload length {declared} overflows the platform length")]
    LengthOverflow { declared: u64 },

    #[error("artifact payload length mismatch: declared {declared}, got {actual}")]
    PayloadLengthMismatch { declared: u64, actual: usize },

    #[error("artifact payload integrity check failed")]
    IntegrityMismatch,
}

impl From<wincode::WriteError> for CodecError {
    fn from(error: wincode::WriteError) -> Self {
        Self::Encode(error)
    }
}

impl From<wincode::ReadError> for CodecError {
    fn from(error: wincode::ReadError) -> Self {
        Self::Decode(error)
    }
}

pub(crate) fn validate_input(input: &[u8], max_bytes: usize) -> Result<(), CodecError> {
    if input.is_empty() {
        return Err(CodecError::EmptyInput);
    }
    if input.len() > max_bytes {
        return Err(CodecError::InputLimitExceeded {
            actual: input.len(),
            max: max_bytes,
        });
    }
    Ok(())
}

pub(crate) fn validate_output_size(size: u64, max_bytes: usize) -> Result<usize, CodecError> {
    let actual =
        usize::try_from(size).map_err(|_| CodecError::LengthOverflow { declared: size })?;
    if actual == 0 {
        return Err(CodecError::EmptyOutput);
    }
    if actual > max_bytes {
        return Err(CodecError::OutputLimitExceeded {
            actual,
            max: max_bytes,
        });
    }
    Ok(actual)
}

pub(crate) fn validate_preallocation_limit<const PREALLOCATION_LIMIT_BYTES: usize>(
    max_bytes: usize,
) -> Result<(), CodecError> {
    if PREALLOCATION_LIMIT_BYTES == 0 || PREALLOCATION_LIMIT_BYTES > max_bytes {
        return Err(CodecError::InvalidPreallocationLimit {
            requested: PREALLOCATION_LIMIT_BYTES,
            max: max_bytes,
        });
    }
    Ok(())
}
