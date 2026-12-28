//! System 16A/16B sprite generators (MAME `sega16sp.cpp`
//! `sega_sys16a_sprite_device::draw`, `sega_sys16b_sprite_device::draw`).
//!
//! Sprites render into a screen-sized bitmap of `colpri | pen` words
//! (`0xffff` = no sprite pixel). MAME draws through a bitmap offset by the
//! device origin, so sprite coordinate (x, y) lands on screen
//! (x - xorigin, y - yorigin) (`sprite.h` `draw_async`).

use crate::tilemap::word;
use crate::video::{SCREEN_HEIGHT, SCREEN_WIDTH};

/// No sprite pixel written.
pub(crate) const NO_SPRITE: u16 = 0xffff;
/// 16A: `set_local_origin(189, -1, -189, -1)`.
const ORIGIN_16A: (i32, i32) = (189, -1);
/// 16B: `set_local_origin(184, 0, -184, 0)`.
const ORIGIN_16B: (i32, i32) = (184, 0);
/// Sprite RAM entries are 8 words.
const ENTRY_WORDS: usize = 8;

/// Screen-space writer honouring the device origin and flip.
struct SpriteTarget<'a> {
    bitmap: &'a mut [u16],
    xorigin: i32,
    yorigin: i32,
}

impl SpriteTarget<'_> {
    fn new(bitmap: &mut [u16], origin: (i32, i32), flip: bool) -> SpriteTarget<'_> {
        let xorigin = if flip { -origin.0 } else { origin.0 };
        SpriteTarget {
            bitmap,
            xorigin,
            yorigin: origin.1,
        }
    }

    fn row_visible(&self, y: i32) -> bool {
        (0..SCREEN_HEIGHT as i32).contains(&(y - self.yorigin))
    }

    /// MAME's `pix != 0 && pix != 15` pen test plus the cliprect.
    fn plot(&mut self, x: i32, y: i32, colpri: u16, pix: u16) {
        let (sx, sy) = (x - self.xorigin, y - self.yorigin);
        if pix != 0
            && pix != 15
            && (0..SCREEN_WIDTH as i32).contains(&sx)
            && (0..SCREEN_HEIGHT as i32).contains(&sy)
        {
            self.bitmap[sy as usize * SCREEN_WIDTH + sx as usize] = colpri | pix;
        }
    }
}

/// Sprite ROM as big-endian words (MAME `ROM_REGION16_BE "sprites"`).
fn rom_word(rom: &[u8], index: usize) -> u16 {
    word(rom, index)
}

/// Nibbles of a sprite ROM word in drawing order.
fn nibbles(pixels: u16, backwards: bool) -> [u16; 4] {
    let forward = [pixels >> 12, pixels >> 8, pixels >> 4, pixels].map(|nibble| nibble & 0xf);
    if backwards {
        [forward[3], forward[2], forward[1], forward[0]]
    } else {
        forward
    }
}

/// MAME's `((xpos - x) & 0x1ff) != 1` loop test. Lines normally end at a
/// pen-15 nibble; MAME would run on forever without one (x moves in steps of
/// four and never meets the test), so a line also ends once it is 512 pixels
/// long, when every further pixel is outside the cliprect in either flip.
fn line_continues(xpos: i32, x: i32) -> bool {
    (xpos - x) & 0x1ff != 1 && (x - xpos).abs() < 512
}

/// Next sprite ROM word address (`++data[7]` or `--data[7]`).
fn step(cursor: u16, backwards: bool) -> u16 {
    if backwards {
        cursor.wrapping_sub(1)
    } else {
        cursor.wrapping_add(1)
    }
}

/// Top/bottom/xpos after MAME's screen-flip adjustment.
fn flip_extent(top: i32, bottom: i32, xpos: i32, flip: bool) -> (i32, i32, i32, i32) {
    if flip {
        (224 - bottom, 224 - top, 320 - xpos, -1)
    } else {
        (top, bottom, xpos, 1)
    }
}

