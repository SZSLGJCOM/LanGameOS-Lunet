use super::*;

#[test]
fn assembled_byte_lanes_match_cps_plane_weights() {
    // The source plane offsets {24,16,8,0} use the decode engine's bit numbering. After CPS-2
    // region assembly, byte lanes 0..=3 therefore contribute pen weights 1,2,4,8 respectively.
    for (byte_lane, expected_pen) in [(0, 1), (1, 2), (2, 4), (3, 8)] {
        let mut graphics = [0u8; 64];
        graphics[byte_lane] = 0x80;
        assert_eq!(
            decode_planar_4bpp_pixel(&graphics, 0, Cps2TileSize::Pixels8, 0, 0).unwrap(),
            expected_pen
        );
    }
}

#[test]
fn scroll1_tilemap_index_bit_five_selects_the_alternate_plane_half() {
    let mut graphics = [0u8; 64];
    graphics[0] = 0x80;
    graphics[4] = 0x40;

    assert_eq!(
        super::super::pixel::decode_scroll_planar_4bpp_pixel(
            &graphics,
            0,
            Cps2TileSize::Pixels8,
            0x00,
            0,
            0,
        )
        .unwrap(),
        1
    );
    assert_eq!(
        super::super::pixel::decode_scroll_planar_4bpp_pixel(
            &graphics,
            0,
            Cps2TileSize::Pixels8,
            0x20,
            1,
            0,
        )
        .unwrap(),
        1
    );
}

#[test]
fn two_mib_graphics_banks_unshuffle_independently() {
    let words_per_bank = CPS2_GRAPHICS_BANK_BYTES / 8;
    let mut assembled = vec![0u8; CPS2_GRAPHICS_BANK_BYTES * 2];
    for bank in 0..2 {
        for word in 0..words_per_bank {
            let label = (bank * words_per_bank + word) as u64;
            let offset = bank * CPS2_GRAPHICS_BANK_BYTES + word * 8;
            assembled[offset..offset + 8].copy_from_slice(&label.to_le_bytes());
        }
    }

    let normalized = Cps2NormalizedGraphics::from_assembled(assembled).unwrap();
    for bank in 0..2 {
        for output_word in 0..words_per_bank {
            let source_word = if output_word < words_per_bank / 2 {
                output_word * 2
            } else {
                (output_word - words_per_bank / 2) * 2 + 1
            };
            let expected = (bank * words_per_bank + source_word) as u64;
            let offset = bank * CPS2_GRAPHICS_BANK_BYTES + output_word * 8;
            assert_eq!(
                u64::from_le_bytes(
                    normalized.as_bytes()[offset..offset + 8]
                        .try_into()
                        .unwrap()
                ),
                expected
            );
        }
    }

    assert!(matches!(
        Cps2NormalizedGraphics::from_assembled(Vec::new()),
        Err(Cps2GraphicsNormalizationError::InvalidBankLayout {
            actual_bytes: 0,
            ..
        })
    ));
    assert!(matches!(
        Cps2NormalizedGraphics::from_assembled(vec![0; CPS2_GRAPHICS_BANK_BYTES - 1]),
        Err(Cps2GraphicsNormalizationError::InvalidBankLayout { .. })
    ));
}

#[test]
fn object_y_marker_terminates_and_y_bank_bits_extend_tile_code() {
    const BANKED_TILE: usize = 0x10001;
    let mut fixture = Fixture::new((BANKED_TILE + 1) * 128);
    set_tile_pen(
        &mut fixture.graphics,
        BANKED_TILE,
        Cps2TileSize::Pixels16,
        0,
        0,
        4,
    );
    fixture.set_palette(4, 0xf0f0);
    set_object(
        &mut fixture.objects[0],
        0,
        CPS2_VISIBLE_X_START as u16,
        (0x2000 | CPS2_VISIBLE_Y_START) as u16,
        1,
        0,
    );
    terminate_objects(&mut fixture.objects[0], 1);

    let mut research_wiring = wiring();
    research_wiring.object.tile_code_mask = 0x3ffff;
    let mut renderer = Cps2ResearchVideoRenderer::new();
    let mut frame = vec![0; CPS2_FRAMEBUFFER_BYTES];
    let banked = renderer
        .render_frame(&fixture.views(), &research_wiring, &mut frame)
        .unwrap();
    assert_eq!(banked.object_entries_considered, 1);
    assert_eq!(pixel(&frame, 0, 0), [0, 255, 0, 255]);

    set_object(
        &mut fixture.objects[0],
        0,
        CPS2_VISIBLE_X_START as u16,
        0x8000,
        1,
        0,
    );
    set_object(
        &mut fixture.objects[0],
        1,
        CPS2_VISIBLE_X_START as u16,
        CPS2_VISIBLE_Y_START as u16,
        1,
        0,
    );
    terminate_objects(&mut fixture.objects[0], 2);
    let terminated = renderer
        .render_frame(&fixture.views(), &research_wiring, &mut frame)
        .unwrap();
    assert_eq!(terminated.object_entries_considered, 0);
    assert_eq!(pixel(&frame, 0, 0), [0, 0, 0, 255]);
}
