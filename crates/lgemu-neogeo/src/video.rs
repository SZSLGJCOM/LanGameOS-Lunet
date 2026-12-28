//! Raw MVS sprite and fixed-layer pixel decoding.
//!
//! These pure decoders expose one tile or one tile row at a time. They do not own video
//! RAM, sprite lists, scrolling, zoom, palette conversion, frame timing, or a
//! framebuffer, so decoded raw cartridge bytes cannot be mistaken for a
//! playable video pipeline.

use std::fmt;

pub const MVS_SPRITE_TILE_WIDTH: usize = 16;
pub const MVS_SPRITE_TILE_HEIGHT: usize = 16;
pub const MVS_SPRITE_TILE_BYTES: usize = 0x80;
pub const MVS_FIXED_LAYER_TILE_WIDTH: usize = 8;
pub const MVS_FIXED_LAYER_TILE_HEIGHT: usize = 8;
pub const MVS_FIXED_LAYER_TILE_BYTES: usize = 0x20;

pub type NeoGeoMvsSpriteTile = [u8; MVS_SPRITE_TILE_WIDTH * MVS_SPRITE_TILE_HEIGHT];
pub type NeoGeoMvsFixedLayerTile = [u8; MVS_FIXED_LAYER_TILE_WIDTH * MVS_FIXED_LAYER_TILE_HEIGHT];
pub type NeoGeoMvsFixedLayerTileRow = [u8; MVS_FIXED_LAYER_TILE_WIDTH];

/// Failure while decoding one raw MVS graphics tile.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NeoGeoMvsVideoDecodeError {
    SpriteTileOutOfBounds {
        tile: usize,
        required_end: usize,
        available: usize,
    },
    FixedLayerTileOutOfBounds {
        tile: usize,
        required_end: usize,
        available: usize,
    },
    FixedLayerTileRowOutOfBounds {
        row: usize,
    },
}

impl fmt::Display for NeoGeoMvsVideoDecodeError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::SpriteTileOutOfBounds {
                tile,
                required_end,
                available,
            } => write!(
                formatter,
                "MVS sprite tile {tile:#x} needs source byte through {required_end:#x}, but the sprite region has {available:#x} bytes"
            ),
            Self::FixedLayerTileOutOfBounds {
                tile,
                required_end,
                available,
            } => write!(
                formatter,
                "MVS fixed-layer tile {tile:#x} needs source byte through {required_end:#x}, but the fixed-layer region has {available:#x} bytes"
            ),
            Self::FixedLayerTileRowOutOfBounds { row } => write!(
                formatter,
                "MVS fixed-layer tile row {row} is outside the 8-pixel tile height"
            ),
        }
    }
}

impl std::error::Error for NeoGeoMvsVideoDecodeError {}

/// Decodes one raw MVS 16x16 4bpp sprite tile to palette-pen indices.
///
/// The caller owns the raw region and must establish any needed C-ROM
/// decryption before this pure decoder is used. Pen zero remains present in
/// the result; transparency and palette policy belong to the later renderer.
pub fn decode_mvs_sprite_tile(
    sprites: &[u8],
    tile: usize,
) -> Result<NeoGeoMvsSpriteTile, NeoGeoMvsVideoDecodeError> {
    let source = sprite_tile_source(sprites, tile)?;
    let mut pixels = [0; MVS_SPRITE_TILE_WIDTH * MVS_SPRITE_TILE_HEIGHT];
    for y in 0..MVS_SPRITE_TILE_HEIGHT {
        let dst = &mut pixels[y * MVS_SPRITE_TILE_WIDTH..(y + 1) * MVS_SPRITE_TILE_WIDTH];
        decode_sprite_half(source, 0x40, y, &mut dst[..8]);
        decode_sprite_half(source, 0x00, y, &mut dst[8..]);
    }
    Ok(pixels)
}

/// Decodes one 16-pixel row of a raw MVS sprite tile to palette-pen indices.
/// This is the allocation-free primitive used by the scanline renderer.
pub fn decode_mvs_sprite_tile_row(
    sprites: &[u8],
    tile: usize,
    row: usize,
) -> Result<[u8; MVS_SPRITE_TILE_WIDTH], NeoGeoMvsVideoDecodeError> {
    let source = sprite_tile_source(sprites, tile)?;
    let row = row & (MVS_SPRITE_TILE_HEIGHT - 1);
    let mut pixels = [0; MVS_SPRITE_TILE_WIDTH];
    decode_sprite_half(source, 0x40, row, &mut pixels[..8]);
    decode_sprite_half(source, 0x00, row, &mut pixels[8..]);
    Ok(pixels)
}

/// Decodes one raw MVS 8x8 4bpp fixed-layer tile to palette-pen indices.
pub fn decode_mvs_fixed_layer_tile(
    fixed_layer: &[u8],
    tile: usize,
) -> Result<NeoGeoMvsFixedLayerTile, NeoGeoMvsVideoDecodeError> {
    let source = fixed_layer_tile_source(fixed_layer, tile)?;
    let mut pixels = [0; MVS_FIXED_LAYER_TILE_WIDTH * MVS_FIXED_LAYER_TILE_HEIGHT];
    for y in 0..MVS_FIXED_LAYER_TILE_HEIGHT {
        let row = decode_fixed_layer_tile_row(source, y);
        pixels[y * MVS_FIXED_LAYER_TILE_WIDTH..(y + 1) * MVS_FIXED_LAYER_TILE_WIDTH]
            .copy_from_slice(&row);
    }
    Ok(pixels)
}

