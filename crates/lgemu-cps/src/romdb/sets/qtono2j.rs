//! Exact `qtono2j` media layout transcribed from MAME `cps1.cpp` ROM_START facts (member names,
//! sizes, CRC32/SHA-1 and physical load spans) under the per-title authorization recorded in
//! `crates/lgemu-cps/REFERENCE.md`. Board wiring is declared in the layout profile below.
//! The quiz panel's fourth answer button is wired to IN1 bit 7 / bit 15; the panel has no joystick.

use super::super::{
    CPS1_12MHZ_CLOCK_PROFILE, CPS1_TWO_PLAYER_QUIZ_FOUR_BUTTON_INPUT, CpsArchiveMemberScope,
    CpsAudioBoardProfile, CpsDisplayRotation, CpsEepromProfile, CpsLayout,
    CpsOptionalPeripheralProfile, CpsProtectionProfile, CpsRuntimeProfile, CpsVideoProfile,
    LoadSpan, RegionSpec, RomFileSpec, RomRegion,
};

const REGIONS: &[RegionSpec] = &[
    RegionSpec {
        region: RomRegion::Program,
        len: 0x400000,
        fill: 0x0,
    },
    RegionSpec {
        region: RomRegion::Gfx,
        len: 0x400000,
        fill: 0x0,
    },
    RegionSpec {
        region: RomRegion::AudioCpu,
        len: 0x18000,
        fill: 0x0,
    },
    RegionSpec {
        region: RomRegion::Oki,
        len: 0x40000,
        fill: 0x0,
    },
];

