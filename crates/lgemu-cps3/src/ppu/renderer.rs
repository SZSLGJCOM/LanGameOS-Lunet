//! Bounded diagnostic rendering of the CPS-3 DMA-latched sprite list.
//!
//! This is intentionally a sprite preview rather than a complete CPS-3 video
//! implementation. It consumes one immutable PPU snapshot, never modifies PPU
//! state, and renders non-alpha 16-by-16 sprite records plus opaque tilemap
//! scanlines (including non-unity per-tile scale when present). Score-screen
//! FG is composited later by `score_overlay`. Sprite/tilemap alpha uses a
//! research palette-index OR blend (oracle: MAME PEN_INDEX_BLEND); palette-fade
//! effects remain explicit report fields; fullscreen CRTC zoom is applied as a
//! research resample at the end of the preview instead of being
//! guessed or silently composited.

use super::Cps3PpuRenderView;

pub const CPS3_SPRITE_PREVIEW_FRAME_WIDTH: usize = 384;
pub const CPS3_SPRITE_PREVIEW_FRAME_HEIGHT: usize = 224;
pub const CPS3_SPRITE_PREVIEW_FRAME_RGBA_BYTES: usize =
    CPS3_SPRITE_PREVIEW_FRAME_WIDTH * CPS3_SPRITE_PREVIEW_FRAME_HEIGHT * 4;
pub const CPS3_SPRITE_PREVIEW_MAX_TILE_INSTANCES: usize = 1_048_576;
pub const CPS3_SPRITE_PREVIEW_MAX_PIXEL_SAMPLES: usize = 4_000_000;

const CPS3_SPRITE_PREVIEW_MAIN_LIST_BYTE_LEN: usize = 0x2000;
const CPS3_SPRITE_RECORD_BYTE_LEN: usize = 16;
const CPS3_CHARACTER_TILE_BYTE_LEN: usize = 16 * 16;
const CPS3_TILE_SIDE_PIXELS: usize = 16;
const CPS3_TILE_DIMENSIONS: [usize; 4] = [8, 1, 2, 4];
const CPS3_TILEMAP_REGISTER_BASE_OFFSET: usize = 0x20;
const CPS3_TILEMAP_REGISTER_BYTE_LEN: usize = 16;
const CPS3_TILEMAP_COUNT: usize = 4;
const CPS3_TILEMAP_COLUMNS: usize = 64;
const CPS3_TILEMAP_ROWS: usize = 64;
/// Character RAM is stored in SH-2 big-endian logical byte order (CPU writes are
/// bus-order bytes; character DMA writes logical addresses). MAME's `[3,2,1,0,..]`
/// gfx layout only compensates for its host little-endian `u32` storage (DMA writes
/// use `addr ^ 3`), so in logical order pixel x is simply byte x.
const CPS3_TILE_X_BYTE_OFFSETS: [usize; CPS3_TILE_SIDE_PIXELS] =
    [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15];

/// Diagnostics from one bounded sprite-preview pass.
///
/// Counts describe the DMA-latched sprite list and the current sprite-RAM data
/// addressed by its tilemap commands. They never prove that a complete game
/// frame or video pipeline is available.
#[derive(
    Clone,
    Copy,
    Debug,
    Default,
    Eq,
    PartialEq,
    langameos_codec::SchemaWrite,
    langameos_codec::SchemaRead,
)]
#[wincode(crate = "langameos_codec::__wincode")]
pub struct Cps3SpritePreviewRenderReport {
    pub main_list_entries: u32,
    pub sprite_entries: u32,
    pub tile_instances_considered: u32,
    pub tile_instances_drawn: u32,
    pub pixel_samples_examined: u32,
    pub opaque_pixels: u32,
    pub alpha_entries_skipped: u32,
    /// Sprite list entries drawn with research index-OR alpha (oracle blend).
    pub alpha_entries_blended: u32,
    /// Pixels written through the research alpha path.
    pub alpha_pixels_blended: u32,
    /// Opaque tiles drawn with per-tile scale other than 1.0 (0x10000).
    /// Research path may sample them; this is not product zoom evidence.
    pub non_unity_sprite_zoom_tiles_drawn: u32,
    /// Fullscreen CRTC zoom was applied at the end of the research preview
    /// (oracle: MAME `fullscreenzoomx/y`, unity `0x40`).
    pub fullscreen_zoom_applied: bool,
    /// Non-unity zoom was detected but left unapplied (should stay false once
    /// the research apply path is healthy).
    pub fullscreen_zoom_non_unity_ignored: bool,
    /// Palette-fade / colour-effect paths are not applied in the preview.
    pub palette_fade_effects_unapplied: bool,
    pub tilemap_entries: u32,
    pub tilemap_entries_disabled: u32,
    pub tilemap_scanlines_drawn: u32,
    pub tilemap_tiles_drawn: u32,
    pub tilemap_alpha_tiles_skipped: u32,
    pub tilemap_alpha_tiles_blended: u32,
    pub tilemap_malformed_reads: u32,
    pub zero_height_entries_skipped: u32,
    pub malformed_main_entries: u32,
    pub unmapped_tiles_skipped: u32,
    pub work_limit_reached: bool,
}

#[derive(Clone, Copy)]
struct TilemapCommand {
    tilemap_index: usize,
    coordinates: u32,
    size: u32,
    gscroll_y: i32,
}

struct TilemapRenderState<'view, 'output> {
    index_buffer: &'output mut [u32],
    view: Cps3PpuRenderView<'view>,
    rendered_tile_instances: &'output mut usize,
    rendered_pixel_samples: &'output mut usize,
    report: &'output mut Cps3SpritePreviewRenderReport,
}

/// Reusable RGBA storage for the bounded CPS-3 sprite preview.
///
/// One renderer instance retains its frame allocation across calls. Its output
/// is valid until the next [`Self::render`] call on that renderer.
#[derive(
    Clone, Debug, Eq, PartialEq, langameos_codec::SchemaWrite, langameos_codec::SchemaRead,
)]
#[wincode(crate = "langameos_codec::__wincode")]
pub struct Cps3SpritePreviewRenderer {
    rgba: Vec<u8>,
    /// Parallel palette-index renderbuffer for research alpha OR-blend.
    /// Length is width*height; values are masked to 0x1ffff on write.
    index_buffer: Vec<u32>,
    last_report: Cps3SpritePreviewRenderReport,
}

impl Default for Cps3SpritePreviewRenderer {
    fn default() -> Self {
        Self::new()
    }
}

impl Cps3SpritePreviewRenderer {
    pub(crate) fn validate_state(&self) -> Result<(), crate::Cps3StateError> {
        crate::state::require(
            self.rgba.len() == CPS3_SPRITE_PREVIEW_FRAME_RGBA_BYTES
                && self.index_buffer.len()
                    == CPS3_SPRITE_PREVIEW_FRAME_WIDTH * CPS3_SPRITE_PREVIEW_FRAME_HEIGHT
                && self.index_buffer.iter().all(|index| *index <= 0x1ffff),
            "renderer buffer dimensions or palette indices",
        )
    }

    pub fn new() -> Self {
        Self {
            rgba: vec![0; CPS3_SPRITE_PREVIEW_FRAME_RGBA_BYTES],
            index_buffer: vec![
                0;
                CPS3_SPRITE_PREVIEW_FRAME_WIDTH * CPS3_SPRITE_PREVIEW_FRAME_HEIGHT
            ],
            last_report: Cps3SpritePreviewRenderReport::default(),
        }
    }

