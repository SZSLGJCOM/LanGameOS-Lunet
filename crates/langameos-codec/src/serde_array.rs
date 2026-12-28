//! Fixed-size arrays for Serde state DTOs, including lengths above 32.
//!
//! The tuple representation has no untrusted collection-length prefix. This is
//! a new field representation; replacing an existing sequence requires changing
//! that artifact's schema version.

use serde::de::{Error, SeqAccess, Visitor};
use serde::ser::SerializeTuple;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::fmt;
use std::marker::PhantomData;

pub fn serialize<S, T, const N: usize>(values: &[T; N], serializer: S) -> Result<S::Ok, S::Error>
where
    S: Serializer,
    T: Serialize,
{
    let mut tuple = serializer.serialize_tuple(N)?;
    for value in values {
        tuple.serialize_element(value)?;
    }
    tuple.end()
}

pub fn deserialize<'de, D, T, const N: usize>(deserializer: D) -> Result<[T; N], D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    struct ArrayVisitor<T, const N: usize>(PhantomData<T>);

    impl<'de, T: Deserialize<'de>, const N: usize> Visitor<'de> for ArrayVisitor<T, N> {
        type Value = [T; N];

        fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            write!(formatter, "exactly {N} array elements")
        }

        fn visit_seq<A: SeqAccess<'de>>(self, mut sequence: A) -> Result<Self::Value, A::Error> {
            // N comes from the state type, never the serialized input. A Vec
            // keeps partial initialization and error cleanup safe for non-Copy T.
            let mut values = Vec::with_capacity(N);
            for index in 0..N {
                values.push(
                    sequence
                        .next_element()?
                        .ok_or_else(|| A::Error::invalid_length(index, &self))?,
                );
            }
            values
                .try_into()
                .map_err(|values: Vec<T>| A::Error::invalid_length(values.len(), &self))
        }
    }

    deserializer.deserialize_tuple(N, ArrayVisitor(PhantomData))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::serde_bridge;

    #[derive(Debug, PartialEq, Serialize, Deserialize)]
    struct Registers {
        #[serde(with = "super")]
        values: [u16; 95],
    }

    #[test]
    fn fixed_arrays_round_trip_without_a_sequence_length_prefix() {
        let state = Registers {
            values: std::array::from_fn(|i| (i * 17) as u16),
        };
        let encoded = serde_bridge::encode_bounded::<512, _>(&state, 512).unwrap();
        assert_eq!(encoded.len(), 95 * 2);
        let decoded: Registers =
            serde_bridge::decode_exact_bounded::<512, _>(&encoded, 512).unwrap();
        assert_eq!(decoded, state);
        assert!(
            serde_bridge::decode_exact_bounded::<512, Registers>(
                &encoded[..encoded.len() - 1],
                512
            )
            .is_err()
        );
        let mut extra = encoded;
        extra.push(0);
        assert!(serde_bridge::decode_exact_bounded::<512, Registers>(&extra, 512).is_err());
    }

    #[test]
    fn partial_non_copy_elements_are_rejected_without_a_length_allocation() {
        #[derive(Serialize, Deserialize)]
        struct Names {
            #[serde(with = "super")]
            values: [String; 33],
        }
        let state = Names {
            values: std::array::from_fn(|i| i.to_string()),
        };
        let encoded = serde_bridge::encode_bounded::<1024, _>(&state, 1024).unwrap();
        let decoded: Names = serde_bridge::decode_exact_bounded::<1024, _>(&encoded, 1024).unwrap();
        assert_eq!(decoded.values, state.values);
        assert!(
            serde_bridge::decode_exact_bounded::<1024, Names>(&encoded[..encoded.len() - 1], 1024)
                .is_err()
        );
    }
}
