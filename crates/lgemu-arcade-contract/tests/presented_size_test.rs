//! Presented size of a board-native framebuffer after presenter rotation.

use lgemu_arcade_contract::ArcadeDisplayRotation;

#[test]
fn presented_size_swaps_axes_for_vertical_cabinets() {
    assert_eq!(
        ArcadeDisplayRotation::None.presented_size(384, 224),
        (384, 224)
    );
    assert_eq!(
        ArcadeDisplayRotation::Clockwise90.presented_size(384, 224),
        (224, 384)
    );
    assert_eq!(
        ArcadeDisplayRotation::CounterClockwise90.presented_size(384, 224),
        (224, 384)
    );
    assert_eq!(
        ArcadeDisplayRotation::CounterClockwise90.presented_size(320, 224),
        (224, 320)
    );
}
