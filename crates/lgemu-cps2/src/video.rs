//! Isolated CPS-2 video composition.
//!
//! The research component consumes immutable assembled graphics, register, graphics-RAM,
//! dedicated palette-RAM and VBlank-buffered object views. It exposes only source-bound per-set
//! wiring and dynamically decodes CPS-B layer order plus latched CPS-2 OBJ_PRI state. Synthetic
//! fixtures exercise palette, planar decode and bounded raster-range composition without admitting
//! a product board or claiming cycle-exact video timing.

mod compositor;
mod graphics;
mod pixel;
mod profile;
#[cfg(test)]
mod tests;

use std::{fmt, ops::Range};

pub use graphics::{
    CPS2_GRAPHICS_BANK_BYTES, Cps2GraphicsNormalizationError, Cps2NormalizedGraphics,
};
pub use pixel::{decode_cps2_palette_word, decode_planar_4bpp_pixel};
pub use profile::Cps2ResearchLayerPlan;

pub const CPS2_FRAME_WIDTH: usize = 384;
pub const CPS2_FRAME_HEIGHT: usize = 224;
pub const CPS2_FRAMEBUFFER_BYTES: usize = CPS2_FRAME_WIDTH * CPS2_FRAME_HEIGHT * 4;
pub const CPS2_VISIBLE_X_START: usize = 64;
pub const CPS2_VISIBLE_Y_START: usize = 16;

pub(crate) const CPS2_REGISTER_BYTES: usize = 0x40;
pub(crate) const CPS2_GFX_RAM_BYTES: usize = 0x30000;
pub(crate) const CPS2_OBJECT_RAM_BYTES: usize = 0x2000;
pub(crate) const CPS2_OBJECT_ENTRY_BYTES: usize = 8;
pub(crate) const CPS2_PALETTE_ENTRIES: usize = 0x0c00;
pub(crate) const CPS2_PALETTE_RAM_BYTES: usize = CPS2_PALETTE_ENTRIES * 2;
pub(crate) const CPS2_SPRITE_COORDINATE_SPACE: usize = 0x0400;
pub(crate) const TRANSPARENT_PEN: u8 = 0x0f;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cps2ResearchVideoProfile {
    /// The common CPS-A/CPS-B register layout admitted by the strict local archive profile.
    CommonCps2,
    Ddtod,
    NineteenFortyFour,
    NineteenXx,
    Spf2t,
    Qndream,
    Mvsc,
    Ssf2,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Cps2ResearchVideoError {
    InvalidView {
        name: &'static str,
        expected: usize,
        actual: usize,
    },
    EmptyGraphics,
    InvalidFramebuffer {
        expected: usize,
        actual: usize,
    },
    InvalidWiring(&'static str),
    GfxRamOutOfRange,
    GraphicsOutOfRange {
        tile_code: usize,
    },
}

impl fmt::Display for Cps2ResearchVideoError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidView {
                name,
                expected,
                actual,
            } => write!(
                formatter,
                "CPS-2 {name} view has {actual} bytes; expected {expected}"
            ),
            Self::EmptyGraphics => formatter.write_str("CPS-2 graphics ROM view is empty"),
            Self::InvalidFramebuffer { expected, actual } => write!(
                formatter,
                "CPS-2 RGBA framebuffer has {actual} bytes; expected {expected}"
            ),
            Self::InvalidWiring(reason) => {
                write!(formatter, "invalid CPS-2 video wiring: {reason}")
            }
            Self::GfxRamOutOfRange => {
                formatter.write_str("CPS-2 video wiring addresses outside graphics RAM")
            }
            Self::GraphicsOutOfRange { tile_code } => write!(
                formatter,
                "CPS-2 tile code {tile_code:#x} addresses outside the assembled graphics ROM"
            ),
        }
    }
}

impl std::error::Error for Cps2ResearchVideoError {}

