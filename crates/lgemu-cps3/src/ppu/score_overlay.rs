//! Independent research Score Screen / FG overlay for CPS-3.
//!
//! Research composite only: paints the 8×8 SS layer (pen 0 transparent) onto an
//! existing sprite/tilemap preview RGBA. This is **not** a product frame, does
//! not implement sprite alpha, zoom, palette-fade effects, or full char-RAM
//! 16×16 composite, and must not be admitted via `ArcadeBoardId`.
//!
//! Layout / scan behaviour is attributed from the public MAME CPS-3 driver
//! (`src/mame/capcom/cps3.cpp`, BSD-3-Clause) as an oracle. The decode and
//! compositors below are written independently; do not treat this as a copy of
//! MAME sources.

/// Packed SS RAM size used by the research session (MAME `m_ss_ram`).
pub const CPS3_SS_RAM_BYTES: usize = 0x8000;

/// 8×8 tiles live in the upper half of SS RAM (`gfx(0)` base).
const SS_TILE_GFX_BASE: usize = 0x4000;

/// Per-scanline rowscroll table (byte at `base + 2 * ((line+scrolly-1) & 0x1ff)`).
const SS_ROWSCROLL_BASE: usize = 0x2000;

/// Tilemap words occupy the low 8 KiB, addressed as `((line+scrolly)/8*128) & 0x1fff`.
const SS_TILEMAP_MASK: usize = 0x1fff;

/// MAME `cps3_tiles8x8_layout`: 0x200 tiles, 4bpp, 32 bytes/char.
const SS_TILE_COUNT: usize = 0x200;
const SS_TILE_BYTES: usize = 32;
const SS_TILE_DIM: usize = 8;
const SS_TILEMAP_COLUMNS: usize = 64;
const SS_WRAP_WIDTH: i32 = 512;
const SS_COLOUR_INDEX_MASK: u32 = 0x1_ffff;
const SS_PEN_TRANSPARENT: u8 = 0;

/// Inputs taken from `Cps3ScoreScreenRenderView` + colour RAM.
///
/// Field names follow the existing score-screen register view (h/v scroll,
/// palette base) plus the packed `ss_ram` the session already exposes. `h_scroll`
/// is accepted for API completeness: current MAME `draw_fg_layer` does not add
/// the SS H register on top of per-line rowscroll, so this overlay does not
/// either.
#[derive(Clone, Copy, Debug)]
pub struct Cps3ScoreScreenOverlayInput<'a> {
    pub ss_ram: &'a [u8],
    pub h_scroll: u16,
    pub v_scroll: u16,
    pub palette_base: u8,
}

impl<'a> Cps3ScoreScreenOverlayInput<'a> {
    /// Build from the crate's score-screen render view when field names match.
    ///
    /// Keep this thin so `Cps3ScoreScreenRenderView` can change accessors without
    /// pulling pixel work back into `score_screen.rs`.
    pub fn from_score_view(
        ss_ram: &'a [u8],
        h_scroll: u16,
        v_scroll: u16,
        palette_base: u8,
    ) -> Self {
        Self {
            ss_ram,
            h_scroll,
            v_scroll,
            palette_base,
        }
    }
}

