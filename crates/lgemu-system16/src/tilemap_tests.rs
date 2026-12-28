use super::*;

const TILES: usize = 0x4000;

/// Tile ROM of `TILES` blank tiles.
fn blank_rom() -> Vec<u8> {
    vec![0; TILES * 8 * 3]
}

/// Makes tile `code` a solid block of `pen`.
fn solid_tile(rom: &mut [u8], code: usize, pen: u8) {
    let plane = rom.len() / 3;
    for bit in 0..3 {
        let fill = if pen >> bit & 1 != 0 { 0xff } else { 0x00 };
        rom[bit * plane + code * 8..bit * plane + code * 8 + 8].fill(fill);
    }
}

fn put(ram: &mut [u8], index: usize, value: u16) {
    ram[index * 2..index * 2 + 2].copy_from_slice(&value.to_be_bytes());
}

fn tilemaps<'a>(
    kind: TilemapKind,
    rom: &'a [u8],
    tile_ram: &'a [u8],
    text_ram: &'a [u8],
) -> Tilemaps<'a> {
    Tilemaps {
        kind,
        tile_rom: TileRom::new(rom),
        tile_ram,
        text_ram,
        flip: false,
        rowscroll: false,
        colscroll: false,
        banks: [0, 1],
        latched: Latched16B::latch(text_ram),
    }
}

/// 16A tile word with palette `color` over the low index bits `code`, and
/// the tile index it selects (the palette field overlaps index bits 5-11).
fn tile_16a(code: u16, color: u16) -> (u16, usize) {
    let data = (color << 5) | code;
    (data, usize::from(((data >> 1) & 0x1000) | (data & 0xfff)))
}

/// 16B tile word and its unbanked tile index (palette overlaps bits 6-12).
fn tile_16b(code: u16, color: u16) -> (u16, usize) {
    let data = (color << 6) | code;
    (data, usize::from(data & 0x1fff))
}

#[test]
fn tile_rom_decodes_three_planes_msb_first() {
    let mut rom = blank_rom();
    let plane = rom.len() / 3;
    // Tile 2, row 3: pixel 0 has only plane 2 set (pen 4), pixel 7 planes 0+1 (pen 3).
    rom[2 * 8 + 3] = 0x01;
    rom[plane + 2 * 8 + 3] = 0x01;
    rom[2 * plane + 2 * 8 + 3] = 0x80;
    let tiles = TileRom::new(&rom);
    assert_eq!(tiles.pen(2, 0, 3), 4);
    assert_eq!(tiles.pen(2, 7, 3), 3);
    assert_eq!(tiles.pen(2, 3, 3), 0);
    // Codes wrap at the ROM size.
    assert_eq!(tiles.pen(2 + TILES, 0, 3), 4);
}

#[test]
fn system16a_page_select_swaps_nibbles_and_splits_at_the_page_edge() {
    let mut rom = blank_rom();
    let (left_tile, left_code) = tile_16a(1, 0x11);
    let (right_tile, right_code) = tile_16a(1, 0x22);
    solid_tile(&mut rom, left_code, 5);
    solid_tile(&mut rom, right_code, 5);
    let mut tile_ram = vec![0; 8 * PAGE_WORDS * 2];
    let mut text_ram = vec![0; 0x1000];
    // Page 1 column 25 row 0 and page 2 column 0 row 0.
    put(&mut tile_ram, PAGE_WORDS + 25, left_tile);
    put(&mut tile_ram, 2 * PAGE_WORDS, right_tile);
    // Foreground page select `-aaa-bbb -ccc-ddd`: upper-left = bbb, upper-right = ddd.
    put(&mut text_ram, 0xe9e / 2, 0x0012);
    // X scroll 0 -> virtual x offset 0xc8 (200).
    let maps = tilemaps(TilemapKind::System16A, &rom, &tile_ram, &text_ram);
    let left = maps.layer_pixel(Layer::Foreground, 0, 0);
    assert_eq!(
        left,
        TilePixel {
            pen_index: 0x11 * 8 + 5,
            opaque: true,
            category: 0
        }
    );
    // Screen x 312 is virtual x 512: the upper-right page's first column.
    assert_eq!(maps.layer_pixel(Layer::Foreground, 311, 0).pen_index, 0);
    assert_eq!(
        maps.layer_pixel(Layer::Foreground, 312, 0).pen_index,
        0x22 * 8 + 5
    );
    // The background reads its own select word.
    assert_eq!(maps.layer_pixel(Layer::Background, 0, 0).pen_index, 0);
}

