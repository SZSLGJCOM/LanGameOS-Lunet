//! System 16A/16B tile and text layers (MAME `segaic16.cpp`
//! `tilemap_16a_draw_layer`, `tilemap_16b_draw_layer`, `draw_virtual_tilemap`
//! and the `tilemap_16a/16b_*_info` tile decoders).
//!
//! Each background/foreground layer is a 1024x512 virtual map of four 64x32
//! tile pages picked by a page-select word; MAME draws it in up to four clipped
//! pieces, which is the same as sampling virtual pixel
//! `((x + xscroll) & 1023, (y + yscroll) & 511)`. Scroll values may change per
//! 8-line row and per 16-pixel column. The text layer is a fixed 64x28 map at
//! the start of text RAM, shown from column 24 (`set_scrolldx(-192)`).

use crate::video::{SCREEN_HEIGHT, SCREEN_WIDTH};

/// Tile pages are 64x32 tiles of 8x8 pixels (0x800 words of tile RAM).
const PAGE_COLS: usize = 64;
const PAGE_WORDS: usize = 64 * 32;
const TEXT_COLS: usize = 64;
/// 16B tile code banks are 0x1000 tiles (`banksize = 0x2000 / numbanks`, 2 banks).
const TILE_BANK_SIZE: usize = 0x1000;
/// System 18 `tilemap_init(0, TILEMAP_16B, 0x000, 0, 8)`: 8 banks of 0x400.
const SYSTEM18_TILE_BANK_SIZE: usize = 0x400;

/// One tilemap pixel before priority mixing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TilePixel {
    /// Palette index `color * 8 + pen` (colorbase 0).
    pub pen_index: u16,
    /// Pen 0 is the transparent pen.
    pub opaque: bool,
    /// MAME tile category (the tile's priority bit).
    pub category: u8,
}

/// Tile ROM as MAME `gfx_8x8x3_planar`: three equal planes, one byte per
/// tile row, the first plane is pen bit 0, bit 7 is the leftmost pixel.
pub struct TileRom<'a> {
    planes: [&'a [u8]; 3],
    tiles: usize,
}

impl<'a> TileRom<'a> {
    pub fn new(rom: &'a [u8]) -> Self {
        let plane = rom.len() / 3;
        Self {
            planes: [
                &rom[..plane],
                &rom[plane..2 * plane],
                &rom[2 * plane..3 * plane],
            ],
            tiles: plane / 8,
        }
    }

    /// Three planar bytes of row `py` in tile `code`; codes wrap at the ROM
    /// size like MAME `gfx_element` codes.
    #[inline]
    fn row_planes(&self, code: usize, py: usize) -> [u8; 3] {
        if self.tiles == 0 {
            return [0; 3];
        }
        let row = (code % self.tiles) * 8 + py;
        [
            self.planes[0][row],
            self.planes[1][row],
            self.planes[2][row],
        ]
    }

    #[cfg(test)]
    /// Pen of pixel (`px`, `py`) in tile `code`; codes wrap at the ROM size
    /// like MAME `gfx_element` codes.
    fn pen(&self, code: usize, px: usize, py: usize) -> u16 {
        pen_from_planes(self.row_planes(code, py), px)
    }
}

#[inline]
fn pen_from_planes([p0, p1, p2]: [u8; 3], px: usize) -> u16 {
    let bit = 7 - px;
    u16::from(((p0 >> bit) & 1) | (((p1 >> bit) & 1) << 1) | (((p2 >> bit) & 1) << 2))
}

/// Tilemap chip flavour.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TilemapKind {
    /// 315-5197 style: 8 pages, scroll registers in text RAM, row/column
    /// scroll enabled by PPI port C (MAME `TILEMAP_16A`).
    System16A,
    /// 315-5197/5198 16B style: 16 pages, alternate page sets, row/column
    /// scroll enabled by register bits, banked tiles (MAME `TILEMAP_16B`).
    System16B,
    /// 16B with MAME `tilemap_16b_alt_tile_info` / `_text_info`: tile color
    /// in bits 5-11, text code in bits 0-7 and color in bits 8-10.
    System16BAlt,
    /// System 18 (MAME `segas18_v.cpp`): `TILEMAP_16B` with eight 0x400-tile
    /// banks set by the mapper (`tilemap_set_bank`), carried here.
    System18([u8; 8]),
}

/// 16B page select and scroll registers, latched from text RAM on scanline
/// 261 (MAME `tilemap_16b_latch_values`). Index 0/1 = foreground/background,
/// 2/3 = their alternates.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Latched16B {
    pages: [u16; 4],
    yscroll: [u16; 4],
    xscroll: [u16; 4],
}

