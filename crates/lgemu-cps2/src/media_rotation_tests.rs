//! ROM-free discriminant tests for CPS-2 rotation metadata.
//!
//! Before this slice there was no [`Cps2Rotation`] and no
//! [`Cps2Media::display_rotation`], so a vertical cabinet such as `19xx`
//! could not be distinguished from a horizontal set. A naive classifier that
//! treated every vertical-scrolling shmup as TATE would also fail the
//! vertizontal assertions for `1944`, `mmatrix`, `gigawing` and `progeara`.

use crate::video::{CPS2_FRAME_HEIGHT, CPS2_FRAME_WIDTH};
use super::{Cps2Rotation, TATE_SET_IDS};

/// Every physical set id currently published by `physical_profile.rs`.
const ALL_SET_IDS: &[&str] = &[
    "1944",
    "1944j",
    "1944u",
    "19xx",
    "armwar",
    "armwaru",
    "avsp",
    "avspj",
    "avspu",
    "batcir",
    "batcira",
    "batcirj",
    "choko",
    "csclub",
    "cybots",
    "ddsom",
    "ddtod",
    "ddtodj",
    "ddtodu",
    "dimahoo",
    "dimahoou",
    "dstlk",
    "dstlka",
    "dstlku",
    "ecofghtr",
    "ecofghtru",
    "gigawing",
    "gigawingh",
    "hsf2",
    "hsf2a",
    "jyangoku",
    "megaman2",
    "mmancp2u",
    "mmatrix",
    "mmatrixj",
    "mpang",
    "msh",
    "mshvsf",
    "mshvsfa",
    "mshvsfu",
    "mvsc",
    "mvscu",
    "nwarr",
    "pfghtj",
    "progeara",
    "pzloop2",
    "qndream",
    "ringdest",
    "ringdesta",
    "ringdesth",
    "sfa",
    "sfa2",
    "sfa3",
    "sfa3u",
    "sfz2al",
    "sgemf",
    "sgemfa",
    "spf2t",
    "ssf2",
    "ssf2t",
    "ssf2ta",
    "ssf2tu",
    "vhunt2",
    "vsav",
    "vsav2",
    "vsava",
    "vsavu",
    "xmcota",
    "xmcotau",
    "xmvsf",
    "xmvsfa",
];

const YOKO_SET_IDS: &[&str] = &[
    "1944",
    "1944j",
    "1944u",
    "armwar",
    "armwaru",
    "avsp",
    "avspj",
    "avspu",
    "batcir",
    "batcira",
    "batcirj",
    "choko",
    "csclub",
    "cybots",
    "ddsom",
    "ddtod",
    "ddtodj",
    "ddtodu",
    "dstlk",
    "dstlka",
    "dstlku",
    "ecofghtr",
    "ecofghtru",
    "gigawing",
    "gigawingh",
    "hsf2",
    "hsf2a",
    "jyangoku",
    "megaman2",
    "mmancp2u",
    "mmatrix",
    "mmatrixj",
    "mpang",
    "msh",
    "mshvsf",
    "mshvsfa",
    "mshvsfu",
    "mvsc",
    "mvscu",
    "nwarr",
    "pfghtj",
    "progeara",
    "pzloop2",
    "qndream",
    "ringdest",
    "ringdesta",
    "ringdesth",
    "sfa",
    "sfa2",
    "sfa3",
    "sfa3u",
    "sfz2al",
    "sgemf",
    "sgemfa",
    "spf2t",
    "ssf2",
    "ssf2t",
    "ssf2ta",
    "ssf2tu",
    "vhunt2",
    "vsav",
    "vsav2",
    "vsava",
    "vsavu",
    "xmcota",
    "xmcotau",
    "xmvsf",
    "xmvsfa",
];

#[test]
fn tate_sets_use_rot270() {
    assert_eq!(TATE_SET_IDS, &["19xx", "dimahoo", "dimahoou"] as &[&str]);
    for set_id in TATE_SET_IDS {
        let rotation = Cps2Rotation::for_set_id(set_id);
        assert_eq!(rotation, Cps2Rotation::Rot270, "{set_id}");
        assert!(rotation.is_vertical());
        assert_eq!(rotation.mame_degrees(), 270);
        assert_eq!(
            rotation.presented_size(),
            (CPS2_FRAME_HEIGHT, CPS2_FRAME_WIDTH)
        );
    }
}

#[test]
fn vertizontal_shmups_stay_rot0() {
    // Genre is vertical-scrolling; the cabinet monitor is horizontal.
    for set_id in [
        "1944",
        "1944j",
        "1944u",
        "mmatrix",
        "mmatrixj",
        "gigawing",
        "gigawingh",
        "progeara",
    ] {
        let rotation = Cps2Rotation::for_set_id(set_id);
        assert_eq!(rotation, Cps2Rotation::Rot0, "{set_id}");
        assert!(!rotation.is_vertical());
        assert_eq!(rotation.mame_degrees(), 0);
        assert_eq!(
            rotation.presented_size(),
            (CPS2_FRAME_WIDTH, CPS2_FRAME_HEIGHT)
        );
    }
}

#[test]
fn product_set_ids_are_fully_classified() {
    assert_eq!(ALL_SET_IDS.len(), 71);
    assert_eq!(TATE_SET_IDS.len() + YOKO_SET_IDS.len(), ALL_SET_IDS.len());
    for set_id in ALL_SET_IDS {
        assert_eq!(
            *set_id,
            set_id.to_ascii_lowercase(),
            "catalog ids are lowercase"
        );
        let expected = if TATE_SET_IDS.contains(set_id) {
            Cps2Rotation::Rot270
        } else {
            assert!(
                YOKO_SET_IDS.contains(set_id),
                "{set_id} missing from the yoko table"
            );
            Cps2Rotation::Rot0
        };
        assert_eq!(Cps2Rotation::for_set_id(set_id), expected, "{set_id}");
    }
    // No duplicates in the catalog or the partition tables.
    fn unique(ids: &[&str]) -> bool {
        let mut seen = ids.to_vec();
        seen.sort_unstable();
        seen.dedup();
        seen.len() == ids.len()
    }
    assert!(unique(ALL_SET_IDS));
    assert!(unique(TATE_SET_IDS));
    assert!(unique(YOKO_SET_IDS));
}

#[test]
fn unknown_or_unlisted_set_ids_default_to_rot0() {
    for set_id in ["", "sf2", "19xxj", "gmahou", "19XX", "DIMAHOO", "not-registered"] {
        // Case folding still recognizes catalogued TATE ids; everything else
        // (including unlisted 19xx / Dimahoo clones) stays horizontal.
        let expected = if set_id.eq_ignore_ascii_case("19xx")
            || set_id.eq_ignore_ascii_case("dimahoo")
        {
            Cps2Rotation::Rot270
        } else {
            Cps2Rotation::Rot0
        };
        assert_eq!(Cps2Rotation::for_set_id(set_id), expected, "{set_id}");
    }
}

#[test]
fn rot90_is_defined_but_unused_by_the_catalog() {
    assert_eq!(Cps2Rotation::Rot90.mame_degrees(), 90);
    assert!(Cps2Rotation::Rot90.is_vertical());
    assert_eq!(
        Cps2Rotation::Rot90.presented_size(),
        (CPS2_FRAME_HEIGHT, CPS2_FRAME_WIDTH)
    );
    assert!(ALL_SET_IDS
        .iter()
        .all(|id| Cps2Rotation::for_set_id(id) != Cps2Rotation::Rot90));
}
