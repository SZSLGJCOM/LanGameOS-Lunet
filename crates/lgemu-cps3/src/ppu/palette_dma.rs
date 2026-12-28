use super::Cps3PpuError;

const PALETTE_DMA_SOURCE_BIAS: u32 = 0x0040_0000;
const PALETTE_DMA_DESTINATION_MASK: u32 = 0x0001_ffff;

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, langameos_codec::SchemaWrite, langameos_codec::SchemaRead,
)]
#[wincode(crate = "langameos_codec::__wincode")]
pub(crate) struct Cps3PaletteDmaRequest {
    pub(crate) source: u32,
    pub(crate) destination: u32,
    pub(crate) fade: u32,
    pub(crate) word_len: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Cps3PaletteDmaWrite {
    pub(crate) word_index: usize,
    pub(crate) value: u16,
}

pub(crate) fn prepare_palette_dma<F>(
    request: Cps3PaletteDmaRequest,
    mut read_graphics: F,
) -> Result<Vec<Cps3PaletteDmaWrite>, Cps3PpuError>
where
    F: FnMut(u32) -> Option<u8>,
{
    let mut writes = Vec::new();
    writes
        .try_reserve_exact(request.word_len as usize)
        .map_err(|_| Cps3PpuError::PaletteDmaPlanAllocationFailed {
            word_len: request.word_len,
        })?;

    let real_source = request
        .source
        .wrapping_shl(1)
        .wrapping_sub(PALETTE_DMA_SOURCE_BIAS);
    let first_source_word = real_source >> 1;
    for offset in 0..request.word_len {
        let source_word = first_source_word.checked_add(offset).ok_or(
            Cps3PpuError::PaletteDmaGraphicsAddressOverflow {
                source: real_source,
                word_offset: offset,
            },
        )? ^ 1;
        let source_address =
            source_word
                .checked_mul(2)
                .ok_or(Cps3PpuError::PaletteDmaGraphicsAddressOverflow {
                    source: real_source,
                    word_offset: offset,
                })?;
        let second_source_address = source_address.checked_add(1).ok_or(
            Cps3PpuError::PaletteDmaGraphicsAddressOverflow {
                source: real_source,
                word_offset: offset,
            },
        )?;
        let high = read_graphics(source_address).ok_or(
            Cps3PpuError::PaletteDmaGraphicsSourceUnmapped {
                address: source_address,
            },
        )?;
        let low = read_graphics(second_source_address).ok_or(
            Cps3PpuError::PaletteDmaGraphicsSourceUnmapped {
                address: second_source_address,
            },
        )?;
        let destination = request.destination.wrapping_add(offset) ^ 1;
        writes.push(Cps3PaletteDmaWrite {
            word_index: (destination & PALETTE_DMA_DESTINATION_MASK) as usize,
            value: apply_fade(u16::from_be_bytes([high, low]), request.fade),
        });
    }
    Ok(writes)
}

fn apply_fade(data: u16, fade: u32) -> u16 {
    if fade & 0x4040_0040 == 0 {
        return data;
    }
    let red = fade_component((data & 0x1f) as u8, (fade >> 24) as u8);
    let green = fade_component(((data >> 5) & 0x1f) as u8, (fade >> 16) as u8);
    let blue = fade_component(((data >> 10) & 0x1f) as u8, fade as u8);
    (data & 0x8000) | u16::from(red) | (u16::from(green) << 5) | (u16::from(blue) << 10)
}

fn fade_component(component: u8, control: u8) -> u8 {
    if control & 0x40 == 0 {
        return component;
    }
    let component = u16::from(component);
    let result = if control & 0x20 != 0 {
        ((((component ^ 0x1f) * u16::from((!control) & 0x1f)) >> 5) ^ 0x1f) & 0x1f
    } else {
        ((component * u16::from(control & 0x1f)) >> 5) & 0x1f
    };
    result as u8
}
