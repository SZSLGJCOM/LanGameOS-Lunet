//! System 16A/16B screen composition (MAME `segas16a_state::screen_update`,
//! `segas16b_state::screen_update`; both boards mix the same way).
//!
//! Layer order: background (opaque), foreground, text, then sprites mixed
//! against a per-pixel priority mask. Tile categories raise the mask
//! (background 0x01/0x02, foreground 0x02/0x04, text 0x04/0x08) and a sprite
//! of priority `p` shows only where `1 << p` exceeds it. Sprite palette 0x3f
//! is the shadow/hilight marker: it re-points the pixel below to its effect
//! pen (`index + 2048`).

use crate::media::System16BoardFamily;
use crate::palette::{PALETTE_ENTRIES, pen_rgb};
use crate::sprites::{NO_SPRITE, draw_16a, draw_16b};
use crate::tilemap::{Latched16B, Layer, TilePixel, TileRom, TilemapKind, Tilemaps};

/// Visible area: 320x224 (MAME 16A `set_visarea(0*8, 40*8-1, 0*8, 28*8-1)`,
/// 16B `set_raw(.., 400, 0, 320, 262, 0, 224)`).
pub(crate) const SCREEN_WIDTH: usize = 320;
pub(crate) const SCREEN_HEIGHT: usize = 224;
/// Sprites use palette entries 0x400-0x7ff (`m_spritepalbase`).
const SPRITE_PALETTE_BASE: u16 = 0x400;

/// Board video controls: 16A PPI ports B/C, 16B `standard_io_w` offset 0.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct VideoControl {
    pub(crate) display_enable: bool,
    pub(crate) flip: bool,
    /// 16A row/column scroll enables (16B uses scroll register bits).
    pub(crate) rowscroll: bool,
    pub(crate) colscroll: bool,
}

/// Board memory the video hardware reads.
pub(crate) struct VideoMemory<'a> {
    pub(crate) family: System16BoardFamily,
    pub(crate) tile_rom: &'a [u8],
    pub(crate) sprite_rom: &'a [u8],
    pub(crate) tile_ram: &'a [u8],
    pub(crate) text_ram: &'a [u8],
    pub(crate) sprite_ram: &'a [u8],
    pub(crate) palette_ram: &'a [u8],
    pub(crate) control: VideoControl,
    /// 16B tile banks (`tilemap_set_bank`).
    pub(crate) tile_banks: [u8; 2],
    /// MAME `TILEMAP_16B_ALT` (16B only).
    pub(crate) tilemap_16b_alt: bool,
}

/// Video state kept between frames: the 16B scroll latch and scratch bitmaps.
#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub(crate) struct System16Video {
    latched: Latched16B,
    #[serde(
        deserialize_with = "langameos_codec::serde_bounded::vec::<_, u16, { SCREEN_WIDTH * SCREEN_HEIGHT }>"
    )]
    sprites: Vec<u16>,
}

impl System16Video {
    pub(crate) fn new() -> Self {
        Self {
            latched: Latched16B::default(),
            sprites: vec![NO_SPRITE; SCREEN_WIDTH * SCREEN_HEIGHT],
        }
    }

    /// 16B scanline-261 latch of page select and scroll registers.
    pub(crate) fn latch_scroll_registers(&mut self, text_ram: &[u8]) {
        self.latched = Latched16B::latch(text_ram);
    }

    #[cfg(test)]
    pub(crate) fn latched(&self) -> Latched16B {
        self.latched
    }