    pub const fn width(&self) -> usize {
        CPS3_SPRITE_PREVIEW_FRAME_WIDTH
    }

    pub const fn height(&self) -> usize {
        CPS3_SPRITE_PREVIEW_FRAME_HEIGHT
    }

    pub fn rgba(&self) -> &[u8] {
        &self.rgba
    }

    /// Mutable research framebuffer for post-preview overlays (SS/FG).
    ///
    /// Not a product compositor entry point — callers must keep research-only
    /// attribution when writing through this aperture.
    pub(crate) fn rgba_mut(&mut self) -> &mut [u8] {
        &mut self.rgba
    }

    pub const fn last_report(&self) -> Cps3SpritePreviewRenderReport {
        self.last_report
    }

    /// Rebuilds the diagnostic preview from one immutable PPU snapshot.
    ///
    /// The preview starts from opaque black. It does not apply CPS-3 palette
    /// effects. Alpha sprites/tilemaps use research index-OR blend and are
    /// counted in the report. Work is capped before any untrusted display
    /// list can cause an unbounded tile expansion.
    pub fn render(&mut self, view: Cps3PpuRenderView<'_>) -> Cps3SpritePreviewRenderReport {
        self.index_buffer.fill(0);
        // Research attribution: palette-fade (MAME set_mame_colours / fadeval)
        // is never applied by this opaque preview path.
        let mut report = Cps3SpritePreviewRenderReport {
            palette_fade_effects_unapplied: true,
            ..Default::default()
        };
        let fullscreen_zoom = read_fullscreen_zoom(view.registers());
        let sprite_list = view.sprite_list();
        let main_entries = (sprite_list
            .len()
            .min(CPS3_SPRITE_PREVIEW_MAIN_LIST_BYTE_LEN)
            / CPS3_SPRITE_RECORD_BYTE_LEN)
            .min(u32::MAX as usize);
        let mut rendered_tile_instances = 0_usize;
        let mut rendered_pixel_samples = 0_usize;

        'main_list: for main_index in 0..main_entries {
            let main_offset = main_index * CPS3_SPRITE_RECORD_BYTE_LEN;
            let Some(descriptor) = read_u32(sprite_list, main_offset) else {
                break;
            };
            if descriptor & 0x8000_0000 != 0 {
                break;
            }
            report.main_list_entries = report.main_list_entries.saturating_add(1);

            let length = ((descriptor >> 16) & 0x01ff) as usize;
            let sublist_start = (descriptor & 0x0000_7fff) as usize * 16;
            let Some(sublist_len) = length.checked_mul(CPS3_SPRITE_RECORD_BYTE_LEN) else {
                report.malformed_main_entries = report.malformed_main_entries.saturating_add(1);
                continue;
            };
            let Some(sublist_end) = sublist_start.checked_add(sublist_len) else {
                report.malformed_main_entries = report.malformed_main_entries.saturating_add(1);
                continue;
            };
            if sublist_end > sprite_list.len() {
                report.malformed_main_entries = report.malformed_main_entries.saturating_add(1);
                continue;
            }

            let Some(main_coordinates) = read_u32(sprite_list, main_offset + 4) else {
                report.malformed_main_entries = report.malformed_main_entries.saturating_add(1);
                continue;
            };
            let Some(main_control) = read_u32(sprite_list, main_offset + 8) else {
                report.malformed_main_entries = report.malformed_main_entries.saturating_add(1);
                continue;
            };
            let gscroll_index = ((descriptor >> 28) & 7) as usize;
            let (gscroll_x, gscroll_y) = gscroll(view.gscroll_buffer(), gscroll_index);
            let main_x = ((main_coordinates >> 16) & 0x03ff) as i32;
            let main_y = (main_coordinates & 0x03ff) as i32;
            let global_bpp_six = main_control & 0x0200_0000 != 0;
            let global_palette = ((main_control >> 16) & 0x01ff) as usize;
            let global_alpha = main_control & 0x0400_0000 != 0;
            let global_flip_y = main_control & 0x0800_0000 != 0;
            let global_flip_x = main_control & 0x1000_0000 != 0;
            let use_global_palette = main_control & 0x2000_0000 != 0;
            let use_global_bpp = main_control & 0x4000_0000 != 0;

            for sprite_index in 0..length {
                let sprite_offset = sublist_start + sprite_index * CPS3_SPRITE_RECORD_BYTE_LEN;
                let Some(attributes) = read_u32(sprite_list, sprite_offset) else {
                    report.malformed_main_entries = report.malformed_main_entries.saturating_add(1);
                    continue;
                };
                let Some(coordinates) = read_u32(sprite_list, sprite_offset + 4) else {
                    report.malformed_main_entries = report.malformed_main_entries.saturating_add(1);
                    continue;
                };
                let Some(size) = read_u32(sprite_list, sprite_offset + 8) else {
                    report.malformed_main_entries = report.malformed_main_entries.saturating_add(1);
                    continue;
                };
                report.sprite_entries = report.sprite_entries.saturating_add(1);

                let y_tiles_code = ((size >> 2) & 3) as usize;
                let x_tiles_code = (size & 3) as usize;
                if y_tiles_code == 0 {
                    report.zero_height_entries_skipped =
                        report.zero_height_entries_skipped.saturating_add(1);
                    continue;
                }
                let entry_blend = global_alpha || attributes & 0x0000_0400 != 0;
                if x_tiles_code == 0 {
                    report.tilemap_entries = report.tilemap_entries.saturating_add(1);
                    let tilemap_index = ((size >> 4) & 3) as usize;
                    let work_limit_reached = {
                        let mut state = TilemapRenderState {
                            index_buffer: &mut self.index_buffer,
                            view,
                            rendered_tile_instances: &mut rendered_tile_instances,
                            rendered_pixel_samples: &mut rendered_pixel_samples,
                            report: &mut report,
                        };
                        draw_tilemap_command(
                            &mut state,
                            TilemapCommand {
                                tilemap_index,
                                coordinates,
                                size,
                                gscroll_y,
                            },
                        )
                    };
                    if work_limit_reached {
                        report.work_limit_reached = true;
                        break 'main_list;
                    }
                    continue;
                }

                if entry_blend {
                    report.alpha_entries_blended = report.alpha_entries_blended.saturating_add(1);
                }

                let tiles_x = CPS3_TILE_DIMENSIONS[x_tiles_code];
                let tiles_y = CPS3_TILE_DIMENSIONS[y_tiles_code];
                let tile_count = tiles_x * tiles_y;
                report.tile_instances_considered = report
                    .tile_instances_considered
                    .saturating_add(tile_count.min(u32::MAX as usize) as u32);
                if rendered_tile_instances.saturating_add(tile_count)
                    > CPS3_SPRITE_PREVIEW_MAX_TILE_INSTANCES
                {
                    report.work_limit_reached = true;
                    break 'main_list;
                }

                let draw_width = ((size >> 16) & 0x7f) + 1;
                let draw_height = ((size >> 24) & 0x7f) + 1;
                let x_increment = fixed_increment(draw_width, tiles_x);
                let y_increment = fixed_increment(draw_height, tiles_y);
                let x_scale = tile_scale(x_increment);
                let y_scale = tile_scale(y_increment);
                let flip_x = (attributes & 0x0000_1000 != 0) ^ global_flip_x;
                let flip_y = (attributes & 0x0000_0800 != 0) ^ global_flip_y;
                let palette = if use_global_palette {
                    global_palette
                } else {
                    (attributes & 0x01ff) as usize
                };
                let bpp_six = if use_global_bpp {
                    global_bpp_six
                } else {
                    attributes & 0x0000_0200 != 0
                };
                let local_x = ((coordinates >> 16) & 0x03ff) as i32;
                let local_y = (coordinates & 0x03ff) as i32;
                let mut sprite_x = local_x;
                let mut sprite_y = local_y + i32::try_from(draw_height / 2).unwrap_or(i32::MAX);
                if flip_x {
                    sprite_x -= i32::try_from(draw_width / 2).unwrap_or(i32::MAX);
                    sprite_x += fixed_to_i32((tiles_x - 1) as u64 * u64::from(x_increment));
                } else {
                    sprite_x += i32::try_from(draw_width / 2).unwrap_or(i32::MAX);
                    sprite_x -= fixed_to_i32(tiles_x as u64 * u64::from(x_increment));
                }
                // Oracle: MAME cps3 screen_update decrements ysize2 before
                // `if (flipy) ypos2 -= (ysize2 * yinc) >> 16`, i.e. (tiles - 1) like flip X.
                if flip_y {
                    sprite_y -= fixed_to_i32((tiles_y - 1) as u64 * u64::from(y_increment));
                }
                let tile_base = ((attributes & 0xfffe_0000) >> 17) as usize;

                for tile_x in 0..tiles_x {
                    let x_delta = fixed_to_i32(tile_x as u64 * u64::from(x_increment));
                    let tile_x_position = if flip_x {
                        main_x + sprite_x - x_delta + gscroll_x + 1
                    } else {
                        main_x + sprite_x + x_delta + gscroll_x + 1
                    };
                    let tile_x_position = signed_10_bit(tile_x_position);

                    for tile_y in 0..tiles_y {
                        let tile_index = tile_x * tiles_y + tile_y;
                        let tile_code = tile_base.saturating_add(tile_index);
                        let y_delta = fixed_to_i32(tile_y as u64 * u64::from(y_increment));
                        let tile_y_position = if flip_y {
                            main_y + sprite_y + y_delta + gscroll_y
                        } else {
                            main_y + sprite_y - y_delta + gscroll_y
                        };
                        let tile_y_position = signed_10_bit(0x03ff - tile_y_position - 17);

                        let draw = TilePreviewDraw {
                            character_ram: view.character_ram(),
                            colour_ram: view.colour_ram(),
                            tile_code,
                            palette,
                            bpp_six,
                            blend: entry_blend,
                            flip_x,
                            flip_y,
                            destination_x: tile_x_position,
                            destination_y: tile_y_position,
                            x_scale,
                            y_scale,
                        };
                        match draw_tile(
                            &mut self.index_buffer,
                            draw,
                            CPS3_SPRITE_PREVIEW_MAX_PIXEL_SAMPLES
                                .saturating_sub(rendered_pixel_samples),
                            &mut report,
                        ) {
                            TilePreviewDrawOutcome::Unmapped => {
                                report.unmapped_tiles_skipped =
                                    report.unmapped_tiles_skipped.saturating_add(1);
                            }
                            TilePreviewDrawOutcome::WorkLimit => {
                                report.work_limit_reached = true;
                                break 'main_list;
                            }
                            TilePreviewDrawOutcome::Drawn { pixel_samples } => {
                                report.tile_instances_drawn =
                                    report.tile_instances_drawn.saturating_add(1);
                                if x_scale != 0x1_0000 || y_scale != 0x1_0000 {
                                    report.non_unity_sprite_zoom_tiles_drawn =
                                        report.non_unity_sprite_zoom_tiles_drawn.saturating_add(1);
                                }
                                report.pixel_samples_examined = report
                                    .pixel_samples_examined
                                    .saturating_add(pixel_samples.min(u32::MAX as usize) as u32);
                                rendered_pixel_samples =
                                    rendered_pixel_samples.saturating_add(pixel_samples);
                            }
                        }
                        rendered_tile_instances = rendered_tile_instances.saturating_add(1);
                    }
                }
            }
        }