/// MAME `sega_sys16a_sprite_device::draw`. The 16-bit address carries into
/// the flip bit (bit 15), which the games rely on.
pub(crate) fn draw_16a(sprite_ram: &[u8], rom: &[u8], flip: bool, bitmap: &mut [u16]) {
    let numbanks = rom.len() / 0x1_0000;
    if numbanks == 0 {
        return;
    }
    let mut target = SpriteTarget::new(bitmap, ORIGIN_16A, flip);
    for entry in (0..sprite_ram.len() / 2).step_by(ENTRY_WORDS) {
        let data = |offset: usize| word(sprite_ram, entry + offset);
        let bottom = i32::from(data(0) >> 8);
        if bottom > 0xf0 {
            break;
        }
        let top = i32::from(data(0) & 0xff);
        let xpos = i32::from(data(1) & 0x1ff);
        let pitch = data(2);
        let mut addr = data(3);
        let colpri = (((data(4) >> 8) & 0x3f) << 4) | ((data(4) & 0x3) << 10);
        let bank = usize::from((data(4) >> 4) & 0x7) % numbanks;
        if top >= bottom {
            continue;
        }
        let bank_base = 0x8000 * bank;
        let (top, bottom, xpos, xdelta) = flip_extent(top, bottom, xpos, flip);
        for y in top..bottom {
            addr = addr.wrapping_add(pitch);
            if !target.row_visible(y) {
                continue;
            }
            let backwards = addr & 0x8000 != 0;
            // `data[7]` pre-steps from one word before (after) `addr`, so the
            // first word read is `addr` itself, masked to the 0x8000-word bank.
            let mut cursor = addr;
            let mut x = xpos;
            while line_continues(xpos, x) {
                let pixels = rom_word(rom, bank_base + usize::from(cursor & 0x7fff));
                cursor = step(cursor, backwards);
                let mut pix = 0;
                for nibble in nibbles(pixels, backwards) {
                    pix = nibble;
                    target.plot(x, y, colpri, pix);
                    x += xdelta;
                }
                if pix == 15 {
                    break;
                }
            }
        }
    }
}

/// MAME `sega_sys16b_sprite_device::draw`, including the vertical and
/// horizontal zoom accumulators.
pub(crate) fn draw_16b(sprite_ram: &[u8], rom: &[u8], flip: bool, bitmap: &mut [u16]) {
    draw_16b_banked(sprite_ram, rom, flip, &IDENTITY_BANKS, bitmap);
}

/// 16B `m_bank` reset state: bank field `n` selects ROM bank `n`.
const IDENTITY_BANKS: [u16; 16] = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15];

