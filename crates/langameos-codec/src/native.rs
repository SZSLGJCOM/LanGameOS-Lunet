use wincode::{config::Serialize, SchemaRead, SchemaWrite};

use crate::{
    __CodecConfig, codec_config,
    error::{validate_input, validate_output_size, validate_preallocation_limit},
    CodecError,
};

pub fn encoded_size_bounded<const PREALLOCATION_LIMIT_BYTES: usize, T>(
    value: &T,
    max_bytes: usize,
) -> Result<usize, CodecError>
where
    T: SchemaWrite<__CodecConfig<PREALLOCATION_LIMIT_BYTES>, Src = T>,
{
    validate_preallocation_limit::<PREALLOCATION_LIMIT_BYTES>(max_bytes)?;
    let size = <T as Serialize<__CodecConfig<PREALLOCATION_LIMIT_BYTES>>>::serialized_size(
        value,
        codec_config::<PREALLOCATION_LIMIT_BYTES>(),
    )?;
    validate_output_size(size, max_bytes)
}

pub fn encode_bounded<const PREALLOCATION_LIMIT_BYTES: usize, T>(
    value: &T,
    max_bytes: usize,
) -> Result<Vec<u8>, CodecError>
where
    T: SchemaWrite<__CodecConfig<PREALLOCATION_LIMIT_BYTES>, Src = T>,
{
    encoded_size_bounded::<PREALLOCATION_LIMIT_BYTES, _>(value, max_bytes)?;
    let encoded = <T as Serialize<__CodecConfig<PREALLOCATION_LIMIT_BYTES>>>::serialize(
        value,
        codec_config::<PREALLOCATION_LIMIT_BYTES>(),
    )?;
    validate_output_size(encoded.len() as u64, max_bytes)?;
    Ok(encoded)
}

pub fn decode_exact_bounded<'de, const PREALLOCATION_LIMIT_BYTES: usize, T>(
    input: &'de [u8],
    max_bytes: usize,
) -> Result<T, CodecError>
where
    T: SchemaRead<'de, __CodecConfig<PREALLOCATION_LIMIT_BYTES>, Dst = T>,
{
    validate_preallocation_limit::<PREALLOCATION_LIMIT_BYTES>(max_bytes)?;
    validate_input(input, max_bytes)?;

    let mut remaining = input;
    let value =
        <T as SchemaRead<'de, __CodecConfig<PREALLOCATION_LIMIT_BYTES>>>::get(&mut remaining)?;
    if !remaining.is_empty() {
        return Err(CodecError::TrailingBytes {
            remaining: remaining.len(),
        });
    }
    Ok(value)
}
