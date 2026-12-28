//! Expected values follow MAME segas18.cpp (`memory_mapper`, `misc_io_r/w`,
//! `rom_5874_bank_w`, `rom_5987_bank_w`, `rom_837_7525_bank_w`) and
//! segas18_v.cpp (`screen_update`, `draw_vdp`).

use super::*;

const W: System18RegionWrite = System18RegionWrite::Ram;

fn win(
    offset: u32,
    length: u32,
    mirror: u32,
    device: System18Device,
    write: System18RegionWrite,
) -> System18Window {
    System18Window {
        offset,
        length,
        mirror,
        device,
        write,
    }
}

#[test]
fn common_regions_match_mame_for_every_board() {
    for board in System18RomBoard::ALL {
        assert_eq!(
            system18_region_windows(board, 0x8_0000, 7),
            &[win(
                0,
                0x4000,
                0xff_c000,
                System18Device::MiscIo,
                System18RegionWrite::Handler
            )]
        );
        assert_eq!(
            system18_region_windows(board, 0x8_0000, 6),
            &[win(0, 0x1000, 0xff_f000, System18Device::PaletteRam, W)]
        );
        assert_eq!(
            system18_region_windows(board, 0x8_0000, 5),
            &[
                win(0, 0x1_0000, 0xfe_0000, System18Device::TileRam, W),
                win(0x1_0000, 0x1000, 0xfe_f000, System18Device::TextRam, W),
            ]
        );
        assert_eq!(
            system18_region_windows(board, 0x8_0000, 4),
            &[win(0, 0x800, 0xff_f800, System18Device::SpriteRam, W)]
        );
        assert_eq!(
            system18_region_windows(board, 0x8_0000, 3),
            &[win(0, 0x4000, 0xff_c000, System18Device::WorkRam, W)]
        );
    }
}

#[test]
fn shadow_board_puts_the_vdp_in_region_one_and_leaves_region_two_empty() {
    let b = System18RomBoard::Board171Shadow;
    assert!(system18_region_windows(b, 0x8_0000, 2).is_empty());
    assert_eq!(
        system18_region_windows(b, 0x8_0000, 1),
        &[win(
            0,
            0x10,
            0xff_fff0,
            System18Device::Vdp,
            System18RegionWrite::Handler
        )]
    );
    assert_eq!(
        system18_region_windows(b, 0x8_0000, 0),
        &[win(
            0,
            0x8_0000,
            0xf8_0000,
            System18Device::ProgramRom { region_offset: 0 },
            System18RegionWrite::Ignored
        )]
    );
}

#[test]
fn rom_boards_put_the_vdp_in_region_two() {
    for b in [
        System18RomBoard::Board171_5874,
        System18RomBoard::Board171_5987,
        System18RomBoard::Board837_7525,
    ] {
        assert_eq!(
            system18_region_windows(b, 0x8_0000, 2),
            &[win(
                0,
                0x10,
                0xff_fff0,
                System18Device::Vdp,
                System18RegionWrite::Handler
            )]
        );
    }
}

#[test]
fn board_5874_maps_two_fixed_512k_rom_windows() {
    let b = System18RomBoard::Board171_5874;
    // The 5874 decode does not depend on the program size.
    for size in [0x8_0000, 0x10_0000, 0x20_0000] {
        assert_eq!(
            system18_region_windows(b, size, 1),
            &[win(
                0,
                0x8_0000,
                0xf8_0000,
                System18Device::ProgramRom {
                    region_offset: 0x8_0000
                },
                System18RegionWrite::Ignored
            )]
        );
        assert_eq!(
            system18_region_windows(b, size, 0),
            &[win(
                0,
                0x8_0000,
                0xf8_0000,
                System18Device::ProgramRom { region_offset: 0 },
                System18RegionWrite::Ignored
            )]
        );
    }
}

