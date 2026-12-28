use super::*;

mod hardware;

const SCROLL_PALETTE_BASE: usize = 0x20;

struct Fixture {
    graphics: Vec<u8>,
    cps_a: [u8; 0x40],
    cps_b: [u8; 0x40],
    gfx_ram: Vec<u8>,
    palette_ram: Vec<u8>,
    objects: [Vec<u8>; 2],
    latched_output: [u8; 12],
}

impl Fixture {
    fn new(graphics_bytes: usize) -> Self {
        let mut fixture = Self {
            graphics: vec![0xff; graphics_bytes],
            cps_a: [0; 0x40],
            cps_b: [0; 0x40],
            gfx_ram: vec![0; 0x30000],
            palette_ram: vec![0; CPS2_PALETTE_RAM_BYTES],
            objects: [vec![0xff; 0x2000], vec![0xff; 0x2000]],
            latched_output: [0; 12],
        };
        write_word(&mut fixture.cps_a, 0x0a, 0x0200);
        write_word(&mut fixture.cps_b, 0x00, 0x0001);
        // Bottom-to-top scroll order 1,2,3 with objects in the fourth slot.
        write_word(&mut fixture.cps_b, 0x26, 0x0e40);
        fixture
    }

    fn views(&self) -> Cps2ResearchVideoViews<'_> {
        self.views_for_bank(0)
    }

    fn views_for_bank(&self, active_object_bank: usize) -> Cps2ResearchVideoViews<'_> {
        let frame = Cps2ResearchVideoFrameState::new(
            active_object_bank,
            &self.latched_output,
            &self.objects[active_object_bank],
        )
        .expect("synthetic frame state must be complete");
        Cps2ResearchVideoViews::new(
            &self.graphics,
            &self.cps_a,
            &self.cps_b,
            &self.gfx_ram,
            &self.palette_ram,
            frame,
        )
        .expect("synthetic video views must have exact board dimensions")
    }

    fn set_palette(&mut self, index: usize, value: u16) {
        write_word(&mut self.palette_ram, index * 2, value);
    }
}

fn register(file: Cps2RegisterFile, offset: u8) -> Cps2RegisterWord {
    Cps2RegisterWord { file, offset }
}

fn scroll_layer(tile_size: Cps2TileSize, enable_mask: u16) -> Cps2ScrollLayerWiring {
    Cps2ScrollLayerWiring {
        tile_size,
        map_base_register: register(Cps2RegisterFile::CpsA, 0x02),
        scroll_x_register: register(Cps2RegisterFile::CpsA, 0x0c),
        scroll_y_register: register(Cps2RegisterFile::CpsA, 0x0e),
        enabled: Some(Cps2RegisterFlag {
            register: register(Cps2RegisterFile::CpsB, 0x00),
            mask: enable_mask,
            active_high: true,
        }),
        video_enabled: None,
        palette_entry_base: SCROLL_PALETTE_BASE,
        tile_code_mask: 0xffff,
        tile_code_offset: 0,
    }
}

fn wiring() -> Cps2ResearchVideoWiring {
    Cps2ResearchVideoWiring {
        viewport_x: CPS2_VISIBLE_X_START,
        viewport_y: CPS2_VISIBLE_Y_START,
        gfx_address_mask: 0x3ffff,
        layer_control_register: register(Cps2RegisterFile::CpsB, 0x26),
        backdrop_palette_index: 0,
        scroll_layers: [
            scroll_layer(Cps2TileSize::Pixels8, 0x0001),
            scroll_layer(Cps2TileSize::Pixels16, 0x0002),
            scroll_layer(Cps2TileSize::Pixels32, 0x0004),
        ],
        object: Cps2ObjectWiring {
            palette_entry_base: 0,
            tile_code_mask: 0xffff,
            tile_code_offset: 0,
            maximum_entries: 0x400,
        },
    }
}

