//! Bounded standard MVS fixed-layer scanline sampling.
//!
//! This consumes only the standard non-banked fixed-layer layout: 40 logical
//! tiles across 32 logical rows. It selects immutable system or cartridge
//! fixed-layer bytes through Q5, resolves raw palette words through Q7, and
//! returns transparent-or-raw-palette-word pixels. It deliberately does not
//! create RGB pixels, a framebuffer, sprite composition, or a video clock.

use std::fmt;

use crate::{
    MVS_FIXED_LAYER_TILE_BYTES, MVS_FIXED_LAYER_TILE_HEIGHT, MVS_FIXED_LAYER_TILE_WIDTH,
    NeoGeoMvsBoardWiring, NeoGeoMvsCartridgeRegion, NeoGeoMvsFixedLayerSource,
    NeoGeoMvsPaletteOutputMode, NeoGeoMvsPaletteRam, NeoGeoMvsPaletteRgb,
    NeoGeoMvsSystemControlSnapshot, NeoGeoMvsSystemFirmwareRegion, NeoGeoMvsVideoDecodeError,
    NeoGeoMvsVideoRegisters, decode_mvs_fixed_layer_tile_row, palette_color::MvsPaletteDecoder,
};

/// Number of standard fixed-layer tile columns sampled per logical scanline.
pub const MVS_FIXED_LAYER_TILE_COLUMNS: usize = 40;
/// Number of standard fixed-layer tile rows addressable by the bounded sampler.
pub const MVS_FIXED_LAYER_TILE_ROWS: usize = 32;
/// Number of pixels in one logical fixed-layer scanline.
pub const MVS_FIXED_LAYER_LOGICAL_WIDTH: usize =
    MVS_FIXED_LAYER_TILE_COLUMNS * MVS_FIXED_LAYER_TILE_WIDTH;
/// Number of logical fixed-layer scanlines addressable by the bounded sampler.
pub const MVS_FIXED_LAYER_LOGICAL_SCANLINES: usize =
    MVS_FIXED_LAYER_TILE_ROWS * MVS_FIXED_LAYER_TILE_HEIGHT;
/// Exact fixed-layer media size accepted by the standard, non-banked sampler.
pub const MVS_STANDARD_FIXED_LAYER_BYTES: usize = MVS_FIXED_LAYER_TILE_BYTES * 0x1000;

const MVS_FIXED_LAYER_TILEMAP_START_WORD: usize = 0x7000;
const MVS_FIXED_LAYER_TILEMAP_COLUMN_STRIDE_WORDS: usize = 0x20;

/// One non-transparent fixed-layer pixel represented without color conversion.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NeoGeoMvsFixedLayerPixel {
    /// Q7-selected raw palette bank observed while sampling this line.
    pub palette_bank: u8,
    /// Raw word offset within the selected palette bank.
    pub palette_word_offset: u16,
    /// Unconverted 16-bit palette RAM word.
    pub raw_palette_word: u16,
}

/// One logical 320-pixel standard fixed-layer scanline. `None` denotes pen
/// zero and therefore does not imply a background color.
pub type NeoGeoMvsFixedLayerScanline =
    [Option<NeoGeoMvsFixedLayerPixel>; MVS_FIXED_LAYER_LOGICAL_WIDTH];

/// One logical 320-pixel standard fixed-layer scanline after raw palette
/// words are converted to RGB8. `None` remains transparent pen zero.
pub type NeoGeoMvsFixedLayerRgbScanline =
    [Option<NeoGeoMvsPaletteRgb>; MVS_FIXED_LAYER_LOGICAL_WIDTH];

/// Failure while sampling the deliberately bounded standard fixed layer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NeoGeoMvsFixedLayerSampleError {
    LogicalScanlineOutOfRange {
        logical_scanline: u16,
    },
    FixedLayerMediaMissing {
        source: NeoGeoMvsFixedLayerSource,
    },
    StandardFixedLayerMediaLengthUnsupported {
        source: NeoGeoMvsFixedLayerSource,
        actual: usize,
    },
    TileMapWordUnavailable {
        word: usize,
    },
    TileDecode {
        source: NeoGeoMvsFixedLayerSource,
        tile: u16,
        reason: NeoGeoMvsVideoDecodeError,
    },
    PaletteWordUnavailable {
        bank: u8,
        offset: u16,
    },
}