#[test]
fn board_5987_rom_windows_grow_above_one_megabyte() {
    let b = System18RomBoard::Board171_5987;
    for size in [0x8_0000, 0x10_0000] {
        assert_eq!(
            system18_region_windows(b, size, 1),
            &[win(
                0,
                0x8_0000,
                0xf8_0000,
                System18Device::ProgramRom {
                    region_offset: 0x8_0000
                },
                System18RegionWrite::Bank5987
            )]
        );
        assert_eq!(
            system18_region_windows(b, size, 0),
            &[win(
                0,
                0x8_0000,
                0xf8_0000,
                System18Device::ProgramRom { region_offset: 0 },
                System18RegionWrite::Ignored
            )]
        );
    }
    assert_eq!(
        system18_region_windows(b, 0x10_0002, 1),
        &[win(
            0,
            0x10_0000,
            0xf0_0000,
            System18Device::ProgramRom {
                region_offset: 0x10_0000
            },
            System18RegionWrite::Bank5987
        )]
    );
    assert_eq!(
        system18_region_windows(b, 0x20_0000, 0),
        &[win(
            0,
            0x10_0000,
            0xf0_0000,
            System18Device::ProgramRom { region_offset: 0 },
            System18RegionWrite::Ignored
        )]
    );
}

#[test]
fn board_837_7525_region_one_stays_512k_but_region_zero_grows() {
    let b = System18RomBoard::Board837_7525;
    for size in [0x8_0000, 0x20_0000] {
        assert_eq!(
            system18_region_windows(b, size, 1),
            &[win(
                0,
                0x8_0000,
                0xf8_0000,
                System18Device::ProgramRom {
                    region_offset: 0x8_0000
                },
                System18RegionWrite::Bank837_7525
            )]
        );
    }
    assert_eq!(system18_region_windows(b, 0x10_0000, 0)[0].length, 0x8_0000);
    assert_eq!(
        system18_region_windows(b, 0x20_0000, 0),
        &[win(
            0,
            0x10_0000,
            0xf0_0000,
            System18Device::ProgramRom { region_offset: 0 },
            System18RegionWrite::Ignored
        )]
    );
}

#[test]
fn region_index_wraps_like_the_eight_mapper_regions() {
    let b = System18RomBoard::Board171_5987;
    assert_eq!(
        system18_region_windows(b, 0x8_0000, 15),
        system18_region_windows(b, 0x8_0000, 7)
    );
    assert_eq!(
        system18_region_windows(b, 0x8_0000, 8),
        system18_region_windows(b, 0x8_0000, 0)
    );
}

#[test]
fn port_h_5874_tile_banks_take_nibbles_times_four() {
    assert_eq!(system18_5874_tile_banks(0x00), [0, 1, 2, 3, 0, 1, 2, 3]);
    assert_eq!(system18_5874_tile_banks(0x21), [4, 5, 6, 7, 8, 9, 10, 11]);
    assert_eq!(
        system18_5874_tile_banks(0xff),
        [60, 61, 62, 63, 60, 61, 62, 63]
    );
}

#[test]
fn tile_bank_count_follows_the_3bpp_planar_decode() {
    // RGN_FRAC(1,3) 8x8 planar: 24 bytes per tile, 1024 tiles per bank.
    assert_eq!(system18_tile_bank_count(0xc_0000), 32);
    assert_eq!(system18_tile_bank_count(0x18_0000), 64);
    assert_eq!(system18_tile_bank_count(0), 0);
}

#[test]
fn bank_5987_tile_writes_wrap_modulo_the_bank_count() {
    let tile = |offset, data| system18_5987_bank_write(offset, data, 0xffff, 32, 0x40_0000);
    assert_eq!(
        tile(0, 5),
        Some(System18BankWrite::Tile { index: 0, bank: 5 })
    );
    assert_eq!(
        tile(7, 33),
        Some(System18BankWrite::Tile { index: 7, bank: 1 })
    );
    // offset &= 0xf, data &= 0xff
    assert_eq!(
        tile(0x13, 0x1_23),
        Some(System18BankWrite::Tile {
            index: 3,
            bank: 0x23 % 32
        })
    );
    // An empty tile ROM must not divide by zero.
    assert_eq!(
        system18_5987_bank_write(2, 9, 0x00ff, 0, 0),
        Some(System18BankWrite::Tile { index: 2, bank: 0 })
    );
}

#[test]
fn bank_5987_sprite_writes_set_bank_pairs_and_blank_out_of_range() {
    // 0x40_0000 bytes of sprite ROM = 16 banks of 0x40000.
    let spr = |offset, data| system18_5987_bank_write(offset, data, 0x00ff, 32, 0x40_0000);
    assert_eq!(
        spr(8, 3),
        Some(System18BankWrite::SpritePair {
            first: 0,
            banks: [6, 7]
        })
    );
    assert_eq!(
        spr(15, 15),
        Some(System18BankWrite::SpritePair {
            first: 14,
            banks: [30, 31]
        })
    );
    assert_eq!(
        spr(9, 16),
        Some(System18BankWrite::SpritePair {
            first: 2,
            banks: [510, 511]
        })
    );
}

