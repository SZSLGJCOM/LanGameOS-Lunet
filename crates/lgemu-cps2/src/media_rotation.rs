//! Display-rotation metadata for CPS-2 product set IDs.
//!
//! The research and product composers still emit a native 384x224 raster.
//! Callers use [`Cps2Rotation`] to present vertical cabinets (`ROT270`)
//! correctly. The framebuffer itself is never rotated here.
//!
//! Orientations follow public cabinet / display records, not shooter genre:
//! - 19XX and Dimahoo (including the crate's `dimahoou` clone) are vertical
//!   cabinets presented at 270° (90° counter-clockwise). Museum of the Game
//!   (MAME display) lists both as "Rotation: 270° Vertical (90° Counter
//!   Clockwise)"; ConsoleMods' Tate list records the same CCW default.
//! - 1944: The Loop Master, Mars Matrix, Giga Wing and Progear are
//!   horizontal-monitor "vertizontal" shooters and stay at 0°. Arcade
//!   Italia lists 1944 as Horizontal; the official Progear manual specifies
//!   a horizontal CRT; contemporary cabinet notes (Aussie Arcade, shmups
//!   discussions) treat Giga Wing and Mars Matrix the same way. Museum of
//!   the Game records no 270° rotation for those four families.
//!
//! This module does not wire the frozen arcade facade; it only publishes
//! crate-local metadata the facade can later consult.

use crate::media::Cps2Media;
use crate::video::{CPS2_FRAME_HEIGHT, CPS2_FRAME_WIDTH};

/// Set IDs in this crate whose cabinets mount the 384x224 raster vertically.
const TATE_SET_IDS: &[&str] = &["19xx", "dimahoo", "dimahoou"];

/// Presentation rotation of a CPS-2 set.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Cps2Rotation {
    /// Horizontal cabinet; the native 384x224 raster is already upright.
    Rot0,
    /// Clockwise 90° presentation. No current set in this crate uses it.
    Rot90,
    /// Counter-clockwise cabinet (270° presentation) used by the TATE sets.
    Rot270,
}

impl Cps2Rotation {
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
            Self::Rot0 => (CPS2_FRAME_WIDTH, CPS2_FRAME_HEIGHT),
            Self::Rot90 | Self::Rot270 => (CPS2_FRAME_HEIGHT, CPS2_FRAME_WIDTH),
        }
    }

    /// Rotation for a CPS-2 physical set id (`19xx`, `dimahoou`, `sfz2al`, …).
    ///
    /// Unknown or not-yet-catalogued identifiers, including unlisted regional
    /// clones, default to [`Cps2Rotation::Rot0`] rather than inventing a
    /// family-prefix rule.
    pub fn for_set_id(set_id: &str) -> Self {
        let lowered = set_id.to_ascii_lowercase();
        if TATE_SET_IDS.iter().any(|id| *id == lowered) {
            Self::Rot270
        } else {
            Self::Rot0
        }
    }
}

impl Cps2Media {
    /// Cabinet presentation rotation for this media's selected set.
    pub fn display_rotation(&self) -> Cps2Rotation {
        Cps2Rotation::for_set_id(self.selected_set_id())
    }

    /// Presented width and height after [`Self::display_rotation`].
    pub fn display_size(&self) -> (usize, usize) {
        self.display_rotation().presented_size()
    }
}

#[cfg(test)]
#[path = "media_rotation_tests.rs"]
mod media_rotation_tests;