        // Oracle: MAME screen_update clears the renderbuffer to index 0 and resolves every
        // pixel through the colour table at the end: undrawn pixels show colour 0 (not black)
        // and blended pixels resolve from their final OR-ed index.
        if fullscreen_zoom_is_active(fullscreen_zoom) {
            apply_research_fullscreen_zoom(
                &mut self.rgba,
                &self.index_buffer,
                view.colour_ram(),
                fullscreen_zoom,
            );
            report.fullscreen_zoom_applied = true;
            report.fullscreen_zoom_non_unity_ignored = false;
        } else {
            resolve_index_buffer(&mut self.rgba, &self.index_buffer, view.colour_ram());
        }

        self.last_report = report;
        report
    }
}

fn read_u32(bytes: &[u8], offset: usize) -> Option<u32> {
    let value: [u8; 4] = bytes.get(offset..offset.checked_add(4)?)?.try_into().ok()?;
    Some(u32::from_be_bytes(value))
}

fn gscroll(bytes: &[u8], index: usize) -> (i32, i32) {
    let value = read_u32(bytes, index.saturating_mul(4)).unwrap_or_default();
    (((value >> 16) & 0x03ff) as i32, (value & 0x03ff) as i32)
}

fn fixed_increment(destination_pixels: u32, tile_count: usize) -> u32 {
    let tile_count = tile_count as u64;
    ((u64::from(destination_pixels) << 16) / tile_count) as u32
}

fn tile_scale(increment: u32) -> u32 {
    let base = increment / CPS3_TILE_SIDE_PIXELS as u32;
    if increment & 0xffff == 0 {
        base
    } else {
        base.saturating_add(0x1000)
    }
}

fn fixed_to_i32(value: u64) -> i32 {
    i32::try_from(value >> 16).unwrap_or(i32::MAX)
}

fn signed_10_bit(value: i32) -> i32 {
    let value = value & 0x03ff;
    if value & 0x0200 != 0 {
        value - 0x0400
    } else {
        value
    }
}

/// Draws the opaque subset of one tilemap command from the DMA-latched list.
///
/// Tilemap layout data itself remains in the current sprite-RAM aperture, so
/// this uses the render view's explicit live-sprite-RAM slice rather than
/// pretending that the list DMA locked the entire aperture.
fn draw_tilemap_command(state: &mut TilemapRenderState<'_, '_>, command: TilemapCommand) -> bool {
    let view = state.view;
    let Some(registers) = tilemap_registers(view.registers(), command.tilemap_index) else {
        state.report.tilemap_malformed_reads =
            state.report.tilemap_malformed_reads.saturating_add(1);
        return false;
    };
    if registers[1] & 0x0000_8000 == 0 {
        state.report.tilemap_entries_disabled =
            state.report.tilemap_entries_disabled.saturating_add(1);
        return false;
    }

    let command_y = (command.coordinates & 0x03ff) as i32;
    let requested_scanlines = ((command.size >> 24) & 0x7f) + 1;
    for scanline in 0..requested_scanlines {
        let raw_line = command_y
            .wrapping_add(command.gscroll_y)
            .wrapping_sub(scanline as i32);
        let drawline = (!raw_line).wrapping_sub(18) & 0x03ff;
        if !(0..CPS3_SPRITE_PREVIEW_FRAME_HEIGHT as i32).contains(&drawline) {
            continue;
        }

        match draw_tilemap_line(state, registers, drawline as usize) {
            TilemapLineDrawOutcome::Complete => {
                state.report.tilemap_scanlines_drawn =
                    state.report.tilemap_scanlines_drawn.saturating_add(1);
            }
            TilemapLineDrawOutcome::WorkLimit => return true,
        }
    }
    false
}

