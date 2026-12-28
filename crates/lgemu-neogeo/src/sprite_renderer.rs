//! MVS LSPC sprite line renderer.
//!
//! Builds the per-scanline active sprite list (at most 96 of 381 sprites),
//! resolves chained blocks, vertical shrink through the zoom-Y table,
//! horizontal shrink through the 16 hardware zoom masks, auto-animation and
//! flips, and writes 12-bit palette indices into one 320-pixel line. The
//! algorithm follows the LSPC behaviour documented by MAME's
//! `neogeo_spr.cpp` (BSD-3-Clause, Bryan McPhail, Ernesto Corvi, Andrew
//! Prime, Zsolt Vasvari); the implementation here is independent.

use std::sync::OnceLock;

use crate::{MVS_SPRITE_TILE_BYTES, NeoGeoMvsVideoRegisters, decode_mvs_sprite_tile_row};

/// Visible pixels per line.
pub const MVS_SPRITE_LINE_WIDTH: usize = 320;
/// Sprites the LSPC can address.
pub const MVS_SPRITES_PER_SCREEN: u16 = 381;
/// Sprites the LSPC draws on one scanline.
pub const MVS_MAX_SPRITES_PER_LINE: usize = 96;
/// Bytes of the zoom-Y lookup consumed by the LSPC (first half of `000-lo`).
pub const MVS_ZOOM_Y_TABLE_BYTES: usize = 0x1_0000;

/// One rendered line: 0 is transparent, otherwise `group << 4 | pen`.
pub type NeoGeoMvsSpriteLine = [u16; MVS_SPRITE_LINE_WIDTH];

/// Horizontal shrink masks, MSB first; bit set = source pixel is drawn.
const ZOOM_X_MASKS: [u16; 16] = [
    0x0080, 0x0880, 0x0888, 0x2888, 0x288a, 0x2a8a, 0x2aaa, 0xaaaa, 0xaaea, 0xbaea, 0xbaeb, 0xbbeb,
    0xbbef, 0xfbef, 0xfbff, 0xffff,
];

const SCB2_ZOOM: usize = 0x8000;
const SCB3_Y: usize = 0x8200;
const SCB4_X: usize = 0x8400;
const CHAIN_BIT: u16 = 0x0040;

/// Vertical shrink lookup: `(zoom_y << 8) | line` -> `tile << 4 | row`.
#[derive(Clone, PartialEq, Eq)]
pub struct NeoGeoMvsZoomYTable(Box<[u8]>);

impl std::fmt::Debug for NeoGeoMvsZoomYTable {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("NeoGeoMvsZoomYTable")
    }
}

impl NeoGeoMvsZoomYTable {
    /// Uses caller-supplied motherboard zoom ROM bytes (`000-lo`).
    pub fn from_lo_rom(bytes: &[u8]) -> Result<Self, String> {
        let table = bytes.get(..MVS_ZOOM_Y_TABLE_BYTES).ok_or_else(|| {
            format!(
                "MVS zoom-Y ROM has {:#x} bytes; at least {MVS_ZOOM_Y_TABLE_BYTES:#x} are required",
                bytes.len()
            )
        })?;
        Ok(Self(table.to_vec().into_boxed_slice()))
    }

    /// Proportional shrink used when no zoom ROM is bound. Exact for full
    /// size (`zoom_y == 0xff`); smaller zooms pick evenly spaced source lines.
    pub fn proportional() -> &'static Self {
        static TABLE: OnceLock<NeoGeoMvsZoomYTable> = OnceLock::new();
        TABLE.get_or_init(|| {
            let mut table = vec![0u8; MVS_ZOOM_Y_TABLE_BYTES];
            for zoom in 0..256usize {
                for line in 0..256usize {
                    let source = ((line << 8) / (zoom + 1)).min(0xff);
                    table[(zoom << 8) | line] = source as u8;
                }
            }
            Self(table.into_boxed_slice())
        })
    }

    fn lookup(&self, zoom_y: u8, line: u8) -> u8 {
        self.0[(usize::from(zoom_y) << 8) | usize::from(line)]
    }
}