impl fmt::Display for NeoGeoMvsFixedLayerSampleError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::LogicalScanlineOutOfRange { logical_scanline } => write!(
                formatter,
                "MVS fixed-layer logical scanline {logical_scanline} is outside the 0..{} standard range",
                MVS_FIXED_LAYER_LOGICAL_SCANLINES - 1
            ),
            Self::FixedLayerMediaMissing { source } => write!(
                formatter,
                "MVS {:?} fixed-layer source is absent from the bound media",
                source
            ),
            Self::StandardFixedLayerMediaLengthUnsupported { source, actual } => write!(
                formatter,
                "MVS {:?} fixed-layer source has {actual:#x} bytes; the standard sampler accepts exactly {MVS_STANDARD_FIXED_LAYER_BYTES:#x} and does not model banked layouts",
                source
            ),
            Self::TileMapWordUnavailable { word } => write!(
                formatter,
                "MVS fixed-layer tile-map word {word:#x} is unavailable from bounded VRAM"
            ),
            Self::TileDecode {
                source,
                tile,
                reason,
            } => write!(
                formatter,
                "MVS {:?} fixed-layer tile {tile:#x} could not be decoded: {reason}",
                source
            ),
            Self::PaletteWordUnavailable { bank, offset } => write!(
                formatter,
                "MVS raw palette bank {bank} has no word at {offset:#x}"
            ),
        }
    }
}

impl std::error::Error for NeoGeoMvsFixedLayerSampleError {}

pub(crate) fn sample_standard_fixed_layer_scanline(
    wiring: &NeoGeoMvsBoardWiring,
    video_registers: &NeoGeoMvsVideoRegisters,
    palette_ram: &NeoGeoMvsPaletteRam,
    logical_scanline: u16,
) -> Result<NeoGeoMvsFixedLayerScanline, NeoGeoMvsFixedLayerSampleError> {
    let control = wiring.system_control_snapshot();
    let mut pixels = [None; MVS_FIXED_LAYER_LOGICAL_WIDTH];
    for_each_standard_fixed_layer_pixel(
        wiring,
        video_registers,
        palette_ram,
        logical_scanline,
        control,
        |x, pixel| pixels[x] = Some(pixel),
    )?;
    Ok(pixels)
}

pub(crate) fn sample_standard_fixed_layer_rgb_scanline(
    wiring: &NeoGeoMvsBoardWiring,
    video_registers: &NeoGeoMvsVideoRegisters,
    palette_ram: &NeoGeoMvsPaletteRam,
    logical_scanline: u16,
) -> Result<NeoGeoMvsFixedLayerRgbScanline, NeoGeoMvsFixedLayerSampleError> {
    let control = wiring.system_control_snapshot();
    let output_mode = if control.screen_shadow_enabled {
        NeoGeoMvsPaletteOutputMode::ScreenShadow
    } else {
        NeoGeoMvsPaletteOutputMode::Normal
    };
    // Resolve the color ladders once per line and convert each opaque pixel as
    // it is produced, instead of building a raw line and converting it after.
    let decoder = MvsPaletteDecoder::new(output_mode);
    let mut pixels = [None; MVS_FIXED_LAYER_LOGICAL_WIDTH];
    for_each_standard_fixed_layer_pixel(
        wiring,
        video_registers,
        palette_ram,
        logical_scanline,
        control,
        |x, pixel| pixels[x] = Some(decoder.decode(pixel.raw_palette_word)),
    )?;
    Ok(pixels)
}

