//! ROM-free discriminant tests for Arcade facade display rotation.
//!
//! Before this slice, `Cps2ProductRuntimeBackend` and
//! `System16ProductRuntimeBackend` always returned
//! [`ArcadeDisplayRotation::None`], so a vertical cabinet such as `19xx`,
//! `dimahoo` or `sonicbom` could not be distinguished from a horizontal set.

use lgemu_arcade::{
    arcade_presented_size, board_descriptor, cps2_display_rotation_for_set,
    system16_display_rotation_for_layout,
};
use lgemu_arcade_contract::{ArcadeBoardId, ArcadeDisplayRotation};

#[test]
fn cps2_facade_uses_crate_rotation_metadata() {
    for set_id in ["19xx", "dimahoo", "dimahoou"] {
        assert_eq!(
            cps2_display_rotation_for_set(set_id),
            ArcadeDisplayRotation::CounterClockwise90,
            "{set_id}"
        );
        assert_eq!(
            arcade_presented_size(ArcadeBoardId::CapcomCps2, cps2_display_rotation_for_set(set_id)),
            (224, 384),
            "{set_id}"
        );
    }
    // Horizontal and vertizontal CPS-2 sets stay unrotated.
    for set_id in ["1944", "1944j", "mmatrix", "gigawing", "progeara", "sfz2al", "mvsc"] {
        assert_eq!(
            cps2_display_rotation_for_set(set_id),
            ArcadeDisplayRotation::None,
            "{set_id}"
        );
        assert_eq!(
            arcade_presented_size(ArcadeBoardId::CapcomCps2, cps2_display_rotation_for_set(set_id)),
            (384, 224),
            "{set_id}"
        );
    }
    let video = board_descriptor(ArcadeBoardId::CapcomCps2).video;
    assert_eq!((video.width, video.height), (384, 224));
}

#[test]
fn system16_facade_uses_crate_rotation_metadata() {
    for layout_id in ["sonicbom", "afighter", "timescan", "passsht", "wrestwar"] {
        assert_eq!(
            system16_display_rotation_for_layout(layout_id),
            ArcadeDisplayRotation::CounterClockwise90,
            "{layout_id}"
        );
        assert_eq!(
            arcade_presented_size(
                ArcadeBoardId::SegaSystem16,
                system16_display_rotation_for_layout(layout_id)
            ),
            (224, 320),
            "{layout_id}"
        );
    }
    for layout_id in ["shinobi", "cotton", "goldnaxe_i8751", "altbeast_i8751"] {
        assert_eq!(
            system16_display_rotation_for_layout(layout_id),
            ArcadeDisplayRotation::None,
            "{layout_id}"
        );
        assert_eq!(
            arcade_presented_size(
                ArcadeBoardId::SegaSystem16,
                system16_display_rotation_for_layout(layout_id)
            ),
            (320, 224),
            "{layout_id}"
        );
    }
}
