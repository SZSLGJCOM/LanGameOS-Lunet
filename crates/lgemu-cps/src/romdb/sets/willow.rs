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

macro_rules! load16_word_swapped {
    ($name:literal, $crc:literal, $sha1:literal, $target:literal) => {
        RomFileSpec {
            name: $name,
            len: 0x80000,
            crc32: $crc,
            sha1: Some($sha1),
            loads: &[LoadSpan {
                region: RomRegion::Program,
                source_offset: 0,
                target_offset: $target,
                len: 0x80000,
                group: 2,
                stride: 2,
                reverse_group: true,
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

macro_rules! load64_byte {
    ($name:literal, $crc:literal, $sha1:literal, $target:literal) => {
        RomFileSpec {
            name: $name,
            len: 0x20000,
            crc32: $crc,
            sha1: Some($sha1),
            loads: &[LoadSpan {
                region: RomRegion::Gfx,
                source_offset: 0,
                target_offset: $target,
                len: 0x20000,
                group: 1,
                stride: 8,
                reverse_group: false,
            }],
        }
    };
}

const FILES: &[RomFileSpec] = &[
    load16_byte!(
        "wle_30.11f",
        0x1537_2aa2,
        "ba8e1984180b0438255dfc68dc4eb560f3ecbe56",
        0x000000
    ),
    load16_byte!(
        "wle_35.11h",
        0x2e64_623b,
        "473f6fd10b2456553f1cbf92fd9a61ce94b1c59f",
        0x000001
    ),
    load16_byte!(
        "wlu_31.12f",
        0x0eb4_8a83,
        "28c40c4b5d767f88922cd899e948abf11a85a864",
        0x040000
    ),
    load16_byte!(
        "wlu_36.12h",
        0x3610_0209,
        "63c9338e71dba8b52daffba50b4bca31aaa10d9e",
        0x040001
    ),
    load16_word_swapped!(
        "wlm-32.8h",
        0xdfd9_f643,
        "9c760c30af593a87e7fd39fb213a4c73c68ca440",
        0x080000
    ),
    load64_word!(
        "wlm-7.7a",
        0xafa7_4b73,
        "09081926260c76986a13ac5351dddd2ea11d7a10",
        0x000000
    ),
    load64_word!(
        "wlm-5.9a",
        0x12a0_dc0b,
        "fea235ce9489f04919daf52f4d3f3bac9b558316",
        0x000002
    ),
    load64_word!(
        "wlm-3.3a",
        0xc6f2_abce,
        "ff5fcfe417c43b4747bbe12db6052fdb60f5f0e4",
        0x000004
    ),
    load64_word!(
        "wlm-1.5a",
        0x4aa4_c6d3,
        "7dd6f18f6126c380821a2ca8955439fd6864f4c6",
        0x000006
    ),
    load64_byte!(
        "wl_24.7d",
        0x6f0a_dee5,
        "07b18e51b376001f25173b78e0e816f252400210",
        0x200000
    ),
    load64_byte!(
        "wl_14.7c",
        0x9cf3_027d,
        "1e8eb20d51a54f6f756c0ab9395ac38b96e67fb2",
        0x200001
    ),
    load64_byte!(
        "wl_26.9d",
        0xf09c_8ecf,
        "b39f83e80af010d6481693d9ec8b1d7e258b531d",
        0x200002
    ),
    load64_byte!(
        "wl_16.9c",
        0xe354_07aa,
        "7ddae9cef96839da72488c1fe73268c50e0262ff",
        0x200003
    ),
    load64_byte!(
        "wl_20.3d",
        0x8499_2350,
        "f0ebd810ce099337cda94222dccce8ab9b3c3281",
        0x200004
    ),
    load64_byte!(
        "wl_10.3c",
        0xb87b_5a36,
        "25fb8f9698142473233ee509d4146089920e94e1",
        0x200005
    ),
    load64_byte!(
        "wl_22.5d",
        0xfd3f_89f0,
        "51ff95cff56ac78682ea56401b35a0aa63cef8cb",
        0x200006
    ),
    load64_byte!(
        "wl_12.5c",
        0x7da4_9d69,
        "b0ae7ac4f858ee8d72e6877c4275da7a631e2e4c",
        0x200007
    ),
    RomFileSpec {
        name: "wl_09.12b",
        len: 0x10000,
        crc32: 0xf6b3_d060,
        sha1: Some("0ed2e2f64ba53ba2c371b66ab1e52e40b16d8baf"),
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
        name: "wl_18.11c",
        len: 0x20000,
        crc32: 0xbde2_3d4d,
        sha1: Some("d1fee2f99c858dfb07edcd600da491c7b656afe0"),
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
        name: "wl_19.12c",
        len: 0x20000,
        crc32: 0x6838_98f5,
        sha1: Some("316a77b663d78c8b9ff6d85756cb05aaaeef4003"),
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
    protection: CpsProtectionProfile::CpsB03IdentityOnly,
    optional_peripherals: CpsOptionalPeripheralProfile::None,
    video: CpsVideoProfile::CpsB03Wl24B,
    display_rotation: CpsDisplayRotation::None,
    dip_switches: [0xff; 3],
};

pub const WILLOW_LAYOUT: CpsLayout = CpsLayout {
    id: "willow",
    title: "Willow (World)",
    parent: None,
    board: "CPS-B-03/WL24B",
    member_scope: CpsArchiveMemberScope::RootExact,
    runtime_profile: RUNTIME_PROFILE,
    regions: REGIONS,
    files: FILES,
};

/// MAME `willowuo` (`ROM_START( willowuo )`): parent files with the clone program ROMs
/// wlu_30.11f, wlu_35.11h.
const WILLOWUO_FILES: &[RomFileSpec] = &[
    load16_byte!(
        "wlu_30.11f",
        0xd604_dbb1,
        "b5d78871011ff11a67f1a0cad147cd4de8d67f35",
        0x000000
    ),
    load16_byte!(
        "wlu_35.11h",
        0xdaee_72fe,
        "2ec62f44394fac2887821881f56b6f24d05234b3",
        0x000001
    ),
    load16_byte!(
        "wlu_31.12f",
        0x0eb4_8a83,
        "28c40c4b5d767f88922cd899e948abf11a85a864",
        0x040000
    ),
    load16_byte!(
        "wlu_36.12h",
        0x3610_0209,
        "63c9338e71dba8b52daffba50b4bca31aaa10d9e",
        0x040001
    ),
    load16_word_swapped!(
        "wlm-32.8h",
        0xdfd9_f643,
        "9c760c30af593a87e7fd39fb213a4c73c68ca440",
        0x080000
    ),
    load64_word!(
        "wlm-7.7a",
        0xafa7_4b73,
        "09081926260c76986a13ac5351dddd2ea11d7a10",
        0x000000
    ),
    load64_word!(
        "wlm-5.9a",
        0x12a0_dc0b,
        "fea235ce9489f04919daf52f4d3f3bac9b558316",
        0x000002
    ),
    load64_word!(
        "wlm-3.3a",
        0xc6f2_abce,
        "ff5fcfe417c43b4747bbe12db6052fdb60f5f0e4",
        0x000004
    ),
    load64_word!(
        "wlm-1.5a",
        0x4aa4_c6d3,
        "7dd6f18f6126c380821a2ca8955439fd6864f4c6",
        0x000006
    ),
    load64_byte!(
        "wl_24.7d",
        0x6f0a_dee5,
        "07b18e51b376001f25173b78e0e816f252400210",
        0x200000
    ),
    load64_byte!(
        "wl_14.7c",
        0x9cf3_027d,
        "1e8eb20d51a54f6f756c0ab9395ac38b96e67fb2",
        0x200001
    ),
    load64_byte!(
        "wl_26.9d",
        0xf09c_8ecf,
        "b39f83e80af010d6481693d9ec8b1d7e258b531d",
        0x200002
    ),
    load64_byte!(
        "wl_16.9c",
        0xe354_07aa,
        "7ddae9cef96839da72488c1fe73268c50e0262ff",
        0x200003
    ),
    load64_byte!(
        "wl_20.3d",
        0x8499_2350,
        "f0ebd810ce099337cda94222dccce8ab9b3c3281",
        0x200004
    ),
    load64_byte!(
        "wl_10.3c",
        0xb87b_5a36,
        "25fb8f9698142473233ee509d4146089920e94e1",
        0x200005
    ),
    load64_byte!(
        "wl_22.5d",
        0xfd3f_89f0,
        "51ff95cff56ac78682ea56401b35a0aa63cef8cb",
        0x200006
    ),
    load64_byte!(
        "wl_12.5c",
        0x7da4_9d69,
        "b0ae7ac4f858ee8d72e6877c4275da7a631e2e4c",
        0x200007
    ),
    RomFileSpec {
        name: "wl_09.12b",
        len: 0x10000,
        crc32: 0xf6b3_d060,
        sha1: Some("0ed2e2f64ba53ba2c371b66ab1e52e40b16d8baf"),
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
        name: "wl_18.11c",
        len: 0x20000,
        crc32: 0xbde2_3d4d,
        sha1: Some("d1fee2f99c858dfb07edcd600da491c7b656afe0"),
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
        name: "wl_19.12c",
        len: 0x20000,
        crc32: 0x6838_98f5,
        sha1: Some("316a77b663d78c8b9ff6d85756cb05aaaeef4003"),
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

/// Willow (USA Old Ver.): MAME `willowuo`, clone of `willow` on the same board (program ROMs only).
pub const WILLOWUO_LAYOUT: CpsLayout = CpsLayout {
    id: "willowuo",
    title: "Willow (USA Old Ver.)",
    parent: Some("willow"),
    board: "CPS-B-03/WL24B",
    member_scope: CpsArchiveMemberScope::RootExact,
    runtime_profile: RUNTIME_PROFILE,
    regions: REGIONS,
    files: WILLOWUO_FILES,
};

/// MAME `willowu` (`ROM_START( willowu )`): parent files with the clone program ROMs
/// wlu_30.11f, 35.11h.
const WILLOWU_FILES: &[RomFileSpec] = &[
    load16_byte!(
        "wlu_30.11f",
        0xd604_dbb1,
        "b5d78871011ff11a67f1a0cad147cd4de8d67f35",
        0x000000
    ),
    load16_byte!(
        "35.11h",
        0x7a79_1e77,
        "fe1429588b7eceab1d369abe03f2cad8de727f71",
        0x000001
    ),
    load16_byte!(
        "wlu_31.12f",
        0x0eb4_8a83,
        "28c40c4b5d767f88922cd899e948abf11a85a864",
        0x040000
    ),
    load16_byte!(
        "wlu_36.12h",
        0x3610_0209,
        "63c9338e71dba8b52daffba50b4bca31aaa10d9e",
        0x040001
    ),
    load16_word_swapped!(
        "wlm-32.8h",
        0xdfd9_f643,
        "9c760c30af593a87e7fd39fb213a4c73c68ca440",
        0x080000
    ),
    load64_word!(
        "wlm-7.7a",
        0xafa7_4b73,
        "09081926260c76986a13ac5351dddd2ea11d7a10",
        0x000000
    ),
    load64_word!(
        "wlm-5.9a",
        0x12a0_dc0b,
        "fea235ce9489f04919daf52f4d3f3bac9b558316",
        0x000002
    ),
    load64_word!(
        "wlm-3.3a",
        0xc6f2_abce,
        "ff5fcfe417c43b4747bbe12db6052fdb60f5f0e4",
        0x000004
    ),
    load64_word!(
        "wlm-1.5a",
        0x4aa4_c6d3,
        "7dd6f18f6126c380821a2ca8955439fd6864f4c6",
        0x000006
    ),
    load64_byte!(
        "wl_24.7d",
        0x6f0a_dee5,
        "07b18e51b376001f25173b78e0e816f252400210",
        0x200000
    ),
    load64_byte!(
        "wl_14.7c",
        0x9cf3_027d,
        "1e8eb20d51a54f6f756c0ab9395ac38b96e67fb2",
        0x200001
    ),
    load64_byte!(
        "wl_26.9d",
        0xf09c_8ecf,
        "b39f83e80af010d6481693d9ec8b1d7e258b531d",
        0x200002
    ),
    load64_byte!(
        "wl_16.9c",
        0xe354_07aa,
        "7ddae9cef96839da72488c1fe73268c50e0262ff",
        0x200003
    ),
    load64_byte!(
        "wl_20.3d",
        0x8499_2350,
        "f0ebd810ce099337cda94222dccce8ab9b3c3281",
        0x200004
    ),
    load64_byte!(
        "wl_10.3c",
        0xb87b_5a36,
        "25fb8f9698142473233ee509d4146089920e94e1",
        0x200005
    ),
    load64_byte!(
        "wl_22.5d",
        0xfd3f_89f0,
        "51ff95cff56ac78682ea56401b35a0aa63cef8cb",
        0x200006
    ),
    load64_byte!(
        "wl_12.5c",
        0x7da4_9d69,
        "b0ae7ac4f858ee8d72e6877c4275da7a631e2e4c",
        0x200007
    ),
    RomFileSpec {
        name: "wl_09.12b",
        len: 0x10000,
        crc32: 0xf6b3_d060,
        sha1: Some("0ed2e2f64ba53ba2c371b66ab1e52e40b16d8baf"),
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
        name: "wl_18.11c",
        len: 0x20000,
        crc32: 0xbde2_3d4d,
        sha1: Some("d1fee2f99c858dfb07edcd600da491c7b656afe0"),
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
        name: "wl_19.12c",
        len: 0x20000,
        crc32: 0x6838_98f5,
        sha1: Some("316a77b663d78c8b9ff6d85756cb05aaaeef4003"),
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

/// Willow (USA): MAME `willowu`, clone of `willow` on the same board (program ROMs only).
pub const WILLOWU_LAYOUT: CpsLayout = CpsLayout {
    id: "willowu",
    title: "Willow (USA)",
    parent: Some("willow"),
    board: "CPS-B-03/WL24B",
    member_scope: CpsArchiveMemberScope::RootExact,
    runtime_profile: RUNTIME_PROFILE,
    regions: REGIONS,
    files: WILLOWU_FILES,
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parent_manifest_declares_the_b03_wl24b_board_and_three_button_cabinet() {
        let layout = WILLOW_LAYOUT;
        assert_eq!(layout.id, "willow");
        assert_eq!(layout.title, "Willow (World)");
        assert_eq!(layout.board, "CPS-B-03/WL24B");
        assert_eq!(layout.member_scope, CpsArchiveMemberScope::RootExact);
        assert_eq!(layout.runtime_profile.clocks, CPS1_STANDARD_CLOCK_PROFILE);
        assert_eq!(
            layout.runtime_profile.input,
            CPS1_TWO_PLAYER_THREE_BUTTON_INPUT
        );
        assert_eq!(layout.runtime_profile.input.action_buttons_per_player(), 3);
        assert_eq!(
            layout.runtime_profile.protection,
            CpsProtectionProfile::CpsB03IdentityOnly
        );
        assert_eq!(layout.runtime_profile.video, CpsVideoProfile::CpsB03Wl24B);
        assert!(layout.runtime_profile.is_supported_by_current_core());
    }

    #[test]
    fn parent_manifest_preserves_word_and_byte_wide_wl24b_graphics_lanes() {
        let layout = WILLOW_LAYOUT;
        assert_eq!(layout.region(RomRegion::Program).unwrap().len, 0x100000);
        assert_eq!(layout.region(RomRegion::Gfx).unwrap().len, 0x400000);
        assert_eq!(layout.region(RomRegion::AudioCpu).unwrap().len, 0x18000);
        assert_eq!(layout.region(RomRegion::Oki).unwrap().len, 0x40000);
        assert_eq!(layout.files.len(), 20);

        let word_gfx = &layout.files[5..9];
        assert!(word_gfx.iter().all(|file| {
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
        }));
        let byte_gfx = &layout.files[9..17];
        assert!(byte_gfx.iter().all(|file| {
            file.len == 0x20000
                && file.loads
                    == [LoadSpan {
                        region: RomRegion::Gfx,
                        source_offset: 0,
                        target_offset: file.loads[0].target_offset,
                        len: 0x20000,
                        group: 1,
                        stride: 8,
                        reverse_group: false,
                    }]
        }));
        assert_eq!(
            byte_gfx
                .iter()
                .map(|file| file.loads[0].target_offset)
                .collect::<Vec<_>>(),
            vec![
                0x200000, 0x200001, 0x200002, 0x200003, 0x200004, 0x200005, 0x200006, 0x200007,
            ]
        );
    }
}