fn tilemap_registers(bytes: &[u8], tilemap_index: usize) -> Option<[u32; 4]> {
    if tilemap_index >= CPS3_TILEMAP_COUNT {
        return None;
    }
    let base = CPS3_TILEMAP_REGISTER_BASE_OFFSET
        .checked_add(tilemap_index.checked_mul(CPS3_TILEMAP_REGISTER_BYTE_LEN)?)?;
    Some([
        read_u32(bytes, base)?,
        read_u32(bytes, base + 4)?,
        read_u32(bytes, base + 8)?,
        read_u32(bytes, base + 12)?,
    ])
}

enum TilemapLineDrawOutcome {
    Complete,
    WorkLimit,
}

fn draw_tilemap_line(
    state: &mut TilemapRenderState<'_, '_>,
    registers: [u32; 4],
    drawline: usize,
) -> TilemapLineDrawOutcome {
    let view = state.view;
    let mut scroll_x = ((registers[0] >> 16) & 0xffff) as usize;
    let mut line = (drawline as u32)
        .wrapping_add(registers[0] & 0xffff)
        .wrapping_add(4)
        & 0x03ff;
    let global_flip_x = registers[1] & 0x0000_0800 != 0;
    if registers[1] & 0x0000_0400 != 0 {
        line ^= 0x03ff;
    }
    let line_base = ((registers[2] >> 24) & 0x7f) as usize * 1024;
    let map_base = ((registers[2] >> 16) & 0x7f) as usize * 1024;
    if registers[1] & 0x0000_4000 != 0 {
        let line_word = line_base.saturating_add(((line + 16) & 0x03ff) as usize);
        let Some(value) = sprite_ram_word(view.sprite_ram(), line_word) else {
            state.report.tilemap_malformed_reads =
                state.report.tilemap_malformed_reads.saturating_add(1);
            return TilemapLineDrawOutcome::Complete;
        };
        scroll_x = scroll_x.wrapping_add(((value >> 16) & 0x03ff) as usize);
    }

    let tile_line = (line as usize / CPS3_TILE_SIDE_PIXELS).saturating_add(1);
    let tile_subline = line as usize % CPS3_TILE_SIDE_PIXELS;
    let xflip_mask = if global_flip_x {
        CPS3_TILEMAP_COLUMNS - 1
    } else {
        0
    };
    let horizontal_tiles = CPS3_SPRITE_PREVIEW_FRAME_WIDTH / CPS3_TILE_SIDE_PIXELS + 1;
    for x in 0..horizontal_tiles {
        let map_column =
            ((x + scroll_x / CPS3_TILE_SIDE_PIXELS) & (CPS3_TILEMAP_COLUMNS - 1)) ^ xflip_mask;
        let map_word = map_base
            .saturating_add((tile_line & (CPS3_TILEMAP_ROWS - 1)) * CPS3_TILEMAP_COLUMNS)
            .saturating_add(map_column);
        let Some(attributes) = sprite_ram_word(view.sprite_ram(), map_word) else {
            state.report.tilemap_malformed_reads =
                state.report.tilemap_malformed_reads.saturating_add(1);
            continue;
        };

        state.report.tile_instances_considered =
            state.report.tile_instances_considered.saturating_add(1);
        if (*state.rendered_tile_instances).saturating_add(1)
            > CPS3_SPRITE_PREVIEW_MAX_TILE_INSTANCES
        {
            return TilemapLineDrawOutcome::WorkLimit;
        }
        *state.rendered_tile_instances = state.rendered_tile_instances.saturating_add(1);

        let tile_blend = attributes & 0x0000_0400 != 0;
        if tile_blend {
            state.report.tilemap_alpha_tiles_blended =
                state.report.tilemap_alpha_tiles_blended.saturating_add(1);
        }
        let tile_code = ((attributes & 0xfffe_0000) >> 17) as usize;
        let palette = (attributes & 0x01ff) as usize;
        let bpp_six = attributes & 0x0000_0200 != 0;
        let flip_x = (attributes & 0x0000_1000 != 0) ^ global_flip_x;
        let flip_y = attributes & 0x0000_0800 != 0;
        let destination_x =
            x as i32 * CPS3_TILE_SIDE_PIXELS as i32 - (scroll_x % CPS3_TILE_SIDE_PIXELS) as i32;
        let available_pixel_samples =
            CPS3_SPRITE_PREVIEW_MAX_PIXEL_SAMPLES.saturating_sub(*state.rendered_pixel_samples);

        match draw_tilemap_scanline(
            &mut *state.index_buffer,
            TilemapScanlineDraw {
                character_ram: view.character_ram(),
                colour_ram: view.colour_ram(),
                tile_code,
                palette,
                bpp_six,
                blend: tile_blend,
                flip_x,
                flip_y,
                destination_x,
                source_y: tile_subline,
                destination_y: drawline,
            },
            available_pixel_samples,
            &mut *state.report,
        ) {
            TilePreviewDrawOutcome::Unmapped => {
                state.report.unmapped_tiles_skipped =
                    state.report.unmapped_tiles_skipped.saturating_add(1);
            }
            TilePreviewDrawOutcome::WorkLimit => return TilemapLineDrawOutcome::WorkLimit,
            TilePreviewDrawOutcome::Drawn { pixel_samples } => {
                state.report.tile_instances_drawn =
                    state.report.tile_instances_drawn.saturating_add(1);
                state.report.tilemap_tiles_drawn =
                    state.report.tilemap_tiles_drawn.saturating_add(1);
                state.report.pixel_samples_examined = state
                    .report
                    .pixel_samples_examined
                    .saturating_add(pixel_samples.min(u32::MAX as usize) as u32);
                *state.rendered_pixel_samples =
                    state.rendered_pixel_samples.saturating_add(pixel_samples);
            }
        }
    }

    TilemapLineDrawOutcome::Complete
}

fn sprite_ram_word(sprite_ram: &[u8], word_offset: usize) -> Option<u32> {
    read_u32(sprite_ram, word_offset.checked_mul(4)?)
}

struct TilePreviewDraw<'a> {
    character_ram: &'a [u8],
    colour_ram: &'a [u8],
    tile_code: usize,
    palette: usize,
    bpp_six: bool,
    /// Research index-OR alpha (oracle PEN_INDEX_BLEND).
    blend: bool,
    flip_x: bool,
    flip_y: bool,
    destination_x: i32,
    destination_y: i32,
    x_scale: u32,
    y_scale: u32,
}

struct TilemapScanlineDraw<'a> {
    character_ram: &'a [u8],
    colour_ram: &'a [u8],
    tile_code: usize,
    palette: usize,
    bpp_six: bool,
    blend: bool,
    flip_x: bool,
    flip_y: bool,
    destination_x: i32,
    source_y: usize,
    destination_y: usize,
}

enum TilePreviewDrawOutcome {
    Unmapped,
    WorkLimit,
    Drawn { pixel_samples: usize },
}

