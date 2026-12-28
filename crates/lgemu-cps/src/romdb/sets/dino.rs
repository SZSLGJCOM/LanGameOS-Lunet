use super::super::{
    CPS1_QSOUND_CLOCK_PROFILE, CPS1_THREE_PLAYER_TWO_BUTTON_INPUT, CpsArchiveMemberScope,
    CpsAudioBoardProfile, CpsDisplayRotation, CpsEepromProfile, CpsLayout,
    CpsOptionalPeripheralProfile, CpsProtectionProfile, CpsRuntimeProfile, CpsVideoProfile,
    LoadSpan, RegionSpec, RomFileSpec, RomRegion,
};

const PROGRAM_REGION_LEN: usize = 0x18_0000;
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
        "cde_23a.8f",
        0x8f4e_585e,
        "55ecba3652066cdafad140c4524b1fc81228e69b",
        0x000000
    ),
    load16_word_swapped!(
        "cde_22a.7f",
        0x9278_aa12,
        "58cbbd53a98abe640ccb233f8dbd8ca6d63475e7",
        0x080000
    ),
    load16_word_swapped!(
        "cde_21a.6f",
        0x66d2_3de2,
        "19b8a365f630411d524d055459020f4c8cf930f1",
        0x100000
    ),
    load64_word!(
        "cd-1m.3a",
        0x8da4_f917,
        "4f7b2304b7d9b545d6707d7ec921d3e28200699d",
        0x000000
    ),
    load64_word!(
        "cd-3m.5a",
        0x6c40_f603,
        "cdbd11dfcec08e87355d7e21e9fd39f7eacab016",
        0x000002
    ),
    load64_word!(
        "cd-2m.4a",
        0x09c8_fc2d,
        "d0c0a1258ec5dd484ab6ec1c5663425431f929ee",
        0x000004
    ),
    load64_word!(
        "cd-4m.6a",
        0x637f_f38f,
        "859926b33b9955b3ed67471c61faa442d42b9696",
        0x000006
    ),
    load64_word!(
        "cd-5m.7a",
        0x470b_efee,
        "a42e38319e9b7424381352512f11bd8edf0bbb96",
        0x200000
    ),
    load64_word!(
        "cd-7m.9a",
        0x22bf_b7a3,
        "c44959bd3d42b9fc8ecb482dfaf63fbd469d2c3e",
        0x200002
    ),
    load64_word!(
        "cd-6m.8a",
        0xe759_9ac4,
        "0e788a38547a8701115d01190ddeaca64388db4d",
        0x200004
    ),
    load64_word!(
        "cd-8m.10a",
        0x211b_4b15,
        "374f6b185faa0f14f5c45b9b1d60d0772d93fb17",
        0x200006
    ),
    RomFileSpec {
        name: "cd_q.5k",
        len: 0x20_000,
        crc32: 0x605f_db0b,
        sha1: Some("9da90ddc6513aaaf2260f0c69719c6b0e585ba8c"),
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
        "cd-q1.1k",
        0x6092_7775,
        "f8599bc84c38573ebbe8685822c58b6a38b50462",
        0x000000
    ),
    load_qsound_sample!(
        "cd-q2.2k",
        0x770f_4c47,
        "fec8ef00a6669d4d5e37787ecc7b58ee46709326",
        0x080000
    ),
    load_qsound_sample!(
        "cd-q3.3k",
        0x2f27_3ffc,
        "f0de462f6c4d251911258e0ebd886152c14d1586",
        0x100000
    ),
    load_qsound_sample!(
        "cd-q4.4k",
        0x2c67_821d,
        "6e2528d0b22508300a6a142a796dd3bf53a66946",
        0x180000
    ),
];

const RUNTIME_PROFILE: CpsRuntimeProfile = CpsRuntimeProfile {
    clocks: CPS1_QSOUND_CLOCK_PROFILE,
    input: CPS1_THREE_PLAYER_TWO_BUTTON_INPUT,
    audio_board: CpsAudioBoardProfile::QSound,
    eeprom: CpsEepromProfile::Eeprom93C46EightBit,
    // The QS2 B-board has no product identity/protection implementation yet.
    // This makes the generic product route fail closed; the isolated research
    // runtime owns only the observations declared in its own module.
    protection: CpsProtectionProfile::Unverified,
    optional_peripherals: CpsOptionalPeripheralProfile::None,
    video: CpsVideoProfile::CpsB21Qs2Cd63B,
    display_rotation: CpsDisplayRotation::None,
    dip_switches: [0xff; 3],
};

