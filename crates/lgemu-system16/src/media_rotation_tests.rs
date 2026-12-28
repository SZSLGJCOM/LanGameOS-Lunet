//! ROM-free discriminant tests for System 16 / 18 rotation metadata.
//!
//! Before this slice there was no [`System16Rotation`] and no
//! [`System16ProductMedia::display_rotation`], so a TATE layout such as
//! `sonicbom` could not be distinguished from a horizontal set.

use super::{NATIVE_HEIGHT, NATIVE_WIDTH, TATE_LAYOUTS, System16Rotation};
use crate::media::System16ProductMedia;

/// Every layout id currently tabulated in `media_games.rs` / `media_system18.rs`.
const ALL_LAYOUTS: &[&str] = &[
    "afighter",
    "alexkidd",
    "aliensyn",
    "altbeast_i8751",
    "aurail",
    "bayroute",
    "bodyslam",
    "bullet",
    "cotton",
    "ddux",
    "dunkshot",
    "eswat",
    "exctleag",
    "fantzn2x",
    "fantzone",
    "fpoint",
    "goldnaxe_i8751",
    "hwchamp",
    "mjleague",
    "mvp",
    "passsht",
    "quartet",
    "riotcity",
    "ryukyu",
    "sdi",
    "shdancer",
    "shinobi",
    "sjryuko",
    "sonicbom",
    "suprleag",
    "tetris",
    "timescan",
    "toryumon",
    "tturf",
    "ultracin",
    "wb3",
    "wfishing",
    "wrestwar",
];

const YOKO_LAYOUTS: &[&str] = &[
    "alexkidd",
    "aliensyn",
    "altbeast_i8751",
    "aurail",
    "bayroute",
    "bodyslam",
    "bullet",
    "cotton",
    "ddux",
    "dunkshot",
    "eswat",
    "exctleag",
    "fantzn2x",
    "fantzone",
    "fpoint",
    "goldnaxe_i8751",
    "hwchamp",
    "mjleague",
    "mvp",
    "quartet",
    "riotcity",
    "ryukyu",
    "sdi",
    "shdancer",
    "shinobi",
    "sjryuko",
    "suprleag",
    "tetris",
    "toryumon",
    "tturf",
    "ultracin",
    "wb3",
    "wfishing",
];

#[test]
fn tate_sets_use_rot270() {
    for layout in TATE_LAYOUTS {
        let rotation = System16Rotation::for_layout(layout);
        assert_eq!(rotation, System16Rotation::Rot270, "{layout}");
        assert!(rotation.is_vertical());
        assert_eq!(rotation.mame_degrees(), 270);
        assert_eq!(rotation.presented_size(), (NATIVE_HEIGHT, NATIVE_WIDTH));
    }
}

#[test]
fn yoko_sets_use_rot0() {
    for layout in YOKO_LAYOUTS {
        let rotation = System16Rotation::for_layout(layout);
        assert_eq!(rotation, System16Rotation::Rot0, "{layout}");
        assert!(!rotation.is_vertical());
        assert_eq!(rotation.mame_degrees(), 0);
        assert_eq!(rotation.presented_size(), (NATIVE_WIDTH, NATIVE_HEIGHT));
    }
}

#[test]
fn every_tabulated_layout_is_listed_exactly_once_with_a_known_orientation() {
    assert_eq!(TATE_LAYOUTS.len() + YOKO_LAYOUTS.len(), ALL_LAYOUTS.len());
    for layout in ALL_LAYOUTS {
        let in_tate = TATE_LAYOUTS.contains(layout);
        let in_yoko = YOKO_LAYOUTS.contains(layout);
        assert_ne!(in_tate, in_yoko, "{layout} must belong to exactly one list");
        assert!(System16ProductMedia::recognizes_layout(layout), "{layout}");
    }
}

#[test]
fn shinobi_altbeast_goldnaxe_clones_share_the_parent_orientation() {
    assert_eq!(
        System16Rotation::for_layout("shinobi2"),
        System16Rotation::for_layout("shinobi")
    );
    assert_eq!(
        System16Rotation::for_layout("altbeast"),
        System16Rotation::Rot0
    );
    assert_eq!(
        System16Rotation::for_layout("altbeast_i8751"),
        System16Rotation::Rot0
    );
    assert_eq!(
        System16Rotation::for_layout("goldnaxeud"),
        System16Rotation::for_layout("goldnaxe_i8751")
    );
}

#[test]
fn product_media_display_rotation_follows_the_layout_id() {
    let mut media = System16ProductMedia {
        layout_id: "sonicbom".to_string(),
        ..Default::default()
    };
    assert_eq!(media.display_rotation(), System16Rotation::Rot270);
    assert_eq!(media.display_size(), (NATIVE_HEIGHT, NATIVE_WIDTH));

    media.layout_id = "cotton".to_string();
    assert_eq!(media.display_rotation(), System16Rotation::Rot0);
    assert_eq!(media.display_size(), (NATIVE_WIDTH, NATIVE_HEIGHT));
}

#[test]
fn unknown_layout_ids_default_to_horizontal() {
    assert_eq!(
        System16Rotation::for_layout("not-a-system16-set"),
        System16Rotation::Rot0
    );
}