#[test]
fn palette_and_all_planar_geometries_decode_exact_pixels() {
    assert_eq!(decode_cps2_palette_word(0xff00), [255, 0, 0, 255]);
    assert_eq!(decode_cps2_palette_word(0xf0f0), [0, 255, 0, 255]);
    assert_eq!(decode_cps2_palette_word(0xf00f), [0, 0, 255, 255]);
    assert_eq!(decode_cps2_palette_word(0x0f00), [85, 0, 0, 255]);

    for tile_size in [
        Cps2TileSize::Pixels8,
        Cps2TileSize::Pixels16,
        Cps2TileSize::Pixels32,
    ] {
        let (tile_bytes, _) = tile_storage(tile_size);
        let mut graphics = vec![0; tile_bytes * 2];
        let edge = tile_size.pixels() - 1;
        set_tile_pen(&mut graphics, 1, tile_size, edge, edge, 0b1010);
        assert_eq!(
            decode_planar_4bpp_pixel(&graphics, 1, tile_size, edge, edge).unwrap(),
            0b1010
        );
        assert_eq!(
            decode_planar_4bpp_pixel(&graphics, 0, tile_size, 0, 0).unwrap(),
            0
        );
        assert!(matches!(
            decode_planar_4bpp_pixel(&graphics, 2, tile_size, 0, 0),
            Err(Cps2ResearchVideoError::GraphicsOutOfRange { tile_code: 2 })
        ));
        assert!(matches!(
            decode_planar_4bpp_pixel(&graphics, 1, tile_size, tile_size.pixels(), 0),
            Err(Cps2ResearchVideoError::InvalidWiring(_))
        ));
    }
}

#[test]
fn scroll_composition_honors_offsets_flip_and_reuses_deterministic_scratch() {
    let mut fixture = Fixture::new(128);
    set_tile_pen(&mut fixture.graphics, 0, Cps2TileSize::Pixels8, 0, 0, 1);
    set_scroll1_alternate_tile_pen(&mut fixture.graphics, 0, 0, 0, 1);
    fixture.set_palette(SCROLL_PALETTE_BASE + 1, 0xff00);
    set_map_entry(&mut fixture.gfx_ram, 0, 0);
    let wiring = wiring();
    let mut renderer = Cps2ResearchVideoRenderer::new();
    let scratch = renderer.scratch_buffer_identity();
    let mut first = vec![0x5a; CPS2_FRAMEBUFFER_BYTES];
    let report = renderer
        .render_frame(&fixture.views(), &wiring, &mut first)
        .unwrap();
    assert_eq!(pixel(&first, 0, 0), [255, 0, 0, 255]);
    assert_eq!(pixel(&first, 1, 0), [0, 0, 0, 255]);
    assert_eq!(report.scroll_layers_rendered, 1);

    let mut second = vec![0; CPS2_FRAMEBUFFER_BYTES];
    assert_eq!(
        renderer
            .render_frame(&fixture.views(), &wiring, &mut second)
            .unwrap(),
        report
    );
    assert_eq!(second, first);
    assert_eq!(renderer.scratch_buffer_identity(), scratch);

    write_word(&mut fixture.cps_a, 0x0c, 1);
    renderer
        .render_frame(&fixture.views(), &wiring, &mut second)
        .unwrap();
    assert_eq!(pixel(&second, 0, 0), [0, 0, 0, 255]);
    assert_eq!(pixel(&second, 7, 0), [255, 0, 0, 255]);

    write_word(&mut fixture.cps_a, 0x0c, 0);
    set_map_entry(&mut fixture.gfx_ram, 0, 0x20);
    renderer
        .render_frame(&fixture.views(), &wiring, &mut second)
        .unwrap();
    assert_eq!(pixel(&second, 0, 0), [0, 0, 0, 255]);
    assert_eq!(pixel(&second, 7, 0), [255, 0, 0, 255]);
    assert_eq!(renderer.scratch_buffer_identity(), scratch);
}

#[test]
fn video_control_global_flip_rotates_the_visible_frame() {
    let mut fixture = Fixture::new(64);
    set_tile_pen(&mut fixture.graphics, 0, Cps2TileSize::Pixels8, 0, 0, 1);
    fixture.set_palette(SCROLL_PALETTE_BASE + 1, 0xff00);
    set_map_entry(&mut fixture.gfx_ram, 0, 0);
    write_word(&mut fixture.cps_a, 0x22, 0x8000);

    let mut framebuffer = vec![0; CPS2_FRAMEBUFFER_BYTES];
    Cps2ResearchVideoRenderer::new()
        .render_frame(&fixture.views(), &wiring(), &mut framebuffer)
        .unwrap();

    assert_eq!(pixel(&framebuffer, 0, 0), [0, 0, 0, 255]);
    assert_eq!(
        pixel(&framebuffer, CPS2_FRAME_WIDTH - 1, CPS2_FRAME_HEIGHT - 1),
        [255, 0, 0, 255]
    );
}

