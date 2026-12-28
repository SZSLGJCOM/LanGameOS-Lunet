//! Bounded raw MVS sprite-control sampling.
//!
//! This module decodes the two raw scanline list banks and their associated
//! sprite control words from existing bounded VRAM. It intentionally exposes
//! controls rather than pixels: there is no C-ROM addressing, tile decode,
//! palette lookup, clipping, zoom-table expansion, composition, video clock,
//! or framebuffer here.

use std::fmt;

use crate::NeoGeoMvsVideoRegisters;

/// Number of raw scanline positions accepted by the MVS sprite-list sampler.
pub const MVS_SPRITE_RAW_SCANLINES: u16 = 0x0200;
/// Number of ordered sprite-list slots sampled for one raw scanline.
pub const MVS_SPRITES_PER_SCANLINE: usize = 96;

const MVS_SPRITE_LIST_EVEN_START_WORD: usize = 0x8600;
const MVS_SPRITE_LIST_ODD_START_WORD: usize = 0x8680;
const MVS_SPRITE_ZOOM_CONTROL_START_WORD: usize = 0x8000;
const MVS_SPRITE_Y_CONTROL_START_WORD: usize = 0x8200;
const MVS_SPRITE_X_CONTROL_START_WORD: usize = 0x8400;
const MVS_SPRITE_NUMBER_MASK: u16 = 0x01ff;
const MVS_SPRITE_CHAIN_BIT: u16 = 0x0040;
const MVS_SPRITE_HORIZONTAL_GAP_START: u16 = 0x0140;
const MVS_SPRITE_HORIZONTAL_GAP_END: u16 = 0x01f0;

/// Raw and resolved controls for one ordered entry in an MVS sprite list.
///
/// `x`, `y`, `rows`, and the zoom fields are the bounded control-state result
/// after processing this entry. A chained entry retains the preceding entry's
/// Y, row-count, and Y-zoom state while advancing its X state. The remaining
/// fields preserve the three original VRAM control words for a future,
/// separately bounded consumer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NeoGeoMvsSpriteScanlineControl {
    /// Zero-based position in the selected 96-entry list bank.
    pub list_slot: u8,
    /// Complete unmasked raw list word from VRAM.
    pub raw_list_word: u16,
    /// Low-nine-bit sprite control-table index selected by `raw_list_word`.
    pub sprite_number: u16,
    /// Raw Y-control word read from the selected sprite control table entry.
    pub y_control: u16,
    /// Raw X-control word read from the selected sprite control table entry.
    pub x_control: u16,
    /// Raw zoom-control word read from the selected sprite control table entry.
    pub zoom_control: u16,
    /// Whether this entry carries forward the previous control block.
    pub is_chained: bool,
    /// Resolved raw X coordinate in the 9-bit sprite coordinate domain.
    pub x: u16,
    /// Resolved raw Y coordinate in the 9-bit sprite coordinate domain.
    pub y: u16,
    /// Resolved sprite row count.
    pub rows: u8,
    /// Resolved horizontal zoom control.
    pub zoom_x: u8,
    /// Resolved vertical zoom control.
    pub zoom_y: u8,
    /// Whether the resolved controls intersect the requested raw scanline.
    ///
    /// This is a raw control predicate only. It does not mean that C-ROM data
    /// is present, that a non-transparent pixel exists, or that anything is
    /// rendered.
    pub intersects_raw_scanline: bool,
    /// Whether the resolved X coordinate falls inside the observed horizontal
    /// draw-suppression gap.
    ///
    /// A later renderer still owns clipping and composition policy.
    pub horizontal_draw_suppressed: bool,
}

impl NeoGeoMvsSpriteScanlineControl {
    const EMPTY: Self = Self {
        list_slot: 0,
        raw_list_word: 0,
        sprite_number: 0,
        y_control: 0,
        x_control: 0,
        zoom_control: 0,
        is_chained: false,
        x: 0,
        y: 0,
        rows: 0,
        zoom_x: 0,
        zoom_y: 0,
        intersects_raw_scanline: false,
        horizontal_draw_suppressed: false,
    };
}

/// Ordered raw controls sampled from one MVS sprite-list bank.
pub type NeoGeoMvsSpriteScanlineControls =
    [NeoGeoMvsSpriteScanlineControl; MVS_SPRITES_PER_SCANLINE];

/// Failure while reading bounded MVS sprite-control state from VRAM.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NeoGeoMvsSpriteScanlineControlError {
    RawScanlineOutOfRange { raw_scanline: u16 },
    VramWordUnavailable { word: usize },
}

impl fmt::Display for NeoGeoMvsSpriteScanlineControlError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::RawScanlineOutOfRange { raw_scanline } => write!(
                formatter,
                "MVS raw sprite scanline {raw_scanline:#x} is outside the 0..{:#x} control range",
                MVS_SPRITE_RAW_SCANLINES - 1
            ),
            Self::VramWordUnavailable { word } => write!(
                formatter,
                "MVS sprite-control VRAM word {word:#x} is unavailable from bounded VRAM"
            ),
        }
    }
}

