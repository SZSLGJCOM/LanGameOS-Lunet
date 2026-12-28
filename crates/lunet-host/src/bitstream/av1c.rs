//! AV1 ISOBMFF §2.3.3. Read the fields from the encoder's sequence_header_obu
//! (AV1 §5.5) rather than inferring profile, tier or bit depth from capture settings.

use bitreader::{BitReader, Result};

pub(super) fn config_obus(data: &[u8]) -> &[u8] {
    match data {
        [0x81, _, _, _, obus @ ..] => obus,
        _ => data,
    }
}

pub(super) fn record_header(sequence: &[u8]) -> Result<[u8; 4]> {
    let mut bits = BitReader::new(sequence);
    let profile = bits.read_u8(3)?;
    bits.skip(1)?; // still_picture
    let reduced = bits.read_bool()?;
    let (level, tier) = if reduced {
        (bits.read_u8(5)?, 0)
    } else {
        operating_points(&mut bits)?
    };
    let width_bits = bits.read_u8(4)? + 1;
    let height_bits = bits.read_u8(4)? + 1;
    bits.skip(u64::from(width_bits + height_bits))?;
    if !reduced && bits.read_bool()? {
        bits.skip(7)?; // frame ID lengths
    }
    bits.skip(3)?; // superblock and intra filters
    if !reduced {
        bits.skip(4)?; // inter prediction tools
        let order_hint = bits.read_bool()?;
        if order_hint {
            bits.skip(2)?;
        }
        let screen_tools = bits.read_bool()? || bits.read_bool()?;
        if screen_tools && !bits.read_bool()? {
            bits.skip(1)?; // seq_force_integer_mv
        }
        if order_hint {
            bits.skip(3)?;
        }
    }
    bits.skip(3)?; // superres, CDEF, restoration
    let color = color_flags(&mut bits, profile)?;
    bits.skip(1)?; // film_grain_params_present
    Ok([0x81, profile << 5 | level, tier << 7 | color, 0])
}

fn operating_points(bits: &mut BitReader<'_>) -> Result<(u8, u8)> {
    let mut delay_bits = 0;
    if bits.read_bool()? {
        bits.skip(64)?; // timing_info
        if bits.read_bool()? {
            // num_ticks_per_picture_minus_1 is unsigned Exp-Golomb coded.
            let mut leading = 0;
            while !bits.read_bool()? {
                leading += 1;
            }
            if leading < 32 {
                bits.skip(leading)?;
            }
        }
        if bits.read_bool()? {
            delay_bits = u64::from(bits.read_u8(5)?) + 1;
            bits.skip(32 + 5 + 5)?; // remaining decoder_model_info
        }
    }
    let initial_delay = bits.read_bool()?;
    let mut first = (0, 0);
    for index in 0..=bits.read_u8(5)? {
        bits.skip(12)?; // operating_point_idc
        let level = bits.read_u8(5)?;
        let tier = if level > 7 { bits.read_u8(1)? } else { 0 };
        if index == 0 {
            first = (level, tier);
        }
        if delay_bits != 0 && bits.read_bool()? {
            bits.skip(2 * delay_bits + 1)?;
        }
        if initial_delay && bits.read_bool()? {
            bits.skip(4)?;
        }
    }
    Ok(first)
}

fn color_flags(bits: &mut BitReader<'_>, profile: u8) -> Result<u8> {
    let high = bits.read_bool()?;
    let twelve = profile == 2 && high && bits.read_bool()?;
    let mono = profile != 1 && bits.read_bool()?;
    // BT.709 primaries, sRGB transfer and identity matrix imply full-range RGB.
    let rgb = bits.read_bool()? && bits.read_u32(24)? == 0x01_0d_00;
    let depth = u8::from(high) << 6 | u8::from(twelve) << 5;
    if mono {
        bits.skip(1)?; // color_range
        return Ok(depth | 0x1c);
    }
    let mut chroma = 0;
    if !rgb {
        bits.skip(1)?; // color_range
        chroma = match profile {
            0 => 0x0c,
            1 => 0,
            _ if !twelve => 0x08,
            _ if !bits.read_bool()? => 0,
            _ => 0x08 | bits.read_u8(1)? << 2,
        };
        if chroma == 0x0c {
            chroma |= bits.read_u8(2)?;
        }
    }
    bits.skip(1)?; // separate_uv_delta_q
    Ok(depth | chroma)
}
