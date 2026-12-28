//! Generated from MAME `cps1.cpp` / `cps1_v.cpp` (ROM_START, game config, CPS-B table,
//! PAL mapper and default DIP settings) for the merged-inbox parent set `pokonyan`.

use super::super::{
    CPS1_STANDARD_CLOCK_PROFILE, CPS1_TWO_PLAYER_THREE_BUTTON_INPUT, CpsArchiveMemberScope,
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
        name: "xmqq-12f.bin",
        len: 0x20000,
        crc32: 0x196297bf,
        sha1: Some("4724c4ccb755d3d457f5224d4c4ea860664d3b10"),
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
        name: "xmqq-12h.bin",
        len: 0x20000,
        crc32: 0x2d7ee2e9,
        sha1: Some("af9f8c346e36b4bd6284913129782187e242aa3f"),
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
        name: "xmqq-13f.bin",
        len: 0x20000,
        crc32: 0x8f6abf26,
        sha1: Some("e9918abc5ca02c8b3f3b5b2410aedc350dc12ec2"),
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
        name: "xmqq-13h.bin",
        len: 0x20000,
        crc32: 0x3fefe432,
        sha1: Some("42763c047fd976c9a8fec3a38f2b132b6e2e15a9"),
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
        name: "xmqq-4b.bin",
        len: 0x20000,
        crc32: 0x933ab76d,
        sha1: Some("a51536b0ad89e08356cbb500c60099bd2a192a76"),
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
        name: "xmqq-4a.bin",
        len: 0x20000,
        crc32: 0xb098e7a9,
        sha1: Some("c848ddc0e6559dac6ca23d29c12bc65ea19b7dc4"),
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
        name: "xmqq-9b.bin",
        len: 0x20000,
        crc32: 0xb66d62d4,
        sha1: Some("1be1b89aa24382b4a3d4585b22b83f35b2a27333"),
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
        name: "xmqq-9a.bin",
        len: 0x20000,
        crc32: 0x9c23e40b,
        sha1: Some("9b5de73c4c6679a53871a45743a60c7cdefc8aaa"),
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
        name: "xmqq-5e.bin",
        len: 0x20000,
        crc32: 0x63d06d6f,
        sha1: Some("364d81aafa4d97e8d709e13b481585f655924254"),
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
        name: "xmqq-5c.bin",
        len: 0x20000,
        crc32: 0xe2169bb5,
        sha1: Some("2ca3d6eeee27606af0b21c69491c3bfbe1f82ed6"),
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
        name: "xmqq-8h.bin",
        len: 0x20000,
        crc32: 0x113121f5,
        sha1: Some("d5b3c97e70c3f53d4d68ed56d98e84df59f42073"),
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
        name: "xmqq-8f.bin",
        len: 0x20000,
        crc32: 0xbeb00e07,
        sha1: Some("ab0264cb98fe9d77c5acff86800273ed4bdf2e1f"),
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
        name: "xmqq-5b.bin",
        len: 0x20000,
        crc32: 0x05354905,
        sha1: Some("6a53c47c9d87f76bf73b8cab540910cdcfcb9133"),
        loads: &[LoadSpan {
            region: RomRegion::Gfx,
            source_offset: 0x0,
            target_offset: 0x100000,
            len: 0x20000,
            group: 1,
            stride: 8,
            reverse_group: false,
        }],
    },
    RomFileSpec {
        name: "xmqq-5a.bin",
        len: 0x20000,
        crc32: 0xbd40215e,
        sha1: Some("7350e56ecef8e87cf5a4d4f50231fada6fc5356b"),
        loads: &[LoadSpan {
            region: RomRegion::Gfx,
            source_offset: 0x0,
            target_offset: 0x100001,
            len: 0x20000,
            group: 1,
            stride: 8,
            reverse_group: false,
        }],
    },
    RomFileSpec {
        name: "xmqq-10b.bin",
        len: 0x20000,
        crc32: 0x9fa773ef,
        sha1: Some("4f0cf813cfe7fbdf20403cfab81b1c01907eb62f"),
        loads: &[LoadSpan {
            region: RomRegion::Gfx,
            source_offset: 0x0,
            target_offset: 0x100002,
            len: 0x20000,
            group: 1,
            stride: 8,
            reverse_group: false,
        }],
    },
    RomFileSpec {
        name: "xmqq-10a.bin",
        len: 0x20000,
        crc32: 0x638d4bc7,
        sha1: Some("fca924ad53ad1d00dc2e70436fd22de81c08115f"),
        loads: &[LoadSpan {
            region: RomRegion::Gfx,
            source_offset: 0x0,
            target_offset: 0x100003,
            len: 0x20000,
            group: 1,
            stride: 8,
            reverse_group: false,
        }],
    },
    RomFileSpec {
        name: "xmqq-7e.bin",
        len: 0x20000,
        crc32: 0x72c45858,
        sha1: Some("e1ea89568077739b891c95f57c867c02f6c109ff"),
        loads: &[LoadSpan {
            region: RomRegion::Gfx,
            source_offset: 0x0,
            target_offset: 0x100004,
            len: 0x20000,
            group: 1,
            stride: 8,
            reverse_group: false,
        }],
    },
    RomFileSpec {
        name: "xmqq-7c.bin",
        len: 0x20000,
        crc32: 0xd91cda18,
        sha1: Some("ef40cb78484355be74d2a08fdd870b49263ab57d"),
        loads: &[LoadSpan {
            region: RomRegion::Gfx,
            source_offset: 0x0,
            target_offset: 0x100005,
            len: 0x20000,
            group: 1,
            stride: 8,
            reverse_group: false,
        }],
    },
    RomFileSpec {
        name: "xmqq-9h.bin",
        len: 0x20000,
        crc32: 0x3cd8594b,
        sha1: Some("a099428d0f0231f91881beee0bd6a80ba2c3d693"),
        loads: &[LoadSpan {
            region: RomRegion::Gfx,
            source_offset: 0x0,
            target_offset: 0x100006,
            len: 0x20000,
            group: 1,
            stride: 8,
            reverse_group: false,
        }],
    },
    RomFileSpec {
        name: "xmqq-9f.bin",
        len: 0x20000,
        crc32: 0x1ec10bed,
        sha1: Some("139563c41450591b5674d885e3260cb99b206e25"),
        loads: &[LoadSpan {
            region: RomRegion::Gfx,
            source_offset: 0x0,
            target_offset: 0x100007,
            len: 0x20000,
            group: 1,
            stride: 8,
            reverse_group: false,
        }],
    },
    RomFileSpec {
        name: "xmqq-13b.bin",
        len: 0x10000,
        crc32: 0x4e8b81a8,
        sha1: Some("4a837345223c51d668ec7f4d7460871c00f71482"),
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
        name: "xmqq-12c.bin",
        len: 0x20000,
        crc32: 0x71ac69ad,
        sha1: Some("401fe0294c6b7bc79426ab1922e02a97415cd2ef"),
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
        name: "xmqq-13c.bin",
        len: 0x20000,
        crc32: 0x71e29699,
        sha1: Some("8f19a925bbd47ef965c41af233359a1552c7f8b0"),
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

pub const POKONYAN_LAYOUT: CpsLayout = CpsLayout {
    id: "pokonyan",
    title: "Pokonyan! Balloon (Japan 940322)",
    parent: None,
    board: "CPS-B-21-DEF/pokonyan",
    member_scope: CpsArchiveMemberScope::RootExact,
    runtime_profile: CpsRuntimeProfile {
        clocks: CPS1_STANDARD_CLOCK_PROFILE,
        input: CPS1_TWO_PLAYER_THREE_BUTTON_INPUT,
        audio_board: CpsAudioBoardProfile::Ym2151Msm6295,
        eeprom: CpsEepromProfile::NotPresent,
        protection: CpsProtectionProfile::MameCpsBTable,
        optional_peripherals: CpsOptionalPeripheralProfile::None,
        video: CpsVideoProfile::CpsB21DefPokonyan,
        display_rotation: CpsDisplayRotation::None,
        dip_switches: [0xbe, 0xfb, 0xff],
    },
    regions: REGIONS,
    files: FILES,
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generated_manifest_is_complete_and_supported() {
        assert_eq!(POKONYAN_LAYOUT.id, "pokonyan");
        assert_eq!(POKONYAN_LAYOUT.files.len(), 23);
        assert!(POKONYAN_LAYOUT.files.iter().all(|file| file.sha1.is_some()));
        assert!(
            POKONYAN_LAYOUT
                .runtime_profile
                .is_supported_by_current_core()
        );
        let names: Vec<String> = POKONYAN_LAYOUT
            .files
            .iter()
            .map(|file| file.name.to_owned())
            .collect();
        assert_eq!(
            crate::romdb::match_layout_inventory(&names).map(|layout| layout.id),
            Some("pokonyan")
        );
    }
}