#[test]
fn partial_global_flip_publishes_only_the_requested_physical_scanlines() {
    let mut fixture = Fixture::new(64);
    set_tile_pen(&mut fixture.graphics, 0, Cps2TileSize::Pixels8, 0, 0, 1);
    fixture.set_palette(SCROLL_PALETTE_BASE + 1, 0xff00);
    set_map_entry(&mut fixture.gfx_ram, 0, 0);
    write_word(&mut fixture.cps_a, 0x22, 0x8000);

    let mut framebuffer = vec![0x5a; CPS2_FRAMEBUFFER_BYTES];
    let report = Cps2ResearchVideoRenderer::new()
        .render_visible_scanlines(
            &fixture.views(),
            &wiring(),
            CPS2_FRAME_HEIGHT - 1..CPS2_FRAME_HEIGHT,
            &mut framebuffer,
        )
        .unwrap();

    assert_eq!(pixel(&framebuffer, 0, 0), [0x5a; 4]);
    assert_eq!(
        pixel(&framebuffer, CPS2_FRAME_WIDTH - 1, CPS2_FRAME_HEIGHT - 1),
        [255, 0, 0, 255]
    );
    assert!(report.frame.opaque_scroll_pixels > 0);
    assert!(report.frame.opaque_scroll_pixels < (CPS2_FRAME_WIDTH * CPS2_FRAME_HEIGHT) as u64);
}

#[test]
fn dual_object_banks_terminate_and_preserve_reverse_list_priority() {
    let mut fixture = Fixture::new(128 * 3);
    set_tile_pen(&mut fixture.graphics, 1, Cps2TileSize::Pixels16, 0, 0, 2);
    set_tile_pen(&mut fixture.graphics, 2, Cps2TileSize::Pixels16, 0, 0, 3);
    fixture.set_palette(2, 0xff00);
    fixture.set_palette(3, 0xf00f);
    set_object(
        &mut fixture.objects[0],
        0,
        CPS2_VISIBLE_X_START as u16,
        CPS2_VISIBLE_Y_START as u16,
        1,
        0,
    );
    terminate_objects(&mut fixture.objects[0], 1);
    set_object(
        &mut fixture.objects[0],
        2,
        CPS2_VISIBLE_X_START as u16,
        CPS2_VISIBLE_Y_START as u16,
        2,
        0,
    );
    set_object(
        &mut fixture.objects[1],
        0,
        CPS2_VISIBLE_X_START as u16,
        CPS2_VISIBLE_Y_START as u16,
        2,
        0,
    );
    terminate_objects(&mut fixture.objects[1], 1);

    let wiring = wiring();
    let mut renderer = Cps2ResearchVideoRenderer::new();
    let mut frame = vec![0; CPS2_FRAMEBUFFER_BYTES];
    let bank_zero = renderer
        .render_frame(&fixture.views(), &wiring, &mut frame)
        .unwrap();
    assert_eq!(bank_zero.active_object_bank, 0);
    assert_eq!(bank_zero.object_entries_considered, 1);
    assert_eq!(pixel(&frame, 0, 0), [255, 0, 0, 255]);

    fixture.latched_output[0] = 0xa5;
    let bank_one = renderer
        .render_frame(&fixture.views_for_bank(1), &wiring, &mut frame)
        .unwrap();
    assert_eq!(bank_one.active_object_bank, 1);
    assert_eq!(bank_one.object_entries_considered, 1);
    assert_eq!(pixel(&frame, 0, 0), [0, 0, 255, 255]);
    assert_eq!(fixture.views_for_bank(1).frame.latched_output()[0], 0xa5);

    set_object(
        &mut fixture.objects[0],
        1,
        CPS2_VISIBLE_X_START as u16,
        CPS2_VISIBLE_Y_START as u16,
        2,
        0,
    );
    terminate_objects(&mut fixture.objects[0], 2);
    let overlapping = renderer
        .render_frame(&fixture.views(), &wiring, &mut frame)
        .unwrap();
    assert_eq!(overlapping.object_entries_considered, 2);
    assert!(overlapping.priority_blocked_object_pixels > 0);
    assert_eq!(pixel(&frame, 0, 0), [0, 0, 255, 255]);
}