/// Visits every opaque pixel of one standard fixed-layer line with its
/// logical x position. Pen-zero pixels are skipped.
fn for_each_standard_fixed_layer_pixel(
    wiring: &NeoGeoMvsBoardWiring,
    video_registers: &NeoGeoMvsVideoRegisters,
    palette_ram: &NeoGeoMvsPaletteRam,
    logical_scanline: u16,
    control: NeoGeoMvsSystemControlSnapshot,
    mut emit: impl FnMut(usize, NeoGeoMvsFixedLayerPixel),
) -> Result<(), NeoGeoMvsFixedLayerSampleError> {
    let logical_scanline = usize::from(logical_scanline);
    if logical_scanline >= MVS_FIXED_LAYER_LOGICAL_SCANLINES {
        return Err(NeoGeoMvsFixedLayerSampleError::LogicalScanlineOutOfRange {
            logical_scanline: logical_scanline as u16,
        });
    }

    let source = control.fixed_layer_source;
    let fixed_layer = fixed_layer_bytes(wiring, source)?;
    // Garou/Metal Slug 3 (NEO-CMC fixed bank type 1) carry 0x80000 bytes of
    // cartridge fixed tiles, banked per tile row by VRAM words at 0x7500/0x7580.
    let banked = source == NeoGeoMvsFixedLayerSource::Cartridge
        && fixed_layer.len() > MVS_STANDARD_FIXED_LAYER_BYTES
        && fixed_layer
            .len()
            .is_multiple_of(MVS_STANDARD_FIXED_LAYER_BYTES);
    if fixed_layer.len() != MVS_STANDARD_FIXED_LAYER_BYTES && !banked {
        return Err(
            NeoGeoMvsFixedLayerSampleError::StandardFixedLayerMediaLengthUnsupported {
                source,
                actual: fixed_layer.len(),
            },
        );
    }

    let tile_row = logical_scanline / MVS_FIXED_LAYER_TILE_HEIGHT;
    let tile_pixel_row = logical_scanline % MVS_FIXED_LAYER_TILE_HEIGHT;
    // Fixed bank type 2 selects tiles by column rather than by row.
    let set_id = wiring.media().cartridge().selected_set_id();
    let kof2000_banking = banked && set_id == "kof2000";
    let garou_banking = banked && !kof2000_banking;
    let bank_add = if garou_banking {
        garou_fixed_bank(video_registers, tile_row) * 0x1000
    } else {
        0
    };
    let tile_mask = fixed_layer.len() / MVS_FIXED_LAYER_TILE_BYTES - 1;
    let bank_words = palette_ram.bank_words(usize::from(control.palette_bank));
    for column in 0..MVS_FIXED_LAYER_TILE_COLUMNS {
        let tile_map_word = MVS_FIXED_LAYER_TILEMAP_START_WORD
            + tile_row
            + column * MVS_FIXED_LAYER_TILEMAP_COLUMN_STRIDE_WORDS;
        let code_and_palette = video_registers.vram_word(tile_map_word).ok_or(
            NeoGeoMvsFixedLayerSampleError::TileMapWordUnavailable {
                word: tile_map_word,
            },
        )?;
        let tile = code_and_palette & 0x0fff;
        let column_bank = if kof2000_banking {
            // MAME FIX_BANKTYPE_KOF2000: two bits per column from VRAM 0x7500.
            let word = video_registers
                .vram_word(0x7500 + (tile_row.wrapping_sub(1) & 31) + 32 * (column / 6))
                .unwrap_or(0);
            usize::from(((word >> ((5 - (column % 6)) * 2)) & 3) ^ 3) * 0x1000
        } else {
            bank_add
        };
        let tile_index = (usize::from(tile) + column_bank) & tile_mask;
        let pens = decode_mvs_fixed_layer_tile_row(fixed_layer, tile_index, tile_pixel_row)
            .map_err(|reason| NeoGeoMvsFixedLayerSampleError::TileDecode {
                source,
                tile,
                reason,
            })?;
        let palette_group = code_and_palette >> 12;
        for (pixel_in_tile, pen) in pens.into_iter().enumerate() {
            if pen == 0 {
                continue;
            }
            let palette_word_offset = (palette_group << 4) | u16::from(pen);
            let raw_palette_word = bank_words
                .and_then(|words| words.get(usize::from(palette_word_offset)).copied())
                .ok_or(NeoGeoMvsFixedLayerSampleError::PaletteWordUnavailable {
                    bank: control.palette_bank,
                    offset: palette_word_offset,
                })?;
            emit(
                column * MVS_FIXED_LAYER_TILE_WIDTH + pixel_in_tile,
                NeoGeoMvsFixedLayerPixel {
                    palette_bank: control.palette_bank,
                    palette_word_offset,
                    raw_palette_word,
                },
            );
        }
    }
    Ok(())
}

