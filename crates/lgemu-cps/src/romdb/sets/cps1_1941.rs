use super::super::{
    CPS1_STANDARD_CLOCK_PROFILE, CPS1_TWO_PLAYER_TWO_BUTTON_INPUT, CpsArchiveMemberScope,
    CpsAudioBoardProfile, CpsDisplayRotation, CpsEepromProfile, CpsLayout,
    CpsOptionalPeripheralProfile, CpsProtectionProfile, CpsRuntimeProfile, CpsVideoProfile,
    LoadSpan, RegionSpec, RomFileSpec, RomRegion,
};

const PROGRAM_REGION_LEN: usize = 0x100000;
const GFX_REGION_LEN: usize = 0x200000;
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

macro_rules! cps1_1941_files {
    ($($program:expr),+ $(,)?) => {
        &[
            $($program,)+
            load64_word!(
                "41-5m.7a",
                0x01d1_cb11,
                "621e5377d1aaa9f7270d85bea1bdeef6721cdd05",
                0x000000
            ),
            load64_word!(
                "41-7m.9a",
                0xaeaa_3509,
                "6124ef06d9dfdd879181856bd49853f1800c3b87",
                0x000002
            ),
            load64_word!(
                "41-1m.3a",
                0xff77_985a,
                "7e08df3a829bf9617470a46c79b713d4d9ebacae",
                0x000004
            ),
            load64_word!(
                "41-3m.5a",
                0x983b_e58f,
                "83a4decdd775f859240771269b8af3a5981b244c",
                0x000006
            ),
            RomFileSpec {
                name: "41_9.12b",
                len: 0x10000,
                crc32: 0x0f9d_8527,
                sha1: Some("3a00dd5772f38081fde11d8d61ba467379e2a636"),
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
                name: "41_18.11c",
                len: 0x20000,
                crc32: 0xd1f1_5aeb,
                sha1: Some("88089383f2d54fc97026a67f067d448eee5bd0c2"),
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
                name: "41_19.12c",
                len: 0x20000,
                crc32: 0x15ae_c3a6,
                sha1: Some("8153c03aba005bab62bf0e8b3d15ec1c346326fd"),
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
        ]
    };
}

const CPS1_1941_FILES: &[RomFileSpec] = cps1_1941_files![
    load16_byte!(
        "41e_30.11f",
        0x9deb_1e75,
        "68d9f91bef6a5c9e1bcbf286629aed6b37b4acb9",
        0x000000
    ),
    load16_byte!(
        "41e_35.11h",
        0xd639_42b3,
        "b4bc7d06dcefbc075d316f2d31abbd4c7a99dbae",
        0x000001
    ),
    load16_byte!(
        "41e_31.12f",
        0xdf20_1112,
        "d84f63bffeb9255cbabc02f23d7511f9b3c6a96c",
        0x040000
    ),
    load16_byte!(
        "41e_36.12h",
        0x816a_818f,
        "3e491a30352b71ddd775142f3a80cdde480b669f",
        0x040001
    ),
    load16_word_swapped!(
        "41-32m.8h",
        0x4e96_48ca,
        "d8e67e6e3a6dc79053e4f56cfd83431385ea7611",
        0x080000
    ),
];

const CPS1_1941R1_FILES: &[RomFileSpec] = cps1_1941_files![
    load16_byte!(
        "41em_30.11f",
        0x4249_ec61,
        "5323cfa6938e6d95db8469f09b2fb5b5c5068bfc",
        0x000000
    ),
    load16_byte!(
        "41em_35.11h",
        0xddbe_e5eb,
        "0fef53398f4e2cd6ccc7bc122dd893e0a4e2e052",
        0x000001
    ),
    load16_byte!(
        "41em_31.12f",
        0x584e_88e5,
        "af254408d939cc439b5653e60afbccdf59777085",
        0x040000
    ),
    load16_byte!(
        "41em_36.12h",
        0x3cfc_31d0,
        "7c0614e4e25502ff2d18aa4a97c91bf05ead875f",
        0x040001
    ),
    load16_word_swapped!(
        "41-32m.8h",
        0x4e96_48ca,
        "d8e67e6e3a6dc79053e4f56cfd83431385ea7611",
        0x080000
    ),
];

const CPS1_1941U_FILES: &[RomFileSpec] = cps1_1941_files![
    load16_byte!(
        "41u_30.11f",
        0xbe54_39d0,
        "a62e0aa4f13f504c0eded99d731f7c820c51cb3d",
        0x000000
    ),
    load16_byte!(
        "41u_35.11h",
        0x6ac9_6595,
        "efff8185fd1aee29d9b5164a9aac61f77f769ae4",
        0x000001
    ),
    load16_byte!(
        "41u_31.12f",
        0x9811_d6eb,
        "6dda86a3a726a2b5459f0b90f58343966e9783cc",
        0x040000
    ),
    load16_byte!(
        "41u_36.12h",
        0xa87e_6137,
        "d4b63a0c14a35ebd61cddd01cdc6fc955d521ae2",
        0x040001
    ),
    load16_word_swapped!(
        "41-32m.8h",
        0x4e96_48ca,
        "d8e67e6e3a6dc79053e4f56cfd83431385ea7611",
        0x080000
    ),
];

const RUNTIME_PROFILE: CpsRuntimeProfile = CpsRuntimeProfile {
    clocks: CPS1_STANDARD_CLOCK_PROFILE,
    input: CPS1_TWO_PLAYER_TWO_BUTTON_INPUT,
    audio_board: CpsAudioBoardProfile::Ym2151Msm6295,
    eeprom: CpsEepromProfile::NotPresent,
    protection: CpsProtectionProfile::CpsB05IdentityOnly,
    optional_peripherals: CpsOptionalPeripheralProfile::None,
    video: CpsVideoProfile::CpsB05Yi24B,
    display_rotation: CpsDisplayRotation::CounterClockwise90,
    dip_switches: [0xff; 3],
};

pub const CPS1_1941_LAYOUT: CpsLayout = CpsLayout {
    id: "1941",
    title: "1941: Counter Attack",
    parent: None,
    board: "CPS-B-05/YI24B",
    member_scope: CpsArchiveMemberScope::UniqueBasename,
    runtime_profile: RUNTIME_PROFILE,
    regions: REGIONS,
    files: CPS1_1941_FILES,
};

pub const CPS1_1941R1_LAYOUT: CpsLayout = CpsLayout {
    id: "1941r1",
    title: "1941: Counter Attack (World, revision 1)",
    parent: Some("1941"),
    board: "CPS-B-05/YI24B",
    member_scope: CpsArchiveMemberScope::UniqueBasename,
    runtime_profile: RUNTIME_PROFILE,
    regions: REGIONS,
    files: CPS1_1941R1_FILES,
};

pub const CPS1_1941U_LAYOUT: CpsLayout = CpsLayout {
    id: "1941u",
    title: "1941: Counter Attack (US)",
    parent: Some("1941"),
    board: "CPS-B-05/YI24B",
    member_scope: CpsArchiveMemberScope::UniqueBasename,
    runtime_profile: RUNTIME_PROFILE,
    regions: REGIONS,
    files: CPS1_1941U_FILES,
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registered_1941_layouts_declare_the_b05_yi24b_portrait_profile() {
        for layout in [CPS1_1941_LAYOUT, CPS1_1941R1_LAYOUT, CPS1_1941U_LAYOUT] {
            assert_eq!(layout.board, "CPS-B-05/YI24B");
            assert_eq!(layout.runtime_profile.clocks, CPS1_STANDARD_CLOCK_PROFILE);
            assert_eq!(
                layout.runtime_profile.input,
                CPS1_TWO_PLAYER_TWO_BUTTON_INPUT
            );
            assert_eq!(
                layout.runtime_profile.audio_board,
                CpsAudioBoardProfile::Ym2151Msm6295
            );
            assert_eq!(layout.runtime_profile.eeprom, CpsEepromProfile::NotPresent);
            assert_eq!(
                layout.runtime_profile.protection,
                CpsProtectionProfile::CpsB05IdentityOnly
            );
            assert_eq!(
                layout.runtime_profile.optional_peripherals,
                CpsOptionalPeripheralProfile::None
            );
            assert_eq!(layout.runtime_profile.video, CpsVideoProfile::CpsB05Yi24B);
            assert_eq!(
                layout.runtime_profile.display_rotation,
                CpsDisplayRotation::CounterClockwise90
            );
            assert_eq!(layout.region(RomRegion::Program).unwrap().len, 0x100000);
            assert_eq!(layout.region(RomRegion::Gfx).unwrap().len, 0x200000);
            assert_eq!(layout.region(RomRegion::AudioCpu).unwrap().len, 0x18000);
            assert_eq!(layout.region(RomRegion::Oki).unwrap().len, 0x40000);
            assert_eq!(layout.files.len(), 12);
        }
    }
}
