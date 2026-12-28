//! Sega System 18 video (MAME `segas18_v.cpp` `screen_update`): the 16B
//! tile and text layers with eight tile banks, the 16B sprite generator with
//! the mapper's sprite bank table, and the 315-5313 (Mega Drive VDP) layer
//! slotted between them by the mixing latch.
//!
//! `mixing` bits 1-2 pick where the VDP is drawn (0 = between the opaque and
//! transparent background passes, 1 = before the foreground, 2 = before the
//! text, 3 = after the text); bit 0 makes VDP pixels mark that layer's
//! priority bit so sprites go behind them.
//!
//! System 18 cabinets with an active VDP overlay latch the 315-5313
//! scanline before blending it with the Sega tile and sprite generators.

use crate::palette::{PALETTE_ENTRIES, pen_rgb};
use crate::sprites::{NO_SPRITE, draw_16b_banked};
use crate::tilemap::{Latched16B, Layer, TilePixel, TileRom, TilemapKind, Tilemaps};
use crate::video::{SCREEN_HEIGHT, SCREEN_WIDTH};

/// MAME sprite colorbase (`0x400 | (pix & 0x3ff)`).
const SPRITE_PALETTE_BASE: u16 = 0x400;
/// MAME `draw_vdp`: VDP pens start after the two 2048-entry palette halves.
const VDP_PALETTE_BASE: u16 = 0x1000;

/// Everything one System 18 frame reads.
pub(crate) struct System18VideoInputs<'a> {
    pub(crate) tile_rom: &'a [u8],
    pub(crate) sprite_rom: &'a [u8],
    pub(crate) tile_ram: &'a [u8],
    pub(crate) text_ram: &'a [u8],
    pub(crate) sprite_ram: &'a [u8],
    pub(crate) palette_ram: &'a [u8],
    pub(crate) display_enable: bool,
    pub(crate) flip: bool,
    pub(crate) mixing: u8,
    pub(crate) tile_banks: [u8; 8],
    pub(crate) sprite_banks: [u16; 16],
}

impl System18VideoInputs<'_> {
    #[cfg(test)]
    pub(crate) fn blank_for_tests() -> System18VideoInputs<'static> {
        System18VideoInputs {
            tile_rom: &[],
            sprite_rom: &[],
            tile_ram: &[],
            text_ram: &[],
            sprite_ram: &[],
            palette_ram: &[],
            display_enable: false,
            flip: false,
            mixing: 0,
            tile_banks: [0, 1, 2, 3, 4, 5, 6, 7],
            sprite_banks: core::array::from_fn(|i| i as u16),
        }
    }
}

/// MAME `draw_vdp`: an opaque VDP pixel (bit 8 set, low nibble non-zero)
/// becomes pen `0x1000 + (raw & 0x3f)`.
pub(crate) fn vdp_pen(raw: u16) -> Option<u16> {
    let pix = raw & 0x3f;
    (raw & 0x100 != 0 && pix & 0xf != 0).then_some(VDP_PALETTE_BASE + pix)
}

/// Final pen of one pixel in `screen_update` order, with the VDP pixel `vdp`
/// drawn at the layer slot chosen by `mixing`.
pub(crate) fn mix_pixel_18(
    background: TilePixel,
    foreground: TilePixel,
    text: TilePixel,
    vdp: Option<u16>,
    mixing: u8,
    sprite: u16,
) -> u16 {
    let vdplayer = (mixing >> 1) & 3;
    let vdppri = if mixing & 1 != 0 { 1_u8 << vdplayer } else { 0 };
    let mut pen = background.pen_index;
    let mut priority = 0_u8;
    let draw_vdp = |slot: u8, pen: &mut u16, priority: &mut u8| {
        if let (true, Some(vdp_pen)) = (slot == vdplayer, vdp) {
            *pen = vdp_pen;
            *priority |= vdppri;
        }
    };
    draw_vdp(0, &mut pen, &mut priority);
    for (slot, layer, mark) in [
        (1, background, 0x01_u8),
        (2, foreground, 0x02),
        (3, text, 0x04),
    ] {
        if layer.opaque {
            pen = layer.pen_index;
            priority |= mark << layer.category;
        }
        draw_vdp(slot, &mut pen, &mut priority);
    }
    if sprite != NO_SPRITE {
        let sprite_priority = (sprite >> 10) & 3;
        if (1_u16 << sprite_priority) > u16::from(priority) {
            pen = if sprite & 0x03f0 == 0x03f0 {
                pen + PALETTE_ENTRIES as u16
            } else {
                SPRITE_PALETTE_BASE | (sprite & 0x03ff)
            };
        }
    }
    pen
}