/// MAME `draw_fixed_layer` FIX_BANKTYPE_GAROU: the per-row bank list is built
/// from (0x7500 + k, 0x7580 + k) pairs and applied to tile row `y - 2`.
fn garou_fixed_bank(video_registers: &NeoGeoMvsVideoRegisters, tile_row: usize) -> usize {
    let word = |index: usize| video_registers.vram_word(index).unwrap_or(0);
    let mut offsets = [0_usize; 34];
    let (mut bank, mut k, mut y) = (0_usize, 0_usize, 0_usize);
    while y < 32 {
        if word(0x7500 + k) == 0x0200 && word(0x7580 + k) & 0xff00 == 0xff00 {
            bank = usize::from(word(0x7580 + k) & 3);
            offsets[y] = bank;
            y += 1;
        }
        offsets[y] = bank;
        y += 1;
        k += 2;
    }
    offsets[tile_row.wrapping_sub(2) & 31] ^ 3
}

fn fixed_layer_bytes(
    wiring: &NeoGeoMvsBoardWiring,
    source: NeoGeoMvsFixedLayerSource,
) -> Result<&[u8], NeoGeoMvsFixedLayerSampleError> {
    match source {
        NeoGeoMvsFixedLayerSource::Cartridge => wiring
            .media()
            .cartridge()
            .region_bytes(NeoGeoMvsCartridgeRegion::FixedLayer)
            .ok_or(NeoGeoMvsFixedLayerSampleError::FixedLayerMediaMissing { source }),
        NeoGeoMvsFixedLayerSource::SystemFirmware => wiring
            .media()
            .firmware()
            .region_bytes(NeoGeoMvsSystemFirmwareRegion::SystemFixedLayer)
            .ok_or(NeoGeoMvsFixedLayerSampleError::FixedLayerMediaMissing { source }),
    }
}

#[cfg(test)]
mod tests {
    use super::{
        MVS_FIXED_LAYER_TILEMAP_COLUMN_STRIDE_WORDS, MVS_FIXED_LAYER_TILEMAP_START_WORD,
        MVS_STANDARD_FIXED_LAYER_BYTES, NeoGeoMvsFixedLayerPixel,
        sample_standard_fixed_layer_rgb_scanline, sample_standard_fixed_layer_scanline,
    };
    use crate::{
        MVS_AUDIO_BIOS_VISIBLE_BYTES, MVS_FIXED_LAYER_TILE_BYTES, MVS_MAIN_BIOS_VISIBLE_BYTES,
        MVS_MAIN_CPU_SYSTEM_CONTROL_START_ADDRESS, MVS_SYSTEM_FIXED_LAYER_BYTES,
        NeoGeoMvsBoardWiring, NeoGeoMvsExecutableMedia, NeoGeoMvsFixedLayerSource,
        NeoGeoMvsPaletteRam, NeoGeoMvsPaletteRgb, NeoGeoMvsVideoRegisters,
    };

    #[test]
    fn garou_fixed_bank_defaults_to_bank_three_and_follows_vram_markers() {
        let mut video_registers = NeoGeoMvsVideoRegisters::default();
        assert_eq!(super::garou_fixed_bank(&video_registers, 5), 3);
        // A marker pair at k=0 selects bank 1 for rows 0 and 1 (applied to row+2).
        write_vram_word(&mut video_registers, 0x7500, 0x0200);
        write_vram_word(&mut video_registers, 0x7580, 0xff01);
        assert_eq!(super::garou_fixed_bank(&video_registers, 2), 1 ^ 3);
        assert_eq!(super::garou_fixed_bank(&video_registers, 3), 1 ^ 3);
    }