impl Latched16B {
    /// MAME `tilemap_16b_fill_latch`.
    pub fn latch(text_ram: &[u8]) -> Self {
        let mut latched = Self::default();
        for index in 0..4 {
            latched.pages[index] = word(text_ram, 0xe80 / 2 + index);
            latched.yscroll[index] = word(text_ram, 0xe90 / 2 + index);
            latched.xscroll[index] = word(text_ram, 0xe98 / 2 + index);
        }
        latched
    }
}

/// Background (`which` = 1) or foreground (`which` = 0), MAME
/// `TILEMAP_BACKGROUND` / `TILEMAP_FOREGROUND`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Layer {
    Foreground = 0,
    Background = 1,
}

/// Everything the tile and text layers read.
pub struct Tilemaps<'a> {
    pub kind: TilemapKind,
    pub tile_rom: TileRom<'a>,
    pub tile_ram: &'a [u8],
    pub text_ram: &'a [u8],
    pub flip: bool,
    /// 16A only: PPI port C row/column scroll enables.
    pub rowscroll: bool,
    pub colscroll: bool,
    /// 16B tile banks (`tilemap_set_bank`).
    pub banks: [u8; 2],
    pub latched: Latched16B,
}

/// Arguments of one MAME `draw_virtual_tilemap` call, already converted to
/// virtual-map offsets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct VirtualScroll {
    pages: u16,
    x: u16,
    y: u16,
}