fn draw_tile(
    index_buffer: &mut [u32],
    draw: TilePreviewDraw<'_>,
    available_pixel_samples: usize,
    report: &mut Cps3SpritePreviewRenderReport,
) -> TilePreviewDrawOutcome {
    let Some(tile_base) = draw.tile_code.checked_mul(CPS3_CHARACTER_TILE_BYTE_LEN) else {
        return TilePreviewDrawOutcome::Unmapped;
    };
    let Some(tile_end) = tile_base.checked_add(CPS3_CHARACTER_TILE_BYTE_LEN) else {
        return TilePreviewDrawOutcome::Unmapped;
    };
    if tile_end > draw.character_ram.len() {
        return TilePreviewDrawOutcome::Unmapped;
    }

    let destination_width = scaled_dimension(draw.x_scale);
    let destination_height = scaled_dimension(draw.y_scale);
    if draw.destination_x >= CPS3_SPRITE_PREVIEW_FRAME_WIDTH as i32
        || draw.destination_y >= CPS3_SPRITE_PREVIEW_FRAME_HEIGHT as i32
        || draw.destination_x.saturating_add(destination_width) <= 0
        || draw.destination_y.saturating_add(destination_height) <= 0
    {
        return TilePreviewDrawOutcome::Drawn { pixel_samples: 0 };
    }

    let min_x = draw.destination_x.max(0) as usize;
    let max_x = draw
        .destination_x
        .saturating_add(destination_width)
        .min(CPS3_SPRITE_PREVIEW_FRAME_WIDTH as i32) as usize;
    let min_y = draw.destination_y.max(0) as usize;
    let max_y = draw
        .destination_y
        .saturating_add(destination_height)
        .min(CPS3_SPRITE_PREVIEW_FRAME_HEIGHT as i32) as usize;
    let pixel_samples = (max_x - min_x).saturating_mul(max_y - min_y);
    if pixel_samples > available_pixel_samples {
        return TilePreviewDrawOutcome::WorkLimit;
    }

    let colour_ram_entries = draw.colour_ram.len() / 2;
    let palette_base = palette_index(draw.palette, 0, draw.bpp_six);
    let pen_mask = if draw.bpp_six { 63_usize } else { 255_usize };
    let blend_palette_bit = ((draw.palette as u32) & 1) << 16;
    let (mut acc_y, delta_y) = zoom_stepper(
        min_y as i32 - draw.destination_y,
        destination_height,
        draw.flip_y,
    );
    let (start_acc_x, delta_x) = zoom_stepper(
        min_x as i32 - draw.destination_x,
        destination_width,
        draw.flip_x,
    );
    let mut written_pixels = 0_u32;

    for target_y in min_y..max_y {
        let source_y = zoom_acc_index(acc_y);
        acc_y += delta_y;
        let tile_row_base = tile_base + source_y * CPS3_TILE_SIDE_PIXELS;
        let tile_row = &draw.character_ram[tile_row_base..tile_row_base + CPS3_TILE_SIDE_PIXELS];
        let row_start = target_y * CPS3_SPRITE_PREVIEW_FRAME_WIDTH;
        let row_end = row_start + max_x;
        let Some(row_slots) = index_buffer.get_mut(row_start + min_x..row_end) else {
            continue;
        };
        let mut acc_x = start_acc_x;
        for slot in row_slots.iter_mut() {
            let source_x = zoom_acc_index(acc_x);
            acc_x += delta_x;
            let pen = tile_row[CPS3_TILE_X_BYTE_OFFSETS[source_x]];
            if pen == 0 {
                continue;
            }
            let colour_index = composite_research_index(
                *slot,
                pen,
                draw.bpp_six,
                draw.blend,
                palette_base,
                pen_mask,
                blend_palette_bit,
            );
            *slot = colour_index;
            if (colour_index as usize) < colour_ram_entries {
                written_pixels = written_pixels.saturating_add(1);
            }
        }
    }
    if draw.blend {
        report.alpha_pixels_blended = report.alpha_pixels_blended.saturating_add(written_pixels);
    } else {
        report.opaque_pixels = report.opaque_pixels.saturating_add(written_pixels);
    }
    TilePreviewDrawOutcome::Drawn { pixel_samples }
}

fn draw_tilemap_scanline(
    index_buffer: &mut [u32],
    draw: TilemapScanlineDraw<'_>,
    available_pixel_samples: usize,
    report: &mut Cps3SpritePreviewRenderReport,
) -> TilePreviewDrawOutcome {
    let Some(tile_base) = draw.tile_code.checked_mul(CPS3_CHARACTER_TILE_BYTE_LEN) else {
        return TilePreviewDrawOutcome::Unmapped;
    };
    let Some(tile_end) = tile_base.checked_add(CPS3_CHARACTER_TILE_BYTE_LEN) else {
        return TilePreviewDrawOutcome::Unmapped;
    };
    if tile_end > draw.character_ram.len()
        || draw.source_y >= CPS3_TILE_SIDE_PIXELS
        || draw.destination_y >= CPS3_SPRITE_PREVIEW_FRAME_HEIGHT
    {
        return TilePreviewDrawOutcome::Unmapped;
    }

    let min_x = draw.destination_x.max(0) as usize;
    let max_x = draw
        .destination_x
        .saturating_add(CPS3_TILE_SIDE_PIXELS as i32)
        .min(CPS3_SPRITE_PREVIEW_FRAME_WIDTH as i32) as usize;
    if max_x <= min_x {
        return TilePreviewDrawOutcome::Drawn { pixel_samples: 0 };
    }
    let pixel_samples = max_x - min_x;
    if pixel_samples > available_pixel_samples {
        return TilePreviewDrawOutcome::WorkLimit;
    }

    let source_y = if draw.flip_y {
        CPS3_TILE_SIDE_PIXELS - 1 - draw.source_y
    } else {
        draw.source_y
    };
    let tile_row_base = tile_base + source_y * CPS3_TILE_SIDE_PIXELS;
    let tile_row = &draw.character_ram[tile_row_base..tile_row_base + CPS3_TILE_SIDE_PIXELS];
    let row_start = draw.destination_y * CPS3_SPRITE_PREVIEW_FRAME_WIDTH;
    let Some(row_slots) = index_buffer.get_mut(row_start + min_x..row_start + max_x) else {
        return TilePreviewDrawOutcome::Drawn { pixel_samples };
    };
    let colour_ram_entries = draw.colour_ram.len() / 2;
    let palette_base = palette_index(draw.palette, 0, draw.bpp_six);
    let pen_mask = if draw.bpp_six { 63_usize } else { 255_usize };
    let blend_palette_bit = ((draw.palette as u32) & 1) << 16;
    let start_source_x = (min_x as i32 - draw.destination_x) as usize;
    let mut written_pixels = 0_u32;

    for (offset, slot) in row_slots.iter_mut().enumerate() {
        let unflipped_source_x = start_source_x + offset;
        let source_x = if draw.flip_x {
            CPS3_TILE_SIDE_PIXELS - 1 - unflipped_source_x
        } else {
            unflipped_source_x
        };
        let pen = tile_row[CPS3_TILE_X_BYTE_OFFSETS[source_x]];
        if pen == 0 {
            continue;
        }
        let colour_index = composite_research_index(
            *slot,
            pen,
            draw.bpp_six,
            draw.blend,
            palette_base,
            pen_mask,
            blend_palette_bit,
        );
        *slot = colour_index;
        if (colour_index as usize) < colour_ram_entries {
            written_pixels = written_pixels.saturating_add(1);
        }
    }
    if draw.blend {
        report.alpha_pixels_blended = report.alpha_pixels_blended.saturating_add(written_pixels);
    } else {
        report.opaque_pixels = report.opaque_pixels.saturating_add(written_pixels);
    }
    TilePreviewDrawOutcome::Drawn { pixel_samples }
}

