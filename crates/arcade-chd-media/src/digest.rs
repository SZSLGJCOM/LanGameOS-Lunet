use std::{fmt, str::FromStr};

use serde::{de, Deserialize, Deserializer, Serialize, Serializer};
use thiserror::Error;

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum DigestParseError {
    #[error("{algorithm} digest must contain exactly {expected} lowercase or uppercase hexadecimal characters; found {actual}")]
    InvalidLength {
        algorithm: &'static str,
        expected: usize,
        actual: usize,
    },
    #[error("{algorithm} digest contains non-hexadecimal data")]
    InvalidHex { algorithm: &'static str },
}

macro_rules! digest_type {
    ($name:ident, $bytes:expr, $algorithm:literal) => {
        #[derive(Clone, Copy, PartialEq, Eq, Hash)]
        pub struct $name([u8; $bytes]);

        impl $name {
            pub const ZERO: Self = Self([0; $bytes]);

            pub const fn from_bytes(bytes: [u8; $bytes]) -> Self {
                Self(bytes)
            }

            pub const fn as_bytes(&self) -> &[u8; $bytes] {
                &self.0
            }

            pub fn is_zero(&self) -> bool {
                self.0.iter().all(|byte| *byte == 0)
            }
        }

        impl From<[u8; $bytes]> for $name {
            fn from(value: [u8; $bytes]) -> Self {
                Self::from_bytes(value)
            }
        }

        impl From<$name> for [u8; $bytes] {
            fn from(value: $name) -> Self {
                value.0
            }
        }

        impl FromStr for $name {
            type Err = DigestParseError;

            fn from_str(value: &str) -> Result<Self, Self::Err> {
                let expected = $bytes * 2;
                if value.len() != expected {
                    return Err(DigestParseError::InvalidLength {
                        algorithm: $algorithm,
                        expected,
                        actual: value.len(),
                    });
                }
                let mut bytes = [0_u8; $bytes];
                hex::decode_to_slice(value, &mut bytes).map_err(|_| {
                    DigestParseError::InvalidHex {
                        algorithm: $algorithm,
                    }
                })?;
                Ok(Self(bytes))
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str(&hex::encode(self.0))
            }
        }

        impl fmt::Debug for $name {
            fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                fmt::Display::fmt(self, formatter)
            }
        }

        impl Serialize for $name {
            fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
            where
                S: Serializer,
            {
                serializer.collect_str(self)
            }
        }

        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
            where
                D: Deserializer<'de>,
            {
                let encoded = String::deserialize(deserializer)?;
                encoded.parse().map_err(de::Error::custom)
            }
        }
    };
}

digest_type!(Sha1Digest, 20, "SHA-1");
digest_type!(Sha256Digest, 32, "SHA-256");

#[cfg(test)]
mod tests {
    use super::{Sha1Digest, Sha256Digest};

    #[test]
    fn digests_round_trip_as_hex_json() {
        let sha1: Sha1Digest = "1156ae04c4dd6dfa67ce110634ccd46bb6881b8d"
            .parse()
            .expect("valid SHA-1");
        let encoded = serde_json::to_string(&sha1).expect("serialize SHA-1");
        assert_eq!(encoded, "\"1156ae04c4dd6dfa67ce110634ccd46bb6881b8d\"");
        assert_eq!(
            serde_json::from_str::<Sha1Digest>(&encoded).expect("deserialize SHA-1"),
            sha1
        );

        assert!("00".parse::<Sha256Digest>().is_err());
        assert!("z".repeat(64).parse::<Sha256Digest>().is_err());
    }
}
