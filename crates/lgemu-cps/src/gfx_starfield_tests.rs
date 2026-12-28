//! ROM-free discriminant tests for the CPS-1 STAR1 / STAR2 raster.
//!
//! The previous composer filled the backdrop and then ignored mixer slots
//! beyond Scroll3 (`match layer { 0 => sprites, 1..=3 => scrolls, _ => {} }`),
//! so an enabled star layer could never tint a pixel.

use super::*;

/// CPS-B-01 `layer_control` at 0x26; mask `0x30` enables both star fields.
const CPS_B01_LAYER_CONTROL: u8 = 0x26;
const CPS_B01_STAR_ENABLE: u16 = 0x0030;

/// Screen (32, 0) with zero scroll lands at hardware (96, 16): column 3, position 0.
const TARGET_SCREEN_X: usize = 32;
const TARGET_SCREEN_Y: usize = 0;
const TARGET_STAR_X: usize = (SCREEN_X_START + TARGET_SCREEN_X) >> 5;
const TARGET_WORLD_Y: usize = SCREEN_Y_START + TARGET_SCREEN_Y;
const TARGET_POSITION: u8 = ((SCREEN_X_START + TARGET_SCREEN_X) & 0x1f) as u8;

fn pixel(framebuffer: &[u8], x: usize, y: usize) -> [u8; 4] {
    let offset = (y * FRAME_WIDTH + x) * 4;
    framebuffer[offset..offset + 4].try_into().unwrap()
}

fn transparent_star_rom() -> Vec<u8> {
    vec![STAR_TRANSPARENT_POSITION; star_rom_offset(1, 0x0f, STAR_FIELD_MASK) + 1]
}

fn starfield_palette(star1: u16, star2: u16, backdrop: u16) -> Vec<u8> {
    let mut palette = vec![0; PALETTE_PAGES * PALETTE_PAGE_WORDS * 2];
    palette[0x800 * 2..0x800 * 2 + 2].copy_from_slice(&star1.to_be_bytes());
    palette[0xa00 * 2..0xa00 * 2 + 2].copy_from_slice(&star2.to_be_bytes());
    palette[0x0bff * 2..0x0bff * 2 + 2].copy_from_slice(&backdrop.to_be_bytes());
    palette
}

fn enabled_b01_gfx() -> Gfx {
    let mut gfx = Gfx::new_for_profile(CpsVideoProfile::CpsB01Lw621);
    gfx.write_cps_b_word(CPS_B01_LAYER_CONTROL, CPS_B01_STAR_ENABLE);
    gfx
}

#[test]
fn star_rom_offset_matches_the_cpsa_hardwired_pattern() {
    // ROMA = 0b100 << 20 | Y8 << 12 | star_x << 8 | Y[7:0], plus an 8 KiB STAR2 bank.
    assert_eq!(star_rom_offset(0, 0, 0), STAR_ROMA_REGION);
    assert_eq!(star_rom_offset(0, 3, 16), STAR_ROMA_REGION + (3 << 8) + 16);
    assert_eq!(
        star_rom_offset(0, 0x0f, 0x1ff),
        STAR_ROMA_REGION + (1 << 12) + (0x0f << 8) + 0xff
    );
    assert_eq!(
        star_rom_offset(1, 0, 0),
        STAR_ROMA_REGION + STAR_LAYER_SPAN
    );
}

#[test]
fn enabled_star1_plots_the_hardwired_roma_pixel() {
    let mut gfx = enabled_b01_gfx();
    assert_eq!(gfx.layer_enable() & 0x30, 0x30);
    assert_eq!(gfx.star_scroll_x(), 0);
    assert_eq!(gfx.star_layer_scroll_x(1), 0);

    let mut rom = transparent_star_rom();
    rom[star_rom_offset(0, TARGET_STAR_X, TARGET_WORLD_Y)] = TARGET_POSITION;

    let palette = starfield_palette(0xffff, 0x0000, 0x0000);
    let star_color = palette_color(&palette, 0x800);
    let backdrop = palette_color(&palette, 0x0bff);
    assert_ne!(star_color, backdrop);

    let mut framebuffer = vec![0; FRAME_PIXELS * 4];
    gfx.render(&palette, &rom, &mut framebuffer);

    assert_eq!(
        pixel(&framebuffer, TARGET_SCREEN_X, TARGET_SCREEN_Y),
        star_color
    );
    assert_eq!(
        pixel(&framebuffer, TARGET_SCREEN_X + 1, TARGET_SCREEN_Y),
        backdrop
    );
}