#[test]
fn scroll_priority_mask_blocks_object_pixels_without_fake_output() {
    let mut fixture = Fixture::new(128 * 2);
    set_tile_pen(&mut fixture.graphics, 0, Cps2TileSize::Pixels8, 0, 0, 1);
    set_tile_pen(&mut fixture.graphics, 1, Cps2TileSize::Pixels16, 0, 0, 2);
    fixture.set_palette(SCROLL_PALETTE_BASE + 1, 0xf0f0);
    fixture.set_palette(2, 0xff00);
    set_map_entry(&mut fixture.gfx_ram, 0, 0);
    set_object(
        &mut fixture.objects[0],
        0,
        CPS2_VISIBLE_X_START as u16,
        CPS2_VISIBLE_Y_START as u16,
        1,
        0,
    );
    terminate_objects(&mut fixture.objects[0], 1);
    // OBJ_PRI gives scroll layer 1 priority one. Object priority one is then
    // blocked wherever the bottom scroll layer wrote a priority pixel.
    write_word(&mut fixture.latched_output, 0x04, 0x0010);
    let wiring = wiring();
    let mut renderer = Cps2ResearchVideoRenderer::new();
    let mut frame = vec![0; CPS2_FRAMEBUFFER_BYTES];
    let blocked = renderer
        .render_frame(&fixture.views(), &wiring, &mut frame)
        .unwrap();
    assert_eq!(pixel(&frame, 0, 0), [0, 255, 0, 255]);
    assert!(blocked.priority_blocked_object_pixels > 0);

    write_word(&mut fixture.latched_output, 0x04, 0);
    let visible = renderer
        .render_frame(&fixture.views(), &wiring, &mut frame)
        .unwrap();
    assert_eq!(pixel(&frame, 0, 0), [255, 0, 0, 255]);
    assert_eq!(visible.priority_blocked_object_pixels, 0);
}

#[test]
fn invalid_sources_never_publish_partial_frames_and_large_object_lists_remain_valid() {
    let fixture = Fixture::new(128);
    let frame =
        Cps2ResearchVideoFrameState::new(0, &fixture.latched_output, &fixture.objects[0]).unwrap();
    assert!(matches!(
        Cps2ResearchVideoViews::new(
            &fixture.graphics,
            &fixture.cps_a[..0x3f],
            &fixture.cps_b,
            &fixture.gfx_ram,
            &fixture.palette_ram,
            frame,
        ),
        Err(Cps2ResearchVideoError::InvalidView {
            name: "CPS-A register",
            ..
        })
    ));
    assert!(matches!(
        Cps2ResearchVideoFrameState::new(2, &fixture.latched_output, &fixture.objects[0],),
        Err(Cps2ResearchVideoError::InvalidWiring(_))
    ));
    assert!(matches!(
        Cps2ResearchVideoFrameState::new(0, &fixture.latched_output, &fixture.objects[0][..0x1fff],),
        Err(Cps2ResearchVideoError::InvalidView {
            name: "buffered object RAM",
            ..
        })
    ));

    let mut invalid_viewport = wiring();
    invalid_viewport.viewport_x = usize::MAX;
    assert!(matches!(
        invalid_viewport.validate(),
        Err(Cps2ResearchVideoError::InvalidWiring(_))
    ));

    let mut renderer = Cps2ResearchVideoRenderer::new();
    let object_wiring = wiring();
    let mut short = vec![0; CPS2_FRAMEBUFFER_BYTES - 1];
    assert!(matches!(
        renderer.render_frame(&fixture.views(), &object_wiring, &mut short),
        Err(Cps2ResearchVideoError::InvalidFramebuffer { .. })
    ));

    let mut out_of_range = Fixture::new(128);
    set_object(
        &mut out_of_range.objects[0],
        0,
        CPS2_VISIBLE_X_START as u16,
        CPS2_VISIBLE_Y_START as u16,
        1,
        0,
    );
    terminate_objects(&mut out_of_range.objects[0], 1);
    let mut published = vec![0x7d; CPS2_FRAMEBUFFER_BYTES];
    assert!(matches!(
        renderer.render_frame(&out_of_range.views(), &object_wiring, &mut published),
        Err(Cps2ResearchVideoError::GraphicsOutOfRange { tile_code: 1 })
    ));
    assert!(published.iter().all(|&byte| byte == 0x7d));

    let mut complete_object_list = Fixture::new(0x10000);
    complete_object_list.graphics.fill(0xff);
    for entry in 0..35 {
        set_object(
            &mut complete_object_list.objects[0],
            entry,
            0x03f0,
            0x03f0,
            0,
            0xfe00,
        );
    }
    terminate_objects(&mut complete_object_list.objects[0], 35);
    let mut bounded_wiring = wiring();
    bounded_wiring.object.maximum_entries = 36;
    let report = renderer
        .render_frame(
            &complete_object_list.views(),
            &bounded_wiring,
            &mut published,
        )
        .expect("a valid object list is not rejected by an artificial aggregate tile cap");
    assert_eq!(report.object_entries_considered, 35);
}

