//! Source-bound scroll-layer and VBlank-buffered object composition.

use std::ops::Range;

use super::pixel::{
    PaletteCache, gfx_base, palette_color, planar_4bpp_group_lanes, planar_4bpp_pen, read_be16,
};
use super::{
    CPS2_FRAME_HEIGHT, CPS2_FRAME_WIDTH, CPS2_OBJECT_ENTRY_BYTES, CPS2_SPRITE_COORDINATE_SPACE,
    Cps2ResearchLayerPlan, Cps2ResearchVideoError, Cps2ResearchVideoFrameReport,
    Cps2ResearchVideoSegmentReport, Cps2ResearchVideoViews, Cps2ResearchVideoWiring, Cps2TileSize,
    TRANSPARENT_PEN,
};

pub(super) fn compose_frame(
    views: &Cps2ResearchVideoViews<'_>,
    wiring: &Cps2ResearchVideoWiring,
    visible_scanlines: Range<usize>,
    output: &mut [u8],
    layer_priority: &mut [u8],
    object_occupied: &mut [u8],
) -> Result<Cps2ResearchVideoSegmentReport, Cps2ResearchVideoError> {
    let backdrop = palette_color(views, wiring.backdrop_palette_index)?;
    let row_bytes = CPS2_FRAME_WIDTH * 4;
    for screen_y in visible_scanlines.clone() {
        for pixel in output[screen_y * row_bytes..(screen_y + 1) * row_bytes]
            .as_chunks_mut::<4>()
            .0
        {
            pixel.copy_from_slice(&backdrop);
        }
    }

    let latched_object_priority = read_be16(views.frame.latched_output, 4).ok_or(
        Cps2ResearchVideoError::InvalidWiring("latched CPS-2 output omits OBJ_PRI"),
    )?;
    let plan = Cps2ResearchLayerPlan::decode(
        wiring.layer_control_register.read(views),
        latched_object_priority,
    )?;
    let mut report = Cps2ResearchVideoFrameReport {
        active_object_bank: views.frame.active_object_bank,
        ..Cps2ResearchVideoFrameReport::default()
    };
    let mut scroll_layer_mask = 0_u8;
    let mut palette = PaletteCache::new();

    for (priority_slot, layer) in plan.tile_layers.into_iter().enumerate() {
        if layer == 0 {
            continue;
        }
        if render_scroll_layer(
            views,
            wiring,
            usize::from(layer - 1),
            1u8 << priority_slot,
            visible_scanlines.clone(),
            output,
            layer_priority,
            &mut palette,
            &mut report,
        )? {
            scroll_layer_mask |= 1 << (layer - 1);
        }
    }
    render_objects(
        views,
        wiring,
        &plan,
        visible_scanlines,
        output,
        layer_priority,
        object_occupied,
        &mut palette,
        &mut report,
    )?;
    Ok(Cps2ResearchVideoSegmentReport {
        frame: report,
        scroll_layer_mask,
    })
}

