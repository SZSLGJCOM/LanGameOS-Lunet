use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use wincode::{SchemaRead, SchemaWrite};

use crate::{__CodecConfig, error::validate_preallocation_limit, native, serde_bridge, CodecError};

pub const ARTIFACT_HEADER_LEN: usize = 56;
pub const ENVELOPE_VERSION: u16 = 1;
pub const WINCODE_CODEC_ID: u16 = 1;

const MAGIC_RANGE: std::ops::Range<usize> = 0..8;
const ENVELOPE_VERSION_RANGE: std::ops::Range<usize> = 8..10;
const CODEC_ID_RANGE: std::ops::Range<usize> = 10..12;
const SCHEMA_VERSION_RANGE: std::ops::Range<usize> = 12..16;
const PAYLOAD_LENGTH_RANGE: std::ops::Range<usize> = 16..24;
const PAYLOAD_DIGEST_RANGE: std::ops::Range<usize> = 24..56;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ArtifactFormat {
    magic: [u8; 8],
    schema_version: u32,
    max_payload_bytes: usize,
}

impl ArtifactFormat {
    pub const fn new(magic: [u8; 8], schema_version: u32, max_payload_bytes: usize) -> Self {
        Self {
            magic,
            schema_version,
            max_payload_bytes,
        }
    }

    pub fn encode_serde<const PREALLOCATION_LIMIT_BYTES: usize, T>(
        &self,
        value: &T,
    ) -> Result<Vec<u8>, CodecError>
    where
        T: Serialize,
    {
        let payload = serde_bridge::encode_bounded::<PREALLOCATION_LIMIT_BYTES, _>(
            value,
            self.max_payload_bytes,
        )?;
        self.wrap_payload(payload)
    }

