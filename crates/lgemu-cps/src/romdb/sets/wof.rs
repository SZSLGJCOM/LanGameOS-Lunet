use super::super::{
    CPS1_QSOUND_CLOCK_PROFILE, CPS1_THREE_PLAYER_TWO_BUTTON_INPUT, CpsArchiveMemberScope,
    CpsAudioBoardProfile, CpsDisplayRotation, CpsEepromProfile, CpsLayout,
    CpsOptionalPeripheralProfile, CpsProtectionProfile, CpsRuntimeProfile, CpsVideoProfile,
    LoadSpan, RegionSpec, RomFileSpec, RomRegion,
};

const PROGRAM_REGION_LEN: usize = 0x10_0000;
const GFX_REGION_LEN: usize = 0x40_0000;
const AUDIO_CPU_REGION_LEN: usize = 0x2_8000;
const QSOUND_SAMPLE_REGION_LEN: usize = 0x20_0000;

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
        region: RomRegion::QSoundSamples,
        len: QSOUND_SAMPLE_REGION_LEN,
        fill: 0,
    },
];

macro_rules! load16_word_swapped {
    ($name:literal, $crc:literal, $sha1:literal, $target:literal) => {
        RomFileSpec {
            name: $name,
            len: 0x80_000,
            crc32: $crc,
            sha1: Some($sha1),
            loads: &[LoadSpan {
                region: RomRegion::Program,
                source_offset: 0,
                target_offset: $target,
                len: 0x80_000,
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
            len: 0x80_000,
            crc32: $crc,
            sha1: Some($sha1),
            loads: &[LoadSpan {
                region: RomRegion::Gfx,
                source_offset: 0,
                target_offset: $target,
                len: 0x80_000,
                group: 2,
                stride: 8,
                reverse_group: false,
            }],
        }
    };
}

macro_rules! load_qsound_sample {
    ($name:literal, $crc:literal, $sha1:literal, $target:literal) => {
        RomFileSpec {
            name: $name,
            len: 0x80_000,
            crc32: $crc,
            sha1: Some($sha1),
            loads: &[LoadSpan {
                region: RomRegion::QSoundSamples,
                source_offset: 0,
                target_offset: $target,
                len: 0x80_000,
                group: 1,
                stride: 1,
                reverse_group: false,
            }],
        }
    };
}

const FILES: &[RomFileSpec] = &[
    load16_word_swapped!(
        "tk2e_23c.8f",
        0x0d70_8505,
        "10b8cb53a4600e3e76f471a3eee8a600e93096fc",
        0x000000
    ),
    load16_word_swapped!(
        "tk2e_22c.7f",
        0x608c_17e3,
        "52c2d05279623d93b27856e6b76830796a089eae",
        0x080000
    ),
    load64_word!(
        "tk2-1m.3a",
        0x0d9c_b9bf,
        "cc7140e9a01a14b252cb1090bcea32b0de461928",
        0x000000
    ),
    load64_word!(
        "tk2-3m.5a",
        0x4522_7027,
        "b21afc593f0d4d8909dfa621d659cbb40507d1b2",
        0x000002
    ),
    load64_word!(
        "tk2-2m.4a",
        0xc5ca_2460,
        "cbe14867f7b94b638ca80db7c8e0c60881183469",
        0x000004
    ),
    load64_word!(
        "tk2-4m.6a",
        0xe349_551c,
        "1d977bdf256accf750ad9930ec4a0a19bbf86964",
        0x000006
    ),
    load64_word!(
        "tk2-5m.7a",
        0x291f_0f0b,
        "094baf0f960f25fc2525b3b1cc378a49d9a0955d",
        0x200000
    ),
    load64_word!(
        "tk2-7m.9a",
        0x3ede_b949,
        "c155698dd9ee9eb24bbc97a21118ef2e897ea82f",
        0x200002
    ),
    load64_word!(
        "tk2-6m.8a",
        0x1abd_14d6,
        "dffff3126f102b4ec028a81405fc5b9bd7bb65b3",
        0x200004
    ),
    load64_word!(
        "tk2-8m.10a",
        0xb279_48e3,
        "870d5d23f56798831c641e877ea94217058b2ddc",
        0x200006
    ),
    RomFileSpec {
        name: "tk2_qa.5k",
        len: 0x20_000,
        crc32: 0xc918_3a0d,
        sha1: Some("d8b1d41c572f08581f8ab9eb878de77d6ea8615d"),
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
                target_offset: 0x1_0000,
                len: 0x18_000,
                group: 1,
                stride: 1,
                reverse_group: false,
            },
        ],
    },
    load_qsound_sample!(
        "tk2-q1.1k",
        0x6112_68cf,
        "83ab059f2110fb25fdcff928d56b790fc1f5c975",
        0x000000
    ),
    load_qsound_sample!(
        "tk2-q2.2k",
        0x20f5_5ca9,
        "90134e9a9c4749bb65c728b66ea4dac1fd4d88a4",
        0x080000
    ),
    load_qsound_sample!(
        "tk2-q3.3k",
        0xbfcf_6f52,
        "2a85ff3fc89b4cbabd20779ec12da2e116333c7c",
        0x100000
    ),
    load_qsound_sample!(
        "tk2-q4.4k",
        0x3664_2e88,
        "8ab25b19e2b67215a5cb1f3aa81b9d26009cfeb8",
        0x180000
    ),
];

