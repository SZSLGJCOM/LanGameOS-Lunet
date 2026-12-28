//! MAME GAME-line orientation (`ROT0` / `ROT90` / `ROT270`) to presenter
//! rotation: MAME `ROT90` turns the native image 90 degrees clockwise,
//! `ROT270` counter-clockwise.

use lgemu_arcade_contract::ArcadeDisplayRotation;

#[test]
fn mame_rotation_degrees_map_to_presenter_rotation() {
    assert_eq!(ArcadeDisplayRotation::from_mame_rotation_degrees(0), Some(ArcadeDisplayRotation::None));
    assert_eq!(ArcadeDisplayRotation::from_mame_rotation_degrees(90), Some(ArcadeDisplayRotation::Clockwise90));
    assert_eq!(
        ArcadeDisplayRotation::from_mame_rotation_degrees(270),
        Some(ArcadeDisplayRotation::CounterClockwise90)
    );
    // ROT180 / other values have no presenter rotation in this contract.
    assert_eq!(ArcadeDisplayRotation::from_mame_rotation_degrees(180), None);
    assert_eq!(ArcadeDisplayRotation::from_mame_rotation_degrees(45), None);
    assert_ne!(ArcadeDisplayRotation::Clockwise90, ArcadeDisplayRotation::CounterClockwise90);
}