/// Cadillacs and Dinosaurs (World 930201), CPS-B-21 QS2 + CD63B QSound board.
///
/// This exact media contract is recognized only. It is deliberately not a
/// generic CPS product runtime admission or a claim that QSound DSP output,
/// third-player input, board protection, or display correctness is complete.
pub const DINO_LAYOUT: CpsLayout = CpsLayout {
    id: "dino",
    title: "Cadillacs and Dinosaurs (World 930201)",
    parent: None,
    board: "CPS-B-21 QS2/CD63B/QSound",
    member_scope: CpsArchiveMemberScope::RootExact,
    runtime_profile: RUNTIME_PROFILE,
    regions: REGIONS,
    files: FILES,
};

/// MAME `dinoj` (`ROM_START( dinoj )`): parent files with the clone program ROMs
/// cdj_23a.8f, cdj_22a.7f.
const DINOJ_FILES: &[RomFileSpec] = &[
    load16_word_swapped!(
        "cdj_23a.8f",
        0x5f3e_ce96,
        "33ffb08ff8c5d3bfb2fa17fa00f254da2fc61f44",
        0x000000
    ),
    load16_word_swapped!(
        "cdj_22a.7f",
        0xa0d8_de29,
        "79d916f181804b6176581efe2a1b7f210ec79c07",
        0x080000
    ),
    load16_word_swapped!(
        "cde_21a.6f",
        0x66d2_3de2,
        "19b8a365f630411d524d055459020f4c8cf930f1",
        0x100000
    ),
    load64_word!(
        "cd-1m.3a",
        0x8da4_f917,
        "4f7b2304b7d9b545d6707d7ec921d3e28200699d",
        0x000000
    ),
    load64_word!(
        "cd-3m.5a",
        0x6c40_f603,
        "cdbd11dfcec08e87355d7e21e9fd39f7eacab016",
        0x000002
    ),
    load64_word!(
        "cd-2m.4a",
        0x09c8_fc2d,
        "d0c0a1258ec5dd484ab6ec1c5663425431f929ee",
        0x000004
    ),
    load64_word!(
        "cd-4m.6a",
        0x637f_f38f,
        "859926b33b9955b3ed67471c61faa442d42b9696",
        0x000006
    ),
    load64_word!(
        "cd-5m.7a",
        0x470b_efee,
        "a42e38319e9b7424381352512f11bd8edf0bbb96",
        0x200000
    ),
    load64_word!(
        "cd-7m.9a",
        0x22bf_b7a3,
        "c44959bd3d42b9fc8ecb482dfaf63fbd469d2c3e",
        0x200002
    ),
    load64_word!(
        "cd-6m.8a",
        0xe759_9ac4,
        "0e788a38547a8701115d01190ddeaca64388db4d",
        0x200004
    ),
    load64_word!(
        "cd-8m.10a",
        0x211b_4b15,
        "374f6b185faa0f14f5c45b9b1d60d0772d93fb17",
        0x200006
    ),
    RomFileSpec {
        name: "cd_q.5k",
        len: 0x20_000,
        crc32: 0x605f_db0b,
        sha1: Some("9da90ddc6513aaaf2260f0c69719c6b0e585ba8c"),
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
        "cd-q1.1k",
        0x6092_7775,
        "f8599bc84c38573ebbe8685822c58b6a38b50462",
        0x000000
    ),
    load_qsound_sample!(
        "cd-q2.2k",
        0x770f_4c47,
        "fec8ef00a6669d4d5e37787ecc7b58ee46709326",
        0x080000
    ),
    load_qsound_sample!(
        "cd-q3.3k",
        0x2f27_3ffc,
        "f0de462f6c4d251911258e0ebd886152c14d1586",
        0x100000
    ),
    load_qsound_sample!(
        "cd-q4.4k",
        0x2c67_821d,
        "6e2528d0b22508300a6a142a796dd3bf53a66946",
        0x180000
    ),
];

/// Cadillacs: Kyouryuu Shin Seiki (Japan 930201): MAME `dinoj`, clone of `dino` on the same board (program ROMs only).
pub const DINOJ_LAYOUT: CpsLayout = CpsLayout {
    id: "dinoj",
    title: "Cadillacs: Kyouryuu Shin Seiki (Japan 930201)",
    parent: Some("dino"),
    board: "CPS-B-21 QS2/CD63B/QSound",
    member_scope: CpsArchiveMemberScope::RootExact,
    runtime_profile: RUNTIME_PROFILE,
    regions: REGIONS,
    files: DINOJ_FILES,
};

