//! Exact `pang3` media layout transcribed from MAME `cps1.cpp` ROM_START facts (member names,
//! sizes, CRC32/SHA-1 and physical load spans) under the per-title authorization recorded in
//! `crates/lgemu-cps/REFERENCE.md`. `pa3_11.11f` is a 128 KiB part of which the board decodes
//! only the first 32 KiB. The Mach215 program cipher and the 16-bit 93C46 EEPROM are declared
//! through the protection and EEPROM profiles below.

use super::super::{
    CPS1_12MHZ_CLOCK_PROFILE, CPS1_TWO_PLAYER_ONE_BUTTON_INPUT, CpsArchiveMemberScope,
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
        name: "pa3e_17a.11l",
        len: 0x80000,
        crc32: 0xa213fa80,
        sha1: Some("fee6b0b21e2ef573ebfb35eaa1785533101c9170"),
        loads: &[LoadSpan {
            region: RomRegion::Program,
            source_offset: 0x0,
            target_offset: 0x0,
            len: 0x80000,
            group: 2,
            stride: 2,
            reverse_group: true,
        }],
    },
    RomFileSpec {
        name: "pa3e_16a.10l",
        len: 0x80000,
        crc32: 0x7169ea67,
        sha1: Some("1076afaff7b05c9009798a0cea13e71fa27f2b7e"),
        loads: &[LoadSpan {
            region: RomRegion::Program,
            source_offset: 0x0,
            target_offset: 0x80000,
            len: 0x80000,
            group: 2,
            stride: 2,
            reverse_group: true,
        }],
    },
    RomFileSpec {
        name: "pa3-01m.2c",
        len: 0x200000,
        crc32: 0x068a152c,
        sha1: Some("fa491874068924c39bcc7de93dfda3b27f5d9613"),
        loads: &[
            LoadSpan {
                region: RomRegion::Gfx,
                source_offset: 0x0,
                target_offset: 0x0,
                len: 0x100000,
                group: 2,
                stride: 8,
                reverse_group: false,
            },
            LoadSpan {
                region: RomRegion::Gfx,
                source_offset: 0x100000,
                target_offset: 0x4,
                len: 0x100000,
                group: 2,
                stride: 8,
                reverse_group: false,
            },
        ],
    },
    RomFileSpec {
        name: "pa3-07m.2f",
        len: 0x200000,
        crc32: 0x3a4a619d,
        sha1: Some("cfe68e24632b53fb6cd6d03b2166d6b5ba28b778"),
        loads: &[
            LoadSpan {
                region: RomRegion::Gfx,
                source_offset: 0x0,
                target_offset: 0x2,
                len: 0x100000,
                group: 2,
                stride: 8,
                reverse_group: false,
            },
            LoadSpan {
                region: RomRegion::Gfx,
                source_offset: 0x100000,
                target_offset: 0x6,
                len: 0x100000,
                group: 2,
                stride: 8,
                reverse_group: false,
            },
        ],
    },
    RomFileSpec {
        name: "pa3_11.11f",
        len: 0x20000,
        crc32: 0xcb1423a2,
        sha1: Some("3191bf5d340168647881738cb2aed09b1d86146e"),
        loads: &[LoadSpan {
            region: RomRegion::AudioCpu,
            source_offset: 0x0,
            target_offset: 0x0,
            len: 0x8000,
            group: 1,
            stride: 1,
            reverse_group: false,
        }],
    },
    RomFileSpec {
        name: "pa3_05.10d",
        len: 0x20000,
        crc32: 0x73a10d5d,
        sha1: Some("999465e4fbc35a34746d2db61ad49f61403d5af7"),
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
        name: "pa3_06.11d",
        len: 0x20000,
        crc32: 0xaffa4f82,
        sha1: Some("27b9292bbc121cf585f53297a79fe8f0d0a729ae"),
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

pub const PANG3_LAYOUT: CpsLayout = CpsLayout {
    id: "pang3",
    title: "Pang! 3 (Europe 950601)",
    parent: None,
    board: "CPS-B-21/CP1B1F",
    member_scope: CpsArchiveMemberScope::RootExact,
    runtime_profile: CpsRuntimeProfile {
        clocks: CPS1_12MHZ_CLOCK_PROFILE,
        input: CPS1_TWO_PLAYER_ONE_BUTTON_INPUT,
        audio_board: CpsAudioBoardProfile::Ym2151Msm6295,
        eeprom: CpsEepromProfile::Eeprom93C46SixteenBitOnCpsB,
        protection: CpsProtectionProfile::Mach215ProgramCipher,
        optional_peripherals: CpsOptionalPeripheralProfile::None,
        video: CpsVideoProfile::CpsB21DefCp1b1f,
        display_rotation: CpsDisplayRotation::None,
        dip_switches: [0xff, 0xff, 0xff],
    },
    regions: REGIONS,
    files: FILES,
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_manifest_is_complete_and_supported() {
        assert_eq!(PANG3_LAYOUT.files.len(), 7);
        assert!(PANG3_LAYOUT.files.iter().all(|file| file.sha1.is_some()));
        assert!(PANG3_LAYOUT.runtime_profile.is_supported_by_current_core());
        let names: Vec<String> = PANG3_LAYOUT
            .files
            .iter()
            .map(|file| file.name.to_owned())
            .collect();
        assert_eq!(
            crate::romdb::match_layout_inventory(&names).map(|layout| layout.id),
            Some("pang3")
        );
    }
}
