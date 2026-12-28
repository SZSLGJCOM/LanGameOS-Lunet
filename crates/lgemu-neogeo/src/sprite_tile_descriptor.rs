//! Bounded raw MVS sprite tile-attribute lookup.
//!
//! This connects an already selected raw sprite control-table entry to one
//! code/attribute pair in VRAM. It intentionally does not decide which tile
//! belongs to a scanline, access C-ROM, substitute an animation counter,
//! expand zoom, decode a pixel row, or compose a frame.

use std::fmt;

use crate::NeoGeoMvsVideoRegisters;

/// Number of code/attribute pairs addressable from one raw sprite control
/// entry.
pub const MVS_SPRITE_TILES_PER_CONTROL: usize = 0x20;

const MVS_SPRITE_NUMBER_MASK: u16 = 0x01ff;
const MVS_SPRITE_ATTRIBUTE_WORDS_PER_CONTROL: usize = 0x40;

/// Auto-animation substitution requested by raw sprite attribute bits.
///
/// This reports the tile's requested substitution width only. The global
/// counter, its enable state, and all timing remain outside this module.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NeoGeoMvsSpriteAutoAnimationMode {
    None,
    LowTwoCodeBits,
    LowThreeCodeBits,
}

/// One raw MVS sprite code/attribute pair resolved without animation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NeoGeoMvsSpriteTileDescriptor {
    /// The bounded raw sprite control-table index that owns this pair.
    pub sprite_number: u16,
    /// The caller-supplied tile position within this sprite control entry.
    pub tile_index: u8,
    /// Raw code word from the first VRAM word of the pair.
    pub raw_tile_code_word: u16,
    /// Raw attribute word from the second VRAM word of the pair.
    pub raw_attribute_word: u16,
    /// Twenty-bit tile code before any auto-animation substitution.
    pub non_animated_tile_code: u32,
    /// Raw palette group selected by the attribute word's high byte.
    pub palette_group: u8,
    /// Raw horizontal-flip request.
    pub horizontal_flip: bool,
    /// Raw vertical-flip request.
    pub vertical_flip: bool,
    /// Requested auto-animation substitution width, without a counter value.
    pub auto_animation_mode: NeoGeoMvsSpriteAutoAnimationMode,
}

/// Failure while reading a bounded MVS sprite code/attribute pair from VRAM.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NeoGeoMvsSpriteTileDescriptorError {
    SpriteNumberOutOfRange { sprite_number: u16 },
    TileIndexOutOfRange { tile_index: u8 },
    VramWordUnavailable { word: usize },
}

impl fmt::Display for NeoGeoMvsSpriteTileDescriptorError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::SpriteNumberOutOfRange { sprite_number } => write!(
                formatter,
                "MVS sprite number {sprite_number:#x} exceeds the raw nine-bit control range"
            ),
            Self::TileIndexOutOfRange { tile_index } => write!(
                formatter,
                "MVS sprite tile index {tile_index:#x} is outside the 0..{:#x} control-pair range",
                MVS_SPRITE_TILES_PER_CONTROL - 1
            ),
            Self::VramWordUnavailable { word } => write!(
                formatter,
                "MVS sprite code/attribute VRAM word {word:#x} is unavailable from bounded VRAM"
            ),
        }
    }
}

impl std::error::Error for NeoGeoMvsSpriteTileDescriptorError {}

/// Reads one raw sprite code/attribute pair from bounded VRAM.
///
/// `tile_index` is intentionally caller-owned. Mapping a raw scanline to a
/// tile index requires zoom-table and display behavior that this bounded
/// descriptor does not model.
pub fn sample_mvs_sprite_tile_descriptor(
    video_registers: &NeoGeoMvsVideoRegisters,
    sprite_number: u16,
    tile_index: u8,
) -> Result<NeoGeoMvsSpriteTileDescriptor, NeoGeoMvsSpriteTileDescriptorError> {
    if sprite_number & !MVS_SPRITE_NUMBER_MASK != 0 {
        return Err(NeoGeoMvsSpriteTileDescriptorError::SpriteNumberOutOfRange { sprite_number });
    }
    if usize::from(tile_index) >= MVS_SPRITE_TILES_PER_CONTROL {
        return Err(NeoGeoMvsSpriteTileDescriptorError::TileIndexOutOfRange { tile_index });
    }

    let pair_start_word = usize::from(sprite_number) * MVS_SPRITE_ATTRIBUTE_WORDS_PER_CONTROL
        + usize::from(tile_index) * 2;
    let raw_tile_code_word = vram_word(video_registers, pair_start_word)?;
    let raw_attribute_word = vram_word(video_registers, pair_start_word + 1)?;
    let auto_animation_mode = auto_animation_mode(raw_attribute_word);

    Ok(NeoGeoMvsSpriteTileDescriptor {
        sprite_number,
        tile_index,
        raw_tile_code_word,
        raw_attribute_word,
        non_animated_tile_code: u32::from(raw_tile_code_word)
            | (u32::from(raw_attribute_word & 0x00f0) << 12),
        palette_group: (raw_attribute_word >> 8) as u8,
        horizontal_flip: raw_attribute_word & 0x0001 != 0,
        vertical_flip: raw_attribute_word & 0x0002 != 0,
        auto_animation_mode,
    })
}

