//! Display-rotation metadata for System 16 / 16A / 16B / 16C and System 18.
//!
//! The video pipeline still emits a native 320x224 raster. Callers use
//! [`System16Rotation`] to present vertical cabinets (`ROT270`) correctly.
//! Orientations are taken from public cabinet / display records (Arcade World,
//! the Museum of the Game System 16B list, ConsoleMods TATE notes, ArcadeRTFM
//! display type): Action Fighter, Time Scanner, Passing Shot, Sonic Boom and
//! Wrestle War are vertical and use a counter-clockwise monitor (presented as
//! 270°). Cotton, Bullet and the remaining sets are horizontal.

use crate::media::System16ProductMedia;

/// Native framebuffer size produced by the System 16 / 18 composers.
const NATIVE_WIDTH: usize = 320;
const NATIVE_HEIGHT: usize = 224;

/// Layout IDs whose cabinets mount the 320x224 raster vertically.
const TATE_LAYOUTS: &[&str] = &["afighter", "passsht", "sonicbom", "timescan", "wrestwar"];

/// Presentation rotation of a System 16 / 18 layout.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum System16Rotation {
    /// Horizontal cabinet; the native 320x224 raster is already upright.
    Rot0,
    /// Clockwise 90° presentation (Hammer Away).
    Rot90,
    /// Counter-clockwise cabinet (270° presentation) used by the TATE sets.
    Rot270,
}

impl System16Rotation {
    /// Degrees a host should rotate the native raster, in the MAME-style
    /// clockwise convention (`0`, `90`, `270`).
    pub const fn mame_degrees(self) -> u16 {
        match self {
            Self::Rot0 => 0,
            Self::Rot90 => 90,
            Self::Rot270 => 270,
        }
    }

    /// True for a vertically mounted cabinet.
    pub const fn is_vertical(self) -> bool {
        !matches!(self, Self::Rot0)
    }

    /// Presented size after applying this rotation.
    pub const fn presented_size(self) -> (usize, usize) {
        match self {
            Self::Rot0 => (NATIVE_WIDTH, NATIVE_HEIGHT),
            Self::Rot90 | Self::Rot270 => (NATIVE_HEIGHT, NATIVE_WIDTH),
        }
    }

    /// Rotation for a product layout id, including `shinobi*` / `altbeast*` /
    /// `goldnaxe*` clone prefixes already recognized by the assembler.
    pub fn for_layout(layout_id: &str) -> Self {
        let lowered = layout_id.to_ascii_lowercase();
        let canonical = System16ProductMedia::parent_zip_stem(&lowered).unwrap_or(&lowered);
        if TATE_LAYOUTS.contains(&canonical) {
            Self::Rot270
        } else {
            Self::Rot0
        }
    }
}

impl System16ProductMedia {
    /// Cabinet presentation rotation for this assembled (or labelled) set.
    pub fn display_rotation(&self) -> System16Rotation {
        System16Rotation::for_layout(&self.layout_id)
    }

    /// Presented width and height after [`Self::display_rotation`].
    pub fn display_size(&self) -> (usize, usize) {
        self.display_rotation().presented_size()
    }
}

#[cfg(test)]
#[path = "media_rotation_tests.rs"]
mod media_rotation_tests;