#[test]
fn qndream_wiring_is_source_bound_but_not_a_product_route() {
    let wiring = verified_research_video_wiring(Cps2ResearchVideoProfile::Qndream).unwrap();
    wiring.validate().unwrap();
    assert_eq!(wiring.scroll_layers[0].tile_code_offset, 0x2_0000);
    assert_eq!(wiring.scroll_layers[1].tile_code_offset, 0x1_0000);
    assert_eq!(wiring.scroll_layers[2].tile_code_offset, 0x4000);
}

#[test]
fn registered_set_wirings_are_independently_selected_and_match_the_attributed_standard_layout() {
    let common = verified_research_video_wiring(Cps2ResearchVideoProfile::CommonCps2).unwrap();
    let ddtod = verified_research_video_wiring(Cps2ResearchVideoProfile::Ddtod).unwrap();
    let nineteen_forty_four =
        verified_research_video_wiring(Cps2ResearchVideoProfile::NineteenFortyFour).unwrap();
    let nineteen_xx = verified_research_video_wiring(Cps2ResearchVideoProfile::NineteenXx).unwrap();
    let spf2t = verified_research_video_wiring(Cps2ResearchVideoProfile::Spf2t).unwrap();
    let qndream = verified_research_video_wiring(Cps2ResearchVideoProfile::Qndream).unwrap();
    let mvsc = verified_research_video_wiring(Cps2ResearchVideoProfile::Mvsc).unwrap();
    let ssf2 = verified_research_video_wiring(Cps2ResearchVideoProfile::Ssf2).unwrap();

    ddtod.validate().unwrap();
    nineteen_forty_four.validate().unwrap();
    nineteen_xx.validate().unwrap();
    spf2t.validate().unwrap();
    mvsc.validate().unwrap();
    ssf2.validate().unwrap();
    common.validate().unwrap();
    assert_eq!(ddtod, qndream);
    assert_eq!(nineteen_forty_four, qndream);
    assert_eq!(nineteen_xx, qndream);
    assert_eq!(spf2t, qndream);
    assert_eq!(mvsc, qndream);
    assert_eq!(ssf2, qndream);
    assert_eq!(common, qndream);
}

#[test]
fn layer_plan_shifts_objects_out_without_rejecting_transient_register_values() {
    let normal = Cps2ResearchLayerPlan::decode(0x0e40, 0x0321).unwrap();
    assert_eq!(normal.tile_layers, [1, 2, 3]);
    assert_eq!(normal.tile_priorities, [2, 3, 0]);

    let object_first = Cps2ResearchLayerPlan::decode(0x0e00, 0x0321).unwrap();
    assert_eq!(object_first.tile_layers, [2, 3, 0]);

    let transient_duplicate = Cps2ResearchLayerPlan::decode(0x0540, 0x0321).unwrap();
    assert_eq!(transient_duplicate.tile_layers, [1, 1, 1]);
}

fn set_map_entry(gfx_ram: &mut [u8], code: u16, attribute: u16) {
    let column = CPS2_VISIBLE_X_START / 8;
    let row = CPS2_VISIBLE_Y_START / 8;
    let tilemap_index = (row & 0x1f) + ((column & 0x3f) << 5) + ((row & 0x20) << 6);
    let entry = tilemap_index * 4;
    write_word(gfx_ram, entry, code);
    write_word(gfx_ram, entry + 2, attribute);
}

fn set_object(object_ram: &mut [u8], entry: usize, x: u16, y: u16, code: u16, attribute: u16) {
    let offset = entry * 8;
    // Tests express positions in visible-raster coordinates. CPS-2 applies
    // the default 64,16 object offsets before clipping to that raster.
    let raw_x = (x & !0x03ff) | (x.wrapping_sub(CPS2_VISIBLE_X_START as u16) & 0x03ff) | (1 << 13);
    let raw_y = (y & !0x03ff) | (y.wrapping_sub(CPS2_VISIBLE_Y_START as u16) & 0x03ff);
    write_word(object_ram, offset, raw_x);
    write_word(object_ram, offset + 2, raw_y);
    write_word(object_ram, offset + 4, code);
    write_word(object_ram, offset + 6, attribute);
}

fn terminate_objects(object_ram: &mut [u8], entry: usize) {
    write_word(object_ram, entry * 8 + 6, 0xff00);
}