/// Composite the research SS/FG layer onto `rgba` (RGBA8888, row-major).
///
/// `palette_rgb` is the existing colour-RAM decoder (`palette_rgb` in
/// `Cps3SpritePreviewRenderer`): 15-bit colour index → RGBA. Pen 0 is skipped.
/// Returns false if the destination or SS RAM is the wrong size (fail closed,
/// framebuffer unchanged).
pub fn composite_score_screen_fg(
    rgba: &mut [u8],
    width: usize,
    height: usize,
    input: Cps3ScoreScreenOverlayInput<'_>,
    palette_rgb: impl Fn(u32) -> [u8; 4],
) -> bool {
    let Some(len) = width.checked_mul(height).and_then(|px| px.checked_mul(4)) else {
        return false;
    };
    if rgba.len() != len || input.ss_ram.len() < CPS3_SS_RAM_BYTES || width == 0 || height == 0 {
        return false;
    }

    // `h_scroll` is intentionally unused: MAME FG draw uses RAM rowscroll only.
    let _ = input.h_scroll;
    let scrolly = u32::from(input.v_scroll);
    let pal_bias = u32::from(input.palette_base) << 5;

    for line in 0..height {
        let line_u = line as u32;
        let map_offset =
            (((line_u.wrapping_add(scrolly) / 8).wrapping_mul(128)) as usize) & SS_TILEMAP_MASK;
        let rowscroll_index = ((line_u.wrapping_add(scrolly).wrapping_sub(1) & 0x1ff) as usize)
            .saturating_mul(2)
            .saturating_add(SS_ROWSCROLL_BASE);
        let rowscroll = i32::from(input.ss_ram.get(rowscroll_index).copied().unwrap_or(0));
        let tile_row_in_cell = (line % SS_TILE_DIM) as u8;

        let mut offset = map_offset;
        for tile_x in 0..SS_TILEMAP_COLUMNS {
            let data = u16::from(input.ss_ram.get(offset).copied().unwrap_or(0))
                | (u16::from(input.ss_ram.get(offset + 1).copied().unwrap_or(0)) << 8);
            offset = offset.saturating_add(2);

            let tile = data & 0x01ff;
            let pal = u32::from((data & 0x3e00) >> 9) + pal_bias;
            let flipy = (data & 0x4000) != 0;
            let flipx = (data & 0x8000) != 0;
            let dest_y = (line / SS_TILE_DIM) * SS_TILE_DIM;
            let origin_x = (tile_x as i32) * (SS_TILE_DIM as i32) - rowscroll;

            plot_ss_tile_scanline(
                rgba,
                width,
                height,
                input.ss_ram,
                SsTile {
                    tile,
                    pal,
                    flipx,
                    flipy,
                },
                SsPlacement {
                    origin_x,
                    origin_y: dest_y,
                    dest_row_in_tile: tile_row_in_cell,
                },
                &palette_rgb,
            );
            plot_ss_tile_scanline(
                rgba,
                width,
                height,
                input.ss_ram,
                SsTile {
                    tile,
                    pal,
                    flipx,
                    flipy,
                },
                SsPlacement {
                    origin_x: origin_x + SS_WRAP_WIDTH,
                    origin_y: dest_y,
                    dest_row_in_tile: tile_row_in_cell,
                },
                &palette_rgb,
            );
        }
    }
    true
}

/// One SS tilemap cell's tile code, palette and flip bits.
#[derive(Debug, Clone, Copy)]
struct SsTile {
    tile: u16,
    pal: u32,
    flipx: bool,
    flipy: bool,
}

/// Where one tile scanline lands on the output.
#[derive(Debug, Clone, Copy)]
struct SsPlacement {
    origin_x: i32,
    origin_y: usize,
    dest_row_in_tile: u8,
}

fn plot_ss_tile_scanline(
    rgba: &mut [u8],
    width: usize,
    height: usize,
    ss_ram: &[u8],
    tile: SsTile,
    place: SsPlacement,
    palette_rgb: &impl Fn(u32) -> [u8; 4],
) {
    let SsTile {
        tile,
        pal,
        flipx,
        flipy,
    } = tile;
    let SsPlacement {
        origin_x,
        origin_y,
        dest_row_in_tile,
    } = place;
    let dest_y = origin_y + usize::from(dest_row_in_tile);
    if dest_y >= height {
        return;
    }
    let src_y = if flipy {
        (SS_TILE_DIM as u8 - 1).saturating_sub(dest_row_in_tile)
    } else {
        dest_row_in_tile
    };

    for px in 0..SS_TILE_DIM as u8 {
        let src_x = if flipx {
            (SS_TILE_DIM as u8 - 1).saturating_sub(px)
        } else {
            px
        };
        let pen = ss_tile_pen(ss_ram, tile, src_x, src_y);
        if pen == SS_PEN_TRANSPARENT {
            continue;
        }
        let dest_x = origin_x + i32::from(px);
        if dest_x < 0 || (dest_x as usize) >= width {
            continue;
        }
        let colour = (pal.wrapping_mul(16) + u32::from(pen)) & SS_COLOUR_INDEX_MASK;
        let pixel = palette_rgb(colour);
        let i = (dest_y * width + dest_x as usize) * 4;
        rgba[i..i + 4].copy_from_slice(&pixel);
    }
}