    #[test]
    fn standard_sampler_uses_the_40_by_32_tile_map_stride_and_preserves_transparency() {
        let cart_fixed = fixed_layer_with_row(1, 2, [0x21, 0x43, 0x65, 0x87]);
        let wiring = wiring_with_fixed_layers(cart_fixed, vec![0; MVS_SYSTEM_FIXED_LAYER_BYTES]);
        let mut video_registers = NeoGeoMvsVideoRegisters::default();
        let mut palette_ram = NeoGeoMvsPaletteRam::default();
        write_vram_word(
            &mut video_registers,
            MVS_FIXED_LAYER_TILEMAP_START_WORD + 1 + MVS_FIXED_LAYER_TILEMAP_COLUMN_STRIDE_WORDS,
            0x3001,
        );
        for pen in 1..=8 {
            assert!(palette_ram.write(0, 0x30 + pen, 0x5a00 + pen as u16));
        }

        let line =
            sample_standard_fixed_layer_scanline(&wiring, &video_registers, &palette_ram, 10)
                .unwrap();

        assert_eq!(line[..8], [None; 8]);
        assert_eq!(
            line[8],
            Some(NeoGeoMvsFixedLayerPixel {
                palette_bank: 0,
                palette_word_offset: 0x31,
                raw_palette_word: 0x5a01,
            })
        );
        assert_eq!(line[15].unwrap().palette_word_offset, 0x38);
        assert_eq!(line[16], None);
    }

    #[test]
    fn q5_switches_fixed_media_and_q7_selects_the_raw_palette_bank() {
        let cart_fixed = fixed_layer_with_row(0, 0, [0x01, 0, 0, 0]);
        let system_fixed = fixed_layer_with_row(0, 0, [0x02, 0, 0, 0]);
        let wiring = wiring_with_fixed_layers(cart_fixed, system_fixed);
        let mut video_registers = NeoGeoMvsVideoRegisters::default();
        let mut palette_ram = NeoGeoMvsPaletteRam::default();
        write_vram_word(
            &mut video_registers,
            MVS_FIXED_LAYER_TILEMAP_START_WORD,
            0x1000,
        );
        assert!(palette_ram.write(0, 0x11, 0x0111));
        assert!(palette_ram.write(0, 0x12, 0x0222));
        assert!(palette_ram.write(1, 0x11, 0x1111));

        let from_cartridge =
            sample_standard_fixed_layer_scanline(&wiring, &video_registers, &palette_ram, 0)
                .unwrap();
        assert_eq!(from_cartridge[0].unwrap().raw_palette_word, 0x0111);
        assert_eq!(
            wiring.system_control_snapshot().fixed_layer_source,
            NeoGeoMvsFixedLayerSource::Cartridge
        );

        wiring
            .write_system_control_word(MVS_MAIN_CPU_SYSTEM_CONTROL_START_ADDRESS + 10, 0)
            .unwrap();
        let from_system =
            sample_standard_fixed_layer_scanline(&wiring, &video_registers, &palette_ram, 0)
                .unwrap();
        assert_eq!(from_system[0].unwrap().raw_palette_word, 0x0222);
        assert_eq!(
            wiring.system_control_snapshot().fixed_layer_source,
            NeoGeoMvsFixedLayerSource::SystemFirmware
        );

        wiring
            .write_system_control_word(MVS_MAIN_CPU_SYSTEM_CONTROL_START_ADDRESS + 0x1a, 1)
            .unwrap();
        wiring
            .write_system_control_word(MVS_MAIN_CPU_SYSTEM_CONTROL_START_ADDRESS + 0x1e, 1)
            .unwrap();
        let bank_one =
            sample_standard_fixed_layer_scanline(&wiring, &video_registers, &palette_ram, 0)
                .unwrap();
        assert_eq!(bank_one[0].unwrap().palette_bank, 1);
        assert_eq!(bank_one[0].unwrap().raw_palette_word, 0x1111);
    }