#[test]
fn system16a_scroll_registers_move_the_layer() {
    let mut rom = blank_rom();
    let (tile, code) = tile_16a(7, 3);
    solid_tile(&mut rom, code, 2);
    let mut tile_ram = vec![0; 8 * PAGE_WORDS * 2];
    let mut text_ram = vec![0; 0x1000];
    // Background tile at page 0, row 2, column 0; tile category bit 12.
    put(&mut tile_ram, 2 * PAGE_COLS, tile | 0x1000);
    // Background X scroll 0xc8 puts virtual x 0 at screen x 0; Y scroll 16.
    put(&mut text_ram, 0xffa / 2, 0xc8);
    put(&mut text_ram, 0xf26 / 2, 16);
    let maps = tilemaps(TilemapKind::System16A, &rom, &tile_ram, &text_ram);
    let pixel = maps.layer_pixel(Layer::Background, 0, 0);
    assert_eq!(
        pixel,
        TilePixel {
            pen_index: 3 * 8 + 2,
            opaque: true,
            category: 1
        }
    );
    assert!(!maps.layer_pixel(Layer::Background, 8, 0).opaque);
    assert!(!maps.layer_pixel(Layer::Background, 0, 8).opaque);
}

#[test]
fn system16a_row_and_column_scroll_follow_the_ppi_enables() {
    let mut rom = blank_rom();
    let (tile, code) = tile_16a(3, 1);
    solid_tile(&mut rom, code, 1);
    let mut tile_ram = vec![0; 8 * PAGE_WORDS * 2];
    let mut text_ram = vec![0; 0x1000];
    put(&mut tile_ram, 0, tile);
    // Global X scroll parks virtual x 0 far off screen.
    put(&mut text_ram, 0xff8 / 2, 0x100);
    // Row 1 (lines 8-15) of the foreground row-scroll table shows virtual x 0
    // at screen x 0 and Y offset -8 via column 0 of the column table.
    put(&mut text_ram, 0xf80 / 2 + 2, 0xc8);
    put(&mut text_ram, 0xf30 / 2, 0xf8);
    let mut maps = tilemaps(TilemapKind::System16A, &rom, &tile_ram, &text_ram);
    assert!(!maps.layer_pixel(Layer::Foreground, 0, 8).opaque);
    maps.rowscroll = true;
    maps.colscroll = true;
    assert!(maps.layer_pixel(Layer::Foreground, 0, 8).opaque);
    // Row 0 keeps the (zero) row entry; column 1 keeps a zero Y scroll.
    assert!(!maps.layer_pixel(Layer::Foreground, 0, 0).opaque);
    assert!(!maps.layer_pixel(Layer::Foreground, 16, 8).opaque);
}

#[test]
fn system16b_latched_pages_scroll_and_alternate_rows() {
    let mut rom = blank_rom();
    let (main_tile, main_code) = tile_16b(1, 0x40);
    let (alt_tile, alt_code) = tile_16b(1, 0x41);
    solid_tile(&mut rom, main_code, 6);
    solid_tile(&mut rom, alt_code, 6);
    let mut tile_ram = vec![0; 16 * PAGE_WORDS * 2];
    let mut text_ram = vec![0; 0x1000];
    put(&mut tile_ram, 9 * PAGE_WORDS, main_tile | 0x8000);
    put(&mut tile_ram, 12 * PAGE_WORDS, alt_tile);
    // Foreground pages `aaaabbbb ccccdddd` nibble 0 = upper-left = page 9;
    // X scroll 0xc0 -> virtual x 0 at screen x 0.
    put(&mut text_ram, 0xe80 / 2, 0x0009);
    put(&mut text_ram, 0xe98 / 2, 0xc0);
    // Alternate foreground: page 12, same scroll.
    put(&mut text_ram, 0xe84 / 2, 0x000c);
    put(&mut text_ram, 0xe9c / 2, 0xc0);
    // Row 1 selects the alternate set.
    put(&mut text_ram, 0xf80 / 2 + 1, 0x8000);
    let maps = tilemaps(TilemapKind::System16B, &rom, &tile_ram, &text_ram);
    let pixel = maps.layer_pixel(Layer::Foreground, 0, 0);
    assert_eq!(
        pixel,
        TilePixel {
            pen_index: 0x40 * 8 + 6,
            opaque: true,
            category: 1
        }
    );
    // Line 8 is row 1 of the map (blank in page 9) but page 12 row 1 is blank
    // too; move the alternate Y scroll up by 8 to reach its tile.
    assert!(!maps.layer_pixel(Layer::Foreground, 0, 8).opaque);
    put(&mut text_ram, 0xe94 / 2, 0x1f8);
    let maps = tilemaps(TilemapKind::System16B, &rom, &tile_ram, &text_ram);
    assert_eq!(
        maps.layer_pixel(Layer::Foreground, 0, 8).pen_index,
        0x41 * 8 + 6
    );
    // Registers are read from the latch, not live text RAM.
    let mut stale = tilemaps(TilemapKind::System16B, &rom, &tile_ram, &text_ram);
    stale.latched = Latched16B::default();
    assert!(!stale.layer_pixel(Layer::Foreground, 0, 0).opaque);
}