impl Tilemaps<'_> {
    /// One screen row of a background/foreground layer, equal to
    /// `layer_pixel` at every `x`. Scroll can change only between
    /// 8-pixel groups (16A columns are `x / 16`, 16B columns `(x + 8) / 16`),
    /// so it is resolved once per group and each 8-pixel tile row is decoded
    /// once per tile entry instead of once per pixel.
    pub fn layer_row(&self, layer: Layer, y: usize, out: &mut [TilePixel; SCREEN_WIDTH]) {
        let fy = if self.flip { SCREEN_HEIGHT - 1 - y } else { y };
        for (group, pixels) in out.as_chunks_mut::<8>().0.iter_mut().enumerate() {
            let x0 = group * 8;
            let scroll = self.layer_scroll(layer, x0, y);
            let vy = (fy + usize::from(scroll.y)) & 0x1ff;
            let quad_y = (vy >> 8) * 2;
            let py = vy & 0xff;
            let py_row = (py >> 3) * PAGE_COLS;
            let fine_y = py & 7;
            let scroll_x = usize::from(scroll.x);
            let mut cached_cell = usize::MAX;
            let mut planes = [0u8; 3];
            let mut color_base = 0u16;
            let mut category = 0u8;
            for (offset, pixel) in pixels.iter_mut().enumerate() {
                let x = x0 + offset;
                let fx = if self.flip { SCREEN_WIDTH - 1 - x } else { x };
                let vx = (fx + scroll_x) & 0x3ff;
                let px = vx & 0x1ff;
                let cell = ((vx >> 9) << 6) | (px >> 3);
                if cell != cached_cell {
                    cached_cell = cell;
                    let quadrant = quad_y + (vx >> 9);
                    let page = usize::from((scroll.pages >> (4 * quadrant)) & 0xf);
                    let data = word(self.tile_ram, page * PAGE_WORDS + py_row + (px >> 3));
                    let (code, color, cat) = self.decode_layer_tile(data);
                    planes = self.tile_rom.row_planes(code, fine_y);
                    color_base = color * 8;
                    category = cat as u8;
                }
                let pen = pen_from_planes(planes, px & 7);
                *pixel = TilePixel {
                    pen_index: color_base + pen,
                    opaque: pen != 0,
                    category,
                };
            }
        }
    }

    /// One screen row of the fixed text layer, equal to `text_pixel`
    /// at every `x`, caching each 8-pixel text tile across its span.
    pub fn text_row(&self, y: usize, out: &mut [TilePixel; SCREEN_WIDTH]) {
        let fy = if self.flip { SCREEN_HEIGHT - 1 - y } else { y };
        let text_row = (fy >> 3) * TEXT_COLS;
        let fine_y = fy & 7;
        let mut cached_cell = usize::MAX;
        let mut planes = [0u8; 3];
        let mut color_base = 0u16;
        let mut category = 0u8;
        for (x, pixel) in out.iter_mut().enumerate() {
            let fx = if self.flip { SCREEN_WIDTH - 1 - x } else { x };
            let tx = (fx + 192) & (TEXT_COLS * 8 - 1);
            let cell = tx >> 3;
            if cell != cached_cell {
                cached_cell = cell;
                let data = word(self.text_ram, text_row + cell);
                let (code, color, cat) = self.decode_text_tile(data);
                planes = self.tile_rom.row_planes(code, fine_y);
                color_base = color * 8;
                category = cat as u8;
            }
            let pen = pen_from_planes(planes, tx & 7);
            *pixel = TilePixel {
                pen_index: color_base + pen,
                opaque: pen != 0,
                category,
            };
        }
    }

    #[inline]
    fn decode_text_tile(&self, data: u16) -> (usize, u16, u16) {
        match self.kind {
            TilemapKind::System16A => (usize::from(data & 0xff), (data >> 8) & 7, (data >> 11) & 1),
            TilemapKind::System16B => (
                usize::from(self.banks[0]) * TILE_BANK_SIZE + usize::from(data & 0x1ff),
                (data >> 9) & 7,
                data >> 15,
            ),
            TilemapKind::System18(banks) => (
                usize::from(banks[0]) * SYSTEM18_TILE_BANK_SIZE + usize::from(data & 0x1ff),
                (data >> 9) & 7,
                data >> 15,
            ),
            TilemapKind::System16BAlt => (
                usize::from(self.banks[0]) * TILE_BANK_SIZE + usize::from(data & 0xff),
                (data >> 8) & 7,
                data >> 15,
            ),
        }
    }

    #[inline]
    fn decode_layer_tile(&self, data: u16) -> (usize, u16, u16) {
        match self.kind {
            TilemapKind::System16A => (
                usize::from(((data >> 1) & 0x1000) | (data & 0xfff)),
                (data >> 5) & 0x7f,
                (data >> 12) & 1,
            ),
            TilemapKind::System18(banks) => {
                let code = usize::from(data & 0x1fff);
                let bank = usize::from(banks[code / SYSTEM18_TILE_BANK_SIZE]);
                (
                    bank * SYSTEM18_TILE_BANK_SIZE + code % SYSTEM18_TILE_BANK_SIZE,
                    (data >> 6) & 0x7f,
                    data >> 15,
                )
            }
            TilemapKind::System16B | TilemapKind::System16BAlt => {
                let code = usize::from(data & 0x1fff);
                let bank = usize::from(self.banks[code / TILE_BANK_SIZE]);
                let color_shift = if self.kind == TilemapKind::System16BAlt {
                    5
                } else {
                    6
                };
                (
                    bank * TILE_BANK_SIZE + code % TILE_BANK_SIZE,
                    (data >> color_shift) & 0x7f,
                    data >> 15,
                )
            }
        }
    }

    fn layer_scroll(&self, layer: Layer, x: usize, y: usize) -> VirtualScroll {
        match self.kind {
            TilemapKind::System16A => self.scroll_16a(layer as usize, x, y),
            TilemapKind::System16B | TilemapKind::System16BAlt | TilemapKind::System18(_) => {
                self.scroll_16b(layer as usize, x, y)
            }
        }
    }

    /// Row-scroll table index of screen row `y` (8-line chunks).
    fn row_index(&self, y: usize) -> usize {
        let chunk = y & !7;
        if self.flip {
            (216 - chunk) / 8
        } else {
            chunk / 8
        }
    }

    /// MAME `tilemap_16a_draw_layer`.
    fn scroll_16a(&self, which: usize, x: usize, y: usize) -> VirtualScroll {
        let tx = self.text_ram;
        let raw_pages = word(tx, (if self.flip { 0xe8e / 2 } else { 0xe9e / 2 }) - which);
        // Pages are swapped along X and only 8 exist.
        let pages = ((raw_pages >> 4) & 0x0707) | ((raw_pages << 4) & 0x7070);
        let mut xscroll = if self.rowscroll {
            word(tx, 0xf80 / 2 + self.row_index(y) * 2 + which) & 0x1ff
        } else {
            word(tx, 0xff8 / 2 + which) & 0x1ff
        };
        let yscroll = if self.colscroll {
            word(tx, 0xf30 / 2 + (x / 16) * 2 + which) & 0xff
        } else {
            word(tx, 0xf24 / 2 + which) & 0xff
        };
        if self.flip {
            xscroll += 17;
        }
        VirtualScroll {
            pages,
            x: 0xc8_u16.wrapping_sub(xscroll) & 0x3ff,
            y: yscroll & 0x1ff,
        }
    }

    /// MAME `tilemap_16b_draw_layer`: bit 15 of the Y scroll selects
    /// per-column Y scroll, bit 15 of the X scroll per-row X scroll, and bit
    /// 15 of a row-scroll word switches that row to the alternate set.
    fn scroll_16b(&self, which: usize, x: usize, y: usize) -> VirtualScroll {
        let tx = self.text_ram;
        let latched = &self.latched;
        let rowscroll = word(tx, 0xf80 / 2 + 0x20 * which + self.row_index(y));
        let (pages, xscroll, yscroll) = if rowscroll & 0x8000 != 0 {
            (
                latched.pages[which + 2],
                latched.xscroll[which + 2],
                latched.yscroll[which + 2],
            )
        } else {
            let xscroll = latched.xscroll[which];
            let yscroll = latched.yscroll[which];
            let effx = if xscroll & 0x8000 != 0 {
                rowscroll
            } else {
                xscroll
            };
            // Columns are 16 pixels wide starting at x = -8.
            let effy = if yscroll & 0x8000 != 0 {
                word(tx, 0xf16 / 2 + 0x20 * which + (x + 8) / 16)
            } else {
                yscroll
            };
            (latched.pages[which], effx, effy)
        };
        VirtualScroll {
            pages,
            x: 0xc0_u16.wrapping_sub(xscroll) & 0x3ff,
            y: yscroll & 0x1ff,
        }
    }
}