    #[test]
    fn sampler_rejects_nonstandard_fixed_layer_banking_and_outside_logical_lines() {
        let wiring = wiring_with_fixed_layers(
            vec![0; MVS_STANDARD_FIXED_LAYER_BYTES + 0x20],
            vec![0; MVS_SYSTEM_FIXED_LAYER_BYTES],
        );
        let video_registers = NeoGeoMvsVideoRegisters::default();
        let palette_ram = NeoGeoMvsPaletteRam::default();

        assert!(
            sample_standard_fixed_layer_scanline(&wiring, &video_registers, &palette_ram, 0)
                .unwrap_err()
                .to_string()
                .contains("banked")
        );
        assert!(
            sample_standard_fixed_layer_scanline(&wiring, &video_registers, &palette_ram, 256)
                .unwrap_err()
                .to_string()
                .contains("outside")
        );
    }

    #[test]
    fn rgb_sampler_applies_q0_from_the_same_latch_snapshot_as_the_raw_sample() {
        let cart_fixed = fixed_layer_with_row(0, 0, [0x01, 0, 0, 0]);
        let wiring = wiring_with_fixed_layers(cart_fixed, vec![0; MVS_SYSTEM_FIXED_LAYER_BYTES]);
        let mut video_registers = NeoGeoMvsVideoRegisters::default();
        let mut palette_ram = NeoGeoMvsPaletteRam::default();
        write_vram_word(
            &mut video_registers,
            MVS_FIXED_LAYER_TILEMAP_START_WORD,
            0x1000,
        );
        assert!(palette_ram.write(0, 0x11, 0x7fff));

        let normal =
            sample_standard_fixed_layer_rgb_scanline(&wiring, &video_registers, &palette_ram, 0)
                .unwrap();
        assert_eq!(
            normal[0],
            Some(NeoGeoMvsPaletteRgb {
                red: 255,
                green: 255,
                blue: 255,
            })
        );

        wiring
            .write_system_control_word(MVS_MAIN_CPU_SYSTEM_CONTROL_START_ADDRESS + 0x10, 1)
            .unwrap();
        let shadow =
            sample_standard_fixed_layer_rgb_scanline(&wiring, &video_registers, &palette_ram, 0)
                .unwrap();
        assert_eq!(
            shadow[0],
            Some(NeoGeoMvsPaletteRgb {
                red: 142,
                green: 142,
                blue: 142,
            })
        );
    }

    fn wiring_with_fixed_layers(
        cart_fixed: Vec<u8>,
        system_fixed: Vec<u8>,
    ) -> NeoGeoMvsBoardWiring {
        let media = NeoGeoMvsExecutableMedia::synthetic_with_fixed_layers(
            vec![0; 0x10_0000],
            cart_fixed,
            vec![0; 0x01_0000],
            vec![0; MVS_MAIN_BIOS_VISIBLE_BYTES],
            vec![0; MVS_AUDIO_BIOS_VISIBLE_BYTES],
            system_fixed,
        )
        .unwrap();
        NeoGeoMvsBoardWiring::new(media)
    }

    fn fixed_layer_with_row(tile: usize, row: usize, pairs: [u8; 4]) -> Vec<u8> {
        let mut fixed_layer = vec![0; MVS_STANDARD_FIXED_LAYER_BYTES];
        let row_start = tile * MVS_FIXED_LAYER_TILE_BYTES + row;
        for (offset, value) in [0x10, 0x18, 0x00, 0x08].into_iter().zip(pairs) {
            fixed_layer[row_start + offset] = value;
        }
        fixed_layer
    }

    fn write_vram_word(video_registers: &mut NeoGeoMvsVideoRegisters, word: usize, value: u16) {
        assert!(video_registers.write_register(0, word as u16));
        assert!(video_registers.write_register(1, value));
    }
}