#[test]
fn system16b_row_scroll_and_column_scroll_modes() {
    let mut rom = blank_rom();
    let (tile, code) = tile_16b(2, 5);
    solid_tile(&mut rom, code, 7);
    let mut tile_ram = vec![0; 16 * PAGE_WORDS * 2];
    let mut text_ram = vec![0; 0x1000];
    put(&mut tile_ram, 0, tile);
    // Background: X scroll bit 15 enables per-row X; Y bit 15 per-column Y.
    put(&mut text_ram, 0xe9a / 2, 0x8000);
    put(&mut text_ram, 0xe92 / 2, 0x8000);
    // Background row 2 (lines 16-23) scrolls virtual x 0 to screen x 0.
    put(&mut text_ram, 0xfc0 / 2 + 2, 0xc0);
    // Background column 0 (x -8..7) Y scroll -16; column 1 (x 8..23) 0.
    put(&mut text_ram, 0xf56 / 2, 0x1f0);
    let maps = tilemaps(TilemapKind::System16B, &rom, &tile_ram, &text_ram);
    assert_eq!(
        maps.layer_pixel(Layer::Background, 0, 16).pen_index,
        5 * 8 + 7
    );
    assert!(!maps.layer_pixel(Layer::Background, 0, 8).opaque);
    // x 8 is in column 1 (no Y offset): line 16 shows map row 2, blank.
    assert!(!maps.layer_pixel(Layer::Background, 8, 16).opaque);
}

#[test]
fn system16b_tile_and_text_banks() {
    let mut rom = blank_rom();
    // Index 0x1045 is bank register 1, entry 0x045.
    let (tile, code) = tile_16b(0x1005, 1);
    assert_eq!(code, 0x1045);
    solid_tile(&mut rom, 0x3045, 4);
    solid_tile(&mut rom, 0x2011, 3);
    let mut tile_ram = vec![0; 16 * PAGE_WORDS * 2];
    let mut text_ram = vec![0; 0x1000];
    put(&mut tile_ram, 0, tile);
    put(&mut text_ram, 0xe80 / 2, 0x0000);
    put(&mut text_ram, 0xe98 / 2, 0xc0);
    // Text cell (column 24, row 0) is screen x 0: code 0x11, palette 2, priority.
    put(&mut text_ram, 24, 0x8000 | (2 << 9) | 0x11);
    let mut maps = tilemaps(TilemapKind::System16B, &rom, &tile_ram, &text_ram);
    maps.banks = [2, 3];
    // Palette field (bits 6-12) of 0x1045 is 0x41.
    assert_eq!(
        maps.layer_pixel(Layer::Foreground, 0, 0).pen_index,
        0x41 * 8 + 4
    );
    let text = maps.text_pixel(0, 0);
    assert_eq!(
        text,
        TilePixel {
            pen_index: 2 * 8 + 3,
            opaque: true,
            category: 1
        }
    );
    // The default banks map index 0x1045 to itself (blank).
    maps.banks = [0, 1];
    assert!(!maps.layer_pixel(Layer::Foreground, 0, 0).opaque);
}

#[test]
fn system16a_text_layer_starts_at_column_24_and_flips_with_the_screen() {
    let mut rom = blank_rom();
    solid_tile(&mut rom, 0x42, 1);
    let tile_ram = vec![0; 8 * PAGE_WORDS * 2];
    let mut text_ram = vec![0; 0x1000];
    // Row 3, column 24: code 0x42, palette 5, priority bit 11.
    put(&mut text_ram, 3 * 64 + 24, 0x0800 | (5 << 8) | 0x42);
    let mut maps = tilemaps(TilemapKind::System16A, &rom, &tile_ram, &text_ram);
    let expected = TilePixel {
        pen_index: 5 * 8 + 1,
        opaque: true,
        category: 1,
    };
    assert_eq!(maps.text_pixel(0, 24), expected);
    assert!(!maps.text_pixel(8, 24).opaque);
    maps.flip = true;
    assert_eq!(maps.text_pixel(319, 223 - 24), expected);
    assert!(!maps.text_pixel(0, 24).opaque);
}

