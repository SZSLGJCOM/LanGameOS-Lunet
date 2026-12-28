use super::super::{
    CPS1_STANDARD_CLOCK_PROFILE, CPS1_TWO_PLAYER_THREE_BUTTON_INPUT, CpsArchiveMemberScope,
    CpsAudioBoardProfile, CpsDisplayRotation, CpsEepromProfile, CpsLayout,
    CpsOptionalPeripheralProfile, CpsProtectionProfile, CpsRuntimeProfile, CpsVideoProfile,
    LoadSpan, RegionSpec, RomFileSpec, RomRegion,
};

const PROGRAM_REGION_LEN: usize = 0x100000;
const GFX_REGION_LEN: usize = 0x400000;
const AUDIO_CPU_REGION_LEN: usize = 0x18000;
const OKI_REGION_LEN: usize = 0x40000;

const REGIONS: &[RegionSpec] = &[
    RegionSpec {
        region: RomRegion::Program,
        len: PROGRAM_REGION_LEN,
        fill: 0,
    },
    RegionSpec {
        region: RomRegion::Gfx,
        len: GFX_REGION_LEN,
        fill: 0,
    },
    RegionSpec {
        region: RomRegion::AudioCpu,
        len: AUDIO_CPU_REGION_LEN,
        fill: 0,
    },
    RegionSpec {
        region: RomRegion::Oki,
        len: OKI_REGION_LEN,
        fill: 0,
    },
];

macro_rules! load16_byte {
    ($name:literal, $crc:literal, $sha1:literal, $target:literal) => {
        RomFileSpec {
            name: $name,
            len: 0x20000,
            crc32: $crc,
            sha1: Some($sha1),
            loads: &[LoadSpan {
                region: RomRegion::Program,
                source_offset: 0,
                target_offset: $target,
                len: 0x20000,
                group: 1,
                stride: 2,
                reverse_group: false,
            }],
        }
    };
}

macro_rules! load64_word {
    ($name:literal, $crc:literal, $sha1:literal, $target:literal) => {
        RomFileSpec {
            name: $name,
            len: 0x80000,
            crc32: $crc,
            sha1: Some($sha1),
            loads: &[LoadSpan {
                region: RomRegion::Gfx,
                source_offset: 0,
                target_offset: $target,
                len: 0x80000,
                group: 2,
                stride: 8,
                reverse_group: false,
            }],
        }
    };
}

