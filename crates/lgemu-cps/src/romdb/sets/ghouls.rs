use super::super::{
    CPS1_STANDARD_CLOCK_PROFILE, CPS1_TWO_PLAYER_TWO_BUTTON_INPUT, CpsArchiveMemberScope,
    CpsAudioBoardProfile, CpsDisplayRotation, CpsEepromProfile, CpsLayout,
    CpsOptionalPeripheralProfile, CpsProtectionProfile, CpsRuntimeProfile, CpsVideoProfile,
    LoadSpan, RegionSpec, RomFileSpec, RomRegion,
};

const PROGRAM_REGION_LEN: usize = 0x100000;
const GFX_REGION_LEN: usize = 0x300000;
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
        fill: 0xff,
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

macro_rules! load16_word {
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
                reverse_group: false,
            }],
        }
    };
}

macro_rules! load64_byte {
    ($name:literal, $crc:literal, $sha1:literal, $target:literal) => {
        RomFileSpec {
            name: $name,
            len: 0x10000,
            crc32: $crc,
            sha1: Some($sha1),
            loads: &[LoadSpan {
                region: RomRegion::Gfx,
                source_offset: 0,
                target_offset: $target,
                len: 0x10000,
                group: 1,
                stride: 8,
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
        "dme_29.10h",
        0x166a_58a2,
        "f21fcf88d2ebb7bc9e8885fde760a5d82f295c1a",
        0x000000
    ),
    load16_byte!(
        "dme_30.10j",
        0x7ac8_407a,
        "3613699213db47bfeabedf87f12eb0fa7e5973b6",
        0x000001
    ),
    load16_byte!(
        "dme_27.9h",
        0xf734_b2be,
        "fa230bf5503487ec11d767485a18f0a55dcc13d2",
        0x040000
    ),
    load16_byte!(
        "dme_28.9j",
        0x03d3_e714,
        "a07786062358c89f3b4634b8822173261802290b",
        0x040001
    ),
    load16_word!(
        "dm-17.7j",
        0x3ea1_b0f2,
        "c51f1c38cdaed77ad715cedd845617a291ab2441",
        0x080000
    ),
    load64_word!(
        "dm-05.3a",
        0x0ba9_c0b0,
        "c4945b603115f32b7346d72426571dc2d361159f",
        0x000000
    ),
    load64_word!(
        "dm-07.3f",
        0x5d76_0ab9,
        "212176947933fcfef991bc80ad5bd91718689ffe",
        0x000002
    ),
    load64_word!(
        "dm-06.3c",
        0x4ba9_0b59,
        "35bc9dec5ddbf064c30c951627581c16764456ac",
        0x000004
    ),
    load64_word!(
        "dm-08.3g",
        0x4bde_e9de,
        "7d0c4736f16577afe9966447a18f039728f6fbdf",
        0x000006
    ),
    load64_byte!(
        "09.4a",
        0xae24_bb19,
        "aa91c6ffe657b878e10e4e930457b530f7bb529b",
        0x200000
    ),
    load64_byte!(
        "18.7a",
        0xd34e_271a,
        "55211fc2861dce32951f41624c9c99c09bf3b184",
        0x200001
    ),
    load64_byte!(
        "13.4e",
        0x3f70_dd37,
        "9ecb4dec9d131e9fca15ded7d71986a9fcb62c19",
        0x200002
    ),
    load64_byte!(
        "22.7e",
        0x7e69_e2e6,
        "4e0b4d2474beaa5c869c8f1a91893c79ac6e7f39",
        0x200003
    ),
    load64_byte!(
        "11.4c",
        0x37c9_b6c6,
        "b2bb82537e335339846dbf9588cfacfdbdd75ee6",
        0x200004
    ),
    load64_byte!(
        "20.7c",
        0x2f13_45b4,
        "14c450abcf9defa29c6f48e5ffd0b9d1e4a66a1d",
        0x200005
    ),
    load64_byte!(
        "15.4g",
        0x3c2a_212a,
        "f8fa0e0e2d09ea37c54d1c2493752b4e97e3f534",
        0x200006
    ),
    load64_byte!(
        "24.7g",
        0x889a_ac05,
        "9301dcecee699e7f7672bb498122e1f4831ce536",
        0x200007
    ),
    load64_byte!(
        "10.4b",
        0xbcc0_f28c,
        "02f587aa4ae71631f27b0e3aaf1829cdded1bdc2",
        0x280000
    ),
    load64_byte!(
        "19.7b",
        0x2a40_166a,
        "dc4e75d7ed87ae5386d721a09113bba364740465",
        0x280001
    ),
    load64_byte!(
        "14.4f",
        0x20f8_5c03,
        "86385139a9b42270aade758bfe338525936f5671",
        0x280002
    ),
    load64_byte!(
        "23.7f",
        0x8426_144b,
        "2dbf9625413b302fcdad5bef8733a9dfbfaead52",
        0x280003
    ),
    load64_byte!(
        "12.4d",
        0xda08_8d61,
        "67229eff2827a42af97a60ceb252e132e7f307bc",
        0x280004
    ),
    load64_byte!(
        "21.7d",
        0x17e1_1df0,
        "42fb15e9300b07fc5f4bc21744484869859b130c",
        0x280005
    ),
    load64_byte!(
        "16.4h",
        0xf187_ba1c,
        "6d9441d04ecef2a9d9c7a2cc7781acd7904c2061",
        0x280006
    ),
    load64_byte!(
        "25.7h",
        0x29f7_9c78,
        "26000a58454a06c3016f99ebc3a79c52911a7070",
        0x280007
    ),
    RomFileSpec {
        name: "26.10a",
        len: 0x10000,
        crc32: 0x3692_f6e5,
        sha1: Some("61b8438d60a39b4cf5062dff0a53228e8a4e4b5f"),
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
];

const RUNTIME_PROFILE: CpsRuntimeProfile = CpsRuntimeProfile {
    clocks: CPS1_STANDARD_CLOCK_PROFILE,
    input: CPS1_TWO_PLAYER_TWO_BUTTON_INPUT,
    audio_board: CpsAudioBoardProfile::Ym2151Msm6295,
    eeprom: CpsEepromProfile::NotPresent,
    protection: CpsProtectionProfile::CpsB01NoProtection,
    optional_peripherals: CpsOptionalPeripheralProfile::None,
    video: CpsVideoProfile::CpsB01Dm620,
    display_rotation: CpsDisplayRotation::None,
    dip_switches: [0xff, 0xfd, 0xff],
};

pub const GHOULS_LAYOUT: CpsLayout = CpsLayout {
    id: "ghouls",
    title: "Ghouls'n Ghosts (World)",
    parent: None,
    board: "CPS-B-01/DM620",
    member_scope: CpsArchiveMemberScope::RootExact,
    runtime_profile: RUNTIME_PROFILE,
    regions: REGIONS,
    files: FILES,
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ghouls_manifest_declares_b01_dm620_board_and_silent_oki_region() {
        let layout = GHOULS_LAYOUT;
        assert_eq!(layout.id, "ghouls");
        assert_eq!(layout.member_scope, CpsArchiveMemberScope::RootExact);
        assert_eq!(layout.runtime_profile.input.action_buttons_per_player(), 2);
        assert_eq!(layout.runtime_profile.video, CpsVideoProfile::CpsB01Dm620);
        assert!(layout.runtime_profile.is_supported_by_current_core());
        assert_eq!(layout.region(RomRegion::Gfx).unwrap().len, 0x300000);
        assert_eq!(layout.region(RomRegion::Oki).unwrap().fill, 0xff);
        assert_eq!(layout.files.len(), 26);
        assert!(layout.files.iter().all(|file| file.sha1.is_some()));
    }

    #[test]
    fn merged_ghouls_archive_is_detected_without_clone_roms() {
        let mut names: Vec<String> = GHOULS_LAYOUT
            .files
            .iter()
            .map(|file| file.name.to_owned())
            .collect();
        names.push("dmu_29.10h".to_owned());
        names.push("dam_05.7a".to_owned());
        assert_eq!(
            crate::romdb::match_layout_inventory(&names).map(|layout| layout.id),
            Some("ghouls")
        );
    }
}