#[allow(clippy::too_many_arguments)]
fn render_scroll_layer(
    views: &Cps2ResearchVideoViews<'_>,
    wiring: &Cps2ResearchVideoWiring,
    layer_index: usize,
    priority_bit: u8,
    visible_scanlines: Range<usize>,
    output: &mut [u8],
    layer_priority: &mut [u8],
    palette: &mut PaletteCache,
    report: &mut Cps2ResearchVideoFrameReport,
) -> Result<bool, Cps2ResearchVideoError> {
    let layer = wiring.scroll_layers[layer_index];
    if layer.enabled.is_some_and(|flag| !flag.is_set(views))
        || layer.video_enabled.is_some_and(|flag| !flag.is_set(views))
    {
        return Ok(false);
    }
    report.scroll_layers_rendered = report.scroll_layers_rendered.saturating_add(1);
    let tile_size = layer.tile_size.pixels();
    let tile_shift = tile_size.trailing_zeros();
    let tile_mask = tile_size - 1;
    let map_mask = (tile_size << 6) - 1;
    let map_base = gfx_base(views, wiring, layer.map_base_register, 0x4000)?;
    let scroll_x = usize::from(layer.scroll_x_register.read(views));
    let scroll_y = usize::from(layer.scroll_y_register.read(views));

    let video_control = read_be16(views.cps_a, 0x22).unwrap_or(0);
    let rowscroll_enabled = layer_index == 1 && (video_control & 1 != 0);
    let other_base = (usize::from(read_be16(views.cps_a, 0x08).unwrap_or(0)) * 0x100)
        & !(0x800 - 1)
        & wiring.gfx_address_mask;
    let rowscroll_offset = usize::from(read_be16(views.cps_a, 0x20).unwrap_or(0));

    let mut opaque_pixels = 0_u64;
    for screen_y in visible_scanlines {
        let output_row =
            &mut output[screen_y * CPS2_FRAME_WIDTH * 4..(screen_y + 1) * CPS2_FRAME_WIDTH * 4];
        let priority_row =
            &mut layer_priority[screen_y * CPS2_FRAME_WIDTH..(screen_y + 1) * CPS2_FRAME_WIDTH];
        let hardware_y = screen_y + wiring.viewport_y;
        let line_scroll_x = if rowscroll_enabled {
            let row = (hardware_y + rowscroll_offset) & 0x03ff;
            let delta = read_be16(views.gfx_ram, other_base + row * 2).unwrap_or(0);
            (scroll_x as u16).wrapping_add(delta) as usize
        } else {
            scroll_x
        };
        let world_y = (hardware_y + scroll_y) & map_mask;
        let row = world_y >> tile_shift;
        let fine_y = world_y & tile_mask;
        // One tilemap entry and tile row cover the pixels up to the next tile boundary (the map
        // width is a whole number of tiles, so wrapping also happens there). Per pixel this does
        // the same reads, in the same order, with the same errors as decoding it alone.
        let mut screen_x = 0;
        while screen_x < CPS2_FRAME_WIDTH {
            let world_x = (screen_x + wiring.viewport_x + line_scroll_x) & map_mask;
            let column = world_x >> tile_shift;
            let first_fine_x = world_x & tile_mask;
            let span = (tile_size - first_fine_x).min(CPS2_FRAME_WIDTH - screen_x);
            let map_index = tilemap_index(layer_index, column, row);
            let entry = map_base
                .checked_add(map_index * 4)
                .ok_or(Cps2ResearchVideoError::GfxRamOutOfRange)?;
            let code =
                read_be16(views.gfx_ram, entry).ok_or(Cps2ResearchVideoError::GfxRamOutOfRange)?;
            let attribute = read_be16(views.gfx_ram, entry + 2)
                .ok_or(Cps2ResearchVideoError::GfxRamOutOfRange)?;
            let tile_code = usize::from(code & layer.tile_code_mask)
                .checked_add(layer.tile_code_offset)
                .ok_or(Cps2ResearchVideoError::GraphicsOutOfRange {
                    tile_code: usize::MAX,
                })?;
            let flip_x = attribute & 0x20 != 0;
            let sample_y = if attribute & 0x40 != 0 {
                tile_mask - fine_y
            } else {
                fine_y
            };
            // The CPS Scroll1 alternate 8x8 plane half.
            let plane_offset = if layer.tile_size == Cps2TileSize::Pixels8 && map_index & 0x20 != 0
            {
                4
            } else {
                0
            };
            let palette_base = layer
                .palette_entry_base
                .checked_add(usize::from(attribute & 0x1f) * 16);
            let mut group_lanes: [Option<[u8; 4]>; 4] = [None; 4];
            for offset in 0..span {
                let fine_x = first_fine_x + offset;
                let sample_x = if flip_x { tile_mask - fine_x } else { fine_x };
                let group = sample_x >> 3;
                let lanes = match group_lanes[group] {
                    Some(lanes) => lanes,
                    None => {
                        let lanes = planar_4bpp_group_lanes(
                            views.graphics_rom,
                            tile_code,
                            layer.tile_size,
                            group,
                            sample_y,
                            plane_offset,
                        )?;
                        group_lanes[group] = Some(lanes);
                        lanes
                    }
                };
                let pen = planar_4bpp_pen(lanes, sample_x);
                if pen == TRANSPARENT_PEN {
                    continue;
                }
                let palette_index = palette_base
                    .and_then(|index| index.checked_add(usize::from(pen)))
                    .ok_or(Cps2ResearchVideoError::GfxRamOutOfRange)?;
                let x = screen_x + offset;
                output_row[x * 4..x * 4 + 4].copy_from_slice(&palette.color(views, palette_index)?);
                priority_row[x] |= priority_bit;
                opaque_pixels += 1;
            }
            screen_x += span;
        }
    }
    report.opaque_scroll_pixels = report.opaque_scroll_pixels.saturating_add(opaque_pixels);
    Ok(true)
}

