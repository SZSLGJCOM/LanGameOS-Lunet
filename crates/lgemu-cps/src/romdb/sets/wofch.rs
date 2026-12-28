//! Exact `wofch` media layout transcribed from MAME `cps1.cpp` ROM_START facts (member names,
//! sizes, CRC32/SHA-1 and physical load spans) under the per-title authorization recorded in
//! `crates/lgemu-cps/REFERENCE.md`. Board wiring is declared in the layout profile below.
//! QSound DSP output requires caller-supplied DL-1425 firmware. The CPS Changer pad's six
//! buttons are wired (button 4 on IN1 bit 7/15, buttons 5/6 on IN0); its SELECT buttons
//! (IN0 bits 2/3) have no host mapping.

use super::super::{
    CPS1_QSOUND_CLOCK_PROFILE, CPS1_TWO_PLAYER_CHANGER_SIX_BUTTON_INPUT, CpsArchiveMemberScope,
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
        len: 0x28000,
        fill: 0x0,
    },
    RegionSpec {
        region: RomRegion::QSoundSamples,
        len: 0x200000,
        fill: 0x0,
    },
];

const FILES: &[RomFileSpec] = &[
    RomFileSpec {
        name: "tk2=ch=_23.8f",
        len: 0x80000,
        crc32: 0x4e0b8dee,
        sha1: Some("d2fb716d62b7a259f46bbc74c1976a18d56696ea"),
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
        name: "tk2=ch=_22.7f",
        len: 0x80000,
        crc32: 0xd0937a8d,
        sha1: Some("01d7be446e2e3ef8ca767f59c178240dfd52dd93"),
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
        name: "tk2-1m.3a",
        len: 0x80000,
        crc32: 0x0d9cb9bf,
        sha1: Some("cc7140e9a01a14b252cb1090bcea32b0de461928"),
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
        name: "tk2-3m.5a",
        len: 0x80000,
        crc32: 0x45227027,
        sha1: Some("b21afc593f0d4d8909dfa621d659cbb40507d1b2"),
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
        name: "tk2-2m.4a",
        len: 0x80000,
        crc32: 0xc5ca2460,
        sha1: Some("cbe14867f7b94b638ca80db7c8e0c60881183469"),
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
        name: "tk2-4m.6a",
        len: 0x80000,
        crc32: 0xe349551c,
        sha1: Some("1d977bdf256accf750ad9930ec4a0a19bbf86964"),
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
        name: "tk2=ch=_05.7a",
        len: 0x80000,
        crc32: 0xe4a44d53,
        sha1: Some("b747679f4d63e5e62d9fd81b3120fba0401fadfb"),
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
        name: "tk2=ch=_06.8a",
        len: 0x80000,
        crc32: 0x58066ba8,
        sha1: Some("c93af968e21094d020e4b2002e0c6fc0d746af0b"),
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
        name: "tk2=ch=_07.9a",
        len: 0x80000,
        crc32: 0xcc9006c9,
        sha1: Some("cfcbec3a67052268a7739538aa28a6391fe5400e"),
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
        name: "tk2=ch=_08.10a",
        len: 0x80000,
        crc32: 0xd4a19a02,
        sha1: Some("ff396b1d33d9b4842140f2c6d085fe05748e3244"),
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
        name: "tk2_qa.5k",
        len: 0x20000,
        crc32: 0xc9183a0d,
        sha1: Some("d8b1d41c572f08581f8ab9eb878de77d6ea8615d"),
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
                len: 0x18000,
                group: 1,
                stride: 1,
                reverse_group: false,
            },
        ],
    },
    RomFileSpec {
        name: "tk2-q1.1k",
        len: 0x80000,
        crc32: 0x611268cf,
        sha1: Some("83ab059f2110fb25fdcff928d56b790fc1f5c975"),
        loads: &[LoadSpan {
            region: RomRegion::QSoundSamples,
            source_offset: 0x0,
            target_offset: 0x0,
            len: 0x80000,
            group: 1,
            stride: 1,
            reverse_group: false,
        }],
    },
    RomFileSpec {
        name: "tk2-q2.2k",
        len: 0x80000,
        crc32: 0x20f55ca9,
        sha1: Some("90134e9a9c4749bb65c728b66ea4dac1fd4d88a4"),
        loads: &[LoadSpan {
            region: RomRegion::QSoundSamples,
            source_offset: 0x0,
            target_offset: 0x80000,
            len: 0x80000,
            group: 1,
            stride: 1,
            reverse_group: false,
        }],
    },
    RomFileSpec {
        name: "tk2-q3.3k",
        len: 0x80000,
        crc32: 0xbfcf6f52,
        sha1: Some("2a85ff3fc89b4cbabd20779ec12da2e116333c7c"),
        loads: &[LoadSpan {
            region: RomRegion::QSoundSamples,
            source_offset: 0x0,
            target_offset: 0x100000,
            len: 0x80000,
            group: 1,
            stride: 1,
            reverse_group: false,
        }],
    },
    RomFileSpec {
        name: "tk2-q4.4k",
        len: 0x80000,
        crc32: 0x36642e88,
        sha1: Some("8ab25b19e2b67215a5cb1f3aa81b9d26009cfeb8"),
        loads: &[LoadSpan {
            region: RomRegion::QSoundSamples,
            source_offset: 0x0,
            target_offset: 0x180000,
            len: 0x80000,
            group: 1,
            stride: 1,
            reverse_group: false,
        }],
    },
];

pub const WOFCH_LAYOUT: CpsLayout = CpsLayout {
    id: "wofch",
    title: "Tenchi wo Kurau II: Sekiheki no Tatakai (CPS Changer, Japan 921031)",
    parent: None,
    board: "CPS-B-21/TK263B/QSound",
    member_scope: CpsArchiveMemberScope::RootExact,
    runtime_profile: CpsRuntimeProfile {
        clocks: CPS1_QSOUND_CLOCK_PROFILE,
        input: CPS1_TWO_PLAYER_CHANGER_SIX_BUTTON_INPUT,
        audio_board: CpsAudioBoardProfile::QSound,
        eeprom: CpsEepromProfile::Eeprom93C46EightBit,
        protection: CpsProtectionProfile::MameCpsBTable,
        optional_peripherals: CpsOptionalPeripheralProfile::None,
        video: CpsVideoProfile::CpsB21DefTk263B,
        display_rotation: CpsDisplayRotation::None,
        dip_switches: [0xff; 3],
    },
    regions: REGIONS,
    files: FILES,
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_manifest_is_complete_and_supported() {
        assert_eq!(WOFCH_LAYOUT.files.len(), 15);
        assert!(WOFCH_LAYOUT.files.iter().all(|file| file.sha1.is_some()));
        assert!(WOFCH_LAYOUT.runtime_profile.is_supported_by_current_core());
        let names: Vec<String> = WOFCH_LAYOUT
            .files
            .iter()
            .map(|file| file.name.to_owned())
            .collect();
        assert_eq!(
            crate::romdb::match_layout_inventory(&names).map(|layout| layout.id),
            Some("wofch")
        );
    }
}
