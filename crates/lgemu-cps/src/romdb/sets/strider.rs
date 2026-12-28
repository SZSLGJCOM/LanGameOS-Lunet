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

const FILES: &[RomFileSpec] = &[
    load16_byte!(
        "30.11f",
        0xda99_7474,
        "3e4ac98f9a6967d61899281b31c7de779723397b",
        0x000000
    ),
    load16_byte!(
        "35.11h",
        0x5463_aaa3,
        "e2d07ec2d818e9a2e2d7a77ff0309ae4011c0083",
        0x000001
    ),
    load16_byte!(
        "31.12f",
        0xd207_86db,
        "c9c75488e6bb37cfd0d56073faf87ff5713bc9a0",
        0x040000
    ),
    load16_byte!(
        "36.12h",
        0x21aa_2863,
        "446dc9280630318deb423531210a4eedfb4adfa6",
        0x040001
    ),
    load16_word_swapped!(
        "st-14.8h",
        0x9b3c_fc08,
        "a7d7f270a097437affa845d80bed82a1fa874878",
        0x080000
    ),
    load64_word!(
        "st-2.8a",
        0x4eee_9aea,
        "5e619fd5f3f1181e32a8fd9dbb4661d74ff8a484",
        0x000000
    ),
    load64_word!(
        "st-11.10a",
        0x2d7f_21e4,
        "593cec513de40ff802084d54313bb25a4561e25d",
        0x000002
    ),
    load64_word!(
        "st-5.4a",
        0x7705_aa46,
        "6cbfa30b2852fd117d117beefba434ce41d24c2f",
        0x000004
    ),
    load64_word!(
        "st-9.6a",
        0x5b18_b722,
        "cf71c62348ca6b404279e87a6686cb3a842eb381",
        0x000006
    ),
    load64_word!(
        "st-1.7a",
        0x005f_000b,
        "e6f65af7cc3295be9efaaded352e7ae6320b4133",
        0x200000
    ),
    load64_word!(
        "st-10.9a",
        0xb944_1519,
        "bb0926dc484dae4f64c5e5a6bce20afdc7aeba55",
        0x200002
    ),
    load64_word!(
        "st-4.3a",
        0xb7d0_4e8b,
        "5c5a079baa694927c33d0e0c23e5ff09d6c9d985",
        0x200004
    ),
    load64_word!(
        "st-8.5a",
        0x6b47_13b4,
        "759b8b1fc7a5c4b00d74a27c2dd11667db44b09e",
        0x200006
    ),
    RomFileSpec {
        name: "09.12b",
        len: 0x10000,
        crc32: 0x2ed4_03bc,
        sha1: Some("4ce863ea40d789db5a7cfce91d2c7c720deb9be5"),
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
        name: "18.11c",
        len: 0x20000,
        crc32: 0x4386_bc80,
        sha1: Some("fb2b261995aeacfa13e7ee40b1a973dfb178f015"),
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
        name: "19.12c",
        len: 0x20000,
        crc32: 0x4445_36d7,
        sha1: Some("a14f5de2f6b5b29ae5161dca1f8c08c566301a91"),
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
    protection: CpsProtectionProfile::CpsB01NoProtection,
    optional_peripherals: CpsOptionalPeripheralProfile::None,
    video: CpsVideoProfile::CpsB01St24M1,
    display_rotation: CpsDisplayRotation::None,
    dip_switches: [0xff, 0x8d, 0xff],
};

pub const STRIDER_LAYOUT: CpsLayout = CpsLayout {
    id: "strider",
    title: "Strider (USA, B-Board 89624B-2)",
    parent: None,
    board: "CPS-B-01/ST24M1",
    member_scope: CpsArchiveMemberScope::RootExact,
    runtime_profile: RUNTIME_PROFILE,
    regions: REGIONS,
    files: FILES,
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strider_manifest_declares_b01_st24m1_board_and_merged_set_root_scope() {
        let layout = STRIDER_LAYOUT;
        assert_eq!(layout.id, "strider");
        assert_eq!(layout.member_scope, CpsArchiveMemberScope::RootExact);
        assert_eq!(layout.runtime_profile.clocks, CPS1_STANDARD_CLOCK_PROFILE);
        assert_eq!(layout.runtime_profile.input.action_buttons_per_player(), 3);
        assert_eq!(layout.runtime_profile.video, CpsVideoProfile::CpsB01St24M1);
        assert!(layout.runtime_profile.is_supported_by_current_core());
        assert_eq!(layout.region(RomRegion::Program).unwrap().len, 0x100000);
        assert_eq!(layout.region(RomRegion::Gfx).unwrap().len, 0x400000);
        assert_eq!(layout.files.len(), 16);
        assert!(layout.files.iter().all(|file| file.sha1.is_some()));
    }

    #[test]
    fn merged_archive_clone_subdirectories_do_not_break_root_exact_detection() {
        let mut names: Vec<String> = STRIDER_LAYOUT
            .files
            .iter()
            .map(|file| file.name.to_owned())
            .collect();
        names.push("striderua/30.11f".to_owned());
        names.push("striderua/09.12b".to_owned());
        names.push("sth_01.4a".to_owned());
        assert_eq!(
            crate::romdb::match_layout_inventory(&names).map(|layout| layout.id),
            Some("strider")
        );
    }
}