// Per-pixel lookup is used by the X Board and as a reference for row decoding.
#[cfg(test)]
impl Tilemaps<'_> {
    /// Pixel of a background/foreground layer at screen (`x`, `y`).
    pub fn layer_pixel(&self, layer: Layer, x: usize, y: usize) -> TilePixel {
        self.virtual_pixel(self.layer_scroll(layer, x, y), x, y)
    }

    /// Pixel of the text layer at screen (`x`, `y`).
    pub fn text_pixel(&self, x: usize, y: usize) -> TilePixel {
        let (x, y) = self.flipped(x, y);
        let tx = (x + 192) & (TEXT_COLS * 8 - 1);
        let data = word(self.text_ram, (y >> 3) * TEXT_COLS + (tx >> 3));
        let (code, color, category) = self.decode_text_tile(data);
        self.tile_pixel(code, color, category, tx & 7, y & 7)
    }

    /// Screen coordinates as seen by an unflipped layer: a flipped tilemap is
    /// mirrored around the 320x224 visible area (MAME `draw_common`).
    fn flipped(&self, x: usize, y: usize) -> (usize, usize) {
        if self.flip {
            (SCREEN_WIDTH - 1 - x, SCREEN_HEIGHT - 1 - y)
        } else {
            (x, y)
        }
    }

    /// MAME `draw_virtual_tilemap`: page nibbles are upper-left, upper-right,
    /// lower-left, lower-right of the 2x2 page map.
    fn virtual_pixel(&self, scroll: VirtualScroll, x: usize, y: usize) -> TilePixel {
        let (x, y) = self.flipped(x, y);
        let vx = (x + usize::from(scroll.x)) & 0x3ff;
        let vy = (y + usize::from(scroll.y)) & 0x1ff;
        let quadrant = (vy >> 8) * 2 + (vx >> 9);
        let page = usize::from((scroll.pages >> (4 * quadrant)) & 0xf);
        let (px, py) = (vx & 0x1ff, vy & 0xff);
        let data = word(
            self.tile_ram,
            page * PAGE_WORDS + (py >> 3) * PAGE_COLS + (px >> 3),
        );
        let (code, color, category) = self.decode_layer_tile(data);
        self.tile_pixel(code, color, category, px & 7, py & 7)
    }

    fn tile_pixel(
        &self,
        code: usize,
        color: u16,
        category: u16,
        px: usize,
        py: usize,
    ) -> TilePixel {
        let pen = self.tile_rom.pen(code, px, py);
        TilePixel {
            pen_index: color * 8 + pen,
            opaque: pen != 0,
            category: category as u8,
        }
    }
}

/// Big-endian word `index` of `ram`; 0 past the end.
pub(crate) fn word(ram: &[u8], index: usize) -> u16 {
    ram.get(index * 2..index * 2 + 2)
        .map_or(0, |bytes| u16::from_be_bytes([bytes[0], bytes[1]]))
}

#[cfg(test)]
#[path = "tilemap_tests.rs"]
mod tests;
