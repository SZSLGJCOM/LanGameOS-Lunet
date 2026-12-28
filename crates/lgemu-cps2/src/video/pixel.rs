//! Palette and graphics-ROM pixel decoding for the CPS-2 compositor.

use super::{
    CPS2_PALETTE_ENTRIES, Cps2RegisterWord, Cps2ResearchVideoError, Cps2ResearchVideoViews,
    Cps2ResearchVideoWiring, Cps2TileSize,
};

/// Decodes one pixel from an explicitly selected CPS-style planar 4bpp geometry.
pub fn decode_planar_4bpp_pixel(
    graphics_rom: &[u8],
    tile_code: usize,
    tile_size: Cps2TileSize,
    x: usize,
    y: usize,
) -> Result<u8, Cps2ResearchVideoError> {
    decode_planar_4bpp_pixel_with_plane_offset(graphics_rom, tile_code, tile_size, x, y, 0)
}

/// Decodes a scroll-layer pixel, including the CPS Scroll1 alternate 8x8 plane half.
#[cfg(test)]
pub(super) fn decode_scroll_planar_4bpp_pixel(
    graphics_rom: &[u8],
    tile_code: usize,
    tile_size: Cps2TileSize,
    tilemap_index: usize,
    x: usize,
    y: usize,
) -> Result<u8, Cps2ResearchVideoError> {
    let plane_offset = if tile_size == Cps2TileSize::Pixels8 && tilemap_index & 0x20 != 0 {
        4
    } else {
        0
    };
    decode_planar_4bpp_pixel_with_plane_offset(
        graphics_rom,
        tile_code,
        tile_size,
        x,
        y,
        plane_offset,
    )
}

fn decode_planar_4bpp_pixel_with_plane_offset(
    graphics_rom: &[u8],
    tile_code: usize,
    tile_size: Cps2TileSize,
    x: usize,
    y: usize,
    plane_offset: usize,
) -> Result<u8, Cps2ResearchVideoError> {
    let pixels = tile_size.pixels();
    if x >= pixels || y >= pixels {
        return Err(Cps2ResearchVideoError::InvalidWiring(
            "tile sample coordinates exceed the selected geometry",
        ));
    }
    let (tile_bytes, row_bytes) = tile_size.storage();
    let base = tile_code
        .checked_mul(tile_bytes)
        .ok_or(Cps2ResearchVideoError::GraphicsOutOfRange { tile_code })?;
    let source = base
        .checked_add(y * row_bytes)
        .and_then(|offset| offset.checked_add((x / 8) * 4))
        .and_then(|offset| offset.checked_add(plane_offset))
        .ok_or(Cps2ResearchVideoError::GraphicsOutOfRange { tile_code })?;
    let end = source
        .checked_add(4)
        .ok_or(Cps2ResearchVideoError::GraphicsOutOfRange { tile_code })?;
    let lanes = graphics_rom
        .get(source..end)
        .ok_or(Cps2ResearchVideoError::GraphicsOutOfRange { tile_code })?;
    let bit = 7 - (x & 7);
    let mut pen = 0u8;
    for (plane, byte) in lanes.iter().enumerate() {
        pen |= ((byte >> bit) & 1) << plane;
    }
    Ok(pen)
}

/// The four plane bytes of one 8-pixel group of a tile row: the bytes
/// [`decode_planar_4bpp_pixel_with_plane_offset`] reads for every `x` in `group * 8..group * 8 + 8`,
/// with the same address arithmetic and errors.
pub(super) fn planar_4bpp_group_lanes(
    graphics_rom: &[u8],
    tile_code: usize,
    tile_size: Cps2TileSize,
    group: usize,
    y: usize,
    plane_offset: usize,
) -> Result<[u8; 4], Cps2ResearchVideoError> {
    let pixels = tile_size.pixels();
    if group * 8 >= pixels || y >= pixels {
        return Err(Cps2ResearchVideoError::InvalidWiring(
            "tile sample coordinates exceed the selected geometry",
        ));
    }
    let (tile_bytes, row_bytes) = tile_size.storage();
    let base = tile_code
        .checked_mul(tile_bytes)
        .ok_or(Cps2ResearchVideoError::GraphicsOutOfRange { tile_code })?;
    let source = base
        .checked_add(y * row_bytes)
        .and_then(|offset| offset.checked_add(group * 4))
        .and_then(|offset| offset.checked_add(plane_offset))
        .ok_or(Cps2ResearchVideoError::GraphicsOutOfRange { tile_code })?;
    let end = source
        .checked_add(4)
        .ok_or(Cps2ResearchVideoError::GraphicsOutOfRange { tile_code })?;
    let lanes = graphics_rom
        .get(source..end)
        .ok_or(Cps2ResearchVideoError::GraphicsOutOfRange { tile_code })?;
    Ok([lanes[0], lanes[1], lanes[2], lanes[3]])
}