/// Computes one research composite palette index.
///
/// Opaque path stores `pen|palbase` into the index buffer; alpha path ORs
/// blend bits into the existing index (oracle: MAME
/// `CPS3_TRANSPARENCY_PEN_INDEX_BLEND`). Final RGBA lookup runs once per frame
/// in [`resolve_index_buffer`] or [`apply_research_fullscreen_zoom`].
#[inline(always)]
fn composite_research_index(
    dest: u32,
    pen: u8,
    bpp_six: bool,
    blend: bool,
    palette_base: usize,
    pen_mask: usize,
    blend_palette_bit: u32,
) -> u32 {
    if blend {
        let blended = if bpp_six {
            dest | ((u32::from(pen) & 0x0f) << 13)
        } else {
            dest | ((u32::from(pen) & 1) << 15) | blend_palette_bit
        };
        blended & 0x1_ffff
    } else {
        palette_base.saturating_add(usize::from(pen) & pen_mask) as u32 & 0x1_ffff
    }
}

/// Oracle: MAME cps3_drawgfxzoom: sprite_screen_width = (scale * 16 + 0x8000) >> 16 (rounded).
fn scaled_dimension(scale: u32) -> i32 {
    let scaled = (u64::from(scale) * CPS3_TILE_SIDE_PIXELS as u64).saturating_add(0x8000) >> 16;
    i32::try_from(scaled.max(1)).unwrap_or(i32::MAX)
}

/// Precomputes the initial fixed-point accumulator and per-pixel delta for
/// MAME `cps3_drawgfxzoom` stepping, avoiding per-pixel 64-bit division.
#[inline]
fn zoom_stepper(start_offset: i32, destination_dimension: i32, flip: bool) -> (i64, i64) {
    let dim = i64::from(destination_dimension.max(1));
    let step = ((CPS3_TILE_SIDE_PIXELS as i64) << 16) / dim;
    let offset = i64::from(start_offset.max(0));
    if flip {
        ((dim - 1 - offset) * step, -step)
    } else {
        (offset * step, step)
    }
}

#[inline(always)]
fn zoom_acc_index(acc: i64) -> usize {
    usize::try_from(acc.max(0) >> 16)
        .unwrap_or(0)
        .min(CPS3_TILE_SIDE_PIXELS - 1)
}

/// Oracle: MAME cps3_drawgfxzoom stepping: dx = (16 << 16) / screen_dim (truncated);
/// flipped base (screen_dim - 1) * dx stepping by -dx; source pixel = index >> 16.
#[cfg(test)]
fn mame_zoom_source_index(offset: i32, destination_dimension: i32, flip: bool) -> usize {
    let (acc, _) = zoom_stepper(offset, destination_dimension, flip);
    zoom_acc_index(acc)
}

fn palette_index(palette: usize, pen: u8, bpp_six: bool) -> usize {
    let entries = if bpp_six { 64 } else { 256 };
    palette
        .saturating_mul(entries)
        .saturating_add(usize::from(pen) & (entries - 1))
}

/// Research attribution helper: MAME treats fullscreen zoom unity as `0x40`.
/// Registers are write-only retained bytes in the PPU aperture; indices follow
/// the observed CRTC zoom longwords (oracle: `m_ppu_crtc_zoom[3]` / `[7]` low
/// bytes at offsets commonly exercised around `0x40c0060..`).
///
/// This does **not** apply zoom — it only reports that a non-unity value was
/// retained so the research composite ignored it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct FullscreenZoom {
    x: u8,
    y: u8,
}

fn read_fullscreen_zoom(registers: &[u8]) -> FullscreenZoom {
    // Oracle: MAME m_ppu_crtc_zoom at 0x040c0060..=0x040c007f.
    // Unity fullscreen zoom is 0x40. Low byte of big-endian longwords [3]/[7]
    // sits at +3 within each dword.
    const ZOOM_X_LONGWORD: usize = 0x006c;
    const ZOOM_Y_LONGWORD: usize = 0x007c;
    FullscreenZoom {
        x: registers.get(ZOOM_X_LONGWORD + 3).copied().unwrap_or(0),
        y: registers.get(ZOOM_Y_LONGWORD + 3).copied().unwrap_or(0),
    }
}

fn fullscreen_zoom_is_active(zoom: FullscreenZoom) -> bool {
    const UNITY: u8 = 0x40;
    // Unwritten retained bytes are 0; treat that as "no zoom programmed".
    let x_active = zoom.x != 0 && zoom.x != UNITY;
    let y_active = zoom.y != 0 && zoom.y != UNITY;
    x_active || y_active
}

/// Research fullscreen zoom: resample the palette-index buffer into RGBA.
///
/// Matches MAME screen_update copy-with-zoom behaviour at a high level
/// (`fsz = (zoom << 16) / 0x40`, clamp zoom to 0x80). Destination stays
/// 384x224. This is not product CRTC fidelity.
fn apply_research_fullscreen_zoom(
    rgba: &mut [u8],
    index_buffer: &[u32],
    colour_ram: &[u8],
    zoom: FullscreenZoom,
) {
    const UNITY: u8 = 0x40;
    const MAX_ZOOM: u8 = 0x80;
    let zoom_x = if zoom.x == 0 {
        UNITY
    } else {
        zoom.x.min(MAX_ZOOM)
    };
    let zoom_y = if zoom.y == 0 {
        UNITY
    } else {
        zoom.y.min(MAX_ZOOM)
    };
    if zoom_x == UNITY && zoom_y == UNITY {
        resolve_index_buffer(rgba, index_buffer, colour_ram);
        return;
    }

    let fszx = (u32::from(zoom_x) << 16) / u32::from(UNITY);
    let fszy = (u32::from(zoom_y) << 16) / u32::from(UNITY);
    let (pixels, _) = rgba.as_chunks_mut::<4>();
    let mut src_y = 0_u32;
    for dest_y in 0..CPS3_SPRITE_PREVIEW_FRAME_HEIGHT {
        let dst_row = &mut pixels[dest_y * CPS3_SPRITE_PREVIEW_FRAME_WIDTH
            ..(dest_y + 1) * CPS3_SPRITE_PREVIEW_FRAME_WIDTH];
        let src_row = (src_y >> 16) as usize;
        if src_row < CPS3_SPRITE_PREVIEW_FRAME_HEIGHT {
            let src_row_base = src_row * CPS3_SPRITE_PREVIEW_FRAME_WIDTH;
            let mut src_x = 0_u32;
            for pixel in dst_row.iter_mut() {
                let src_col = (src_x >> 16) as usize;
                let rgb = if src_col < CPS3_SPRITE_PREVIEW_FRAME_WIDTH {
                    let index = index_buffer[src_row_base + src_col] & 0x1_ffff;
                    palette_rgb(colour_ram, index as usize).unwrap_or([0, 0, 0])
                } else {
                    [0, 0, 0]
                };
                *pixel = [rgb[0], rgb[1], rgb[2], 0xff];
                src_x = src_x.wrapping_add(fszx);
            }
        } else {
            dst_row.fill([0, 0, 0, 0xff]);
        }
        src_y = src_y.wrapping_add(fszy);
    }
}

fn resolve_index_buffer(rgba: &mut [u8], index_buffer: &[u32], colour_ram: &[u8]) {
    for (pixel, index) in rgba.as_chunks_mut::<4>().0.iter_mut().zip(index_buffer) {
        let rgb = palette_rgb(colour_ram, (*index & 0x1_ffff) as usize).unwrap_or([0, 0, 0]);
        pixel.copy_from_slice(&[rgb[0], rgb[1], rgb[2], 0xff]);
    }
}

