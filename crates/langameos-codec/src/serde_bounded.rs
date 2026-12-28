//! Length-bounded sequence readers for persisted state. Wire representation is
//! unchanged; advertised lengths are rejected before any backing allocation.
use serde::de::{Error, SeqAccess, Visitor};
use serde::{Deserialize, Deserializer};
use std::{collections::VecDeque, fmt, marker::PhantomData};

pub fn vec<'de, D, T, const MAX: usize>(deserializer: D) -> Result<Vec<T>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    struct Bounded<T, const MAX: usize>(PhantomData<T>);
    impl<'de, T: Deserialize<'de>, const MAX: usize> Visitor<'de> for Bounded<T, MAX> {
        type Value = Vec<T>;
        fn expecting(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
            write!(formatter, "at most {MAX} sequence elements")
        }
        fn visit_seq<A: SeqAccess<'de>>(self, mut input: A) -> Result<Self::Value, A::Error> {
            let declared = input.size_hint().unwrap_or(0);
            if declared > MAX {
                return Err(A::Error::custom("sequence exceeds its state limit"));
            }
            let mut values = Vec::with_capacity(declared.min(1024));
            while let Some(value) = input.next_element()? {
                if values.len() == MAX {
                    return Err(A::Error::custom("sequence exceeds its state limit"));
                }
                values.push(value);
            }
            Ok(values)
        }
    }
    deserializer.deserialize_seq(Bounded::<T, MAX>(PhantomData))
}

pub fn boxed<'de, D, T, const MAX: usize>(deserializer: D) -> Result<Box<[T]>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    vec::<D, T, MAX>(deserializer).map(Vec::into_boxed_slice)
}

pub fn deque<'de, D, T, const MAX: usize>(deserializer: D) -> Result<VecDeque<T>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    vec::<D, T, MAX>(deserializer).map(VecDeque::from)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[derive(Debug, serde::Serialize, Deserialize, PartialEq)]
    struct State {
        #[serde(deserialize_with = "vec::<_, _, 4>")]
        data: Vec<u8>,
    }
    #[test]
    fn bounded_sequence_roundtrips_and_rejects_advertised_oversize() {
        let state = State {
            data: vec![1, 2, 3, 4],
        };
        let bytes = crate::serde_bridge::encode_bounded::<1024, _>(&state, 1024).unwrap();
        let decoded =
            crate::serde_bridge::decode_exact_bounded::<1024, State>(&bytes, 1024).unwrap();
        assert_eq!(decoded, state);
        let bytes =
            crate::serde_bridge::encode_bounded::<1024, _>(&State { data: vec![1; 5] }, 1024)
                .unwrap();
        assert!(crate::serde_bridge::decode_exact_bounded::<1024, State>(&bytes, 1024).is_err());
    }

    #[test]
    fn forged_length_is_rejected_without_reading_an_element() {
        struct HostileSequence;
        impl<'de> SeqAccess<'de> for HostileSequence {
            type Error = serde::de::value::Error;
            fn size_hint(&self) -> Option<usize> {
                Some(usize::MAX)
            }
            fn next_element_seed<T: serde::de::DeserializeSeed<'de>>(
                &mut self,
                _: T,
            ) -> Result<Option<T::Value>, Self::Error> {
                panic!("must reject the length before reading or allocating elements")
            }
        }
        let input = serde::de::value::SeqAccessDeserializer::new(HostileSequence);
        assert!(vec::<_, u8, 4>(input).is_err());
    }
}
