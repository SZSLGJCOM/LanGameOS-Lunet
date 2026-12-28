//! Exact `qad` media layout transcribed from MAME `cps1.cpp` ROM_START facts (member names,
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
        len: 0x200000,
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
        name: "qdu_36a.12f",
        len: 0x20000,
        crc32: 0xde9c24a0,
        sha1: Some("458962943e8d97d1f4e5a15ac1c8d3bcaa32918b"),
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
        name: "qdu_42a.12h",
        len: 0x20000,
        crc32: 0xcfe36f0c,
        sha1: Some("370a47461b2dbb7807f547f5b4b33296572c5d78"),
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
        name: "qdu_37a.13f",
        len: 0x20000,
        crc32: 0x10d22320,
        sha1: Some("73b2876d5447f50a850c466789d9297269f732d6"),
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
        name: "qdu_43a.13h",
        len: 0x20000,
        crc32: 0x15e6beb9,
        sha1: Some("68d11e9bdd82775060281c5880f249e3515dc235"),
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
        name: "qd_09.4b",
        len: 0x20000,
        crc32: 0x8c3f9f44,
        sha1: Some("b5ab20515b7f3e7db023be42d4c7ed1941b37d9b"),
        loads: &[LoadSpan {
            region: RomRegion::Gfx,
            source_offset: 0x0,
            target_offset: 0x0,
            len: 0x20000,
            group: 1,
            stride: 8,
            reverse_group: false,
        }],
    },
    RomFileSpec {
        name: "qd_01.4a",
        len: 0x20000,
        crc32: 0xf688cf8f,
        sha1: Some("1b20095e536a24406513715cded249c9be1aa1d2"),
        loads: &[LoadSpan {
            region: RomRegion::Gfx,
            source_offset: 0x0,
            target_offset: 0x1,
            len: 0x20000,
            group: 1,
            stride: 8,
            reverse_group: false,
        }],
    },
    RomFileSpec {
        name: "qd_13.9b",
        len: 0x20000,
        crc32: 0xafbd551b,
        sha1: Some("02e2f12196c542a004325689bda8949213ef0333"),
        loads: &[LoadSpan {
            region: RomRegion::Gfx,
            source_offset: 0x0,
            target_offset: 0x2,
            len: 0x20000,
            group: 1,
            stride: 8,
            reverse_group: false,
        }],
    },
    RomFileSpec {
        name: "qd_05.9a",
        len: 0x20000,
        crc32: 0xc3db0910,
        sha1: Some("cf3aa3d3b64031dea92a80e5650151315cf871bf"),
        loads: &[LoadSpan {
            region: RomRegion::Gfx,
            source_offset: 0x0,
            target_offset: 0x3,
            len: 0x20000,
            group: 1,
            stride: 8,
            reverse_group: false,
        }],
    },
    RomFileSpec {
        name: "qd_24.5e",
        len: 0x20000,
        crc32: 0x2f1bd0ec,
        sha1: Some("017e0dc521bf402c700775ee06cbc124f7ce0e3f"),
        loads: &[LoadSpan {
            region: RomRegion::Gfx,
            source_offset: 0x0,
            target_offset: 0x4,
            len: 0x20000,
            group: 1,
            stride: 8,
            reverse_group: false,
        }],
    },
    RomFileSpec {
        name: "qd_17.5c",
        len: 0x20000,
        crc32: 0xa812f9e2,
        sha1: Some("9b7ceb347fbe00c40338b97ee6e8e4d1db9e7cb3"),
        loads: &[LoadSpan {
            region: RomRegion::Gfx,
            source_offset: 0x0,
            target_offset: 0x5,
            len: 0x20000,
            group: 1,
            stride: 8,
            reverse_group: false,
        }],
    },
    RomFileSpec {
        name: "qd_38.8h",
        len: 0x20000,
        crc32: 0xccdddd1f,
        sha1: Some("8304c4cdfaa1ae6b37e2733e9a6ddce9252fd43a"),
        loads: &[LoadSpan {
            region: RomRegion::Gfx,
            source_offset: 0x0,
            target_offset: 0x6,
            len: 0x20000,
            group: 1,
            stride: 8,
            reverse_group: false,
        }],
    },
    RomFileSpec {
        name: "qd_32.8f",
        len: 0x20000,
        crc32: 0xa8d295d3,
        sha1: Some("d4d0bdaeb40f652ef33b317cb2b566b4c3550242"),
        loads: &[LoadSpan {
            region: RomRegion::Gfx,
            source_offset: 0x0,
            target_offset: 0x7,
            len: 0x20000,
            group: 1,
            stride: 8,
            reverse_group: false,
        }],
    },
    RomFileSpec {
        name: "qd_23.13b",
        len: 0x10000,
        crc32: 0xcfb5264b,
        sha1: Some("e662ed5555d02ccf4e62cdbcfa0bbfc019734ee1"),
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
        name: "qdu_30.12c",
        len: 0x20000,
        crc32: 0xf190da84,
        sha1: Some("d5cd4c69b5d135a2f2fea8ca9631251c9da79e70"),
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
        name: "qdu_31.13c",
        len: 0x20000,
        crc32: 0xb7583f73,
        sha1: Some("3896e0fcf375e9e5d9ba70cc1ed001cd702f9ff7"),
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

pub const QAD_LAYOUT: CpsLayout = CpsLayout {
    id: "qad",
    title: "Quiz & Dragons: Capcom Quiz Game (USA 920701)",
    parent: None,
    board: "CPS-B-21 BT7/QD22B",
    member_scope: CpsArchiveMemberScope::RootExact,
    runtime_profile: CpsRuntimeProfile {
        clocks: CPS1_12MHZ_CLOCK_PROFILE,
        input: CPS1_TWO_PLAYER_QUIZ_FOUR_BUTTON_INPUT,
        audio_board: CpsAudioBoardProfile::Ym2151Msm6295,
        eeprom: CpsEepromProfile::NotPresent,
        protection: CpsProtectionProfile::MameCpsBTable,
        optional_peripherals: CpsOptionalPeripheralProfile::None,
        video: CpsVideoProfile::CpsB21Bt7Qd22B,
        display_rotation: CpsDisplayRotation::None,
        dip_switches: [0xff, 0xf4, 0xff],
    },
    regions: REGIONS,
    files: FILES,
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_manifest_is_complete_and_supported() {
        assert_eq!(QAD_LAYOUT.files.len(), 15);
        assert!(QAD_LAYOUT.files.iter().all(|file| file.sha1.is_some()));
        assert!(QAD_LAYOUT.runtime_profile.is_supported_by_current_core());
        let names: Vec<String> = QAD_LAYOUT
            .files
            .iter()
            .map(|file| file.name.to_owned())
            .collect();
        assert_eq!(
            crate::romdb::match_layout_inventory(&names).map(|layout| layout.id),
            Some("qad")
        );
    }
}