/// Inputs shared by every line of one frame.
pub struct NeoGeoMvsSpriteSource<'a> {
    pub video: &'a NeoGeoMvsVideoRegisters,
    /// Interleaved C-ROM bytes, 0x80 bytes per 16x16 tile.
    pub sprite_rom: &'a [u8],
    pub zoom_y: &'a NeoGeoMvsZoomYTable,
    /// Auto-animation phase, or `None` while the LSPC disables it.
    pub auto_animation: Option<u8>,
}

#[derive(Default)]
struct Block {
    x: u16,
    y: u16,
    rows: u16,
    zoom_x: u8,
    zoom_y: u8,
}

fn on_scanline(scanline: u16, y: u16, rows: u16) -> bool {
    rows == 0 || rows >= 0x20 || (scanline.wrapping_sub(y) & 0x1ff) < rows * 0x10
}

impl NeoGeoMvsSpriteSource<'_> {
    fn word(&self, offset: usize) -> u16 {
        self.video.vram_word(offset).unwrap_or(0)
    }

    /// Active sprite numbers for `scanline`, in drawing order.
    pub fn active_sprites(&self, scanline: u16) -> Vec<u16> {
        let mut list = [0; MVS_MAX_SPRITES_PER_LINE];
        let count = self.collect_active_sprites(scanline, &mut list);
        list[..count].to_vec()
    }

    /// Fills `list` with the active sprites of `scanline` and returns how
    /// many there are. The renderer calls this for every visible line, so it
    /// writes into caller storage rather than allocating.
    fn collect_active_sprites(
        &self,
        scanline: u16,
        list: &mut [u16; MVS_MAX_SPRITES_PER_LINE],
    ) -> usize {
        let mut count = 0;
        let (mut y, mut rows) = (0u16, 0u16);
        for sprite in 0..MVS_SPRITES_PER_SCREEN {
            let y_control = self.word(SCB3_Y | usize::from(sprite));
            if y_control & CHAIN_BIT == 0 {
                y = 0x200u16.wrapping_sub(y_control >> 7) & 0x1ff;
                rows = y_control & 0x3f;
            }
            // Zero-row blocks are how games park unused sprites: they never
            // occupy one of the 96 per-line slots.
            if rows != 0 && on_scanline(scanline, y, rows) {
                list[count] = sprite;
                count += 1;
                if count == MVS_MAX_SPRITES_PER_LINE {
                    break;
                }
            }
        }
        count
    }

    /// Renders all sprites on raw `scanline` (0..0x108) into `line`.
    pub fn render_line(&self, scanline: u16, line: &mut NeoGeoMvsSpriteLine) {
        let tile_count = self.sprite_rom.len() / MVS_SPRITE_TILE_BYTES;
        let tile_mask = tile_count.next_power_of_two().saturating_sub(1);
        let mut block = Block::default();
        let mut active = [0; MVS_MAX_SPRITES_PER_LINE];
        let count = self.collect_active_sprites(scanline, &mut active);
        for &sprite in &active[..count] {
            let index = usize::from(sprite);
            let y_control = self.word(SCB3_Y | index);
            let zoom_control = self.word(SCB2_ZOOM | index);
            if y_control & CHAIN_BIT != 0 {
                block.x = (block.x + u16::from(block.zoom_x) + 1) & 0x1ff;
                block.zoom_x = ((zoom_control >> 8) & 0x0f) as u8;
            } else {
                block.y = 0x200u16.wrapping_sub(y_control >> 7) & 0x1ff;
                block.x = self.word(SCB4_X | index) >> 7;
                block.zoom_y = zoom_control as u8;
                block.zoom_x = ((zoom_control >> 8) & 0x0f) as u8;
                block.rows = y_control & 0x3f;
            }
            if (0x140..=0x1f0).contains(&block.x) {
                continue;
            }
            self.draw_sprite(sprite, &block, scanline, (tile_count, tile_mask), line);
        }
    }

    fn draw_sprite(
        &self,
        sprite: u16,
        block: &Block,
        scanline: u16,
        (tile_count, tile_mask): (usize, usize),
        line: &mut NeoGeoMvsSpriteLine,
    ) {
        let sprite_line = scanline.wrapping_sub(block.y) & 0x1ff;
        let mut zoom_line = (sprite_line & 0xff) as u8;
        let mut invert = sprite_line & 0x100 != 0;
        if invert {
            zoom_line ^= 0xff;
        }
        if block.rows > 0x20 {
            let period = (u16::from(block.zoom_y) + 1) << 1;
            let mut folded = u16::from(zoom_line) % period;
            if folded > u16::from(block.zoom_y) {
                folded = period - 1 - folded;
                invert = !invert;
            }
            zoom_line = folded as u8;
        }
        let entry = self.zoom_y.lookup(block.zoom_y, zoom_line);
        let mut row = entry & 0x0f;
        let mut tile = usize::from(entry >> 4);
        if invert {
            row ^= 0x0f;
            tile ^= 0x1f;
        }
        let pair = (usize::from(sprite) << 6) | (tile << 1);
        let attribute = self.word(pair + 1);
        let mut code = (u32::from(attribute & 0x00f0) << 12) | u32::from(self.word(pair));
        if let Some(phase) = self.auto_animation {
            if attribute & 0x0008 != 0 {
                code = (code & !0x07) | u32::from(phase & 0x07);
            } else if attribute & 0x0004 != 0 {
                code = (code & !0x03) | u32::from(phase & 0x03);
            }
        }
        if attribute & 0x0002 != 0 {
            row ^= 0x0f;
        }
        let tile_index = code as usize & tile_mask;
        if tile_index >= tile_count {
            return;
        }
        let Ok(pens) = decode_mvs_sprite_tile_row(self.sprite_rom, tile_index, usize::from(row))
        else {
            return;
        };
        let palette_base = (attribute >> 8) << 4;
        let flip_x = attribute & 0x0001 != 0;
        let mut mask = ZOOM_X_MASKS[usize::from(block.zoom_x)];
        let mut screen_x = block.x;
        for source in 0..16usize {
            if mask & 0x8000 != 0 {
                let pen = pens[if flip_x { 15 - source } else { source }];
                let column = usize::from(screen_x & 0x1ff);
                if pen != 0 && column < MVS_SPRITE_LINE_WIDTH {
                    line[column] = palette_base | u16::from(pen);
                }
                screen_x = screen_x.wrapping_add(1);
            }
            mask <<= 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(video: &mut NeoGeoMvsVideoRegisters, word: usize, value: u16) {
        assert!(video.write_register(0, word as u16));
        assert!(video.write_register(1, value));
    }

    /// Tile 1: every row is pen 1 at pixel 0 and pen 2 elsewhere.
    fn rom() -> Vec<u8> {
        let mut rom = vec![0u8; 0x80 * 2];
        let tile = 0x80;
        for row in 0..16 {
            // Pixels 0..7 come from half 0x40, bit x; plane bit 1 -> pen 2.
            rom[tile + (0x40 | (row << 2) | 0x02)] = 0xfe;
            rom[tile + (0x40 | (row << 2))] = 0x01;
            rom[tile + ((row << 2) | 0x02)] = 0xff;
        }
        rom
    }

    fn sprite(video: &mut NeoGeoMvsVideoRegisters, n: usize, x: u16, y_screen: u16, rows: u16) {
        let y_field = (0x200 - y_screen) & 0x1ff;
        write(video, SCB3_Y | n, (y_field << 7) | rows);
        write(video, SCB4_X | n, x << 7);
        write(video, SCB2_ZOOM | n, 0x0fff);
        write(video, n << 6, 1);
        write(video, (n << 6) + 1, 0x0500);
    }

    fn render(video: &NeoGeoMvsVideoRegisters, rom: &[u8], scanline: u16) -> NeoGeoMvsSpriteLine {
        let source = NeoGeoMvsSpriteSource {
            video,
            sprite_rom: rom,
            zoom_y: NeoGeoMvsZoomYTable::proportional(),
            auto_animation: None,
        };
        let mut line = [0; MVS_SPRITE_LINE_WIDTH];
        source.render_line(scanline, &mut line);
        line
    }

    fn hide_unused(video: &mut NeoGeoMvsVideoRegisters, used: usize) {
        // Park the rest off-list with one row far below the visible area.
        for n in used..usize::from(MVS_SPRITES_PER_SCREEN) {
            write(video, SCB3_Y | n, (0x10 << 7) | 1);
        }
    }

    #[test]
    fn zero_row_sprites_do_not_consume_line_slots() {
        let mut video = NeoGeoMvsVideoRegisters::default();
        let rom = rom();
        // 200 parked zero-row sprites precede the one visible sprite.
        for n in 0..200 {
            write(&mut video, SCB3_Y | n, 0);
        }
        hide_unused(&mut video, 201);
        sprite(&mut video, 200, 10, 0x20, 1);
        let source = NeoGeoMvsSpriteSource {
            video: &video,
            sprite_rom: &rom,
            zoom_y: NeoGeoMvsZoomYTable::proportional(),
            auto_animation: None,
        };
        assert_eq!(source.active_sprites(0x20), vec![200]);
        assert_eq!(render(&video, &rom, 0x20)[10], 0x0051);
    }

    #[test]
    fn full_size_sprite_draws_sixteen_pixels_with_palette_group() {
        let mut video = NeoGeoMvsVideoRegisters::default();
        let rom = rom();
        hide_unused(&mut video, 0);
        sprite(&mut video, 1, 10, 0x20, 1);
        let line = render(&video, &rom, 0x25);
        assert_eq!(line[9], 0);
        assert_eq!(line[10], 0x0051);
        assert_eq!(line[11], 0x0052);
        assert_eq!(line[25], 0x0052);
        assert_eq!(line[26], 0);
        assert!(render(&video, &rom, 0x30).iter().all(|&p| p == 0));
    }

    #[test]
    fn horizontal_flip_and_zoom_mask_shrink_the_line() {
        let mut video = NeoGeoMvsVideoRegisters::default();
        let rom = rom();
        hide_unused(&mut video, 0);
        sprite(&mut video, 1, 10, 0x20, 1);
        write(&mut video, (1 << 6) + 1, 0x0501);
        let flipped = render(&video, &rom, 0x20);
        assert_eq!(flipped[10], 0x0052);
        assert_eq!(flipped[25], 0x0051);
        write(&mut video, SCB2_ZOOM | 1, 0x07ff);
        let shrunk = render(&video, &rom, 0x20);
        assert_eq!(shrunk.iter().filter(|&&p| p != 0).count(), 8);
    }

    #[test]
    fn chained_sprite_follows_previous_block_horizontally() {
        let mut video = NeoGeoMvsVideoRegisters::default();
        let rom = rom();
        hide_unused(&mut video, 0);
        sprite(&mut video, 1, 10, 0x20, 1);
        write(&mut video, SCB3_Y | 2, CHAIN_BIT);
        write(&mut video, SCB2_ZOOM | 2, 0x0fff);
        write(&mut video, 2 << 6, 1);
        write(&mut video, (2 << 6) + 1, 0x0600);
        let line = render(&video, &rom, 0x20);
        assert_eq!(line[26], 0x0061);
        assert_eq!(line[41], 0x0062);
    }

    #[test]
    fn auto_animation_replaces_low_code_bits() {
        let mut video = NeoGeoMvsVideoRegisters::default();
        let rom = rom();
        hide_unused(&mut video, 0);
        sprite(&mut video, 1, 0, 0x20, 1);
        write(&mut video, 1 << 6, 0);
        write(&mut video, (1 << 6) + 1, 0x0504);
        let source = NeoGeoMvsSpriteSource {
            video: &video,
            sprite_rom: &rom,
            zoom_y: NeoGeoMvsZoomYTable::proportional(),
            auto_animation: Some(5),
        };
        let mut line = [0; MVS_SPRITE_LINE_WIDTH];
        source.render_line(0x20, &mut line);
        assert_eq!(line[0], 0x0051, "phase 5 & 3 selects tile 1");
    }

    #[test]
    fn line_list_is_capped_at_ninety_six_sprites() {
        let mut video = NeoGeoMvsVideoRegisters::default();
        for n in 1..200 {
            sprite(&mut video, n, 0, 0x20, 1);
        }
        let source = NeoGeoMvsSpriteSource {
            video: &video,
            sprite_rom: &[],
            zoom_y: NeoGeoMvsZoomYTable::proportional(),
            auto_animation: None,
        };
        assert_eq!(source.active_sprites(0x20).len(), MVS_MAX_SPRITES_PER_LINE);
    }

    #[test]
    fn zoom_rom_must_cover_the_lookup() {
        assert!(NeoGeoMvsZoomYTable::from_lo_rom(&[0; 0x100]).is_err());
        assert!(NeoGeoMvsZoomYTable::from_lo_rom(&vec![0; 0x2_0000]).is_ok());
    }
}