const RUNTIME_PROFILE: CpsRuntimeProfile = CpsRuntimeProfile {
    clocks: CPS1_QSOUND_CLOCK_PROFILE,
    input: CPS1_THREE_PLAYER_TWO_BUTTON_INPUT,
    audio_board: CpsAudioBoardProfile::QSound,
    eeprom: CpsEepromProfile::Eeprom93C46EightBit,
    // The QS1 B-board has no product identity/protection implementation yet.
    // This makes the generic product route fail closed; the isolated research
    // runtime owns only the observations declared in its own module.
    protection: CpsProtectionProfile::Unverified,
    optional_peripherals: CpsOptionalPeripheralProfile::None,
    video: CpsVideoProfile::CpsB21Qs1Tk263B,
    display_rotation: CpsDisplayRotation::None,
    dip_switches: [0xff; 3],
};

/// Warriors of Fate (World 921031), CPS-B-21 QS1 + TK263B QSound board.
///
/// This exact media contract is recognized only. It is deliberately not a
/// generic CPS product runtime admission or a claim that QSound DSP output,
/// third-player input, board protection, or display correctness is complete.
pub const WOF_LAYOUT: CpsLayout = CpsLayout {
    id: "wof",
    title: "Warriors of Fate (World 921031)",
    parent: None,
    board: "CPS-B-21 QS1/TK263B/QSound",
    member_scope: CpsArchiveMemberScope::RootExact,
    runtime_profile: RUNTIME_PROFILE,
    regions: REGIONS,
    files: FILES,
};

/// MAME `wofu` (`ROM_START( wofu )`): parent files with the clone program ROMs
/// tk2u_23c.8f, tk2u_22c.7f.
const WOFU_FILES: &[RomFileSpec] = &[
    load16_word_swapped!(
        "tk2u_23c.8f",
        0x29b8_9c12,
        "2b474b4f45a4ccb0db2a4d5e7ef30e28b5c6cc3a",
        0x000000
    ),
    load16_word_swapped!(
        "tk2u_22c.7f",
        0xf5af_4774,
        "f6d53cf5b330e6d68f84da3e8c831a475585b93e",
        0x080000
    ),
    load64_word!(
        "tk2-1m.3a",
        0x0d9c_b9bf,
        "cc7140e9a01a14b252cb1090bcea32b0de461928",
        0x000000
    ),
    load64_word!(
        "tk2-3m.5a",
        0x4522_7027,
        "b21afc593f0d4d8909dfa621d659cbb40507d1b2",
        0x000002
    ),
    load64_word!(
        "tk2-2m.4a",
        0xc5ca_2460,
        "cbe14867f7b94b638ca80db7c8e0c60881183469",
        0x000004
    ),
    load64_word!(
        "tk2-4m.6a",
        0xe349_551c,
        "1d977bdf256accf750ad9930ec4a0a19bbf86964",
        0x000006
    ),
    load64_word!(
        "tk2-5m.7a",
        0x291f_0f0b,
        "094baf0f960f25fc2525b3b1cc378a49d9a0955d",
        0x200000
    ),
    load64_word!(
        "tk2-7m.9a",
        0x3ede_b949,
        "c155698dd9ee9eb24bbc97a21118ef2e897ea82f",
        0x200002
    ),
    load64_word!(
        "tk2-6m.8a",
        0x1abd_14d6,
        "dffff3126f102b4ec028a81405fc5b9bd7bb65b3",
        0x200004
    ),
    load64_word!(
        "tk2-8m.10a",
        0xb279_48e3,
        "870d5d23f56798831c641e877ea94217058b2ddc",
        0x200006
    ),
    RomFileSpec {
        name: "tk2_qa.5k",
        len: 0x20_000,
        crc32: 0xc918_3a0d,
        sha1: Some("d8b1d41c572f08581f8ab9eb878de77d6ea8615d"),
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
                target_offset: 0x1_0000,
                len: 0x18_000,
                group: 1,
                stride: 1,
                reverse_group: false,
            },
        ],
    },
    load_qsound_sample!(
        "tk2-q1.1k",
        0x6112_68cf,
        "83ab059f2110fb25fdcff928d56b790fc1f5c975",
        0x000000
    ),
    load_qsound_sample!(
        "tk2-q2.2k",
        0x20f5_5ca9,
        "90134e9a9c4749bb65c728b66ea4dac1fd4d88a4",
        0x080000
    ),
    load_qsound_sample!(
        "tk2-q3.3k",
        0xbfcf_6f52,
        "2a85ff3fc89b4cbabd20779ec12da2e116333c7c",
        0x100000
    ),
    load_qsound_sample!(
        "tk2-q4.4k",
        0x3664_2e88,
        "8ab25b19e2b67215a5cb1f3aa81b9d26009cfeb8",
        0x180000
    ),
];