impl std::error::Error for NeoGeoMvsSpriteScanlineControlError {}

/// Samples the selected 96-entry raw sprite list and its control words.
///
/// The caller supplies a raw 9-bit scanline value; this function does not own
/// a display counter or advance time. Every physical list slot is returned,
/// including zero-valued entries, so no renderer-speed optimization or
/// implicit list terminator changes the raw VRAM observation.
pub fn sample_mvs_sprite_scanline_controls(
    video_registers: &NeoGeoMvsVideoRegisters,
    raw_scanline: u16,
) -> Result<NeoGeoMvsSpriteScanlineControls, NeoGeoMvsSpriteScanlineControlError> {
    if raw_scanline >= MVS_SPRITE_RAW_SCANLINES {
        return Err(NeoGeoMvsSpriteScanlineControlError::RawScanlineOutOfRange { raw_scanline });
    }

    let list_start_word = if raw_scanline & 1 == 0 {
        MVS_SPRITE_LIST_EVEN_START_WORD
    } else {
        MVS_SPRITE_LIST_ODD_START_WORD
    };
    let mut state = ResolvedSpriteControlState::default();
    let mut controls = [NeoGeoMvsSpriteScanlineControl::EMPTY; MVS_SPRITES_PER_SCANLINE];

    for (list_slot, control_slot) in controls.iter_mut().enumerate() {
        let raw_list_word = vram_word(video_registers, list_start_word + list_slot)?;
        let sprite_number = raw_list_word & MVS_SPRITE_NUMBER_MASK;
        let sprite_word_offset = usize::from(sprite_number);
        let y_control = vram_word(
            video_registers,
            MVS_SPRITE_Y_CONTROL_START_WORD | sprite_word_offset,
        )?;
        let x_control = vram_word(
            video_registers,
            MVS_SPRITE_X_CONTROL_START_WORD | sprite_word_offset,
        )?;
        let zoom_control = vram_word(
            video_registers,
            MVS_SPRITE_ZOOM_CONTROL_START_WORD | sprite_word_offset,
        )?;
        let is_chained = y_control & MVS_SPRITE_CHAIN_BIT != 0;

        if is_chained {
            state.x = (state.x + u16::from(state.zoom_x) + 1) & MVS_SPRITE_NUMBER_MASK;
            state.zoom_x = ((zoom_control >> 8) & 0x000f) as u8;
        } else {
            state.y = 0x0200 - (y_control >> 7);
            state.x = x_control >> 7;
            state.rows = (y_control & 0x003f) as u8;
            state.zoom_y = zoom_control as u8;
            state.zoom_x = ((zoom_control >> 8) & 0x000f) as u8;
        }

        *control_slot = NeoGeoMvsSpriteScanlineControl {
            list_slot: list_slot as u8,
            raw_list_word,
            sprite_number,
            y_control,
            x_control,
            zoom_control,
            is_chained,
            x: state.x,
            y: state.y,
            rows: state.rows,
            zoom_x: state.zoom_x,
            zoom_y: state.zoom_y,
            intersects_raw_scanline: intersects_raw_scanline(raw_scanline, state.y, state.rows),
            horizontal_draw_suppressed: (MVS_SPRITE_HORIZONTAL_GAP_START
                ..=MVS_SPRITE_HORIZONTAL_GAP_END)
                .contains(&state.x),
        };
    }

    Ok(controls)
}

#[derive(Debug, Default)]
struct ResolvedSpriteControlState {
    x: u16,
    y: u16,
    rows: u8,
    zoom_x: u8,
    zoom_y: u8,
}

fn vram_word(
    video_registers: &NeoGeoMvsVideoRegisters,
    word: usize,
) -> Result<u16, NeoGeoMvsSpriteScanlineControlError> {
    video_registers
        .vram_word(word)
        .ok_or(NeoGeoMvsSpriteScanlineControlError::VramWordUnavailable { word })
}

fn intersects_raw_scanline(raw_scanline: u16, y: u16, rows: u8) -> bool {
    rows == 0
        || rows >= 0x20
        || ((raw_scanline.wrapping_sub(y) & MVS_SPRITE_NUMBER_MASK) < u16::from(rows) * 0x10)
}

#[cfg(test)]
mod tests {
    use super::{
        MVS_SPRITE_LIST_EVEN_START_WORD, MVS_SPRITE_LIST_ODD_START_WORD,
        NeoGeoMvsSpriteScanlineControlError, sample_mvs_sprite_scanline_controls,
    };
    use crate::NeoGeoMvsVideoRegisters;