#[test]
fn bank_writes_without_the_low_byte_are_ignored() {
    assert_eq!(system18_5987_bank_write(0, 5, 0xff00, 32, 0x40_0000), None);
    assert_eq!(system18_837_7525_bank_write(0, 5, 0xff00), None);
}

#[test]
fn bank_837_7525_folds_bit_seven_into_bit_five() {
    let w = |offset, data| system18_837_7525_bank_write(offset, data, 0x00ff);
    assert_eq!(
        w(0, 0x05),
        Some(System18BankWrite::Tile {
            index: 0,
            bank: 0x05
        })
    );
    // 0x9f mask drops bits 5/6; bit 7 adds 0x20, then & 0x3f.
    assert_eq!(
        w(1, 0x7f),
        Some(System18BankWrite::Tile {
            index: 1,
            bank: 0x1f
        })
    );
    assert_eq!(
        w(2, 0x81),
        Some(System18BankWrite::Tile {
            index: 2,
            bank: 0x21
        })
    );
    assert_eq!(
        w(3, 0xff),
        Some(System18BankWrite::Tile {
            index: 3,
            bank: 0x3f
        })
    );
    // Sprite offsets do nothing on this board.
    assert_eq!(w(8, 0x12), None);
    assert_eq!(w(0x1f, 0x12), None);
}

#[test]
fn misc_io_reads_decode_on_byte_bits_12_and_13() {
    use System18MiscIoRead::*;
    assert_eq!(system18_misc_io_read(0x0000), IoChip { offset: 0x0000 });
    assert_eq!(system18_misc_io_read(0x07ff), IoChip { offset: 0x07ff });
    assert_eq!(system18_misc_io_read(0x0800), IoChip { offset: 0x0800 });
    assert_eq!(system18_misc_io_read(0x1000), SpecialPort { port: 0 });
    assert_eq!(system18_misc_io_read(0x1001), SpecialPort { port: 1 });
    assert_eq!(system18_misc_io_read(0x17ff), SpecialPort { port: 1 });
    assert_eq!(system18_misc_io_read(0x1800), Custom { offset: 0x1800 });
    assert_eq!(system18_misc_io_read(0x180b), Custom { offset: 0x180b });
    // offset &= 0x1fff (the 16K region mirrors through the mapper mask).
    assert_eq!(system18_misc_io_read(0x3001), SpecialPort { port: 1 });
    assert_eq!(system18_misc_io_read(0x2004), IoChip { offset: 0x0004 });
}

#[test]
fn misc_io_writes_need_the_low_byte_or_fall_through_to_custom() {
    use System18MiscIoWrite::*;
    assert_eq!(
        system18_misc_io_write(0x0003, 0x1234, 0x00ff),
        IoChip {
            offset: 3,
            data: 0x34
        }
    );
    assert_eq!(
        system18_misc_io_write(0x0803, 0xabcd, 0xffff),
        IoChip {
            offset: 0x803,
            data: 0xcd
        }
    );
    assert_eq!(
        system18_misc_io_write(0x1000, 0x0105, 0xffff),
        VdpMixing { latch: 0x05 }
    );
    assert_eq!(
        system18_misc_io_write(0x17ff, 0x00ff, 0x00ff),
        VdpMixing { latch: 0xff }
    );
    // High-byte-only writes to the I/O chip or the latch reach the custom handler.
    assert_eq!(
        system18_misc_io_write(0x0001, 0x1200, 0xff00),
        Custom {
            offset: 1,
            data: 0x1200,
            mem_mask: 0xff00
        }
    );
    assert_eq!(
        system18_misc_io_write(0x1000, 0x0500, 0xff00),
        Custom {
            offset: 0x1000,
            data: 0x0500,
            mem_mask: 0xff00
        }
    );
    assert_eq!(
        system18_misc_io_write(0x3810, 0x0001, 0x00ff),
        Custom {
            offset: 0x1810,
            data: 0x0001,
            mem_mask: 0x00ff
        }
    );
}

#[test]
fn io_chip_read_keeps_the_open_bus_high_byte() {
    assert_eq!(system18_io_chip_read_word(0x5a, 0x4e75), 0x4e5a);
    assert_eq!(system18_io_chip_read_word(0xff, 0x00ff), 0x00ff);
}