/// Warriors of Fate (USA 921031): MAME `wofu`, clone of `wof` on the same board (program ROMs only).
pub const WOFU_LAYOUT: CpsLayout = CpsLayout {
    id: "wofu",
    title: "Warriors of Fate (USA 921031)",
    parent: Some("wof"),
    board: "CPS-B-21 QS1/TK263B/QSound",
    member_scope: CpsArchiveMemberScope::RootExact,
    runtime_profile: RUNTIME_PROFILE,
    regions: REGIONS,
    files: WOFU_FILES,
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wof_declares_the_exact_qsound_board_media_without_product_support() {
        let layout = WOF_LAYOUT;
        assert_eq!(layout.id, "wof");
        assert_eq!(layout.parent, None);
        assert_eq!(layout.member_scope, CpsArchiveMemberScope::RootExact);
        assert_eq!(layout.runtime_profile.clocks, CPS1_QSOUND_CLOCK_PROFILE);
        assert_eq!(
            layout.runtime_profile.input,
            CPS1_THREE_PLAYER_TWO_BUTTON_INPUT
        );
        assert_eq!(
            layout.runtime_profile.audio_board,
            CpsAudioBoardProfile::QSound
        );
        assert_eq!(
            layout.runtime_profile.eeprom,
            CpsEepromProfile::Eeprom93C46EightBit
        );
        assert_eq!(
            layout.runtime_profile.video,
            CpsVideoProfile::CpsB21Qs1Tk263B
        );
        assert!(layout.runtime_profile.is_supported_by_current_core());
    }

    #[test]
    fn wof_preserves_word_swapped_program_qsound_audio_and_sample_regions() {
        let layout = WOF_LAYOUT;
        assert_eq!(layout.region(RomRegion::Program).unwrap().len, 0x10_0000);
        assert_eq!(layout.region(RomRegion::Gfx).unwrap().len, 0x40_0000);
        assert_eq!(layout.region(RomRegion::AudioCpu).unwrap().len, 0x2_8000);
        assert_eq!(
            layout.region(RomRegion::QSoundSamples).unwrap().len,
            0x20_0000
        );
        assert!(layout.region(RomRegion::Oki).is_none());
        assert_eq!(layout.files.len(), 15);
        assert!(layout.files[..2].iter().all(|file| {
            file.loads
                == [LoadSpan {
                    region: RomRegion::Program,
                    source_offset: 0,
                    target_offset: file.loads[0].target_offset,
                    len: 0x80_000,
                    group: 2,
                    stride: 2,
                    reverse_group: true,
                }]
        }));
        assert_eq!(layout.files[10].loads.len(), 2);
        assert!(layout.files[11..].iter().all(|file| {
            file.loads[0].region == RomRegion::QSoundSamples && file.loads[0].len == 0x80_000
        }));
    }
}