/// Expands one CPS-3 15-bit colour word to 8-bit RGB with low-bit replication.
///
/// Each 5-bit channel `v` becomes `(v << 3) | (v >> 2)`, so 0x1F reaches 0xFF.
/// A shift-only expand leaves full-scale channels at 0xF8.
pub(crate) fn expand_rgb555(value: u16) -> [u8; 3] {
    fn channel(component: u16) -> u8 {
        let v = (component & 0x001f) as u8;
        (v << 3) | (v >> 2)
    }
    [channel(value), channel(value >> 5), channel(value >> 10)]
}

fn palette_rgb(colour_ram: &[u8], index: usize) -> Option<[u8; 3]> {
    let offset = index.checked_mul(2)?;
    let value = u16::from_be_bytes([*colour_ram.get(offset)?, *colour_ram.get(offset + 1)?]);
    Some(expand_rgb555(value))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn undrawn_pixels_resolve_colour_zero_like_mame_renderbuffer() {
        let mut sprite_list = vec![0; 0x20_000];
        write_u32(&mut sprite_list, 0, 0x8000_0000);
        let mut colour_ram = vec![0; 0x40_000];
        colour_ram[0..2].copy_from_slice(&0x7fff_u16.to_be_bytes());
        let character_ram = vec![0; 0x80_0000];
        let mut renderer = Cps3SpritePreviewRenderer::new();
        renderer.render(fixture_view(&sprite_list, &colour_ram, &character_ram));
        assert_eq!(&renderer.rgba()[..4], &[255, 255, 255, 255]);
        assert_eq!(
            &renderer.rgba()[renderer.rgba().len() - 4..],
            &[255, 255, 255, 255]
        );
    }

    #[test]
    fn rgb555_low_bit_replication_reaches_full_white_and_channel_boundaries() {
        assert_eq!(expand_rgb555(0x0000), [0, 0, 0]);
        assert_eq!(expand_rgb555(0x7fff), [255, 255, 255]);
        // Bit 15 is unused in the 15-bit word and must not change the result.
        assert_eq!(expand_rgb555(0xffff), [255, 255, 255]);
        assert_eq!(expand_rgb555(0x001f), [255, 0, 0]);
        assert_eq!(expand_rgb555(0x03e0), [0, 255, 0]);
        assert_eq!(expand_rgb555(0x7c00), [0, 0, 255]);
        // These mid values differ from a shift-only `(v << 3)` expand (128 / 32 / 128).
        assert_eq!(expand_rgb555(0x0010), [132, 0, 0]);
        assert_eq!(expand_rgb555(0x0080), [0, 33, 0]);
        assert_eq!(expand_rgb555(0x4000), [0, 0, 132]);
        assert_eq!(palette_rgb(&[0x7f, 0xff], 0), Some([255, 255, 255]));
    }

    #[test]
    fn undrawn_pixels_resolve_mid_grey_channel_with_low_bit_replication() {
        let mut sprite_list = vec![0; 0x20_000];
        write_u32(&mut sprite_list, 0, 0x8000_0000);
        let mut colour_ram = vec![0; 0x40_000];
        colour_ram[0..2].copy_from_slice(&0x0010_u16.to_be_bytes());
        let character_ram = vec![0; 0x80_0000];
        let mut renderer = Cps3SpritePreviewRenderer::new();
        renderer.render(fixture_view(&sprite_list, &colour_ram, &character_ram));
        // Shift-only expansion would publish 128, 0, 0, 255.
        assert_eq!(&renderer.rgba()[..4], &[132, 0, 0, 255]);
        assert_eq!(
            &renderer.rgba()[renderer.rgba().len() - 4..],
            &[132, 0, 0, 255]
        );
    }

    #[test]
    fn sprite_zoom_rounding_and_stepping_follow_mame_drawgfxzoom() {
        // (scale * 16 + 0x8000) >> 16: 16.25 px rounds to 16 (old ceil gave 17).
        assert_eq!(scaled_dimension(0x1_0400), 16);
        assert_eq!(scaled_dimension(0x1_8000), 24);
        assert_eq!(scaled_dimension(0x8000), 8);
        // dx = (16 << 16) / 8 = 2.0
        assert_eq!(mame_zoom_source_index(3, 8, false), 6);
        assert_eq!(mame_zoom_source_index(0, 8, true), 14);
        assert_eq!(mame_zoom_source_index(7, 8, true), 0);
        // dx = 0x10000 * 16 / 24 = 43690 (truncated)
        assert_eq!(mame_zoom_source_index(23, 24, false), 15);
        assert_eq!(mame_zoom_source_index(2, 24, false), 1);
        assert_eq!(mame_zoom_source_index(0, 24, true), 15);
        for dim in 1..=64 {
            for flip in [false, true] {
                let (mut acc, delta) = zoom_stepper(0, dim, flip);
                for offset in 0..dim {
                    assert_eq!(zoom_acc_index(acc), mame_zoom_source_index(offset, dim, flip));
                    acc += delta;
                }
            }
        }
    }
    #[test]
    fn opaque_single_tile_uses_dma_latched_sprite_data_and_cps3_palette_order() {
        let mut sprite_list = vec![0; 0x20_000];
        write_u32(&mut sprite_list, 0, 0x0001_0002);
        write_u32(&mut sprite_list, 4, (7 << 16) | 998);
        write_u32(&mut sprite_list, 16, 0x8000_0000);
        write_u32(&mut sprite_list, 32, 0);
        write_u32(&mut sprite_list, 36, 0);
        write_u32(&mut sprite_list, 40, (15 << 24) | (15 << 16) | (1 << 2) | 1);

        let mut colour_ram = vec![0; 0x40_000];
        colour_ram[2..4].copy_from_slice(&0x001f_u16.to_be_bytes());
        let character_ram = vec![1; 0x80_0000];
        let view = fixture_view(&sprite_list, &colour_ram, &character_ram);
        let mut renderer = Cps3SpritePreviewRenderer::new();

        let report = renderer.render(view);

        assert_eq!(report.main_list_entries, 1);
        assert_eq!(report.sprite_entries, 1);
        assert_eq!(report.tile_instances_drawn, 1);
        assert_eq!(report.opaque_pixels, 16 * 16);
        assert_eq!(&renderer.rgba()[..4], &[255, 0, 0, 255]);
        assert_eq!(renderer.rgba().len(), CPS3_SPRITE_PREVIEW_FRAME_RGBA_BYTES);
    }

    #[test]
    fn sprite_flip_uses_the_cps3_character_byte_order() {
        let mut sprite_list = one_tile_sprite_list();
        write_u32(&mut sprite_list, 32, 0x0000_1000);
        let mut colour_ram = vec![0; 0x40_000];
        colour_ram[2..4].copy_from_slice(&0x001f_u16.to_be_bytes());
        colour_ram[4..6].copy_from_slice(&0x03e0_u16.to_be_bytes());
        let mut character_ram = vec![0; 0x80_0000];
        character_ram[0] = 1;
        character_ram[15] = 2;
        let view = fixture_view(&sprite_list, &colour_ram, &character_ram);
        let mut renderer = Cps3SpritePreviewRenderer::new();

        let report = renderer.render(view);

        assert_eq!(report.opaque_pixels, 2);
        assert_eq!(&renderer.rgba()[..4], &[0, 255, 0, 255]);
        assert_eq!(&renderer.rgba()[15 * 4..16 * 4], &[255, 0, 0, 255]);
    }

    #[test]
    fn alpha_and_malformed_tilemap_records_are_reported_without_fabricating_compositing() {
        let mut alpha_list = one_tile_sprite_list();
        write_u32(&mut alpha_list, 32, 0x0000_0400);
        let mut tilemap_list = one_tile_sprite_list();
        write_u32(&mut tilemap_list, 40, (15 << 24) | (15 << 16) | (1 << 2));
        let mut colour_ram = vec![0; 0x40_000];
        colour_ram[2..4].copy_from_slice(&0x001f_u16.to_be_bytes());
        let character_ram = vec![1; 0x80_0000];
        let mut renderer = Cps3SpritePreviewRenderer::new();

        let alpha_report = renderer.render(fixture_view(&alpha_list, &colour_ram, &character_ram));
        assert_eq!(alpha_report.alpha_entries_blended, 1);
        assert_eq!(alpha_report.alpha_entries_skipped, 0);
        assert!(alpha_report.alpha_pixels_blended > 0 || alpha_report.tile_instances_drawn > 0);
        assert_eq!(&renderer.rgba()[..4], &[0, 0, 0, 255]);

        let tilemap_report =
            renderer.render(fixture_view(&tilemap_list, &colour_ram, &character_ram));
        assert_eq!(tilemap_report.tilemap_entries, 1);
        assert_eq!(tilemap_report.tilemap_malformed_reads, 1);
        assert_eq!(tilemap_report.opaque_pixels, 0);
    }

    #[test]
    fn opaque_tilemap_scanline_uses_live_sprite_ram_and_retained_registers() {
        let mut sprite_list = one_tile_sprite_list();
        write_u32(&mut sprite_list, 36, 0x0000_03ed);
        write_u32(&mut sprite_list, 40, 1 << 2);
        let mut sprite_ram = vec![0; 0x80_000];
        write_u32(&mut sprite_ram, 64 * 4, 0);
        for column in 1..25 {
            write_u32(&mut sprite_ram, (64 + column) * 4, 0x0002_0000);
        }
        let mut registers = [0; 0x80];
        registers[0x24..0x28].copy_from_slice(&0x0000_8000_u32.to_be_bytes());
        let mut colour_ram = vec![0; 0x40_000];
        colour_ram[2..4].copy_from_slice(&0x001f_u16.to_be_bytes());
        let mut character_ram = vec![0; 0x80_0000];
        character_ram[4 * CPS3_TILE_SIDE_PIXELS] = 1;
        let view = fixture_view_with_state(
            &sprite_list,
            &sprite_ram,
            &registers,
            &colour_ram,
            &character_ram,
        );
        let mut renderer = Cps3SpritePreviewRenderer::new();

        let report = renderer.render(view);

        assert_eq!(report.tilemap_entries, 1);
        assert_eq!(report.tilemap_scanlines_drawn, 1);
        assert_eq!(report.tilemap_tiles_drawn, 25);
        assert_eq!(report.opaque_pixels, 1);
        assert_eq!(&renderer.rgba()[..4], &[255, 0, 0, 255]);
    }

    #[test]
    fn malformed_display_list_is_contained_without_a_framebuffer_overrun() {
        let mut sprite_list = vec![0; 0x20_000];
        write_u32(&mut sprite_list, 0, (1 << 16) | 0x7fff);
        write_u32(&mut sprite_list, 16, 0x8000_0000);
        let colour_ram = vec![0; 0x40_000];
        let character_ram = vec![0; 0x80_0000];
        let mut renderer = Cps3SpritePreviewRenderer::new();

        let report = renderer.render(fixture_view(&sprite_list, &colour_ram, &character_ram));

        assert_eq!(report.malformed_main_entries, 1);
        assert_eq!(renderer.rgba().len(), CPS3_SPRITE_PREVIEW_FRAME_RGBA_BYTES);
    }

    #[test]
    fn pixel_sampling_budget_rejects_a_tile_before_mutating_the_framebuffer() {
        let mut colour_ram = vec![0; 0x40_000];
        colour_ram[2..4].copy_from_slice(&0x001f_u16.to_be_bytes());
        let character_ram = vec![1; 0x80_0000];
        let mut report = Cps3SpritePreviewRenderReport::default();
        let mut index_buffer =
            vec![0x5a_u32; CPS3_SPRITE_PREVIEW_FRAME_WIDTH * CPS3_SPRITE_PREVIEW_FRAME_HEIGHT];

        let outcome = draw_tile(
            &mut index_buffer,
            TilePreviewDraw {
                character_ram: &character_ram,
                colour_ram: &colour_ram,
                tile_code: 0,
                palette: 0,
                bpp_six: false,
                blend: false,
                flip_x: false,
                flip_y: false,
                destination_x: 0,
                destination_y: 0,
                x_scale: 0x1_0000,
                y_scale: 0x1_0000,
            },
            255,
            &mut report,
        );

        assert!(matches!(outcome, TilePreviewDrawOutcome::WorkLimit));
        assert!(index_buffer.iter().all(|index| *index == 0x5a));
        assert_eq!(report.opaque_pixels, 0);
    }

    fn one_tile_sprite_list() -> Vec<u8> {
        let mut sprite_list = vec![0; 0x20_000];
        write_u32(&mut sprite_list, 0, 0x0001_0002);
        write_u32(&mut sprite_list, 4, (7 << 16) | 998);
        write_u32(&mut sprite_list, 16, 0x8000_0000);
        write_u32(&mut sprite_list, 32, 0);
        write_u32(&mut sprite_list, 36, 0);
        write_u32(&mut sprite_list, 40, (15 << 24) | (15 << 16) | (1 << 2) | 1);
        sprite_list
    }

    fn fixture_view<'a>(
        sprite_list: &'a [u8],
        colour_ram: &'a [u8],
        character_ram: &'a [u8],
    ) -> Cps3PpuRenderView<'a> {
        fixture_view_with_state(sprite_list, &[], &[], colour_ram, character_ram)
    }

    fn fixture_view_with_state<'a>(
        sprite_list: &'a [u8],
        sprite_ram: &'a [u8],
        registers: &'a [u8],
        colour_ram: &'a [u8],
        character_ram: &'a [u8],
    ) -> Cps3PpuRenderView<'a> {
        Cps3PpuRenderView {
            registers,
            sprite_ram,
            sprite_list,
            colour_ram,
            character_ram,
            gscroll_buffer: &[0; 0x20],
        }
    }

    fn write_u32(bytes: &mut [u8], offset: usize, value: u32) {
        bytes[offset..offset + 4].copy_from_slice(&value.to_be_bytes());
    }

    #[test]
    fn fullscreen_zoom_non_unity_is_applied_from_index_buffer() {
        let sprite_list = one_tile_sprite_list();
        let mut colour_ram = vec![0; 0x40_000];
        // pen/index 1 -> red-ish so resampled pixels stay observable
        colour_ram[2..4].copy_from_slice(&0x001f_u16.to_be_bytes());
        let character_ram = vec![1; 0x80_0000];
        let mut registers = vec![0_u8; 0x80];
        // BE longword at +0x6c: low byte 0x20 => zoom-in on X (fsz = 0.5).
        registers[0x6f] = 0x20;
        let mut renderer = Cps3SpritePreviewRenderer::new();
        let report = renderer.render(fixture_view_with_state(
            &sprite_list,
            &[],
            &registers,
            &colour_ram,
            &character_ram,
        ));
        assert!(report.fullscreen_zoom_applied);
        assert!(!report.fullscreen_zoom_non_unity_ignored);
        assert!(report.palette_fade_effects_unapplied);
        let report_unity = renderer.render(fixture_view(&sprite_list, &colour_ram, &character_ram));
        assert!(!report_unity.fullscreen_zoom_applied);
        assert!(!report_unity.fullscreen_zoom_non_unity_ignored);
    }
}