fn vram_word(
    video_registers: &NeoGeoMvsVideoRegisters,
    word: usize,
) -> Result<u16, NeoGeoMvsSpriteTileDescriptorError> {
    video_registers
        .vram_word(word)
        .ok_or(NeoGeoMvsSpriteTileDescriptorError::VramWordUnavailable { word })
}

fn auto_animation_mode(attribute: u16) -> NeoGeoMvsSpriteAutoAnimationMode {
    if attribute & 0x0008 != 0 {
        NeoGeoMvsSpriteAutoAnimationMode::LowThreeCodeBits
    } else if attribute & 0x0004 != 0 {
        NeoGeoMvsSpriteAutoAnimationMode::LowTwoCodeBits
    } else {
        NeoGeoMvsSpriteAutoAnimationMode::None
    }
}

#[cfg(test)]
mod tests {
    use super::{
        NeoGeoMvsSpriteAutoAnimationMode, NeoGeoMvsSpriteTileDescriptorError,
        sample_mvs_sprite_tile_descriptor,
    };
    use crate::NeoGeoMvsVideoRegisters;

    #[test]
    fn descriptor_reads_the_bounded_code_attribute_pair_and_decodes_its_raw_fields() {
        let mut video_registers = NeoGeoMvsVideoRegisters::default();
        write_vram_word(&mut video_registers, 0x7ffe, 0x5678);
        write_vram_word(&mut video_registers, 0x7fff, 0x12ff);

        let descriptor = sample_mvs_sprite_tile_descriptor(&video_registers, 0x01ff, 31).unwrap();
        assert_eq!(descriptor.sprite_number, 0x01ff);
        assert_eq!(descriptor.tile_index, 31);
        assert_eq!(descriptor.raw_tile_code_word, 0x5678);
        assert_eq!(descriptor.raw_attribute_word, 0x12ff);
        assert_eq!(descriptor.non_animated_tile_code, 0x0f_5678);
        assert_eq!(descriptor.palette_group, 0x12);
        assert!(descriptor.horizontal_flip);
        assert!(descriptor.vertical_flip);
        assert_eq!(
            descriptor.auto_animation_mode,
            NeoGeoMvsSpriteAutoAnimationMode::LowThreeCodeBits
        );
    }

    #[test]
    fn descriptor_reports_the_two_bit_auto_animation_request_when_three_bit_is_clear() {
        let mut video_registers = NeoGeoMvsVideoRegisters::default();
        write_vram_word(&mut video_registers, 0, 0);
        write_vram_word(&mut video_registers, 1, 0x3404);

        let descriptor = sample_mvs_sprite_tile_descriptor(&video_registers, 0, 0).unwrap();
        assert_eq!(descriptor.palette_group, 0x34);
        assert_eq!(
            descriptor.auto_animation_mode,
            NeoGeoMvsSpriteAutoAnimationMode::LowTwoCodeBits
        );
    }

    #[test]
    fn descriptor_rejects_indices_outside_the_bounded_control_table() {
        let video_registers = NeoGeoMvsVideoRegisters::default();
        assert_eq!(
            sample_mvs_sprite_tile_descriptor(&video_registers, 0x0200, 0).unwrap_err(),
            NeoGeoMvsSpriteTileDescriptorError::SpriteNumberOutOfRange {
                sprite_number: 0x0200
            }
        );
        assert_eq!(
            sample_mvs_sprite_tile_descriptor(&video_registers, 0, 32).unwrap_err(),
            NeoGeoMvsSpriteTileDescriptorError::TileIndexOutOfRange { tile_index: 32 }
        );
    }

    fn write_vram_word(video_registers: &mut NeoGeoMvsVideoRegisters, word: usize, value: u16) {
        assert!(video_registers.write_register(0, word as u16));
        assert!(video_registers.write_register(1, value));
    }
}