const FILES: &[RomFileSpec] = &[
    load16_byte!(
        "rte_30a.11f",
        0xef5b_8b33,
        "2313168e5f10505ceece5fdaada0d30df3ca146c",
        0x000000
    ),
    load16_byte!(
        "rte_35a.11h",
        0x7d70_5529,
        "b456629b5755b701cca8a438d24957367a260ec5",
        0x000001
    ),
    load16_byte!(
        "rte_31a.12f",
        0x3283_5e5e,
        "9ec530561030a75a1283ff2aacc21e55613b682b",
        0x040000
    ),
    load16_byte!(
        "rte_36a.12h",
        0x7637_975f,
        "56935032eebd3e1c5059f6842b97001dae0aa55f",
        0x040001
    ),
    load16_byte!(
        "rt_28a.9f",
        0x0541_37c8,
        "e4c406e0a32198323a5931093fbaa6836510b8ad",
        0x080000
    ),
    load16_byte!(
        "rt_33a.9h",
        0x7264_cb1b,
        "b367acb9f6579569321ecaa98a14e29dd775b9db",
        0x080001
    ),
    load16_byte!(
        "rte_29a.10f",
        0xcdda_a919,
        "0c98e95ad5033d2c5ade7651243e7ccdb4e35463",
        0x0c0000
    ),
    load16_byte!(
        "rte_34a.10h",
        0xed52_e7e5,
        "352433ae484967d26376141e3a8a0f968b98fde6",
        0x0c0001
    ),
    load64_word!(
        "rt-5m.7a",
        0x86ae_f804,
        "723927ef3bf992d12395c52db051ece7bf57d5e5",
        0x000000
    ),
    load64_word!(
        "rt-7m.9a",
        0x4f05_7110,
        "b7d35c883a74cf4bfb242d9f15a0e40ed1ec111f",
        0x000002
    ),
    load64_word!(
        "rt-1m.3a",
        0x9024_89d0,
        "748ba416a8b9343059a3e7d8b93f02162feb1d0b",
        0x000004
    ),
    load64_word!(
        "rt-3m.5a",
        0xe35c_e720,
        "6c1a87a1f819bdc20408b5a7823cf35a79d34110",
        0x000006
    ),
    load64_word!(
        "rt-6m.8a",
        0x13cb_0e7c,
        "e429d594d9a7ff4cc6306e2796a9d6ad0fa25569",
        0x200000
    ),
    load64_word!(
        "rt-8m.10a",
        0x1f05_5014,
        "d64f5be9bb2ef761ca9b2e797dbc3554cf996a79",
        0x200002
    ),
    load64_word!(
        "rt-2m.4a",
        0xe9a0_34f4,
        "deb4cb5886705380b57d4fe9b9bf3c032e1d6227",
        0x200004
    ),
    load64_word!(
        "rt-4m.6a",
        0xdf0e_ea8b,
        "5afa05654cccb0504bd44569d42fd68f08fd172f",
        0x200006
    ),
    RomFileSpec {
        name: "rt_9.12b",
        len: 0x10000,
        crc32: 0xabfc_a165,
        sha1: Some("428069d3bdc45775854cd0e8abe447f134fe5492"),
        loads: &[
            LoadSpan {
                region: RomRegion::AudioCpu,
                source_offset: 0,
                target_offset: 0,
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
        name: "rt_18.11c",
        len: 0x20000,
        crc32: 0x26b2_11ab,
        sha1: Some("0ea03fdd9edff41eacfc52aa9e0421c10968356b"),
        loads: &[LoadSpan {
            region: RomRegion::Oki,
            source_offset: 0,
            target_offset: 0,
            len: 0x20000,
            group: 1,
            stride: 1,
            reverse_group: false,
        }],
    },
    RomFileSpec {
        name: "rt_19.12c",
        len: 0x20000,
        crc32: 0xdbe6_4ad0,
        sha1: Some("09f2ad522fe75d7bcca094b8c6696c3733b539d5"),
        loads: &[LoadSpan {
            region: RomRegion::Oki,
            source_offset: 0,
            target_offset: 0x20000,
            len: 0x20000,
            group: 1,
            stride: 1,
            reverse_group: false,
        }],
    },
];

const RUNTIME_PROFILE: CpsRuntimeProfile = CpsRuntimeProfile {
    clocks: CPS1_STANDARD_CLOCK_PROFILE,
    input: CPS1_TWO_PLAYER_THREE_BUTTON_INPUT,
    audio_board: CpsAudioBoardProfile::Ym2151Msm6295,
    eeprom: CpsEepromProfile::NotPresent,
    protection: CpsProtectionProfile::CpsB21Bt1Multiply,
    optional_peripherals: CpsOptionalPeripheralProfile::None,
    video: CpsVideoProfile::CpsB21Rt24B,
    display_rotation: CpsDisplayRotation::None,
    dip_switches: [0xff; 3],
};

pub const THREE_WONDERS_LAYOUT: CpsLayout = CpsLayout {
    id: "3wonders",
    title: "Three Wonders (World 910520)",
    parent: None,
    board: "CPS-B-21/RT24B",
    member_scope: CpsArchiveMemberScope::RootExact,
    runtime_profile: RUNTIME_PROFILE,
    regions: REGIONS,
    files: FILES,
};

/// MAME `3wondersu` (`ROM_START( 3wondersu )`): parent files with the clone program ROMs
/// rtu_30a.11f, rtu_35a.11h, rtu_31a.12f, rtu_36a.12h, rtu_29a.10f, rtu_34a.10h.
const THREE_WONDERSU_FILES: &[RomFileSpec] = &[
    load16_byte!(
        "rtu_30a.11f",
        0x0b15_6fd8,
        "1ec811cd7cbd12066f876db7255394e754ceb25e",
        0x000000
    ),
    load16_byte!(
        "rtu_35a.11h",
        0x5735_0bf4,
        "33e8685cce82eee7bcb7c2787318a130764e97e2",
        0x000001
    ),
    load16_byte!(
        "rtu_31a.12f",
        0x0e72_3fcc,
        "91eeab6376a5aa852152af9920aef60bc7c689dd",
        0x040000
    ),
    load16_byte!(
        "rtu_36a.12h",
        0x523a_45dc,
        "6d6743803016fa5ba713e0d6f61affce8a3255ec",
        0x040001
    ),
    load16_byte!(
        "rt_28a.9f",
        0x0541_37c8,
        "e4c406e0a32198323a5931093fbaa6836510b8ad",
        0x080000
    ),
    load16_byte!(
        "rt_33a.9h",
        0x7264_cb1b,
        "b367acb9f6579569321ecaa98a14e29dd775b9db",
        0x080001
    ),
    load16_byte!(
        "rtu_29a.10f",
        0x37ba_3e20,
        "a128b1a17639b06a4fd8acffe0357f1dbd1d4fe9",
        0x0c0000
    ),
    load16_byte!(
        "rtu_34a.10h",
        0xf99f_46c0,
        "cda24a6baa3f861e7078fb2fa91328cc1cddc866",
        0x0c0001
    ),
    load64_word!(
        "rt-5m.7a",
        0x86ae_f804,
        "723927ef3bf992d12395c52db051ece7bf57d5e5",
        0x000000
    ),
    load64_word!(
        "rt-7m.9a",
        0x4f05_7110,
        "b7d35c883a74cf4bfb242d9f15a0e40ed1ec111f",
        0x000002
    ),
    load64_word!(
        "rt-1m.3a",
        0x9024_89d0,
        "748ba416a8b9343059a3e7d8b93f02162feb1d0b",
        0x000004
    ),
    load64_word!(
        "rt-3m.5a",
        0xe35c_e720,
        "6c1a87a1f819bdc20408b5a7823cf35a79d34110",
        0x000006
    ),
    load64_word!(
        "rt-6m.8a",
        0x13cb_0e7c,
        "e429d594d9a7ff4cc6306e2796a9d6ad0fa25569",
        0x200000
    ),
    load64_word!(
        "rt-8m.10a",
        0x1f05_5014,
        "d64f5be9bb2ef761ca9b2e797dbc3554cf996a79",
        0x200002
    ),
    load64_word!(
        "rt-2m.4a",
        0xe9a0_34f4,
        "deb4cb5886705380b57d4fe9b9bf3c032e1d6227",
        0x200004
    ),
    load64_word!(
        "rt-4m.6a",
        0xdf0e_ea8b,
        "5afa05654cccb0504bd44569d42fd68f08fd172f",
        0x200006
    ),
    RomFileSpec {
        name: "rt_9.12b",
        len: 0x10000,
        crc32: 0xabfc_a165,
        sha1: Some("428069d3bdc45775854cd0e8abe447f134fe5492"),
        loads: &[
            LoadSpan {
                region: RomRegion::AudioCpu,
                source_offset: 0,
                target_offset: 0,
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
        name: "rt_18.11c",
        len: 0x20000,
        crc32: 0x26b2_11ab,
        sha1: Some("0ea03fdd9edff41eacfc52aa9e0421c10968356b"),
        loads: &[LoadSpan {
            region: RomRegion::Oki,
            source_offset: 0,
            target_offset: 0,
            len: 0x20000,
            group: 1,
            stride: 1,
            reverse_group: false,
        }],
    },
    RomFileSpec {
        name: "rt_19.12c",
        len: 0x20000,
        crc32: 0xdbe6_4ad0,
        sha1: Some("09f2ad522fe75d7bcca094b8c6696c3733b539d5"),
        loads: &[LoadSpan {
            region: RomRegion::Oki,
            source_offset: 0,
            target_offset: 0x20000,
            len: 0x20000,
            group: 1,
            stride: 1,
            reverse_group: false,
        }],
    },
];

/// Three Wonders (USA 910520): MAME `3wondersu`, clone of `3wonders` on the same board (program ROMs only).
pub const THREE_WONDERSU_LAYOUT: CpsLayout = CpsLayout {
    id: "3wondersu",
    title: "Three Wonders (USA 910520)",
    parent: Some("3wonders"),
    board: "CPS-B-21/RT24B",
    member_scope: CpsArchiveMemberScope::RootExact,
    runtime_profile: RUNTIME_PROFILE,
    regions: REGIONS,
    files: THREE_WONDERSU_FILES,
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parent_manifest_declares_the_b21_rt24b_board_and_2p_three_button_cabinet() {
        let layout = THREE_WONDERS_LAYOUT;

        assert_eq!(layout.id, "3wonders");
        assert_eq!(layout.title, "Three Wonders (World 910520)");
        assert_eq!(layout.parent, None);
        assert_eq!(layout.board, "CPS-B-21/RT24B");
        assert_eq!(layout.member_scope, CpsArchiveMemberScope::RootExact);
        assert_eq!(layout.runtime_profile.clocks, CPS1_STANDARD_CLOCK_PROFILE);
        assert_eq!(
            layout.runtime_profile.input,
            CPS1_TWO_PLAYER_THREE_BUTTON_INPUT
        );
        assert_eq!(layout.runtime_profile.input.action_buttons_per_player(), 3);
        assert_eq!(
            layout.runtime_profile.audio_board,
            CpsAudioBoardProfile::Ym2151Msm6295
        );
        assert_eq!(layout.runtime_profile.eeprom, CpsEepromProfile::NotPresent);
        assert_eq!(
            layout.runtime_profile.protection,
            CpsProtectionProfile::CpsB21Bt1Multiply
        );
        assert_eq!(
            layout.runtime_profile.optional_peripherals,
            CpsOptionalPeripheralProfile::None
        );
        assert_eq!(layout.runtime_profile.video, CpsVideoProfile::CpsB21Rt24B);
        assert_eq!(
            layout.runtime_profile.display_rotation,
            CpsDisplayRotation::None
        );
        assert!(layout.runtime_profile.is_supported_by_current_core());
    }

    #[test]
    fn parent_manifest_preserves_the_audited_physical_rom_regions_and_lanes() {
        let layout = THREE_WONDERS_LAYOUT;
        assert_eq!(layout.region(RomRegion::Program).unwrap().len, 0x100000);
        assert_eq!(layout.region(RomRegion::Gfx).unwrap().len, 0x400000);
        assert_eq!(layout.region(RomRegion::AudioCpu).unwrap().len, 0x18000);
        assert_eq!(layout.region(RomRegion::Oki).unwrap().len, 0x40000);
        assert_eq!(layout.files.len(), 19);

        let program = &layout.files[..8];
        assert_eq!(
            program.iter().map(|file| file.name).collect::<Vec<_>>(),
            vec![
                "rte_30a.11f",
                "rte_35a.11h",
                "rte_31a.12f",
                "rte_36a.12h",
                "rt_28a.9f",
                "rt_33a.9h",
                "rte_29a.10f",
                "rte_34a.10h",
            ]
        );
        assert_eq!(
            program
                .iter()
                .map(|file| file.loads[0].target_offset)
                .collect::<Vec<_>>(),
            vec![0, 1, 0x40000, 0x40001, 0x80000, 0x80001, 0xc0000, 0xc0001]
        );
        assert!(program.iter().all(|file| {
            file.len == 0x20000
                && file.loads
                    == [LoadSpan {
                        region: RomRegion::Program,
                        source_offset: 0,
                        target_offset: file.loads[0].target_offset,
                        len: 0x20000,
                        group: 1,
                        stride: 2,
                        reverse_group: false,
                    }]
                && file.sha1.is_some()
        }));

        let gfx = &layout.files[8..16];
        assert_eq!(
            gfx.iter().map(|file| file.name).collect::<Vec<_>>(),
            vec![
                "rt-5m.7a",
                "rt-7m.9a",
                "rt-1m.3a",
                "rt-3m.5a",
                "rt-6m.8a",
                "rt-8m.10a",
                "rt-2m.4a",
                "rt-4m.6a",
            ]
        );
        assert_eq!(
            gfx.iter()
                .map(|file| file.loads[0].target_offset)
                .collect::<Vec<_>>(),
            vec![0, 2, 4, 6, 0x200000, 0x200002, 0x200004, 0x200006]
        );
        assert!(gfx.iter().all(|file| {
            file.len == 0x80000
                && file.loads
                    == [LoadSpan {
                        region: RomRegion::Gfx,
                        source_offset: 0,
                        target_offset: file.loads[0].target_offset,
                        len: 0x80000,
                        group: 2,
                        stride: 8,
                        reverse_group: false,
                    }]
                && file.sha1.is_some()
        }));

        let audio_cpu = &layout.files[16];
        assert_eq!(audio_cpu.name, "rt_9.12b");
        assert_eq!(audio_cpu.loads.len(), 2);
        assert_eq!(audio_cpu.loads[0].target_offset, 0);
        assert_eq!(audio_cpu.loads[1].target_offset, 0x10000);
        assert_eq!(layout.files[17].name, "rt_18.11c");
        assert_eq!(layout.files[18].name, "rt_19.12c");
        assert_eq!(layout.files[18].loads[0].target_offset, 0x20000);
    }
}