/// Immutable views needed to compose one CPS-2 frame.
#[derive(Debug, Clone, Copy)]
pub struct Cps2ResearchVideoViews<'a> {
    pub(crate) graphics_rom: &'a [u8],
    pub(crate) cps_a: &'a [u8],
    pub(crate) cps_b: &'a [u8],
    pub(crate) gfx_ram: &'a [u8],
    pub(crate) palette_ram: &'a [u8],
    pub(crate) frame: Cps2ResearchVideoFrameState<'a>,
}

impl<'a> Cps2ResearchVideoViews<'a> {
    pub fn new(
        graphics_rom: &'a [u8],
        cps_a: &'a [u8],
        cps_b: &'a [u8],
        gfx_ram: &'a [u8],
        palette_ram: &'a [u8],
        frame: Cps2ResearchVideoFrameState<'a>,
    ) -> Result<Self, Cps2ResearchVideoError> {
        if graphics_rom.is_empty() {
            return Err(Cps2ResearchVideoError::EmptyGraphics);
        }
        require_view_len("CPS-A register", cps_a, CPS2_REGISTER_BYTES)?;
        require_view_len("CPS-B register", cps_b, CPS2_REGISTER_BYTES)?;
        require_view_len("graphics RAM", gfx_ram, CPS2_GFX_RAM_BYTES)?;
        require_view_len("palette RAM", palette_ram, CPS2_PALETTE_RAM_BYTES)?;
        Ok(Self {
            graphics_rom,
            cps_a,
            cps_b,
            gfx_ram,
            palette_ram,
            frame,
        })
    }
}

/// VBlank-owned CPS-2 object and output snapshot.
///
/// The bus owns the 0x8040e0 write-port lifecycle. At VBlank it selects one live object bank,
/// copies that bank into a stable buffer, and latches the twelve output bytes. Video never derives
/// this state from CPS-A/CPS-B and never reads a live object bank while rendering. Layer order is
/// decoded dynamically from the frame's immutable CPS-B register view.
#[derive(Debug, Clone, Copy)]
pub struct Cps2ResearchVideoFrameState<'a> {
    pub(crate) active_object_bank: usize,
    pub(crate) latched_output: &'a [u8; 12],
    pub(crate) buffered_objects: &'a [u8],
}

impl<'a> Cps2ResearchVideoFrameState<'a> {
    pub fn new(
        active_object_bank: usize,
        latched_output: &'a [u8; 12],
        buffered_objects: &'a [u8],
    ) -> Result<Self, Cps2ResearchVideoError> {
        if active_object_bank > 1 {
            return Err(Cps2ResearchVideoError::InvalidWiring(
                "active object bank must be zero or one",
            ));
        }
        require_view_len(
            "buffered object RAM",
            buffered_objects,
            CPS2_OBJECT_RAM_BYTES,
        )?;
        Ok(Self {
            active_object_bank,
            latched_output,
            buffered_objects,
        })
    }

    pub const fn active_object_bank(&self) -> usize {
        self.active_object_bank
    }

    pub const fn latched_output(&self) -> &[u8; 12] {
        self.latched_output
    }
}