#[test]
fn system18_text_uses_bank_zero_of_eight_0x400_banks() {
    let mut rom = blank_rom();
    solid_tile(&mut rom, 3 * 0x400 + 1, 2);
    let tile_ram = vec![0; 0x10000];
    let mut text_ram = vec![0; 0x1000];
    // Screen x 0 is text column 24; color 1, code 1.
    put(&mut text_ram, 24, 0x0201);
    let mut maps = tilemaps(
        TilemapKind::System18([3, 5, 0, 0, 0, 0, 0, 0]),
        &rom,
        &tile_ram,
        &text_ram,
    );
    maps.banks = [0, 1];
    let pixel = maps.text_pixel(0, 0);
    assert!(pixel.opaque);
    assert_eq!(pixel.pen_index, 8 + 2);
}

#[test]
fn system18_tiles_map_code_through_eight_banks() {
    let mut rom = blank_rom();
    solid_tile(&mut rom, 5 * 0x400 + 1, 3);
    solid_tile(&mut rom, 0x401, 6);
    let mut tile_ram = vec![0; 0x10000];
    let text_ram = vec![0; 0x1000];
    // Latched scroll 0: screen (0, 0) is virtual x 0xc0 = page 0 column 24.
    // Color is bits 6-12, overlapping the code: 0x0401 is color 0x10.
    put(&mut tile_ram, 24, 0x0401);
    let maps = tilemaps(
        TilemapKind::System18([3, 5, 0, 0, 0, 0, 0, 0]),
        &rom,
        &tile_ram,
        &text_ram,
    );
    let pixel = maps.layer_pixel(Layer::Background, 0, 0);
    assert_eq!(
        pixel.pen_index,
        0x10 * 8 + 3,
        "code 0x401 -> bank[1]=5 -> 0x1401"
    );
    let maps16b = tilemaps(TilemapKind::System16B, &rom, &tile_ram, &text_ram);
    assert_eq!(
        maps16b.layer_pixel(Layer::Background, 0, 0).pen_index,
        0x10 * 8 + 6,
        "16B keeps 0x1000 banks"
    );
}

/// Deterministic byte filler for the row/pixel equivalence test.
fn noise(bytes: &mut [u8], mut state: u32) {
    for byte in bytes {
        state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        *byte = (state >> 24) as u8;
    }
}

#[test]
fn layer_rows_match_per_pixel_sampling_with_row_and_column_scroll() {
    let mut rom = blank_rom();
    noise(&mut rom, 1);
    let mut tile_ram = vec![0; 16 * PAGE_WORDS * 2];
    noise(&mut tile_ram, 2);
    let mut text_ram = vec![0; 0x1000];
    noise(&mut text_ram, 3);
    // Force 16B per-row X and per-column Y scroll for both layers.
    for index in 0..4 {
        put(
            &mut text_ram,
            0xe90 / 2 + index,
            0x8000 | (index as u16 * 37),
        );
        put(
            &mut text_ram,
            0xe98 / 2 + index,
            0x8000 | (index as u16 * 91),
        );
    }
    for kind in [
        TilemapKind::System16A,
        TilemapKind::System16B,
        TilemapKind::System16BAlt,
        TilemapKind::System18([0, 1, 2, 3, 4, 5, 6, 7]),
    ] {
        for flip in [false, true] {
            let mut maps = tilemaps(kind, &rom, &tile_ram, &text_ram);
            maps.flip = flip;
            maps.rowscroll = true;
            maps.colscroll = true;
            let blank = TilePixel {
                pen_index: 0,
                opaque: false,
                category: 0,
            };
            let mut row = [blank; SCREEN_WIDTH];
            for layer in [Layer::Background, Layer::Foreground] {
                for y in 0..SCREEN_HEIGHT {
                    maps.layer_row(layer, y, &mut row);
                    for (x, pixel) in row.iter().enumerate() {
                        assert_eq!(
                            *pixel,
                            maps.layer_pixel(layer, x, y),
                            "{kind:?} flip={flip} {layer:?} ({x}, {y})"
                        );
                    }
                }
            }
            for y in 0..SCREEN_HEIGHT {
                maps.text_row(y, &mut row);
                for (x, pixel) in row.iter().enumerate() {
                    assert_eq!(
                        *pixel,
                        maps.text_pixel(x, y),
                        "{kind:?} flip={flip} text ({x}, {y})"
                    );
                }
            }
        }
    }
}