/// Pen of pixel `x` (any tile column; only `x & 7` selects the bit) from its group's lanes.
pub(super) const fn planar_4bpp_pen(lanes: [u8; 4], x: usize) -> u8 {
    let bit = 7 - (x & 7);
    ((lanes[0] >> bit) & 1)
        | (((lanes[1] >> bit) & 1) << 1)
        | (((lanes[2] >> bit) & 1) << 2)
        | (((lanes[3] >> bit) & 1) << 3)
}

/// `nibble * 0x11 * (0x0f + 2 * brightness) / 0x2d` for every brightness and colour nibble.
const PALETTE_COMPONENTS: [[u8; 16]; 16] = {
    let mut table = [[0u8; 16]; 16];
    let mut brightness = 0;
    while brightness < 16 {
        let scale = 0x0f + brightness as u32 * 2;
        let mut nibble = 0;
        while nibble < 16 {
            table[brightness][nibble] = (nibble as u32 * 0x11 * scale / 0x2d) as u8;
            nibble += 1;
        }
        brightness += 1;
    }
    table
};

/// Converts one CPS brightness/R/G/B word to opaque RGBA8.
pub fn decode_cps2_palette_word(value: u16) -> [u8; 4] {
    let components = &PALETTE_COMPONENTS[usize::from((value >> 12) & 0x0f)];
    [
        components[usize::from((value >> 8) & 0x0f)],
        components[usize::from((value >> 4) & 0x0f)],
        components[usize::from(value & 0x0f)],
        255,
    ]
}

pub(super) fn palette_color(
    views: &Cps2ResearchVideoViews<'_>,
    palette_index: usize,
) -> Result<[u8; 4], Cps2ResearchVideoError> {
    if palette_index >= CPS2_PALETTE_ENTRIES {
        return Err(Cps2ResearchVideoError::GfxRamOutOfRange);
    }
    let offset = palette_index
        .checked_mul(2)
        .ok_or(Cps2ResearchVideoError::GfxRamOutOfRange)?;
    read_be16(views.palette_ram, offset)
        .map(decode_cps2_palette_word)
        .ok_or(Cps2ResearchVideoError::GfxRamOutOfRange)
}

/// Per-composition memo of [`palette_color`]: palette RAM is immutable while one
/// `compose_frame` call runs, so each index is decoded at most once, with the same errors.
/// A zero slot means "not decoded yet" (decoded colours always have alpha 255).
pub(super) struct PaletteCache {
    colors: [u32; CPS2_PALETTE_ENTRIES],
}

impl PaletteCache {
    pub(super) const fn new() -> Self {
        Self {
            colors: [0; CPS2_PALETTE_ENTRIES],
        }
    }

    #[inline]
    pub(super) fn color(
        &mut self,
        views: &Cps2ResearchVideoViews<'_>,
        palette_index: usize,
    ) -> Result<[u8; 4], Cps2ResearchVideoError> {
        let Some(slot) = self.colors.get_mut(palette_index) else {
            return Err(Cps2ResearchVideoError::GfxRamOutOfRange);
        };
        if *slot == 0 {
            *slot = u32::from_ne_bytes(palette_color(views, palette_index)?);
        }
        Ok(slot.to_ne_bytes())
    }
}

pub(super) fn gfx_base(
    views: &Cps2ResearchVideoViews<'_>,
    wiring: &Cps2ResearchVideoWiring,
    register: Cps2RegisterWord,
    alignment: usize,
) -> Result<usize, Cps2ResearchVideoError> {
    let raw = usize::from(register.read(views)) << 8;
    let base = (raw & wiring.gfx_address_mask) & !(alignment - 1);
    if base >= views.gfx_ram.len() {
        return Err(Cps2ResearchVideoError::GfxRamOutOfRange);
    }
    Ok(base)
}

pub(super) fn read_be16(bytes: &[u8], offset: usize) -> Option<u16> {
    let value = bytes.get(offset..offset.checked_add(2)?)?;
    Some(u16::from_be_bytes([value[0], value[1]]))
}

#[cfg(test)]
mod palette_cache_tests {
    use super::*;

    #[test]
    fn palette_cache_matches_palette_color_including_errors() {
        let mut palette_ram = vec![0u8; CPS2_PALETTE_ENTRIES * 2 - 6];
        for (index, byte) in palette_ram.iter_mut().enumerate() {
            *byte = (index * 37 + 11) as u8;
        }
        let latched_output = [0u8; 12];
        let views = Cps2ResearchVideoViews {
            graphics_rom: &[0],
            cps_a: &[],
            cps_b: &[],
            gfx_ram: &[],
            palette_ram: &palette_ram,
            frame: super::super::Cps2ResearchVideoFrameState {
                active_object_bank: 0,
                latched_output: &latched_output,
                buffered_objects: &[],
            },
        };
        let mut cache = PaletteCache::new();
        for _ in 0..2 {
            for index in (0..CPS2_PALETTE_ENTRIES + 4).chain([usize::MAX]) {
                assert_eq!(
                    cache.color(&views, index),
                    palette_color(&views, index),
                    "index {index}"
                );
            }
        }
    }
}