/// [`draw_16b`] with the sprite bank table (`sega_16bit_sprite_device::set_bank`),
/// which System 18 programs through its mapper.
pub(crate) fn draw_16b_banked(
    sprite_ram: &[u8],
    rom: &[u8],
    flip: bool,
    banks: &[u16; 16],
    bitmap: &mut [u16],
) {
    let numbanks = rom.len() / 0x2_0000;
    if numbanks == 0 {
        return;
    }
    let mut target = SpriteTarget::new(bitmap, ORIGIN_16B, flip);
    for entry in (0..sprite_ram.len() / 2).step_by(ENTRY_WORDS) {
        let data = |offset: usize| word(sprite_ram, entry + offset);
        if data(2) & 0x8000 != 0 {
            break;
        }
        let bottom = i32::from(data(0) >> 8);
        let top = i32::from(data(0) & 0xff);
        let xpos = i32::from(data(1) & 0x1ff);
        let hide = data(2) & 0x4000 != 0;
        let backwards = data(2) & 0x100 != 0;
        let pitch = (data(2) & 0xff) as u8 as i8 as i16 as u16;
        let mut addr = data(3);
        let bank = usize::from(banks[usize::from((data(4) >> 8) & 0xf)]) % numbanks;
        let colpri = ((data(4) & 0xff) << 4) | (((data(1) >> 9) & 0xf) << 12);
        let vzoom = (data(5) >> 5) & 0x1f;
        let hzoom = data(5) & 0x1f;
        if hide || top >= bottom {
            continue;
        }
        let bank_base = 0x1_0000 * bank;
        // `data[5] &= 0x03ff`: the Y zoom accumulator restarts per sprite.
        let mut yacc = data(5) & 0x03ff;
        let (top, bottom, xpos, xdelta) = flip_extent(top, bottom, xpos, flip);
        for y in top..bottom {
            addr = addr.wrapping_add(pitch);
            yacc = yacc.wrapping_add(vzoom << 10);
            if yacc & 0x8000 != 0 {
                addr = addr.wrapping_add(pitch);
                yacc &= !0x8000;
            }
            if !target.row_visible(y) {
                continue;
            }
            let mut xacc = 4 * hzoom;
            // First word read is `addr`; the index wraps within the bank.
            let mut cursor = addr;
            let mut x = xpos;
            while line_continues(xpos, x) {
                let pixels = rom_word(rom, bank_base + usize::from(cursor));
                cursor = step(cursor, backwards);
                let mut pix = 0;
                for nibble in nibbles(pixels, backwards) {
                    pix = nibble;
                    xacc = (xacc & 0x3f) + hzoom;
                    if xacc < 0x40 {
                        target.plot(x, y, colpri, pix);
                        x += xdelta;
                    }
                }
                if pix == 15 {
                    break;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn put(ram: &mut [u8], index: usize, value: u16) {
        ram[index * 2..index * 2 + 2].copy_from_slice(&value.to_be_bytes());
    }

    fn blank_bitmap() -> Vec<u16> {
        vec![NO_SPRITE; SCREEN_WIDTH * SCREEN_HEIGHT]
    }

    fn at(bitmap: &[u16], x: usize, y: usize) -> u16 {
        bitmap[y * SCREEN_WIDTH + x]
    }

    #[test]
    fn system16a_sprite_lands_at_the_mame_origin_and_stops_at_pen_15() {
        let mut rom = vec![0; 0x8_0000];
        // Bank 2, words 0x101-0x102: pens 1 2 3 4 | 5 0 6 15 (0 and 15 transparent).
        put(&mut rom, 2 * 0x8000 + 0x101, 0x1234);
        put(&mut rom, 2 * 0x8000 + 0x102, 0x506f);
        put(&mut rom, 2 * 0x8000 + 0x103, 0x7777);
        let mut ram = vec![0; 0x800];
        // Rows 10..11 (screen line 11), x 189 + 5, pitch 1 with addr 0x100 -> first read 0x101.
        put(&mut ram, 0, (11 << 8) | 10);
        put(&mut ram, 1, 189 + 5);
        put(&mut ram, 2, 0x0001);
        put(&mut ram, 3, 0x0100);
        // Palette 0x2a, bank 2, priority 3.
        put(&mut ram, 4, (0x2a << 8) | (2 << 4) | 3);
        put(&mut ram, 8, 0xff00);
        let mut bitmap = blank_bitmap();
        draw_16a(&ram, &rom, false, &mut bitmap);
        let colpri = (0x2a << 4) | (3 << 10);
        assert_eq!(at(&bitmap, 5, 11), colpri | 1);
        assert_eq!(at(&bitmap, 8, 11), colpri | 4);
        assert_eq!(at(&bitmap, 9, 11), colpri | 5);
        assert_eq!(at(&bitmap, 10, 11), NO_SPRITE);
        assert_eq!(at(&bitmap, 11, 11), colpri | 6);
        // Pen 15 ends the line: word 0x103 is never drawn.
        assert_eq!(at(&bitmap, 13, 11), NO_SPRITE);
        assert_eq!(at(&bitmap, 5, 10), NO_SPRITE);
        assert_eq!(at(&bitmap, 5, 12), NO_SPRITE);
    }

    #[test]
    fn system16a_address_bit_15_reads_backwards() {
        let mut rom = vec![0; 0x1_0000];
        put(&mut rom, 0x7fff, 0x1230);
        put(&mut rom, 0x7ffe, 0xf000);
        let mut ram = vec![0; 0x800];
        put(&mut ram, 0, 1 << 8);
        put(&mut ram, 1, 189);
        put(&mut ram, 2, 0);
        // Flip bit set; word 0x7fff read first, nibbles low to high.
        put(&mut ram, 3, 0xffff);
        put(&mut ram, 8, 0xff00);
        let mut bitmap = blank_bitmap();
        draw_16a(&ram, &rom, false, &mut bitmap);
        assert_eq!(at(&bitmap, 0, 1), NO_SPRITE);
        assert_eq!(at(&bitmap, 1, 1), 3);
        assert_eq!(at(&bitmap, 3, 1), 1);
    }

    #[test]
    fn system16b_sprite_zoom_hide_and_end_marker() {
        let mut rom = vec![0; 0x4_0000];
        for index in 0..4 {
            put(&mut rom, 0x1_0000 + 0x40 + index, 0x1111);
        }
        put(&mut rom, 0x1_0000 + 0x44, 0xffff);
        let mut ram = vec![0; 0x800];
        // Entry 0: hidden.
        put(&mut ram, 0, 50 << 8);
        put(&mut ram, 2, 0x4000);
        // Entry 1: line 20, x 184, pitch 0, addr 0x40, bank 1, priority 2, palette 5.
        put(&mut ram, 8, (21 << 8) | 20);
        put(&mut ram, 9, 184);
        put(&mut ram, 10, 0x0000);
        put(&mut ram, 11, 0x0040);
        put(&mut ram, 12, (1 << 8) | (2 << 6) | 5);
        put(&mut ram, 13, 0);
        // Entry 2: end of list.
        put(&mut ram, 18, 0x8000);
        let mut bitmap = blank_bitmap();
        draw_16b(&ram, &rom, false, &mut bitmap);
        let colpri = ((2 << 6) | 5) << 4;
        let row: Vec<u16> = (0..18).map(|x| at(&bitmap, x, 20)).collect();
        assert!(row[..16].iter().all(|&pixel| pixel == colpri | 1));
        assert_eq!(row[16], NO_SPRITE);
        assert_eq!(at(&bitmap, 0, 0), NO_SPRITE);
        // Horizontal zoom 0x10 drops every fourth source pixel: 12 of 16 survive.
        put(&mut ram, 13, 0x10);
        let mut bitmap = blank_bitmap();
        draw_16b(&ram, &rom, false, &mut bitmap);
        let drawn = (0..20).filter(|&x| at(&bitmap, x, 20) != NO_SPRITE).count();
        assert_eq!(drawn, 12);
    }

    #[test]
    fn system16b_vertical_zoom_skips_source_rows() {
        let mut rom = vec![0; 0x2_0000];
        // Row n of a pitch-1 sprite starts at word n + 1: pen = row number.
        for row in 1..8_u16 {
            put(&mut rom, usize::from(row), 0xf000 | (row << 8) | 0x00f0);
        }
        let mut ram = vec![0; 0x800];
        put(&mut ram, 0, 4 << 8);
        put(&mut ram, 1, 184);
        put(&mut ram, 2, 0x0001);
        put(&mut ram, 3, 0x0000);
        // Vertical zoom 0x10: every second row carries into bit 15 and skips.
        put(&mut ram, 5, 0x10 << 5);
        put(&mut ram, 8, 0x8000);
        let mut bitmap = blank_bitmap();
        draw_16b(&ram, &rom, false, &mut bitmap);
        let pens: Vec<u16> = (0..4).map(|y| at(&bitmap, 1, y) & 0xf).collect();
        assert_eq!(pens, vec![1, 3, 4, 6]);
    }
    #[test]
    fn system18_sprite_banks_remap_the_bank_field() {
        let mut rom = vec![0; 0x4_0000];
        rom[0x2_0000..0x2_0002].copy_from_slice(&0x111f_u16.to_be_bytes());
        let mut ram = vec![0; 0x800];
        put(&mut ram, 0, 0x0100);
        put(&mut ram, 1, 184);
        put(&mut ram, 4, 0x0001);
        put(&mut ram, 8 + 2, 0x8000);
        let mut identity = blank_bitmap();
        draw_16b(&ram, &rom, false, &mut identity);
        assert_eq!(at(&identity, 0, 0), NO_SPRITE);
        let mut banks: [u16; 16] = core::array::from_fn(|i| i as u16);
        banks[0] = 1;
        let mut remapped = blank_bitmap();
        draw_16b_banked(&ram, &rom, false, &banks, &mut remapped);
        assert_eq!(at(&remapped, 0, 0), 0x0011);
    }
}