#[allow(clippy::too_many_arguments)]
fn render_objects(
    views: &Cps2ResearchVideoViews<'_>,
    wiring: &Cps2ResearchVideoWiring,
    plan: &Cps2ResearchLayerPlan,
    visible_scanlines: Range<usize>,
    output: &mut [u8],
    layer_priority: &[u8],
    object_occupied: &mut [u8],
    palette: &mut PaletteCache,
    report: &mut Cps2ResearchVideoFrameReport,
) -> Result<(), Cps2ResearchVideoError> {
    let objects = views.frame.buffered_objects;
    let mut entry_count = 0usize;
    for entry_index in 0..wiring.object.maximum_entries {
        let entry = object_entry(objects, entry_index)?;
        if entry.y >= 0x8000 || entry.attribute >= 0xff00 {
            break;
        }
        entry_count += 1;
    }
    report.object_entries_considered = entry_count;

    let output_x = usize::from(read_be16(views.frame.latched_output, 8).ok_or(
        Cps2ResearchVideoError::InvalidWiring("latched CPS-2 output omits OBJ_XOFFS"),
    )?);
    let output_y = usize::from(read_be16(views.frame.latched_output, 10).ok_or(
        Cps2ResearchVideoError::InvalidWiring("latched CPS-2 output omits OBJ_YOFFS"),
    )?);

    for entry_index in (0..entry_count).rev() {
        let entry = object_entry(objects, entry_index)?;
        render_object(
            views,
            wiring,
            plan,
            entry,
            output_x,
            output_y,
            visible_scanlines.clone(),
            output,
            layer_priority,
            object_occupied,
            palette,
            report,
        )?;
    }
    Ok(())
}

#[derive(Debug, Clone, Copy)]
struct ObjectEntry {
    x: u16,
    y: u16,
    code: u16,
    attribute: u16,
}

fn object_entry(objects: &[u8], index: usize) -> Result<ObjectEntry, Cps2ResearchVideoError> {
    let offset = index * CPS2_OBJECT_ENTRY_BYTES;
    let read = |word_offset| {
        read_be16(objects, offset + word_offset).ok_or(Cps2ResearchVideoError::InvalidWiring(
            "object entry crosses its VBlank-buffered RAM view",
        ))
    };
    Ok(ObjectEntry {
        x: read(0)?,
        y: read(2)?,
        code: read(4)?,
        attribute: read(6)?,
    })
}