fn require_view_len(
    name: &'static str,
    view: &[u8],
    expected: usize,
) -> Result<(), Cps2ResearchVideoError> {
    if view.len() != expected {
        return Err(Cps2ResearchVideoError::InvalidView {
            name,
            expected,
            actual: view.len(),
        });
    }
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cps2RegisterFile {
    CpsA,
    CpsB,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cps2RegisterWord {
    pub file: Cps2RegisterFile,
    pub offset: u8,
}

impl Cps2RegisterWord {
    pub(crate) fn validate(self) -> Result<(), Cps2ResearchVideoError> {
        if self.offset & 1 != 0 || usize::from(self.offset) + 1 >= CPS2_REGISTER_BYTES {
            return Err(Cps2ResearchVideoError::InvalidWiring(
                "word registers must be even and fit the 0x40-byte mirror",
            ));
        }
        Ok(())
    }

    pub(crate) fn read(self, views: &Cps2ResearchVideoViews<'_>) -> u16 {
        let registers = match self.file {
            Cps2RegisterFile::CpsA => views.cps_a,
            Cps2RegisterFile::CpsB => views.cps_b,
        };
        pixel::read_be16(registers, usize::from(self.offset)).unwrap_or(0)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cps2RegisterFlag {
    pub register: Cps2RegisterWord,
    pub mask: u16,
    pub active_high: bool,
}

impl Cps2RegisterFlag {
    pub(crate) fn validate(self) -> Result<(), Cps2ResearchVideoError> {
        self.register.validate()?;
        if self.mask == 0 {
            return Err(Cps2ResearchVideoError::InvalidWiring(
                "register flag masks must be non-zero",
            ));
        }
        Ok(())
    }

    pub(crate) fn is_set(self, views: &Cps2ResearchVideoViews<'_>) -> bool {
        (self.register.read(views) & self.mask != 0) == self.active_high
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cps2TileSize {
    Pixels8,
    Pixels16,
    Pixels32,
}

impl Cps2TileSize {
    pub const fn pixels(self) -> usize {
        match self {
            Self::Pixels8 => 8,
            Self::Pixels16 => 16,
            Self::Pixels32 => 32,
        }
    }

    pub(crate) const fn storage(self) -> (usize, usize) {
        match self {
            Self::Pixels8 => (64, 8),
            Self::Pixels16 => (128, 8),
            Self::Pixels32 => (512, 16),
        }
    }
}

/// Explicit scroll-layer wiring. No instance in this module is a product board declaration.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cps2ScrollLayerWiring {
    pub tile_size: Cps2TileSize,
    pub map_base_register: Cps2RegisterWord,
    pub scroll_x_register: Cps2RegisterWord,
    pub scroll_y_register: Cps2RegisterWord,
    pub enabled: Option<Cps2RegisterFlag>,
    pub video_enabled: Option<Cps2RegisterFlag>,
    pub palette_entry_base: usize,
    pub tile_code_mask: u16,
    pub tile_code_offset: usize,
}

/// Object entry decoding applied only to the VBlank-buffered object view.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cps2ObjectWiring {
    pub palette_entry_base: usize,
    pub tile_code_mask: usize,
    pub tile_code_offset: usize,
    pub maximum_entries: usize,
}

/// Caller-owned research wiring used by the isolated compositor.
///
/// This describes address and decode rules only. It is not a complete CPS-2 board renderer and
/// deliberately contains no static layer order or inferred OBJ_PRI state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cps2ResearchVideoWiring {
    pub viewport_x: usize,
    pub viewport_y: usize,
    pub gfx_address_mask: usize,
    pub layer_control_register: Cps2RegisterWord,
    pub backdrop_palette_index: usize,
    pub scroll_layers: [Cps2ScrollLayerWiring; 3],
    pub object: Cps2ObjectWiring,
}

impl Cps2ResearchVideoWiring {
    pub fn validate(&self) -> Result<(), Cps2ResearchVideoError> {
        if self.viewport_x != CPS2_VISIBLE_X_START || self.viewport_y != CPS2_VISIBLE_Y_START {
            return Err(Cps2ResearchVideoError::InvalidWiring(
                "the CPS-2 visible raster must start at raw coordinate 64,16",
            ));
        }
        if self.gfx_address_mask == 0
            || self.object.tile_code_mask == 0
            || self.backdrop_palette_index >= CPS2_PALETTE_ENTRIES
        {
            return Err(Cps2ResearchVideoError::InvalidWiring(
                "graphics masks or backdrop palette index are invalid",
            ));
        }
        self.layer_control_register.validate()?;
        if !(1..=CPS2_OBJECT_RAM_BYTES / CPS2_OBJECT_ENTRY_BYTES)
            .contains(&self.object.maximum_entries)
        {
            return Err(Cps2ResearchVideoError::InvalidWiring(
                "object entry limit is zero or exceeds one RAM bank",
            ));
        }
        for layer in self.scroll_layers {
            layer.map_base_register.validate()?;
            layer.scroll_x_register.validate()?;
            layer.scroll_y_register.validate()?;
            if let Some(enabled) = layer.enabled {
                enabled.validate()?;
            }
            if let Some(enabled) = layer.video_enabled {
                enabled.validate()?;
            }
            if layer.palette_entry_base >= CPS2_PALETTE_ENTRIES {
                return Err(Cps2ResearchVideoError::InvalidWiring(
                    "scroll palette base is outside CPS palette space",
                ));
            }
        }
        if self.object.palette_entry_base >= CPS2_PALETTE_ENTRIES {
            return Err(Cps2ResearchVideoError::InvalidWiring(
                "object palette base is outside CPS palette space",
            ));
        }
        Ok(())
    }
}

/// Returns source-bound research wiring without creating product admission or runtime dispatch.
pub fn verified_research_video_wiring(
    profile: Cps2ResearchVideoProfile,
) -> Result<Cps2ResearchVideoWiring, Cps2ResearchVideoError> {
    match profile {
        Cps2ResearchVideoProfile::CommonCps2 => Ok(profile::common_cps2_research_wiring()),
        Cps2ResearchVideoProfile::Ddtod => Ok(profile::ddtod_research_wiring()),
        Cps2ResearchVideoProfile::NineteenFortyFour => {
            Ok(profile::nineteen_forty_four_research_wiring())
        }
        Cps2ResearchVideoProfile::NineteenXx => Ok(profile::nineteen_xx_research_wiring()),
        Cps2ResearchVideoProfile::Spf2t => Ok(profile::spf2t_research_wiring()),
        Cps2ResearchVideoProfile::Qndream => Ok(profile::qndream_research_wiring()),
        Cps2ResearchVideoProfile::Mvsc => Ok(profile::mvsc_research_wiring()),
        Cps2ResearchVideoProfile::Ssf2 => Ok(profile::ssf2_research_wiring()),
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Cps2ResearchVideoFrameReport {
    pub active_object_bank: usize,
    pub scroll_layers_rendered: u8,
    pub object_entries_considered: usize,
    pub opaque_scroll_pixels: u64,
    pub opaque_object_pixels: u64,
    pub priority_blocked_object_pixels: u64,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Cps2ResearchVideoSegmentReport {
    pub(crate) frame: Cps2ResearchVideoFrameReport,
    pub(crate) scroll_layer_mask: u8,
}

/// Isolated research compositor with reusable scratch and transactional frame publication.
///
/// Per-set register wiring, dynamic layer order and latched OBJ_PRI are research evidence only;
/// this type must not be wired to a product guest framebuffer or described as release-qualified.
#[derive(Debug)]
pub struct Cps2ResearchVideoRenderer {
    output: Vec<u8>,
    object_mask: Vec<u8>,
    object_occupied: Vec<u8>,
}

impl Clone for Cps2ResearchVideoRenderer {
    fn clone(&self) -> Self {
        // Scratch contents are not guest state and every frame clears them before use.
        Self::new()
    }

    /// Same result as `clone` (zeroed buffers) without reallocating them.
    fn clone_from(&mut self, _source: &Self) {
        let Self {
            output,
            object_mask,
            object_occupied,
        } = self;
        output.fill(0);
        object_mask.fill(0);
        object_occupied.fill(0);
    }
}

impl Cps2ResearchVideoRenderer {
    pub fn new() -> Self {
        let pixels = CPS2_FRAME_WIDTH * CPS2_FRAME_HEIGHT;
        Self {
            output: vec![0; CPS2_FRAMEBUFFER_BYTES],
            object_mask: vec![0; pixels],
            object_occupied: vec![0; pixels],
        }
    }

    /// Composes one frame and publishes it only after every source access succeeds.
    pub fn render_frame(
        &mut self,
        views: &Cps2ResearchVideoViews<'_>,
        wiring: &Cps2ResearchVideoWiring,
        framebuffer: &mut [u8],
    ) -> Result<Cps2ResearchVideoFrameReport, Cps2ResearchVideoError> {
        self.render_visible_scanlines(views, wiring, 0..CPS2_FRAME_HEIGHT, framebuffer)
            .map(|segment| segment.frame)
    }

    /// Composes and transactionally publishes one physical visible-scanline range.
    /// The report counts only pixels published by this call, including when
    /// global flip maps the physical range to the opposite logical rows.
    pub(crate) fn render_visible_scanlines(
        &mut self,
        views: &Cps2ResearchVideoViews<'_>,
        wiring: &Cps2ResearchVideoWiring,
        visible_scanlines: Range<usize>,
        framebuffer: &mut [u8],
    ) -> Result<Cps2ResearchVideoSegmentReport, Cps2ResearchVideoError> {
        if framebuffer.len() != CPS2_FRAMEBUFFER_BYTES {
            return Err(Cps2ResearchVideoError::InvalidFramebuffer {
                expected: CPS2_FRAMEBUFFER_BYTES,
                actual: framebuffer.len(),
            });
        }
        if visible_scanlines.start > visible_scanlines.end
            || visible_scanlines.end > CPS2_FRAME_HEIGHT
        {
            return Err(Cps2ResearchVideoError::InvalidWiring(
                "visible scanline range exceeds the CPS-2 framebuffer",
            ));
        }
        wiring.validate()?;
        let globally_flipped =
            pixel::read_be16(views.cps_a, 0x22).is_some_and(|value| value & 0x8000 != 0);
        let source_scanlines = if globally_flipped {
            CPS2_FRAME_HEIGHT - visible_scanlines.end..CPS2_FRAME_HEIGHT - visible_scanlines.start
        } else {
            visible_scanlines.clone()
        };
        // The compositor reads and writes the priority scratch only inside the segment's source
        // rows, so clearing those rows is the same as clearing the whole frame per segment.
        let scratch_rows =
            source_scanlines.start * CPS2_FRAME_WIDTH..source_scanlines.end * CPS2_FRAME_WIDTH;
        self.object_mask[scratch_rows.clone()].fill(0);
        self.object_occupied[scratch_rows].fill(0);
        let report = compositor::compose_frame(
            views,
            wiring,
            source_scanlines,
            &mut self.output,
            &mut self.object_mask,
            &mut self.object_occupied,
        )?;
        if globally_flipped {
            copy_rotated_scanlines(&self.output, framebuffer, visible_scanlines);
        } else {
            let row_bytes = CPS2_FRAME_WIDTH * 4;
            let start = visible_scanlines.start * row_bytes;
            let end = visible_scanlines.end * row_bytes;
            framebuffer[start..end].copy_from_slice(&self.output[start..end]);
        }
        Ok(report)
    }

    #[cfg(test)]
    fn scratch_buffer_identity(&self) -> [usize; 3] {
        [
            self.output.as_ptr() as usize,
            self.object_mask.as_ptr() as usize,
            self.object_occupied.as_ptr() as usize,
        ]
    }
}

fn copy_rotated_scanlines(source: &[u8], destination: &mut [u8], scanlines: Range<usize>) {
    for destination_y in scanlines {
        let source_y = CPS2_FRAME_HEIGHT - 1 - destination_y;
        for destination_x in 0..CPS2_FRAME_WIDTH {
            let source_x = CPS2_FRAME_WIDTH - 1 - destination_x;
            let source_offset = (source_y * CPS2_FRAME_WIDTH + source_x) * 4;
            let destination_offset = (destination_y * CPS2_FRAME_WIDTH + destination_x) * 4;
            destination[destination_offset..destination_offset + 4]
                .copy_from_slice(&source[source_offset..source_offset + 4]);
        }
    }
}

impl Default for Cps2ResearchVideoRenderer {
    fn default() -> Self {
        Self::new()
    }
}