/// 4bpp packed 8×8 char: LOW nibble is the left pixel of each pair, 4 bytes/row
/// (MAME x offsets `{1*4,0*4,..}` read MSB-first bits, so pixel 0 = bits 4..7 = low nibble).
///
/// Matches `cps3_tiles8x8_layout` behaviour:
/// `{STEP4(0,1)}`, x `{1*4,0*4,3*4,2*4,5*4,4*4,7*4,6*4}`, y `{STEP8(0,8*4)}`,
/// charinc `64*4` bits (32 bytes). Written independently of MAME decodechar.
fn ss_tile_pen(ss_ram: &[u8], tile: u16, px: u8, py: u8) -> u8 {
    let tile_index = (tile as usize) % SS_TILE_COUNT;
    let byte_index =
        SS_TILE_GFX_BASE + tile_index * SS_TILE_BYTES + usize::from(py) * 4 + usize::from(px) / 2;
    let byte = ss_ram.get(byte_index).copied().unwrap_or(0);
    if px.is_multiple_of(2) {
        byte & 0x0f
    } else {
        byte >> 4
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const W: usize = 384;
    const H: usize = 224;

    fn blank_ram() -> Vec<u8> {
        vec![0; CPS3_SS_RAM_BYTES]
    }

    fn palette(index: u32) -> [u8; 4] {
        [
            (index & 0xff) as u8,
            ((index >> 8) & 0xff) as u8,
            ((index >> 16) & 0xff) as u8,
            0xff,
        ]
    }

    fn frame(fill: u8) -> Vec<u8> {
        vec![fill; W * H * 4]
    }

    fn pixel(rgba: &[u8], x: usize, y: usize) -> [u8; 4] {
        let i = (y * W + x) * 4;
        [rgba[i], rgba[i + 1], rgba[i + 2], rgba[i + 3]]
    }

    fn write_tile_pen(ram: &mut [u8], tile: u16, px: u8, py: u8, pen: u8) {
        let tile_index = (tile as usize) % SS_TILE_COUNT;
        let byte_index = SS_TILE_GFX_BASE
            + tile_index * SS_TILE_BYTES
            + usize::from(py) * 4
            + usize::from(px) / 2;
        let mut byte = ram[byte_index];
        if px.is_multiple_of(2) {
            byte = (byte & 0xf0) | (pen & 0x0f);
        } else {
            byte = (byte & 0x0f) | (pen << 4);
        }
        ram[byte_index] = byte;
    }

    fn write_map_word(
        ram: &mut [u8],
        offset: usize,
        tile: u16,
        pal: u16,
        flipx: bool,
        flipy: bool,
    ) {
        let mut data = tile & 0x01ff;
        data |= (pal & 0x1f) << 9;
        if flipy {
            data |= 0x4000;
        }
        if flipx {
            data |= 0x8000;
        }
        ram[offset] = data as u8;
        ram[offset + 1] = (data >> 8) as u8;
    }

    fn overlay(rgba: &mut [u8], ram: &[u8], v_scroll: u16, palette_base: u8) -> bool {
        composite_score_screen_fg(
            rgba,
            W,
            H,
            Cps3ScoreScreenOverlayInput::from_score_view(ram, 0, v_scroll, palette_base),
            palette,
        )
    }

    #[test]
    fn empty_ss_ram_leaves_research_rgba_untouched() {
        let ram = blank_ram();
        let mut rgba = frame(0x22);
        assert!(overlay(&mut rgba, &ram, 0, 0));
        assert!(rgba.iter().all(|b| *b == 0x22));
    }

    #[test]
    fn pen_zero_is_transparent_over_sprite_preview() {
        let mut ram = blank_ram();
        write_tile_pen(&mut ram, 1, 0, 0, 0);
        write_map_word(&mut ram, 0, 1, 0, false, false);
        let mut rgba = frame(0x44);
        assert!(overlay(&mut rgba, &ram, 0, 0));
        assert_eq!(pixel(&rgba, 0, 0), [0x44, 0x44, 0x44, 0x44]);
    }

    #[test]
    fn opaque_pen_composites_over_sprite_preview() {
        let mut ram = blank_ram();
        write_tile_pen(&mut ram, 2, 0, 0, 3);
        write_map_word(&mut ram, 0, 2, 1, false, false);
        let mut rgba = frame(0x10);
        assert!(overlay(&mut rgba, &ram, 0, 0));
        // pal=1, pen=3 → colour 16+3 = 19
        assert_eq!(pixel(&rgba, 0, 0), palette(19));
        assert_eq!(pixel(&rgba, 1, 0), [0x10, 0x10, 0x10, 0x10]);
    }

    #[test]
    fn packed_4bpp_low_nibble_is_left_pixel() {
        let mut ram = blank_ram();
        write_tile_pen(&mut ram, 0, 0, 0, 0xa);
        write_tile_pen(&mut ram, 0, 1, 0, 0xb);
        // Raw byte: pixel 1 in the high nibble, pixel 0 in the low nibble.
        assert_eq!(ram[SS_TILE_GFX_BASE], 0xba);
        write_map_word(&mut ram, 0, 0, 0, false, false);
        let mut rgba = frame(0);
        assert!(overlay(&mut rgba, &ram, 0, 0));
        assert_eq!(pixel(&rgba, 0, 0), palette(0xa));
        assert_eq!(pixel(&rgba, 1, 0), palette(0xb));
    }

    #[test]
    fn rowscroll_shifts_scanline() {
        // line 0, scrolly 0 → ((0+0-1)&0x1ff)*2 + 0x2000
        // origin_x = 0 - 3; opaque pen at px=3 lands at dest x=0.
        let mut ram = blank_ram();
        write_tile_pen(&mut ram, 4, 3, 0, 7);
        write_map_word(&mut ram, 0, 4, 0, false, false);
        ram[SS_ROWSCROLL_BASE + 0x1ff * 2] = 3;
        let mut rgba = frame(0);
        assert!(overlay(&mut rgba, &ram, 0, 0));
        assert_eq!(pixel(&rgba, 0, 0), palette(7));
        assert_eq!(pixel(&rgba, 3, 0), [0, 0, 0, 0]);
    }

    #[test]
    fn wrap_copy_at_plus_512_is_visible_when_rowscroll_negative_relative() {
        // origin_x = 0 - 0 + 512 = 512, off-screen on 384-wide preview.
        // A tile in column 0 with rowscroll that pulls the +512 copy into view
        // is equivalent to drawing at 512 - rowscroll. Use rowscroll such that
        // 512 - rowscroll is on-screen: rowscroll = 512 - 16 = 496, but the
        // table is a u8 so max 255 → dest of wrap copy is 512-255=257, on-screen.
        let mut ram = blank_ram();
        write_tile_pen(&mut ram, 5, 0, 0, 9);
        write_map_word(&mut ram, 0, 5, 0, false, false);
        ram[SS_ROWSCROLL_BASE + 0x1ff * 2] = 255;
        let mut rgba = frame(0);
        assert!(overlay(&mut rgba, &ram, 0, 0));
        // primary origin_x = -255 (off); wrap origin_x = 257
        assert_eq!(pixel(&rgba, 257, 0), palette(9));
        assert_eq!(pixel(&rgba, 0, 0), [0, 0, 0, 0]);
    }

    #[test]
    fn flipx_mirrors_within_tile() {
        let mut ram = blank_ram();
        write_tile_pen(&mut ram, 6, 0, 0, 2);
        write_map_word(&mut ram, 0, 6, 0, true, false);
        let mut rgba = frame(0);
        assert!(overlay(&mut rgba, &ram, 0, 0));
        // dest px 0 samples src x=7 (empty); dest px 7 samples src x=0 (pen 2)
        assert_eq!(pixel(&rgba, 0, 0), [0, 0, 0, 0]);
        assert_eq!(pixel(&rgba, 7, 0), palette(2));
    }

    #[test]
    fn flipy_mirrors_within_tile() {
        let mut ram = blank_ram();
        write_tile_pen(&mut ram, 7, 0, 0, 4);
        write_map_word(&mut ram, 0, 7, 0, false, true);
        let mut rgba = frame(0);
        assert!(overlay(&mut rgba, &ram, 0, 0));
        assert_eq!(pixel(&rgba, 0, 0), [0, 0, 0, 0]);
        assert_eq!(pixel(&rgba, 0, 7), palette(4));
    }

    #[test]
    fn palette_base_shifts_colour_bank() {
        let mut ram = blank_ram();
        write_tile_pen(&mut ram, 8, 0, 0, 1);
        write_map_word(&mut ram, 0, 8, 0, false, false);
        let mut rgba = frame(0);
        assert!(overlay(&mut rgba, &ram, 0, 3));
        // pal = 0 + (3<<5) = 96; colour = 96*16 + 1 = 1537
        assert_eq!(pixel(&rgba, 0, 0), palette(1537));
    }

    #[test]
    fn v_scroll_selects_later_tilemap_row() {
        let mut ram = blank_ram();
        // With scrolly=8, line 0 uses map row 1: offset (1*128)=128
        write_tile_pen(&mut ram, 9, 0, 0, 6);
        write_map_word(&mut ram, 128, 9, 0, false, false);
        let mut rgba = frame(0);
        assert!(overlay(&mut rgba, &ram, 8, 0));
        assert_eq!(pixel(&rgba, 0, 0), palette(6));
        // Without that map word, line 0 would have been empty
        let ram_empty_row1 = {
            let mut r = blank_ram();
            write_tile_pen(&mut r, 9, 0, 0, 6);
            write_map_word(&mut r, 0, 9, 0, false, false);
            r
        };
        let mut rgba = frame(0);
        assert!(overlay(&mut rgba, &ram_empty_row1, 8, 0));
        assert_eq!(pixel(&rgba, 0, 0), [0, 0, 0, 0]);
    }

    #[test]
    fn undersized_buffer_fails_closed() {
        let ram = blank_ram();
        let mut rgba = vec![1; 16];
        assert!(!composite_score_screen_fg(
            &mut rgba,
            W,
            H,
            Cps3ScoreScreenOverlayInput::from_score_view(&ram, 0, 0, 0),
            palette,
        ));
        assert!(rgba.iter().all(|b| *b == 1));
    }
}