/// Decodes one row of a raw MVS 8x8 4bpp fixed-layer tile to palette-pen
/// indices. This is the allocation-free row primitive used by the bounded
/// standard fixed-layer sampler.
pub fn decode_mvs_fixed_layer_tile_row(
    fixed_layer: &[u8],
    tile: usize,
    row: usize,
) -> Result<NeoGeoMvsFixedLayerTileRow, NeoGeoMvsVideoDecodeError> {
    if row >= MVS_FIXED_LAYER_TILE_HEIGHT {
        return Err(NeoGeoMvsVideoDecodeError::FixedLayerTileRowOutOfBounds { row });
    }
    let source = fixed_layer_tile_source(fixed_layer, tile)?;
    Ok(decode_fixed_layer_tile_row(source, row))
}

fn sprite_tile_source(sprites: &[u8], tile: usize) -> Result<&[u8], NeoGeoMvsVideoDecodeError> {
    let start = tile.checked_mul(MVS_SPRITE_TILE_BYTES).ok_or(
        NeoGeoMvsVideoDecodeError::SpriteTileOutOfBounds {
            tile,
            required_end: usize::MAX,
            available: sprites.len(),
        },
    )?;
    let end = start.checked_add(MVS_SPRITE_TILE_BYTES).ok_or(
        NeoGeoMvsVideoDecodeError::SpriteTileOutOfBounds {
            tile,
            required_end: usize::MAX,
            available: sprites.len(),
        },
    )?;
    sprites
        .get(start..end)
        .ok_or(NeoGeoMvsVideoDecodeError::SpriteTileOutOfBounds {
            tile,
            required_end: end,
            available: sprites.len(),
        })
}

fn fixed_layer_tile_source(
    fixed_layer: &[u8],
    tile: usize,
) -> Result<&[u8], NeoGeoMvsVideoDecodeError> {
    let start = tile.checked_mul(MVS_FIXED_LAYER_TILE_BYTES).ok_or(
        NeoGeoMvsVideoDecodeError::FixedLayerTileOutOfBounds {
            tile,
            required_end: usize::MAX,
            available: fixed_layer.len(),
        },
    )?;
    let end = start.checked_add(MVS_FIXED_LAYER_TILE_BYTES).ok_or(
        NeoGeoMvsVideoDecodeError::FixedLayerTileOutOfBounds {
            tile,
            required_end: usize::MAX,
            available: fixed_layer.len(),
        },
    )?;
    fixed_layer
        .get(start..end)
        .ok_or(NeoGeoMvsVideoDecodeError::FixedLayerTileOutOfBounds {
            tile,
            required_end: end,
            available: fixed_layer.len(),
        })
}

fn decode_fixed_layer_tile_row(source: &[u8], row: usize) -> NeoGeoMvsFixedLayerTileRow {
    let mut pixels = [0; MVS_FIXED_LAYER_TILE_WIDTH];
    for (pair, offset) in [0x10, 0x18, 0x00, 0x08].into_iter().enumerate() {
        let packed = source[row + offset];
        pixels[pair * 2] = packed & 0x0f;
        pixels[pair * 2 + 1] = packed >> 4;
    }
    pixels
}

#[inline]
fn decode_sprite_half(source: &[u8], half: usize, y: usize, out: &mut [u8]) {
    let base = half | (y << 2);
    let p0 = source[base];
    let p2 = source[base | 0x01];
    let p1 = source[base | 0x02];
    let p3 = source[base | 0x03];
    for (x, pixel) in out.iter_mut().take(8).enumerate() {
        let bit = x as u32;
        *pixel = (((p3 >> bit) & 1) << 3)
            | (((p2 >> bit) & 1) << 2)
            | (((p1 >> bit) & 1) << 1)
            | ((p0 >> bit) & 1);
    }
}

#[cfg(test)]
mod tests {
    use super::{
        decode_mvs_fixed_layer_tile, decode_mvs_fixed_layer_tile_row, decode_mvs_sprite_tile,
    };

    #[test]
    fn sprite_decoder_preserves_the_two_halves_and_plane_order() {
        let mut raw = vec![0; 0x80];
        raw[0x43] = 0x01;
        raw[0x41] = 0x01;
        raw[0x42] = 0x01;
        raw[0x40] = 0x01;
        raw[0x03] = 0x80;
        raw[0x01] = 0x80;
        raw[0x02] = 0x80;
        raw[0x00] = 0x80;

        let tile = decode_mvs_sprite_tile(&raw, 0).unwrap();

        assert_eq!(tile[0], 0x0f);
        assert_eq!(tile[8 + 7], 0x0f);
        assert_eq!(tile[1], 0);
    }

    #[test]
    fn fixed_layer_decoder_uses_low_then_high_nibbles_in_hardware_pair_order() {
        let mut raw = vec![0; 0x20];
        raw[0x10] = 0x21;
        raw[0x18] = 0x43;
        raw[0x00] = 0x65;
        raw[0x08] = 0x87;

        let tile = decode_mvs_fixed_layer_tile(&raw, 0).unwrap();

        assert_eq!(&tile[..8], &[1, 2, 3, 4, 5, 6, 7, 8]);
        assert_eq!(
            decode_mvs_fixed_layer_tile_row(&raw, 0, 0).unwrap(),
            [1, 2, 3, 4, 5, 6, 7, 8]
        );
        assert!(
            decode_mvs_fixed_layer_tile_row(&raw, 0, 8)
                .unwrap_err()
                .to_string()
                .contains("outside")
        );
    }

    #[test]
    fn decoders_reject_incomplete_regions() {
        assert!(
            decode_mvs_sprite_tile(&[0; 0x7f], 0)
                .unwrap_err()
                .to_string()
                .contains("sprite")
        );
        assert!(
            decode_mvs_fixed_layer_tile(&[0; 0x1f], 0)
                .unwrap_err()
                .to_string()
                .contains("fixed-layer")
        );
    }
}