/// MAME `dinoa` (`ROM_START( dinoa )`): parent files with the clone program ROMs
/// cdt_23.8f, cdt_22.7f, cdt_21.6f.
const DINOA_FILES: &[RomFileSpec] = &[
    load16_word_swapped!(
        "cdt_23.8f",
        0xf477_f7a0,
        "bad4979093ced8ae09273454c80de704b798e590",
        0x000000
    ),
    load16_word_swapped!(
        "cdt_22.7f",
        0x1e53_4ca5,
        "8233a1a5de2a1fdd2b1c2b8616eda29db4be725a",
        0x080000
    ),
    load16_word_swapped!(
        "cdt_21.6f",
        0x74b0_4329,
        "138db4749acfb922bb31023cc0203df40e467fba",
        0x100000
    ),
    load64_word!(
        "cd-1m.3a",
        0x8da4_f917,
        "4f7b2304b7d9b545d6707d7ec921d3e28200699d",
        0x000000
    ),
    load64_word!(
        "cd-3m.5a",
        0x6c40_f603,
        "cdbd11dfcec08e87355d7e21e9fd39f7eacab016",
        0x000002
    ),
    load64_word!(
        "cd-2m.4a",
        0x09c8_fc2d,
        "d0c0a1258ec5dd484ab6ec1c5663425431f929ee",
        0x000004
    ),
    load64_word!(
        "cd-4m.6a",
        0x637f_f38f,
        "859926b33b9955b3ed67471c61faa442d42b9696",
        0x000006
    ),
    load64_word!(
        "cd-5m.7a",
        0x470b_efee,
        "a42e38319e9b7424381352512f11bd8edf0bbb96",
        0x200000
    ),
    load64_word!(
        "cd-7m.9a",
        0x22bf_b7a3,
        "c44959bd3d42b9fc8ecb482dfaf63fbd469d2c3e",
        0x200002
    ),
    load64_word!(
        "cd-6m.8a",
        0xe759_9ac4,
        "0e788a38547a8701115d01190ddeaca64388db4d",
        0x200004
    ),
    load64_word!(
        "cd-8m.10a",
        0x211b_4b15,
        "374f6b185faa0f14f5c45b9b1d60d0772d93fb17",
        0x200006
    ),
    RomFileSpec {
        name: "cd_q.5k",
        len: 0x20_000,
        crc32: 0x605f_db0b,
        sha1: Some("9da90ddc6513aaaf2260f0c69719c6b0e585ba8c"),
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
        "cd-q1.1k",
        0x6092_7775,
        "f8599bc84c38573ebbe8685822c58b6a38b50462",
        0x000000
    ),
    load_qsound_sample!(
        "cd-q2.2k",
        0x770f_4c47,
        "fec8ef00a6669d4d5e37787ecc7b58ee46709326",
        0x080000
    ),
    load_qsound_sample!(
        "cd-q3.3k",
        0x2f27_3ffc,
        "f0de462f6c4d251911258e0ebd886152c14d1586",
        0x100000
    ),
    load_qsound_sample!(
        "cd-q4.4k",
        0x2c67_821d,
        "6e2528d0b22508300a6a142a796dd3bf53a66946",
        0x180000
    ),
];

/// Cadillacs and Dinosaurs (Asia TW 930223): MAME `dinoa`, clone of `dino` on the same board (program ROMs only).
pub const DINOA_LAYOUT: CpsLayout = CpsLayout {
    id: "dinoa",
    title: "Cadillacs and Dinosaurs (Asia TW 930223)",
    parent: Some("dino"),
    board: "CPS-B-21 QS2/CD63B/QSound",
    member_scope: CpsArchiveMemberScope::RootExact,
    runtime_profile: RUNTIME_PROFILE,
    regions: REGIONS,
    files: DINOA_FILES,
};