    #[test]
    fn sampler_selects_the_raw_list_by_scanline_parity_and_masks_sprite_numbers() {
        let mut video_registers = NeoGeoMvsVideoRegisters::default();
        write_vram_word(
            &mut video_registers,
            MVS_SPRITE_LIST_EVEN_START_WORD,
            0xfe02,
        );
        write_sprite_controls(&mut video_registers, 2, 0xf803, 0x0900, 0x0b07);
        write_vram_word(&mut video_registers, MVS_SPRITE_LIST_ODD_START_WORD, 3);
        write_sprite_controls(&mut video_registers, 3, 0xf004, 0x0a00, 0x0102);

        let even = sample_mvs_sprite_scanline_controls(&video_registers, 0).unwrap();
        assert_eq!(even[0].list_slot, 0);
        assert_eq!(even[0].raw_list_word, 0xfe02);
        assert_eq!(even[0].sprite_number, 2);
        assert_eq!(even[0].y, 0x0010);
        assert_eq!(even[0].x, 0x0012);
        assert_eq!(even[0].rows, 3);
        assert_eq!(even[0].zoom_x, 0x0b);
        assert_eq!(even[0].zoom_y, 0x07);
        assert!(!even[0].is_chained);

        let odd = sample_mvs_sprite_scanline_controls(&video_registers, 1).unwrap();
        assert_eq!(odd[0].sprite_number, 3);
        assert_eq!(odd[0].y, 0x0020);
        assert_eq!(odd[0].x, 0x0014);
        assert_eq!(odd[0].rows, 4);
    }

    #[test]
    fn chained_entries_retain_vertical_controls_and_advance_wrapped_x() {
        let mut video_registers = NeoGeoMvsVideoRegisters::default();
        write_vram_word(&mut video_registers, MVS_SPRITE_LIST_EVEN_START_WORD, 1);
        write_vram_word(&mut video_registers, MVS_SPRITE_LIST_EVEN_START_WORD + 1, 2);
        write_vram_word(&mut video_registers, MVS_SPRITE_LIST_EVEN_START_WORD + 2, 3);
        write_sprite_controls(&mut video_registers, 1, 0x0803, 0xff80, 0x0f04);
        write_sprite_controls(&mut video_registers, 2, 0x007f, 0x0000, 0x0200);
        write_sprite_controls(&mut video_registers, 3, 0x0040, 0x0000, 0x0700);

        let controls = sample_mvs_sprite_scanline_controls(&video_registers, 0).unwrap();
        assert_eq!(controls[0].x, 0x01ff);
        assert_eq!(controls[0].y, 0x01f0);
        assert_eq!(controls[0].rows, 3);
        assert_eq!(controls[0].zoom_x, 0x0f);
        assert_eq!(controls[0].zoom_y, 0x04);

        assert!(controls[1].is_chained);
        assert_eq!(controls[1].x, 0x000f);
        assert_eq!(controls[1].y, 0x01f0);
        assert_eq!(controls[1].rows, 3);
        assert_eq!(controls[1].zoom_x, 0x02);
        assert_eq!(controls[1].zoom_y, 0x04);

        assert!(controls[2].is_chained);
        assert_eq!(controls[2].x, 0x0012);
        assert_eq!(controls[2].y, 0x01f0);
        assert_eq!(controls[2].rows, 3);
        assert_eq!(controls[2].zoom_x, 0x07);
        assert_eq!(controls[2].zoom_y, 0x04);
    }

    #[test]
    fn sampler_reports_raw_vertical_relevance_and_horizontal_suppression_without_rendering() {
        let mut video_registers = NeoGeoMvsVideoRegisters::default();
        write_vram_word(&mut video_registers, MVS_SPRITE_LIST_ODD_START_WORD, 1);
        write_sprite_controls(&mut video_registers, 1, 0xfd82, 0xa000, 0x0000);

        let on_first_line = sample_mvs_sprite_scanline_controls(&video_registers, 5).unwrap();
        assert!(on_first_line[0].intersects_raw_scanline);
        assert!(on_first_line[0].horizontal_draw_suppressed);

        let after_two_rows = sample_mvs_sprite_scanline_controls(&video_registers, 37).unwrap();
        assert!(!after_two_rows[0].intersects_raw_scanline);

        write_sprite_controls(&mut video_registers, 1, 0xfd80, 0x0000, 0x0000);
        let zero_rows = sample_mvs_sprite_scanline_controls(&video_registers, 37).unwrap();
        assert!(zero_rows[0].intersects_raw_scanline);
    }

    #[test]
    fn sampler_rejects_scanlines_outside_the_raw_nine_bit_domain() {
        let error =
            sample_mvs_sprite_scanline_controls(&NeoGeoMvsVideoRegisters::default(), 0x0200)
                .unwrap_err();
        assert_eq!(
            error,
            NeoGeoMvsSpriteScanlineControlError::RawScanlineOutOfRange {
                raw_scanline: 0x0200
            }
        );
    }

    fn write_sprite_controls(
        video_registers: &mut NeoGeoMvsVideoRegisters,
        sprite_number: usize,
        y_control: u16,
        x_control: u16,
        zoom_control: u16,
    ) {
        write_vram_word(video_registers, 0x8200 | sprite_number, y_control);
        write_vram_word(video_registers, 0x8400 | sprite_number, x_control);
        write_vram_word(video_registers, 0x8000 | sprite_number, zoom_control);
    }

    fn write_vram_word(video_registers: &mut NeoGeoMvsVideoRegisters, word: usize, value: u16) {
        assert!(video_registers.write_register(0, word as u16));
        assert!(video_registers.write_register(1, value));
    }
}