#[test]
fn vdp_mixing_latch_selects_layer_and_priority() {
    let m = |latch| system18_vdp_mixing(latch);
    assert_eq!(
        m(0x00),
        System18VdpMixing {
            layer: 0,
            priority: 0x00
        }
    );
    assert_eq!(
        m(0x01),
        System18VdpMixing {
            layer: 0,
            priority: 0x01
        }
    );
    assert_eq!(
        m(0x03),
        System18VdpMixing {
            layer: 1,
            priority: 0x02
        }
    );
    assert_eq!(
        m(0x04),
        System18VdpMixing {
            layer: 2,
            priority: 0x00
        }
    );
    assert_eq!(
        m(0x05),
        System18VdpMixing {
            layer: 2,
            priority: 0x04
        }
    );
    assert_eq!(
        m(0x07),
        System18VdpMixing {
            layer: 3,
            priority: 0x08
        }
    );
    // Only bits 0-2 matter.
    assert_eq!(m(0xf9), m(0x01));
}

#[test]
fn vdp_pen_needs_the_active_bit_and_a_nonzero_colour() {
    assert_eq!(system18_vdp_pen(0x0000), None);
    assert_eq!(system18_vdp_pen(0x0011), None); // bit 8 clear
    assert_eq!(system18_vdp_pen(0x0110), None); // colour index 0 in its line
    assert_eq!(system18_vdp_pen(0x0101), Some(0x1001));
    assert_eq!(system18_vdp_pen(0x013f), Some(0x103f));
    assert_eq!(system18_vdp_pen(0x01ff), Some(0x103f)); // pix & 0x3f
    assert_eq!(system18_vdp_pen(0xff25), Some(0x1025)); // high bits above 8 ignored
    assert_eq!(system18_vdp_pen(0xfe25), None); // bit 8 clear
}

#[test]
fn sprite_beats_the_layer_priority_only_when_strictly_greater() {
    // (1 << ((pix >> 10) & 3)) > pri
    assert!(system18_sprite_wins(0x0000, 0x00));
    assert!(!system18_sprite_wins(0x0000, 0x01));
    assert!(system18_sprite_wins(0x0c00, 0x04));
    assert!(!system18_sprite_wins(0x0c00, 0x08));
    assert!(!system18_sprite_wins(0x0c00, 0x0f));
    assert!(system18_sprite_wins(0x1400, 0x01)); // bit 12 ignored: priority 1
}

#[test]
fn draw_order_matches_screen_update() {
    use System18DrawStep::*;
    use System18Tilemap::*;
    let base = |vdp_after: Option<u8>, pri: u8| {
        let mut steps = vec![
            Tilemap {
                map: Background,
                layer: 0,
                opaque: true,
                priority: 0x00,
            },
            Tilemap {
                map: Background,
                layer: 1,
                opaque: true,
                priority: 0x00,
            },
            Tilemap {
                map: Background,
                layer: 0,
                opaque: false,
                priority: 0x01,
            },
            Tilemap {
                map: Background,
                layer: 1,
                opaque: false,
                priority: 0x02,
            },
            Tilemap {
                map: Foreground,
                layer: 0,
                opaque: false,
                priority: 0x02,
            },
            Tilemap {
                map: Foreground,
                layer: 1,
                opaque: false,
                priority: 0x04,
            },
            Tilemap {
                map: Text,
                layer: 0,
                opaque: false,
                priority: 0x04,
            },
            Tilemap {
                map: Text,
                layer: 1,
                opaque: false,
                priority: 0x08,
            },
        ];
        if let Some(slot) = vdp_after {
            let at = [2, 4, 6, 8][usize::from(slot)];
            steps.insert(at, Vdp { priority: pri });
        }
        steps.push(Sprites);
        steps
    };
    assert_eq!(system18_draw_steps(0x00, false, true), base(None, 0));
    assert_eq!(system18_draw_steps(0x01, true, true), base(Some(0), 0x01));
    assert_eq!(system18_draw_steps(0x03, true, true), base(Some(1), 0x02));
    assert_eq!(system18_draw_steps(0x05, true, true), base(Some(2), 0x04));
    assert_eq!(system18_draw_steps(0x06, true, true), base(Some(3), 0x00));
    // Display disabled: MAME fills black and draws nothing.
    assert!(system18_draw_steps(0x05, true, false).is_empty());
}