/// MAME `dinou` (`ROM_START( dinou )`): parent files with the clone program ROMs
/// cdu_23a.8f, cdu_22a.7f.
const DINOU_FILES: &[RomFileSpec] = &[
    load16_word_swapped!(
        "cdu_23a.8f",
        0x7c25_43cd,
        "6b7a90392fe4c31b2d57620b0ddcb3412401efc3",
        0x000000
    ),
    load16_word_swapped!(
        "cdu_22a.7f",
        0xd19f_981e,
        "acb951caba3867c21149286185b94beb37721bd2",
        0x080000
    ),
    load16_word_swapped!(
        "cde_21a.6f",
        0x66d2_3de2,
        "19b8a365f630411d524d055459020f4c8cf930f1",
        0x100000
    ),
    load64_word!(
        "cd-1m.3a",
        0x8da4_f917,
        "4f7b2304b7d9b545d6707d7ec921d3e28200699d",
        0x000000
    ),
    load64_word!(
        "cd-3m.5a",
        0x6c40_f603,
        "cdbd11dfcec08e87355d7e21e9fd39f7eacab016",
        0x000002
    ),
    load64_word!(
        "cd-2m.4a",
        0x09c8_fc2d,
        "d0c0a1258ec5dd484ab6ec1c5663425431f929ee",
        0x000004
    ),
    load64_word!(
        "cd-4m.6a",
        0x637f_f38f,
        "859926b33b9955b3ed67471c61faa442d42b9696",
        0x000006
    ),
    load64_word!(
        "cd-5m.7a",
        0x470b_efee,
        "a42e38319e9b7424381352512f11bd8edf0bbb96",
        0x200000
    ),
    load64_word!(
        "cd-7m.9a",
        0x22bf_b7a3,
        "c44959bd3d42b9fc8ecb482dfaf63fbd469d2c3e",
        0x200002
    ),
    load64_word!(
        "cd-6m.8a",
        0xe759_9ac4,
        "0e788a38547a8701115d01190ddeaca64388db4d",
        0x200004
    ),
    load64_word!(
        "cd-8m.10a",
        0x211b_4b15,
        "374f6b185faa0f14f5c45b9b1d60d0772d93fb17",
        0x200006
    ),
    RomFileSpec {
        name: "cd_q.5k",
        len: 0x20_000,
        crc32: 0x605f_db0b,
        sha1: Some("9da90ddc6513aaaf2260f0c69719c6b0e585ba8c"),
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
        "cd-q1.1k",
        0x6092_7775,
        "f8599bc84c38573ebbe8685822c58b6a38b50462",
        0x000000
    ),
    load_qsound_sample!(
        "cd-q2.2k",
        0x770f_4c47,
        "fec8ef00a6669d4d5e37787ecc7b58ee46709326",
        0x080000
    ),
    load_qsound_sample!(
        "cd-q3.3k",
        0x2f27_3ffc,
        "f0de462f6c4d251911258e0ebd886152c14d1586",
        0x100000
    ),
    load_qsound_sample!(
        "cd-q4.4k",
        0x2c67_821d,
        "6e2528d0b22508300a6a142a796dd3bf53a66946",
        0x180000
    ),
];

/// Cadillacs and Dinosaurs (USA 930201): MAME `dinou`, clone of `dino` on the same board (program ROMs only).
pub const DINOU_LAYOUT: CpsLayout = CpsLayout {
    id: "dinou",
    title: "Cadillacs and Dinosaurs (USA 930201)",
    parent: Some("dino"),
    board: "CPS-B-21 QS2/CD63B/QSound",
    member_scope: CpsArchiveMemberScope::RootExact,
    runtime_profile: RUNTIME_PROFILE,
    regions: REGIONS,
    files: DINOU_FILES,
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dino_declares_the_exact_qsound_board_media_without_product_support() {
        let layout = DINO_LAYOUT;
        assert_eq!(layout.id, "dino");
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
            CpsVideoProfile::CpsB21Qs2Cd63B
        );
        assert!(layout.runtime_profile.is_supported_by_current_core());
    }

    #[test]
    fn dino_preserves_word_swapped_program_qsound_audio_and_sample_regions() {
        let layout = DINO_LAYOUT;
        assert_eq!(layout.region(RomRegion::Program).unwrap().len, 0x18_0000);
        assert_eq!(layout.region(RomRegion::Gfx).unwrap().len, 0x40_0000);
        assert_eq!(layout.region(RomRegion::AudioCpu).unwrap().len, 0x2_8000);
        assert_eq!(
            layout.region(RomRegion::QSoundSamples).unwrap().len,
            0x20_0000
        );
        assert!(layout.region(RomRegion::Oki).is_none());
        assert_eq!(layout.files.len(), 16);
        assert!(layout.files[..3].iter().all(|file| {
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
        assert_eq!(layout.files[11].loads.len(), 2);
        assert!(layout.files[12..].iter().all(|file| {
            file.loads[0].region == RomRegion::QSoundSamples && file.loads[0].len == 0x80_000
        }));
    }
}
