//! System 18 mixer (MAME `segas18_v.cpp` `screen_update` / `draw_vdp`).

use super::*;
use crate::tilemap::TilePixel;
use crate::video::mix_pixel;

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
fn without_a_vdp_pixel_every_mixing_value_matches_the_16b_mixer() {
    let layers = [EMPTY, tile(9, 0), tile(10, 1)];
    let sprites = [
        NO_SPRITE,
        sprite(0, 2, 3),
        sprite(1, 2, 3),
        sprite(2, 0x3f, 1),
        sprite(3, 5, 5),
    ];
    for mixing in 0..16_u8 {
        for &bg in &layers {
            for &fg in &layers {
                for &text in &layers {
                    for &spr in &sprites {
                        assert_eq!(
                            mix_pixel_18(bg, fg, text, None, mixing, spr),
                            mix_pixel(bg, fg, text, spr),
                            "mixing {mixing:#x}"
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn vdp_pixel_decodes_like_draw_vdp() {
    assert_eq!(vdp_pen(0x105), Some(0x1005));
    assert_eq!(vdp_pen(0x13f), Some(0x103f));
    assert_eq!(vdp_pen(0x100), None, "pen 0 is transparent");
    assert_eq!(vdp_pen(0x110), None, "low nibble 0 is transparent");
    assert_eq!(vdp_pen(0x005), None, "bit 8 clear is transparent");
}

#[test]
fn vdp_layer_position_follows_mixing_bits_1_2() {
    let vdp = Some(0x1005);
    // vdplayer 0: under the opaque transparent-pass background.
    assert_eq!(
        mix_pixel_18(EMPTY, EMPTY, EMPTY, vdp, 0 << 1, NO_SPRITE),
        0x1005
    );
    assert_eq!(
        mix_pixel_18(tile(9, 0), EMPTY, EMPTY, vdp, 0 << 1, NO_SPRITE),
        9
    );
    // vdplayer 1: over background, under foreground.
    assert_eq!(
        mix_pixel_18(tile(9, 0), EMPTY, EMPTY, vdp, 1 << 1, NO_SPRITE),
        0x1005
    );
    assert_eq!(
        mix_pixel_18(tile(9, 0), tile(17, 0), EMPTY, vdp, 1 << 1, NO_SPRITE),
        17
    );
    // vdplayer 2: over foreground, under text.
    assert_eq!(
        mix_pixel_18(EMPTY, tile(17, 1), EMPTY, vdp, 2 << 1, NO_SPRITE),
        0x1005
    );
    assert_eq!(
        mix_pixel_18(EMPTY, tile(17, 1), tile(33, 0), vdp, 2 << 1, NO_SPRITE),
        33
    );
    // vdplayer 3: over text.
    assert_eq!(
        mix_pixel_18(EMPTY, EMPTY, tile(33, 1), vdp, 3 << 1, NO_SPRITE),
        0x1005
    );
}

#[test]
fn mixing_bit_0_gives_the_vdp_sprite_priority() {
    let vdp = Some(0x1005);
    let low = sprite(0, 2, 3);
    let top = sprite(3, 2, 3);
    // Bit 0 clear: the VDP adds no priority, every sprite covers it.
    assert_eq!(mix_pixel_18(EMPTY, EMPTY, EMPTY, vdp, 3 << 1, low), 0x0423);
    // Bit 0 set on layer 3: pri |= 0x08 hides even priority-3 sprites.
    assert_eq!(
        mix_pixel_18(EMPTY, EMPTY, EMPTY, vdp, (3 << 1) | 1, top),
        0x1005
    );
    // Bit 0 set on layer 0: pri |= 0x01 hides only priority-0 sprites.
    assert_eq!(mix_pixel_18(EMPTY, EMPTY, EMPTY, vdp, 1, low), 0x1005);
    assert_eq!(
        mix_pixel_18(EMPTY, EMPTY, EMPTY, vdp, 1, sprite(1, 2, 3)),
        0x0423
    );
    // Shadow sprites add the palette size to the VDP pen as MAME does.
    assert_eq!(
        mix_pixel_18(EMPTY, EMPTY, EMPTY, vdp, 0, sprite(1, 0x3f, 1)),
        0x1005 + 2048
    );
}

#[test]
fn disabled_display_renders_black() {
    let mut video = System18Video::new();
    let inputs = System18VideoInputs::blank_for_tests();
    let mut rgba = vec![0x55; SCREEN_WIDTH * SCREEN_HEIGHT * 4];
    video.render(&inputs, &mut rgba);
    assert!(
        rgba.as_chunks::<4>()
            .0
            .iter()
            .all(|p| *p == [0, 0, 0, 0xff])
    );
}
