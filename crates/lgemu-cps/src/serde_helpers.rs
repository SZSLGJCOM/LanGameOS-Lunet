use serde::{Deserialize, Deserializer, Serialize, Serializer};

#[cfg(test)]
use langameos_codec::{CodecError, serde_bridge};
#[cfg(test)]
use serde::de::DeserializeOwned;

pub fn serialize<S: Serializer, const N: usize>(
    bytes: &[u8; N],
    serializer: S,
) -> Result<S::Ok, S::Error> {
    bytes.as_slice().serialize(serializer)
}

pub fn deserialize<'de, D: Deserializer<'de>, const N: usize>(
    deserializer: D,
) -> Result<[u8; N], D::Error> {
    let bytes = <Vec<u8>>::deserialize(deserializer)?;
    bytes.try_into().map_err(|bytes: Vec<u8>| {
        serde::de::Error::invalid_length(bytes.len(), &"expected fixed byte array length")
    })
}

#[cfg(test)]
pub(crate) fn encode_bounded<const MAX_BYTES: usize, T: Serialize>(
    value: &T,
) -> Result<Vec<u8>, CodecError> {
    serde_bridge::encode_bounded::<MAX_BYTES, _>(value, MAX_BYTES)
}

#[cfg(test)]
pub(crate) fn decode_bounded<const MAX_BYTES: usize, T: DeserializeOwned>(
    input: &[u8],
) -> Result<T, CodecError> {
    serde_bridge::decode_exact_bounded::<MAX_BYTES, T>(input, MAX_BYTES)
}

#[cfg(test)]
pub(crate) fn encoded_size_bounded<const MAX_BYTES: usize, T: Serialize>(
    value: &T,
) -> Result<usize, CodecError> {
    serde_bridge::encoded_size_bounded::<MAX_BYTES, _>(value, MAX_BYTES)
}