    pub fn decode_serde<'de, const PREALLOCATION_LIMIT_BYTES: usize, T>(
        &self,
        input: &'de [u8],
    ) -> Result<T, CodecError>
    where
        T: Deserialize<'de>,
    {
        validate_preallocation_limit::<PREALLOCATION_LIMIT_BYTES>(self.max_payload_bytes)?;
        let payload = self.validate_and_extract_payload(input)?;
        serde_bridge::decode_exact_bounded::<PREALLOCATION_LIMIT_BYTES, T>(
            payload,
            self.max_payload_bytes,
        )
    }

    pub fn encode_native<const PREALLOCATION_LIMIT_BYTES: usize, T>(
        &self,
        value: &T,
    ) -> Result<Vec<u8>, CodecError>
    where
        T: SchemaWrite<__CodecConfig<PREALLOCATION_LIMIT_BYTES>, Src = T>,
    {
        let payload =
            native::encode_bounded::<PREALLOCATION_LIMIT_BYTES, _>(value, self.max_payload_bytes)?;
        self.wrap_payload(payload)
    }

    pub fn decode_native<'de, const PREALLOCATION_LIMIT_BYTES: usize, T>(
        &self,
        input: &'de [u8],
    ) -> Result<T, CodecError>
    where
        T: SchemaRead<'de, __CodecConfig<PREALLOCATION_LIMIT_BYTES>, Dst = T>,
    {
        validate_preallocation_limit::<PREALLOCATION_LIMIT_BYTES>(self.max_payload_bytes)?;
        let payload = self.validate_and_extract_payload(input)?;
        native::decode_exact_bounded::<PREALLOCATION_LIMIT_BYTES, T>(
            payload,
            self.max_payload_bytes,
        )
    }

    fn wrap_payload(&self, payload: Vec<u8>) -> Result<Vec<u8>, CodecError> {
        let payload_length = u64::try_from(payload.len())
            .map_err(|_| CodecError::LengthOverflow { declared: u64::MAX })?;
        let total_length =
            ARTIFACT_HEADER_LEN
                .checked_add(payload.len())
                .ok_or(CodecError::LengthOverflow {
                    declared: payload_length,
                })?;
        let payload_digest: [u8; 32] = Sha256::digest(&payload).into();

        let mut encoded = Vec::with_capacity(total_length);
        encoded.extend_from_slice(&self.magic);
        encoded.extend_from_slice(&ENVELOPE_VERSION.to_le_bytes());
        encoded.extend_from_slice(&WINCODE_CODEC_ID.to_le_bytes());
        encoded.extend_from_slice(&self.schema_version.to_le_bytes());
        encoded.extend_from_slice(&payload_length.to_le_bytes());
        encoded.extend_from_slice(&payload_digest);
        encoded.extend_from_slice(&payload);
        Ok(encoded)
    }

    fn validate_and_extract_payload<'a>(&self, input: &'a [u8]) -> Result<&'a [u8], CodecError> {
        if input.is_empty() {
            return Err(CodecError::EmptyInput);
        }
        if input.len() < ARTIFACT_HEADER_LEN {
            return Err(CodecError::TruncatedHeader {
                actual: input.len(),
                expected: ARTIFACT_HEADER_LEN,
            });
        }

        let mut actual_magic = [0; 8];
        actual_magic.copy_from_slice(&input[MAGIC_RANGE]);
        if actual_magic != self.magic {
            return Err(CodecError::MagicMismatch {
                expected: self.magic,
                actual: actual_magic,
            });
        }

        let envelope_version = read_u16(input, ENVELOPE_VERSION_RANGE);
        if envelope_version != ENVELOPE_VERSION {
            return Err(CodecError::UnsupportedEnvelopeVersion {
                actual: envelope_version,
            });
        }

        let codec_id = read_u16(input, CODEC_ID_RANGE);
        if codec_id != WINCODE_CODEC_ID {
            return Err(CodecError::UnsupportedCodec { actual: codec_id });
        }

        let schema_version = read_u32(input, SCHEMA_VERSION_RANGE);
        if schema_version != self.schema_version {
            return Err(CodecError::SchemaVersionMismatch {
                expected: self.schema_version,
                actual: schema_version,
            });
        }

        let declared_payload_length = read_u64(input, PAYLOAD_LENGTH_RANGE);
        let payload_length =
            usize::try_from(declared_payload_length).map_err(|_| CodecError::LengthOverflow {
                declared: declared_payload_length,
            })?;
        ARTIFACT_HEADER_LEN
            .checked_add(payload_length)
            .ok_or(CodecError::LengthOverflow {
                declared: declared_payload_length,
            })?;
        if payload_length > self.max_payload_bytes {
            return Err(CodecError::InputLimitExceeded {
                actual: payload_length,
                max: self.max_payload_bytes,
            });
        }

        let actual_payload_length = input.len() - ARTIFACT_HEADER_LEN;
        if actual_payload_length != payload_length {
            return Err(CodecError::PayloadLengthMismatch {
                declared: declared_payload_length,
                actual: actual_payload_length,
            });
        }

        let payload = &input[ARTIFACT_HEADER_LEN..];
        let mut expected_digest = [0; 32];
        expected_digest.copy_from_slice(&input[PAYLOAD_DIGEST_RANGE]);
        let actual_digest: [u8; 32] = Sha256::digest(payload).into();
        if actual_digest != expected_digest {
            return Err(CodecError::IntegrityMismatch);
        }
        Ok(payload)
    }
}

fn read_u16(input: &[u8], range: std::ops::Range<usize>) -> u16 {
    let mut bytes = [0; 2];
    bytes.copy_from_slice(&input[range]);
    u16::from_le_bytes(bytes)
}

fn read_u32(input: &[u8], range: std::ops::Range<usize>) -> u32 {
    let mut bytes = [0; 4];
    bytes.copy_from_slice(&input[range]);
    u32::from_le_bytes(bytes)
}

fn read_u64(input: &[u8], range: std::ops::Range<usize>) -> u64 {
    let mut bytes = [0; 8];
    bytes.copy_from_slice(&input[range]);
    u64::from_le_bytes(bytes)
}