fn set_tile_pen(
    graphics: &mut [u8],
    tile_code: usize,
    tile_size: Cps2TileSize,
    x: usize,
    y: usize,
    pen: u8,
) {
    let (tile_bytes, row_bytes) = tile_storage(tile_size);
    let source = tile_code * tile_bytes + y * row_bytes + (x / 8) * 4;
    let bit = 7 - (x & 7);
    for plane in 0..4 {
        let mask = 1 << bit;
        if pen & (1 << plane) != 0 {
            graphics[source + plane] |= mask;
        } else {
            graphics[source + plane] &= !mask;
        }
    }
}

fn set_scroll1_alternate_tile_pen(
    graphics: &mut [u8],
    tile_code: usize,
    x: usize,
    y: usize,
    pen: u8,
) {
    let source = tile_code * 64 + y * 8 + 4;
    let bit = 7 - x;
    for plane in 0..4 {
        let mask = 1 << bit;
        if pen & (1 << plane) != 0 {
            graphics[source + plane] |= mask;
        } else {
            graphics[source + plane] &= !mask;
        }
    }
}

fn tile_storage(tile_size: Cps2TileSize) -> (usize, usize) {
    match tile_size {
        Cps2TileSize::Pixels8 => (64, 8),
        Cps2TileSize::Pixels16 => (128, 8),
        Cps2TileSize::Pixels32 => (512, 16),
    }
}

fn write_word(bytes: &mut [u8], offset: usize, value: u16) {
    bytes[offset..offset + 2].copy_from_slice(&value.to_be_bytes());
}

fn pixel(framebuffer: &[u8], x: usize, y: usize) -> [u8; 4] {
    let offset = (y * CPS2_FRAME_WIDTH + x) * 4;
    framebuffer[offset..offset + 4].try_into().unwrap()
}

#[test]
fn scroll_layer_2_applies_rowscroll_when_enabled() {
    let mut fixture = Fixture::new(128);
    // Draw a pen at (5, 0) of tile 0
    set_tile_pen(&mut fixture.graphics, 0, Cps2TileSize::Pixels16, 5, 0, 1);
    fixture.set_palette(SCROLL_PALETTE_BASE + 1, 0xff00);

    // Map entry for layer 1 (16x16) at column = 4 (64/16), row = 1 (16/16)
    let (column, row) = (4_usize, 1_usize);
    let map_index = (row & 0x0f) + ((column & 0x3f) << 4) + ((row & 0x30) << 6);
    write_word(&mut fixture.gfx_ram, map_index * 4, 0);
    write_word(&mut fixture.gfx_ram, map_index * 4 + 2, 0);

    // Enable layer 1 (mask 0x0002)
    write_word(&mut fixture.cps_b, 0x00, 0x0002);
    // video_control bit 0 enables rowscroll on layer 2 (16x16)
    write_word(&mut fixture.cps_a, 0x22, 0x0001);
    // other_base = 0x0100 -> gfx_ram offset = 0x1_0000
    write_word(&mut fixture.cps_a, 0x08, 0x0100);
    // rowscroll_offset = 0
    write_word(&mut fixture.cps_a, 0x20, 0x0000);

    // For scanline 0, hardware_y = 0 + 16 = 16.
    // Set row 16 delta = 5 pixels in other table (at gfx_ram[0x10000 + 16 * 2]).
    let other_base = 0x1_0000;
    write_word(&mut fixture.gfx_ram, other_base + 16 * 2, 5);

    let mut framebuffer = vec![0; CPS2_FRAMEBUFFER_BYTES];
    Cps2ResearchVideoRenderer::new()
        .render_visible_scanlines(&fixture.views(), &wiring(), 0..1, &mut framebuffer)
        .unwrap();

    // With delta = 5, screen_x = 0 samples world_x = 64 + 5 = 69, fine_x = 5.
    // Since we put the red pen at fine_x = 5, pixel at (0, 0) should be red!
    assert_eq!(pixel(&framebuffer, 0, 0), [255, 0, 0, 255]);

    // When rowscroll is disabled (video_control bit 0 cleared):
    write_word(&mut fixture.cps_a, 0x22, 0x0000);
    let mut unshifted = vec![0; CPS2_FRAMEBUFFER_BYTES];
    Cps2ResearchVideoRenderer::new()
        .render_visible_scanlines(&fixture.views(), &wiring(), 0..1, &mut unshifted)
        .unwrap();
    // Without delta, screen_x = 0 samples fine_x = 0, which has no pen (black backdrop).
    assert_ne!(pixel(&unshifted, 0, 0), [255, 0, 0, 255]);
}