#[test]
fn enabled_star2_uses_the_upper_palette_half() {
    let mut gfx = enabled_b01_gfx();
    let mut rom = transparent_star_rom();
    // Palette id 1 (bits 5..7 = 1) selects group 0xA00 + 0x10; phase 0 uses pen 0.
    rom[star_rom_offset(1, TARGET_STAR_X, TARGET_WORLD_Y)] = TARGET_POSITION | (1 << 5);

    let mut palette = starfield_palette(0x0000, 0x0000, 0x0000);
    let index = (0xa00 + 0x10) * 2;
    palette[index..index + 2].copy_from_slice(&0x0f00_u16.to_be_bytes());
    let star_color = palette_color(&palette, 0xa00 + 0x10);
    let backdrop = palette_color(&palette, 0x0bff);
    assert_ne!(star_color, backdrop);

    let mut framebuffer = vec![0; FRAME_PIXELS * 4];
    gfx.render(&palette, &rom, &mut framebuffer);

    assert_eq!(
        pixel(&framebuffer, TARGET_SCREEN_X, TARGET_SCREEN_Y),
        star_color
    );
}

#[test]
fn star_position_0x0f_stays_transparent() {
    let mut gfx = enabled_b01_gfx();
    let mut rom = transparent_star_rom();
    rom[star_rom_offset(0, TARGET_STAR_X, TARGET_WORLD_Y)] = STAR_TRANSPARENT_POSITION;

    let palette = starfield_palette(0xffff, 0x0000, 0x0000);
    let backdrop = palette_color(&palette, 0x0bff);
    let mut framebuffer = vec![0; FRAME_PIXELS * 4];
    gfx.render(&palette, &rom, &mut framebuffer);

    assert_eq!(
        pixel(&framebuffer, TARGET_SCREEN_X, TARGET_SCREEN_Y),
        backdrop
    );
}

#[test]
fn star1_x_scroll_shifts_the_plotted_pixel() {
    let mut gfx = enabled_b01_gfx();
    let scroll = 5_u16;
    gfx.write_cps_a_word(CPS_A_STARS1_X, scroll);
    assert_eq!(gfx.star_scroll_x(), scroll);

    let mut rom = transparent_star_rom();
    rom[star_rom_offset(0, TARGET_STAR_X, TARGET_WORLD_Y)] = TARGET_POSITION;

    let palette = starfield_palette(0xffff, 0x0000, 0x0000);
    let star_color = palette_color(&palette, 0x800);
    let backdrop = palette_color(&palette, 0x0bff);
    let mut framebuffer = vec![0; FRAME_PIXELS * 4];
    gfx.render(&palette, &rom, &mut framebuffer);

    let shifted_x = TARGET_SCREEN_X - scroll as usize;
    assert_eq!(pixel(&framebuffer, shifted_x, TARGET_SCREEN_Y), star_color);
    assert_eq!(
        pixel(&framebuffer, TARGET_SCREEN_X, TARGET_SCREEN_Y),
        backdrop
    );
}

#[test]
fn video_control_bit_15_flips_star_output_coordinates() {
    let mut gfx = enabled_b01_gfx();
    gfx.write_cps_a_word(CPS_A_VIDEO_CONTROL, 0x8000);

    let mut rom = transparent_star_rom();
    rom[star_rom_offset(0, TARGET_STAR_X, TARGET_WORLD_Y)] = TARGET_POSITION;

    let palette = starfield_palette(0xffff, 0x0000, 0x0000);
    let star_color = palette_color(&palette, 0x800);
    let backdrop = palette_color(&palette, 0x0bff);
    let mut framebuffer = vec![0; FRAME_PIXELS * 4];
    gfx.render(&palette, &rom, &mut framebuffer);

    let flipped_x = FRAME_WIDTH - 1 - TARGET_SCREEN_X;
    let flipped_y = FRAME_HEIGHT - 1 - TARGET_SCREEN_Y;
    assert_eq!(pixel(&framebuffer, flipped_x, flipped_y), star_color);
    assert_eq!(
        pixel(&framebuffer, TARGET_SCREEN_X, TARGET_SCREEN_Y),
        backdrop
    );
}

#[test]
fn default_b11_profile_does_not_enable_star_layers() {
    let mut gfx = Gfx::new();
    let mut rom = transparent_star_rom();
    rom[star_rom_offset(0, TARGET_STAR_X, TARGET_WORLD_Y)] = TARGET_POSITION;

    let palette = starfield_palette(0xffff, 0x0000, 0x0000);
    let backdrop = palette_color(&palette, 0x0bff);
    let mut framebuffer = vec![0; FRAME_PIXELS * 4];
    gfx.render(&palette, &rom, &mut framebuffer);

    assert_eq!(gfx.layer_enable() & 0x30, 0);
    assert_eq!(
        pixel(&framebuffer, TARGET_SCREEN_X, TARGET_SCREEN_Y),
        backdrop
    );
}