    /// Renders one 320x224 RGBA frame into `rgba`.
    pub(crate) fn render(&mut self, memory: &VideoMemory<'_>, rgba: &mut [u8]) {
        if !memory.control.display_enable {
            rgba.as_chunks_mut::<4>().0.fill([0, 0, 0, 0xff]);
            return;
        }
        let kind = match memory.family {
            System16BoardFamily::System18 => {
                unreachable!("System 18 is rejected by System16ExecutionProbe::try_new")
            }
            System16BoardFamily::System16A => TilemapKind::System16A,
            System16BoardFamily::System16B if memory.tilemap_16b_alt => TilemapKind::System16BAlt,
            System16BoardFamily::System16B => TilemapKind::System16B,
        };
        let tilemaps = Tilemaps {
            kind,
            tile_rom: TileRom::new(memory.tile_rom),
            tile_ram: memory.tile_ram,
            text_ram: memory.text_ram,
            flip: memory.control.flip,
            rowscroll: memory.control.rowscroll,
            colscroll: memory.control.colscroll,
            banks: memory.tile_banks,
            latched: self.latched,
        };
        self.sprites.fill(NO_SPRITE);
        match memory.family {
            System16BoardFamily::System18 => {
                unreachable!("System 18 is rejected by System16ExecutionProbe::try_new")
            }
            System16BoardFamily::System16A => draw_16a(
                memory.sprite_ram,
                memory.sprite_rom,
                memory.control.flip,
                &mut self.sprites,
            ),
            System16BoardFamily::System16B => draw_16b(
                memory.sprite_ram,
                memory.sprite_rom,
                memory.control.flip,
                &mut self.sprites,
            ),
        }
        // Every mixed pen is below 2 * PALETTE_ENTRIES; converting the whole
        // palette once is far cheaper than converting all 71,680 pixels.
        let mut colors = [[0; 3]; 2 * PALETTE_ENTRIES];
        for (pen, color) in colors.iter_mut().enumerate() {
            *color = pen_rgb(memory.palette_ram, pen);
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
        {
            tilemaps.layer_row(Layer::Background, y, &mut background);
            tilemaps.layer_row(Layer::Foreground, y, &mut foreground);
            tilemaps.text_row(y, &mut text);
            for (x, pixel) in row.iter_mut().enumerate() {
                let pen = usize::from(mix_pixel(
                    background[x],
                    foreground[x],
                    text[x],
                    sprites[x],
                ));
                let [r, g, b] = colors
                    .get(pen)
                    .copied()
                    .unwrap_or_else(|| pen_rgb(memory.palette_ram, pen));
                *pixel = [r, g, b, 0xff];
            }
        }
    }
}

/// Final pen (0..4096) of one pixel, following MAME's draw order.
pub(crate) fn mix_pixel(
    background: TilePixel,
    foreground: TilePixel,
    text: TilePixel,
    sprite: u16,
) -> u16 {
    // Background is drawn opaque (both categories) without priority, then
    // again transparently to mark 0x01 (category 0) or 0x02 (category 1).
    let mut pen = background.pen_index;
    let mut priority = 0_u8;
    if background.opaque {
        priority |= 0x01 << background.category;
    }
    for (layer, mark) in [(foreground, 0x02_u8), (text, 0x04)] {
        if layer.opaque {
            pen = layer.pen_index;
            priority |= mark << layer.category;
        }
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

impl System16Video {
    pub(crate) fn validate_state(&self) -> Result<(), String> {
        if self.sprites.len() != SCREEN_WIDTH * SCREEN_HEIGHT {
            return Err("System16 sprite bitmap dimensions mismatch".into());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const EMPTY: TilePixel = TilePixel {
        pen_index: 0x100,
        opaque: false,
        category: 0,
    };

    fn tile(pen_index: u16, category: u8) -> TilePixel {
        TilePixel {
            pen_index,
            opaque: true,
            category,
        }
    }

    fn sprite(priority: u16, color: u16, pen: u16) -> u16 {
        (priority << 10) | (color << 4) | pen
    }

    #[test]
    fn layers_stack_background_foreground_text() {
        // A transparent background pixel still shows its pen-0 color.
        assert_eq!(mix_pixel(EMPTY, EMPTY, EMPTY, NO_SPRITE), 0x100);
        assert_eq!(mix_pixel(tile(9, 0), EMPTY, EMPTY, NO_SPRITE), 9);
        assert_eq!(mix_pixel(tile(9, 1), tile(17, 0), EMPTY, NO_SPRITE), 17);
        assert_eq!(
            mix_pixel(tile(9, 1), tile(17, 1), tile(33, 0), NO_SPRITE),
            33
        );
    }

    #[test]
    fn sprite_priority_beats_only_lower_tile_marks() {
        let pixel = sprite(1, 0x12, 3);
        let sprite_pen = SPRITE_PALETTE_BASE | 0x123;
        // Priority 1 (1 << 1 = 2) beats background category 0 (mark 1)...
        assert_eq!(mix_pixel(tile(9, 0), EMPTY, EMPTY, pixel), sprite_pen);
        // ...but not background category 1 or foreground category 0 (mark 2).
        assert_eq!(mix_pixel(tile(9, 1), EMPTY, EMPTY, pixel), 9);
        assert_eq!(mix_pixel(EMPTY, tile(17, 0), EMPTY, pixel), 17);
        // Priority 3 (8) beats everything below text category 1 (mark 8).
        let top = sprite(3, 0x12, 3);
        assert_eq!(
            mix_pixel(tile(9, 1), tile(17, 1), tile(33, 0), top),
            SPRITE_PALETTE_BASE | 0x123
        );
        assert_eq!(mix_pixel(EMPTY, EMPTY, tile(33, 1), top), 33);
        // Priority 0 still shows over a fully transparent stack.
        assert_eq!(
            mix_pixel(EMPTY, EMPTY, EMPTY, sprite(0, 1, 1)),
            SPRITE_PALETTE_BASE | 0x11
        );
    }

    #[test]
    fn sprite_palette_3f_shadows_the_pixel_below() {
        let shadow = sprite(2, 0x3f, 5);
        assert_eq!(
            mix_pixel(tile(17, 0), EMPTY, EMPTY, shadow),
            17 + PALETTE_ENTRIES as u16
        );
        // Hidden shadows change nothing.
        assert_eq!(mix_pixel(EMPTY, EMPTY, tile(33, 0), shadow), 33);
    }

    fn memory<'a>(
        family: System16BoardFamily,
        palette_ram: &'a [u8],
        text_ram: &'a [u8],
        sprite_ram: &'a [u8],
        display_enable: bool,
    ) -> VideoMemory<'a> {
        VideoMemory {
            family,
            tile_rom: &[],
            sprite_rom: &[],
            tile_ram: &[],
            text_ram,
            sprite_ram,
            palette_ram,
            control: VideoControl {
                display_enable,
                ..VideoControl::default()
            },
            tile_banks: [0, 1],
            tilemap_16b_alt: false,
        }
    }

    #[test]
    fn display_disable_blanks_and_enabled_frame_uses_the_palette() {
        let mut palette_ram = vec![0; 0x1000];
        // Pen 0 of palette 0 (the empty background) is pure blue.
        palette_ram[0..2].copy_from_slice(&0x4f00_u16.to_be_bytes());
        let text_ram = vec![0; 0x1000];
        let mut sprite_ram = vec![0; 0x800];
        sprite_ram[4..6].copy_from_slice(&0x8000_u16.to_be_bytes());
        let mut video = System16Video::new();
        let mut rgba = vec![0x55; SCREEN_WIDTH * SCREEN_HEIGHT * 4];
        let blank = memory(
            System16BoardFamily::System16B,
            &palette_ram,
            &text_ram,
            &sprite_ram,
            false,
        );
        video.render(&blank, &mut rgba);
        assert!(
            rgba.as_chunks::<4>()
                .0
                .iter()
                .all(|pixel| *pixel == [0, 0, 0, 0xff])
        );
        let shown = memory(
            System16BoardFamily::System16B,
            &palette_ram,
            &text_ram,
            &sprite_ram,
            true,
        );
        video.render(&shown, &mut rgba);
        assert!(
            rgba.as_chunks::<4>()
                .0
                .iter()
                .all(|pixel| *pixel == [0, 0, 255, 0xff])
        );
    }
}