const FILES: &[RomFileSpec] = &[
    RomFileSpec {
        name: "tn2j_30.11e",
        len: 0x20000,
        crc32: 0x9226eb5e,
        sha1: Some("91649974f9652caed90eb28ec6caf4fe61f5d279"),
        loads: &[LoadSpan {
            region: RomRegion::Program,
            source_offset: 0x0,
            target_offset: 0x0,
            len: 0x20000,
            group: 1,
            stride: 2,
            reverse_group: false,
        }],
    },
    RomFileSpec {
        name: "tn2j_37.11f",
        len: 0x20000,
        crc32: 0xd1d30da1,
        sha1: Some("7ca1695ed804b5860d4c15964cdbb922db3918ee"),
        loads: &[LoadSpan {
            region: RomRegion::Program,
            source_offset: 0x0,
            target_offset: 0x1,
            len: 0x20000,
            group: 1,
            stride: 2,
            reverse_group: false,
        }],
    },
    RomFileSpec {
        name: "tn2j_31.12e",
        len: 0x20000,
        crc32: 0x015e6a8a,
        sha1: Some("0835bec4867438a167bd01e3550090c88e7ae779"),
        loads: &[LoadSpan {
            region: RomRegion::Program,
            source_offset: 0x0,
            target_offset: 0x40000,
            len: 0x20000,
            group: 1,
            stride: 2,
            reverse_group: false,
        }],
    },
    RomFileSpec {
        name: "tn2j_38.12f",
        len: 0x20000,
        crc32: 0x1f139bcc,
        sha1: Some("ee907f1bfef1a887e2c768648fe811e0733eddf7"),
        loads: &[LoadSpan {
            region: RomRegion::Program,
            source_offset: 0x0,
            target_offset: 0x40001,
            len: 0x20000,
            group: 1,
            stride: 2,
            reverse_group: false,
        }],
    },
    RomFileSpec {
        name: "tn2j_28.9e",
        len: 0x20000,
        crc32: 0x86d27f71,
        sha1: Some("89d6d18e05deaaa1ac7deb70ca03d051d2fde472"),
        loads: &[LoadSpan {
            region: RomRegion::Program,
            source_offset: 0x0,
            target_offset: 0x80000,
            len: 0x20000,
            group: 1,
            stride: 2,
            reverse_group: false,
        }],
    },
    RomFileSpec {
        name: "tn2j_35.9f",
        len: 0x20000,
        crc32: 0x7a1ab87d,
        sha1: Some("f1729a8c0c82cf42f60644a7796dc8a39bf7c6fa"),
        loads: &[LoadSpan {
            region: RomRegion::Program,
            source_offset: 0x0,
            target_offset: 0x80001,
            len: 0x20000,
            group: 1,
            stride: 2,
            reverse_group: false,
        }],
    },
    RomFileSpec {
        name: "tn2j_29.10e",
        len: 0x20000,
        crc32: 0x9c384e99,
        sha1: Some("3d3961f625ccc4776531eff50fc1b4bee062370e"),
        loads: &[LoadSpan {
            region: RomRegion::Program,
            source_offset: 0x0,
            target_offset: 0xc0000,
            len: 0x20000,
            group: 1,
            stride: 2,
            reverse_group: false,
        }],
    },
    RomFileSpec {
        name: "tn2j_36.10f",
        len: 0x20000,
        crc32: 0x4c4b2a0a,
        sha1: Some("9a25fcfb9358ea42d9bc662df2cafea08febb411"),
        loads: &[LoadSpan {
            region: RomRegion::Program,
            source_offset: 0x0,
            target_offset: 0xc0001,
            len: 0x20000,
            group: 1,
            stride: 2,
            reverse_group: false,
        }],
    },
    RomFileSpec {
        name: "tn2-02m.4a",
        len: 0x80000,
        crc32: 0xf2016a34,
        sha1: Some("3862960fa14742547f6a6deacf0b9f409d08fee8"),
        loads: &[LoadSpan {
            region: RomRegion::Gfx,
            source_offset: 0x0,
            target_offset: 0x0,
            len: 0x80000,
            group: 2,
            stride: 8,
            reverse_group: false,
        }],
    },
    RomFileSpec {
        name: "tn2-04m.6a",
        len: 0x80000,
        crc32: 0x094e0fb1,
        sha1: Some("7c9a9a7d03e226109002dd389c872e3d4be43287"),
        loads: &[LoadSpan {
            region: RomRegion::Gfx,
            source_offset: 0x0,
            target_offset: 0x2,
            len: 0x80000,
            group: 2,
            stride: 8,
            reverse_group: false,
        }],
    },
    RomFileSpec {
        name: "tn2-01m.3a",
        len: 0x80000,
        crc32: 0xcb950cf9,
        sha1: Some("8337a500141c1aec82b6636ad79ecafbdbebd691"),
        loads: &[LoadSpan {
            region: RomRegion::Gfx,
            source_offset: 0x0,
            target_offset: 0x4,
            len: 0x80000,
            group: 2,
            stride: 8,
            reverse_group: false,
        }],
    },
    RomFileSpec {
        name: "tn2-03m.5a",
        len: 0x80000,
        crc32: 0x18a5bf59,
        sha1: Some("afbfcb28c40551747bb5276aac2b9c15a24328e1"),
        loads: &[LoadSpan {
            region: RomRegion::Gfx,
            source_offset: 0x0,
            target_offset: 0x6,
            len: 0x80000,
            group: 2,
            stride: 8,
            reverse_group: false,
        }],
    },
    RomFileSpec {
        name: "tn2-11m.4c",
        len: 0x80000,
        crc32: 0xd0edd30b,
        sha1: Some("a76d7f134f9e52f79a485402d17dcc7a1fe99f29"),
        loads: &[LoadSpan {
            region: RomRegion::Gfx,
            source_offset: 0x0,
            target_offset: 0x200000,
            len: 0x80000,
            group: 2,
            stride: 8,
            reverse_group: false,
        }],
    },
    RomFileSpec {
        name: "tn2-13m.6c",
        len: 0x80000,
        crc32: 0x426621c3,
        sha1: Some("89156bc9d585f546cd619db419dd1f4d9871d930"),
        loads: &[LoadSpan {
            region: RomRegion::Gfx,
            source_offset: 0x0,
            target_offset: 0x200002,
            len: 0x80000,
            group: 2,
            stride: 8,
            reverse_group: false,
        }],
    },
    RomFileSpec {
        name: "tn2-10m.3c",
        len: 0x80000,
        crc32: 0xa34ece70,
        sha1: Some("15864d6b280f624245add8a611f1699da570392b"),
        loads: &[LoadSpan {
            region: RomRegion::Gfx,
            source_offset: 0x0,
            target_offset: 0x200004,
            len: 0x80000,
            group: 2,
            stride: 8,
            reverse_group: false,
        }],
    },
    RomFileSpec {
        name: "tn2-12m.5c",
        len: 0x80000,
        crc32: 0xe04ff2f4,
        sha1: Some("774c19909a2ae2c691f5d3f15b6e19cc94baf799"),
        loads: &[LoadSpan {
            region: RomRegion::Gfx,
            source_offset: 0x0,
            target_offset: 0x200006,
            len: 0x80000,
            group: 2,
            stride: 8,
            reverse_group: false,
        }],
    },
    RomFileSpec {
        name: "tn2j_09.12a",
        len: 0x10000,
        crc32: 0xe464b969,
        sha1: Some("18a0b9fd3a1eb4d1364b0e8601cd49a9574406c8"),
        loads: &[
            LoadSpan {
                region: RomRegion::AudioCpu,
                source_offset: 0x0,
                target_offset: 0x0,
                len: 0x8000,
                group: 1,
                stride: 1,
                reverse_group: false,
            },
            LoadSpan {
                region: RomRegion::AudioCpu,
                source_offset: 0x8000,
                target_offset: 0x10000,
                len: 0x8000,
                group: 1,
                stride: 1,
                reverse_group: false,
            },
        ],
    },
    RomFileSpec {
        name: "tn2j_18.11c",
        len: 0x20000,
        crc32: 0xa40bf9a7,
        sha1: Some("07cb1076262a281e31a621cbcc10be0cae883175"),
        loads: &[LoadSpan {
            region: RomRegion::Oki,
            source_offset: 0x0,
            target_offset: 0x0,
            len: 0x20000,
            group: 1,
            stride: 1,
            reverse_group: false,
        }],
    },
    RomFileSpec {
        name: "tn2j_19.12c",
        len: 0x20000,
        crc32: 0x5b3b931e,
        sha1: Some("cf28891f84814cbfaa3adaade8bb08b1e0546a3d"),
        loads: &[LoadSpan {
            region: RomRegion::Oki,
            source_offset: 0x0,
            target_offset: 0x20000,
            len: 0x20000,
            group: 1,
            stride: 1,
            reverse_group: false,
        }],
    },
];