/// Scanline-261 scroll latch plus the sprite bitmap.
#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub(crate) struct System18Video {
    latched: Latched16B,
    #[serde(skip, default = "blank_sprites")]
    sprites: Vec<u16>,
}

fn blank_sprites() -> Vec<u16> {
    vec![NO_SPRITE; SCREEN_WIDTH * SCREEN_HEIGHT]
}

impl System18Video {
    pub(crate) fn new() -> Self {
        Self {
            latched: Latched16B::default(),
            sprites: blank_sprites(),
        }
    }

    /// MAME `tilemap_16b_latch_values` at scanline 261.
    pub(crate) fn latch_scroll_registers(&mut self, text_ram: &[u8]) {
        self.latched = Latched16B::latch(text_ram);
    }

    #[cfg(test)]
    pub(crate) fn render(&mut self, inputs: &System18VideoInputs<'_>, rgba: &mut [u8]) {
        self.render_rows(inputs, rgba, 0..SCREEN_HEIGHT);
    }

    /// A mid-frame hardware latch only redraws newly completed rows.
    pub(crate) fn render_rows(
        &mut self,
        inputs: &System18VideoInputs<'_>,
        rgba: &mut [u8],
        range: std::ops::Range<usize>,
    ) {
        if !inputs.display_enable {
            rgba.as_chunks_mut::<4>().0[range.start * SCREEN_WIDTH..range.end * SCREEN_WIDTH]
                .fill([0, 0, 0, 0xff]);
            return;
        }
        let tilemaps = Tilemaps {
            kind: TilemapKind::System18(inputs.tile_banks),
            tile_rom: TileRom::new(inputs.tile_rom),
            tile_ram: inputs.tile_ram,
            text_ram: inputs.text_ram,
            flip: inputs.flip,
            rowscroll: false,
            colscroll: false,
            banks: [0, 1],
            latched: self.latched,
        };
        self.sprites.fill(NO_SPRITE);
        draw_16b_banked(
            inputs.sprite_ram,
            inputs.sprite_rom,
            inputs.flip,
            &inputs.sprite_banks,
            &mut self.sprites,
        );
        let mut colors = [[0u8; 3]; 2 * PALETTE_ENTRIES];
        for (pen, color) in colors.iter_mut().enumerate() {
            *color = pen_rgb(inputs.palette_ram, pen);
        }
        let blank = TilePixel {
            pen_index: 0,
            opaque: false,
            category: 0,
        };
        let mut background = [blank; SCREEN_WIDTH];
        let mut foreground = [blank; SCREEN_WIDTH];
        let mut text = [blank; SCREEN_WIDTH];
        let rows = rgba
            .as_chunks_mut::<4>()
            .0
            .as_chunks_mut::<SCREEN_WIDTH>()
            .0
            .iter_mut();
        for ((y, row), sprites) in rows
            .enumerate()
            .zip(self.sprites.as_chunks::<SCREEN_WIDTH>().0)
            .take(range.end)
            .skip(range.start)
        {
            tilemaps.layer_row(Layer::Background, y, &mut background);
            tilemaps.layer_row(Layer::Foreground, y, &mut foreground);
            tilemaps.text_row(y, &mut text);
            for (x, pixel) in row.iter_mut().enumerate() {
                let raw = 0;
                let pen = mix_pixel_18(
                    background[x],
                    foreground[x],
                    text[x],
                    vdp_pen(raw),
                    inputs.mixing,
                    sprites[x],
                );
                let [r, g, b] = if pen < VDP_PALETTE_BASE {
                    colors
                        .get(usize::from(pen))
                        .copied()
                        .unwrap_or_else(|| pen_rgb(inputs.palette_ram, usize::from(pen)))
                } else {
                    [0, 0, 0]
                };
                *pixel = [r, g, b, 0xff];
            }
        }
    }
}

#[cfg(test)]
#[path = "system18_video_tests.rs"]
mod tests;