#[allow(clippy::too_many_arguments)]
fn render_object(
    views: &Cps2ResearchVideoViews<'_>,
    wiring: &Cps2ResearchVideoWiring,
    plan: &Cps2ResearchLayerPlan,
    entry: ObjectEntry,
    output_x: usize,
    output_y: usize,
    visible_scanlines: Range<usize>,
    output: &mut [u8],
    layer_priority: &[u8],
    object_occupied: &mut [u8],
    palette: &mut PaletteCache,
    report: &mut Cps2ResearchVideoFrameReport,
) -> Result<(), Cps2ResearchVideoError> {
    let relative = entry.attribute & 0x80 != 0;
    let object_x = adjusted_object_coordinate(
        usize::from(entry.x & 0x03ff),
        output_x,
        wiring.viewport_x,
        relative,
    );
    let object_y = adjusted_object_coordinate(
        usize::from(entry.y & 0x03ff),
        output_y,
        wiring.viewport_y,
        relative,
    );
    let object_priority = ((entry.x >> 13) & 7) as u8;
    let expanded_root = usize::from(entry.code)
        .checked_add(usize::from(entry.y & 0x6000) << 3)
        .ok_or(Cps2ResearchVideoError::GraphicsOutOfRange {
            tile_code: usize::MAX,
        })?;
    let mapped_root = (expanded_root & wiring.object.tile_code_mask)
        .checked_add(wiring.object.tile_code_offset)
        .ok_or(Cps2ResearchVideoError::GraphicsOutOfRange {
            tile_code: usize::MAX,
        })?;
    let width = usize::from(((entry.attribute >> 8) & 0x0f) + 1);
    let height = usize::from(((entry.attribute >> 12) & 0x0f) + 1);
    let flip_x = entry.attribute & 0x20 != 0;
    let flip_y = entry.attribute & 0x40 != 0;
    for row in 0..height {
        for column in 0..width {
            let tile_code =
                object_tile_code(mapped_root, column, row, width, height, flip_x, flip_y).ok_or(
                    Cps2ResearchVideoError::GraphicsOutOfRange {
                        tile_code: usize::MAX,
                    },
                )?;
            render_object_tile(
                views,
                wiring,
                plan,
                object_x,
                object_y,
                column,
                row,
                tile_code,
                entry.attribute,
                object_priority,
                flip_x,
                flip_y,
                visible_scanlines.clone(),
                output,
                layer_priority,
                object_occupied,
                palette,
                report,
            )?;
        }
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn render_object_tile(
    views: &Cps2ResearchVideoViews<'_>,
    wiring: &Cps2ResearchVideoWiring,
    plan: &Cps2ResearchLayerPlan,
    object_x: usize,
    object_y: usize,
    column: usize,
    row: usize,
    tile_code: usize,
    attribute: u16,
    object_priority: u8,
    flip_x: bool,
    flip_y: bool,
    visible_scanlines: Range<usize>,
    output: &mut [u8],
    layer_priority: &[u8],
    object_occupied: &mut [u8],
    palette: &mut PaletteCache,
    report: &mut Cps2ResearchVideoFrameReport,
) -> Result<(), Cps2ResearchVideoError> {
    let base_x = (object_x + column * 16) & 0x03ff;
    let base_y = (object_y + row * 16) & 0x03ff;
    let palette_base = wiring
        .object
        .palette_entry_base
        .checked_add(usize::from(attribute & 0x1f) * 16);
    for y in 0..16 {
        let hardware_y = (base_y + y) & 0x03ff;
        if !(wiring.viewport_y..wiring.viewport_y + CPS2_FRAME_HEIGHT).contains(&hardware_y) {
            continue;
        }
        let screen_y = hardware_y - wiring.viewport_y;
        if !visible_scanlines.contains(&screen_y) {
            continue;
        }
        let sample_y = if flip_y { 15 - y } else { y };
        let mut group_lanes: [Option<[u8; 4]>; 2] = [None; 2];
        for x in 0..16 {
            let hardware_x = (base_x + x) & 0x03ff;
            if !(wiring.viewport_x..wiring.viewport_x + CPS2_FRAME_WIDTH).contains(&hardware_x) {
                continue;
            }
            let sample_x = if flip_x { 15 - x } else { x };
            let group = sample_x >> 3;
            let lanes = match group_lanes[group] {
                Some(lanes) => lanes,
                None => {
                    let lanes = planar_4bpp_group_lanes(
                        views.graphics_rom,
                        tile_code,
                        Cps2TileSize::Pixels16,
                        group,
                        sample_y,
                        0,
                    )?;
                    group_lanes[group] = Some(lanes);
                    lanes
                }
            };
            let pen = planar_4bpp_pen(lanes, sample_x);
            if pen == TRANSPARENT_PEN {
                continue;
            }
            let screen_x = hardware_x - wiring.viewport_x;
            let destination = screen_y * CPS2_FRAME_WIDTH + screen_x;
            if object_occupied[destination] != 0
                || plan.blocks_object_pixel(object_priority, layer_priority[destination])
            {
                report.priority_blocked_object_pixels =
                    report.priority_blocked_object_pixels.saturating_add(1);
                object_occupied[destination] = 1;
                continue;
            }
            let palette_index = palette_base
                .and_then(|index| index.checked_add(usize::from(pen)))
                .ok_or(Cps2ResearchVideoError::GfxRamOutOfRange)?;
            output[destination * 4..destination * 4 + 4]
                .copy_from_slice(&palette.color(views, palette_index)?);
            object_occupied[destination] = 1;
            report.opaque_object_pixels = report.opaque_object_pixels.saturating_add(1);
        }
    }
    Ok(())
}

fn adjusted_object_coordinate(
    coordinate: usize,
    output_offset: usize,
    visible_start: usize,
    relative: bool,
) -> usize {
    let output_offset = output_offset & (CPS2_SPRITE_COORDINATE_SPACE - 1);
    let relative_offset = if relative { output_offset } else { 0 };
    (coordinate + relative_offset + visible_start + CPS2_SPRITE_COORDINATE_SPACE - output_offset)
        & (CPS2_SPRITE_COORDINATE_SPACE - 1)
}

#[allow(clippy::too_many_arguments)]
fn object_tile_code(
    root: usize,
    column: usize,
    row: usize,
    width: usize,
    height: usize,
    flip_x: bool,
    flip_y: bool,
) -> Option<usize> {
    let tile_column = if flip_x { width - 1 - column } else { column };
    let tile_row = if flip_y { height - 1 - row } else { row };
    if !flip_x && !flip_y {
        let low_nibble = root.checked_add(tile_column)? & 0x0f;
        return (root & !0x0f)
            .checked_add(low_nibble)?
            .checked_add(tile_row.checked_mul(0x10)?);
    }
    root.checked_add(tile_column)?
        .checked_add(tile_row.checked_mul(0x10)?)
}

fn tilemap_index(layer: usize, column: usize, row: usize) -> usize {
    match layer {
        0 => (row & 0x1f) + ((column & 0x3f) << 5) + ((row & 0x20) << 6),
        1 => (row & 0x0f) + ((column & 0x3f) << 4) + ((row & 0x30) << 6),
        2 => (row & 0x07) + ((column & 0x3f) << 3) + ((row & 0x38) << 6),
        _ => unreachable!("validated CPS-2 layer plans contain only scroll layers 1..=3"),
    }
}