pub const QTONO2J_LAYOUT: CpsLayout = CpsLayout {
    id: "qtono2j",
    title: "Quiz Tonosama no Yabou 2: Zenkoku-ban (Japan 950123)",
    parent: None,
    board: "CPS-B-21/TN2292",
    member_scope: CpsArchiveMemberScope::RootExact,
    runtime_profile: CpsRuntimeProfile {
        clocks: CPS1_12MHZ_CLOCK_PROFILE,
        input: CPS1_TWO_PLAYER_QUIZ_FOUR_BUTTON_INPUT,
        audio_board: CpsAudioBoardProfile::Ym2151Msm6295,
        eeprom: CpsEepromProfile::NotPresent,
        protection: CpsProtectionProfile::MameCpsBTable,
        optional_peripherals: CpsOptionalPeripheralProfile::None,
        video: CpsVideoProfile::CpsB21DefTn2292,
        display_rotation: CpsDisplayRotation::None,
        dip_switches: [0xff, 0xfc, 0xdf],
    },
    regions: REGIONS,
    files: FILES,
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_manifest_is_complete_and_supported() {
        assert_eq!(QTONO2J_LAYOUT.files.len(), 19);
        assert!(QTONO2J_LAYOUT.files.iter().all(|file| file.sha1.is_some()));
        assert!(
            QTONO2J_LAYOUT
                .runtime_profile
                .is_supported_by_current_core()
        );
        let names: Vec<String> = QTONO2J_LAYOUT
            .files
            .iter()
            .map(|file| file.name.to_owned())
            .collect();
        assert_eq!(
            crate::romdb::match_layout_inventory(&names).map(|layout| layout.id),
            Some("qtono2j")
        );
    }
}
