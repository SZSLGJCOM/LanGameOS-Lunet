#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RomRegion {
    Program,
    Gfx,
    AudioCpu,
    Oki,
    /// QSound sample ROMs on CPS-QSound boards. These bytes are never routed
    /// through the CPS-1 MSM6295 path.
    QSoundSamples,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RegionSpec {
    pub region: RomRegion,
    pub len: usize,
    pub fill: u8,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LoadSpan {
    pub region: RomRegion,
    pub source_offset: usize,
    pub target_offset: usize,
    pub len: usize,
    pub group: usize,
    pub stride: usize,
    pub reverse_group: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RomFileSpec {
    pub name: &'static str,
    pub len: usize,
    pub crc32: u32,
    pub sha1: Option<&'static str>,
    pub loads: &'static [LoadSpan],
}

/// Defines how declared ROM member names are matched within a ZIP archive.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CpsArchiveMemberScope {
    /// A ROM may appear in an archive subdirectory, but its basename must be unique.
    UniqueBasename,
    /// A ROM must appear at the archive root with its declared filename.
    RootExact,
}

/// Selects the CPS-B register map used by the video hardware.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CpsVideoProfile {
    CpsB11Stf29,
    CpsB17Stf29,
    /// CPS-B-05 registers paired with the YI24B graphics mapper.
    CpsB05Yi24B,
    /// CPS-B-21 BT1 register placement paired with the RT24B graphics mapper.
    CpsB21Rt24B,
    /// CPS-B-03 registers paired with the WL24B graphics mapper.
    CpsB03Wl24B,
    /// CPS-B-04 registers paired with the S224B graphics mapper used by Final Fight.
    CpsB04S224B,
    /// CPS-B-21 BT4 registers paired with the KR63B mapper used by Knights of the Round.
    /// CPS-B-21 BT4 / KR63B three-player cabinet path used by Knights of the Round.
    CpsB21Bt4Kr63B,
    /// CPS-B-21 BT3 registers paired with the CC63B mapper used by Captain Commando.
    /// CPS-B-21 BT3 / CC63B four-player cabinet path used by Captain Commando.
    CpsB21Bt3Cc63B,
    /// CPS-B-21 QS1 registers paired with the TK263B graphics mapper used by
    /// Warriors of Fate. This is research-only until its full board path is
    /// qualified independently of the normal CPS-1 product core.
    CpsB21Qs1Tk263B,
    /// CPS-B-21 QS2 registers paired with the CD63B graphics mapper used by
    /// Cadillacs and Dinosaurs. This is research-only until its full board
    /// path is qualified independently of the normal CPS-1 product core.
    CpsB21Qs2Cd63B,
    /// CPS-B-01 registers (no identity port) paired with the ST24M1 graphics mapper used by
    /// Strider.
    CpsB01St24M1,
    /// CPS-B-01 registers paired with the DM620 graphics mapper used by Ghouls'n Ghosts.
    CpsB01Dm620,
    /// CPS-B-21 default wiring (MAME `CPS_B_21_DEF`) paired with the S9263B mapper (sf2ce).
    CpsB21DefS9263B,
    /// MAME `CPS_B_02` + `mapper_TK24B1` (dynwar).
    CpsB02Tk24b1,
    /// MAME `CPS_B_11` + `mapper_AR24B` (unsquad).
    CpsB11Ar24B,
    /// MAME `CPS_B_12` + `mapper_O224B` (mercs).
    CpsB12O224B,
    /// MAME `CPS_B_13` + `mapper_MS24B` (msword).
    CpsB13Ms24B,
    /// MAME `CPS_B_14` + `mapper_CK24B` (mtwins).
    CpsB14Ck24B,
    /// MAME `CPS_B_15` + `mapper_NM24B` (nemo).
    CpsB15Nm24B,
    /// MAME `CPS_B_16` + `mapper_CA24B` (cawing).
    CpsB16Ca24B,
    /// MAME `CPS_B_21_BT2` + `mapper_KD29B` (kod).
    CpsB21Bt2Kd29B,
    /// MAME `CPS_B_04` + `mapper_VA24B` (varth).
    CpsB04Va24B,
    /// MAME `CPS_B_21_DEF` + `mapper_RCM63B` (megaman).
    CpsB21DefRcm63B,
    /// MAME `CPS_B_21_DEF` + `mapper_PKB10B` (pnickj).
    CpsB21DefPkb10B,
    /// MAME `CPS_B_21_DEF` + `mapper_pokonyan` (pokonyan).
    CpsB21DefPokonyan,
    /// MAME `CPS_B_01` + `mapper_LW621` (forgottn).
    CpsB01Lw621,
    /// MAME `CPS_B_21_BT7` + `mapper_QD22B` (qad).
    CpsB21Bt7Qd22B,
    /// MAME `CPS_B_21_DEF` + `mapper_TN2292` (qtono2j).
    CpsB21DefTn2292,
    /// MAME `CPS_B_21_DEF` + `mapper_CP1B1F` (pang3).
    CpsB21DefCp1b1f,
    /// MAME `CPS_B_21_DEF` + `mapper_TK263B` (wofch).
    CpsB21DefTk263B,
    /// MAME `CPS_B_21_QS3` + `mapper_PS63B` (punisher).
    CpsB21Qs3Ps63B,
    /// MAME `CPS_B_21_QS4` + `mapper_MB63B` (slammast).
    CpsB21Qs4Mb63B,
    /// MAME `CPS_B_21_QS5` + `mapper_MB63B` (mbombrd).
    CpsB21Qs5Mb63B,
}

/// Presentation rotation applied after the CPS board has rendered its native raster.
///
/// The board framebuffer always remains in its native `384×224` scan order. A layout can request
/// a deterministic display transform for the player-facing surface without changing board video
/// timing, register coordinates, or raw-frame diagnostics.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CpsDisplayRotation {
    None,
    CounterClockwise90,
}

/// Clock domains consumed by the current CPS-1 runtime.
///
/// Keeping the clocks in the exact-set profile prevents a future board revision from silently
/// inheriting the scheduler's current fixed values. A registered set can still
/// be unavailable for local execution when its clock profile is unsupported by
/// the current runtime; that technical limitation is independent from its
/// development-assessment status.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CpsClockProfile {
    pub main_cpu_hz: u32,
    pub pixel_hz: u32,
    pub audio_cpu_hz: u32,
    pub ym2151_hz: u32,
    pub msm6295_hz: u32,
}

/// Clock profile implemented by the current CPS-1 scheduler and audio path.
pub const CPS1_STANDARD_CLOCK_PROFILE: CpsClockProfile = CpsClockProfile {
    main_cpu_hz: 10_000_000,
    pixel_hz: 8_000_000,
    audio_cpu_hz: 3_579_545,
    ym2151_hz: 3_579_545,
    msm6295_hz: 1_000_000,
};

/// "Dash" CPS-1 boards (MAME `cps1_12MHz`, e.g. sf2ce) run the 68000 at 12 MHz; video and
/// YM2151/MSM6295 audio clocks are unchanged.
pub const CPS1_12MHZ_CLOCK_PROFILE: CpsClockProfile = CpsClockProfile {
    main_cpu_hz: 12_000_000,
    pixel_hz: 8_000_000,
    audio_cpu_hz: 3_579_545,
    ym2151_hz: 3_579_545,
    msm6295_hz: 1_000_000,
};

/// CPS-QSound boards replace the original CPS-1 YM2151/MSM6295 audio subsystem with an 8 MHz
/// Kabuki Z80 and the QSound DSP. Zero marks an absent YM2151/MSM6295 clock rather than a
/// schedulable device.
pub const CPS1_QSOUND_CLOCK_PROFILE: CpsClockProfile = CpsClockProfile {
    main_cpu_hz: 12_000_000,
    pixel_hz: 8_000_000,
    audio_cpu_hz: 8_000_000,
    ym2151_hz: 0,
    msm6295_hz: 0,
};

/// Digital cabinet controls declared by one exact CPS-1 set.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CpsJoystickProfile {
    EightWayDigital,
    /// The panel has no joystick; the direction bits of the player byte are not driven.
    NotWired,
}

/// Additional cabinet button wiring outside the ordinary per-player input byte.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CpsExtraButtonProfile {
    None,
    /// Three additional action buttons per player on the CPS-B IN2 port.
    ThreeButtonsPerPlayer,
    /// A fourth action button on bit 7 of each player's `IN1` byte (CPS-1 quiz panels and
    /// later QSound titles).
    FourthButtonInPlayerByte,
    /// CPS Changer pad: button 4 on bit 7 of each player's `IN1` byte, button 5 on `IN0`
    /// bits 0/1 and button 6 on `IN0` bits 6/7.
    ChangerSixButtons,
}

/// Exact-set cabinet input shape declared by a CPS-1 board.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CpsInputProfile {
    pub players: u8,
    pub joystick: CpsJoystickProfile,
    /// Action buttons carried in each player's ordinary input byte.
    pub primary_action_buttons_per_player: u8,
    pub extra_buttons: CpsExtraButtonProfile,
}

impl CpsInputProfile {
    pub const fn action_buttons_per_player(self) -> u8 {
        self.primary_action_buttons_per_player
            + match self.extra_buttons {
                CpsExtraButtonProfile::None => 0,
                CpsExtraButtonProfile::ThreeButtonsPerPlayer => 3,
                CpsExtraButtonProfile::FourthButtonInPlayerByte => 1,
                CpsExtraButtonProfile::ChangerSixButtons => 3,
            }
    }
}

pub const CPS1_TWO_PLAYER_ONE_BUTTON_INPUT: CpsInputProfile = CpsInputProfile {
    players: 2,
    joystick: CpsJoystickProfile::EightWayDigital,
    primary_action_buttons_per_player: 1,
    extra_buttons: CpsExtraButtonProfile::None,
};

pub const CPS1_TWO_PLAYER_TWO_BUTTON_INPUT: CpsInputProfile = CpsInputProfile {
    players: 2,
    joystick: CpsJoystickProfile::EightWayDigital,
    primary_action_buttons_per_player: 2,
    extra_buttons: CpsExtraButtonProfile::None,
};

pub const CPS1_TWO_PLAYER_THREE_BUTTON_INPUT: CpsInputProfile = CpsInputProfile {
    players: 2,
    joystick: CpsJoystickProfile::EightWayDigital,
    primary_action_buttons_per_player: 3,
    extra_buttons: CpsExtraButtonProfile::None,
};

pub const CPS1_TWO_PLAYER_SIX_BUTTON_INPUT: CpsInputProfile = CpsInputProfile {
    players: 2,
    joystick: CpsJoystickProfile::EightWayDigital,
    primary_action_buttons_per_player: 3,
    extra_buttons: CpsExtraButtonProfile::ThreeButtonsPerPlayer,
};

/// CPS-1 quiz panel: four answer buttons per player and no joystick.
pub const CPS1_TWO_PLAYER_QUIZ_FOUR_BUTTON_INPUT: CpsInputProfile = CpsInputProfile {
    players: 2,
    joystick: CpsJoystickProfile::NotWired,
    primary_action_buttons_per_player: 3,
    extra_buttons: CpsExtraButtonProfile::FourthButtonInPlayerByte,
};

/// CPS Changer six-button pad for two players.
pub const CPS1_TWO_PLAYER_CHANGER_SIX_BUTTON_INPUT: CpsInputProfile = CpsInputProfile {
    players: 2,
    joystick: CpsJoystickProfile::EightWayDigital,
    primary_action_buttons_per_player: 3,
    extra_buttons: CpsExtraButtonProfile::ChangerSixButtons,
};

/// Three-player CPS-QSound cabinet wiring used by titles such as Dino and Warriors of Fate.
/// The current product input adapter is intentionally two-player only, so this remains
/// recognition/research metadata until the third input port is implemented end to end.
pub const CPS1_THREE_PLAYER_TWO_BUTTON_INPUT: CpsInputProfile = CpsInputProfile {
    players: 3,
    joystick: CpsJoystickProfile::EightWayDigital,
    primary_action_buttons_per_player: 2,
    extra_buttons: CpsExtraButtonProfile::None,
};

/// Four-player CPS-1 cabinet wiring used by titles such as Captain Commando.
/// The current product input adapter is intentionally two-player only, so this remains
/// recognition/research metadata until the fourth input port is implemented end to end.
pub const CPS1_FOUR_PLAYER_TWO_BUTTON_INPUT: CpsInputProfile = CpsInputProfile {
    players: 4,
    joystick: CpsJoystickProfile::EightWayDigital,
    primary_action_buttons_per_player: 2,
    extra_buttons: CpsExtraButtonProfile::None,
};

/// Four-player, three-button CPS-QSound wiring (Saturday Night Slam Masters family). Players
/// 3 and 4 carry their third button on bit 7 of the player 1/2 `IN1` bytes.
pub const CPS1_FOUR_PLAYER_THREE_BUTTON_INPUT: CpsInputProfile = CpsInputProfile {
    players: 4,
    joystick: CpsJoystickProfile::EightWayDigital,
    primary_action_buttons_per_player: 3,
    extra_buttons: CpsExtraButtonProfile::None,
};

/// Sound-board topology exposed by the current CPS-1 runtime.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CpsAudioBoardProfile {
    Ym2151Msm6295,
    QSound,
}

/// EEPROM requirement for an exact set.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CpsEepromProfile {
    NotPresent,
    /// 93C46 serial EEPROM configured for eight-bit words on CPS-QSound boards.
    Eeprom93C46EightBit,
    /// 93C46 serial EEPROM configured for sixteen-bit words, switched onto the 68000 bus at
    /// CPS-B register 0x3a by the Pang! 3 Mach215.
    Eeprom93C46SixteenBitOnCpsB,
    /// Developer media without an exact registered layout cannot claim EEPROM behavior.
    Unverified,
}

/// Protection behavior implemented for the selected CPS-B revision.
///
/// These variants deliberately promise only the board identity readback used by the current core;
/// they are not a claim of general CPS protection-device coverage.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CpsProtectionProfile {
    CpsB05IdentityOnly,
    CpsB11IdentityOnly,
    CpsB17IdentityOnly,
    /// CPS-B-21 BT1 identity and its two-factor multiplication readback.
    CpsB21Bt1Multiply,
    /// Developer media without an exact registered layout cannot claim protection behavior.
    Unverified,
    /// CPS-B-03 identity readback used by the WL24B board.
    CpsB03IdentityOnly,
    /// CPS-B-04 identity readback used by the S224B Final Fight board.
    CpsB04IdentityOnly,
    /// CPS-B-21 BT4 identity readback used by the KR63B Knights of the Round board.
    CpsB21Bt4IdentityOnly,
    /// CPS-B-21 BT3 identity readback used by the CC63B Captain Commando board.
    CpsB21Bt3IdentityOnly,
    /// CPS-B-01 exposes no identity or multiplication port.
    CpsB01NoProtection,
    /// CPS-B-21 default multiplier (factors 0x00/0x02, product 0x04/0x06), no identity value.
    CpsB21DefMultiply,
    /// Identity/multiplier behaviour taken verbatim from the paired video board's MAME CPS-B
    /// table (used by generated layouts).
    MameCpsBTable,
    /// Pang! 3 Mach215: CPS-B identity/multiplier from the paired MAME table plus the program
    /// cipher on the low byte of every word in 0x80000..0x100000, removed at media assembly.
    Mach215ProgramCipher,
}

impl CpsInputProfile {
    /// Returns whether the current CPS-1 input adapter can represent this cabinet wiring.
    pub const fn is_supported_by_current_core(self) -> bool {
        matches!(self.players, 2..=4)
            && matches!(
                (
                    self.joystick,
                    self.primary_action_buttons_per_player,
                    self.extra_buttons,
                ),
                (
                    CpsJoystickProfile::EightWayDigital,
                    1 | 2,
                    CpsExtraButtonProfile::None
                ) | (
                    CpsJoystickProfile::EightWayDigital,
                    3,
                    CpsExtraButtonProfile::None
                ) | (
                    CpsJoystickProfile::EightWayDigital,
                    3,
                    CpsExtraButtonProfile::ThreeButtonsPerPlayer
                        | CpsExtraButtonProfile::ChangerSixButtons
                ) | (
                    CpsJoystickProfile::NotWired,
                    3,
                    CpsExtraButtonProfile::FourthButtonInPlayerByte
                )
            )
    }
}

impl CpsVideoProfile {
    /// Returns whether a registered protection declaration belongs to this video board profile.
    pub const fn has_compatible_protection(self, protection: CpsProtectionProfile) -> bool {
        matches!(
            (self, protection),
            (Self::CpsB05Yi24B, CpsProtectionProfile::CpsB05IdentityOnly,)
                | (Self::CpsB11Stf29, CpsProtectionProfile::CpsB11IdentityOnly,)
                | (Self::CpsB17Stf29, CpsProtectionProfile::CpsB17IdentityOnly,)
                | (Self::CpsB21Rt24B, CpsProtectionProfile::CpsB21Bt1Multiply,)
                | (Self::CpsB03Wl24B, CpsProtectionProfile::CpsB03IdentityOnly,)
                | (Self::CpsB04S224B, CpsProtectionProfile::CpsB04IdentityOnly,)
                | (
                    Self::CpsB21Bt4Kr63B,
                    CpsProtectionProfile::CpsB21Bt4IdentityOnly,
                )
                | (
                    Self::CpsB21Bt3Cc63B,
                    CpsProtectionProfile::CpsB21Bt3IdentityOnly,
                )
                | (Self::CpsB01St24M1, CpsProtectionProfile::CpsB01NoProtection,)
                | (Self::CpsB01Dm620, CpsProtectionProfile::CpsB01NoProtection,)
                | (
                    Self::CpsB21DefS9263B,
                    CpsProtectionProfile::CpsB21DefMultiply,
                )
                | (
                    Self::CpsB21Qs1Tk263B | Self::CpsB21Qs2Cd63B,
                    CpsProtectionProfile::Unverified | CpsProtectionProfile::CpsB01NoProtection,
                )
                | (
                    Self::CpsB02Tk24b1
                        | Self::CpsB11Ar24B
                        | Self::CpsB12O224B
                        | Self::CpsB13Ms24B
                        | Self::CpsB14Ck24B
                        | Self::CpsB15Nm24B
                        | Self::CpsB16Ca24B
                        | Self::CpsB21Bt2Kd29B
                        | Self::CpsB04Va24B
                        | Self::CpsB21DefRcm63B
                        | Self::CpsB21DefPkb10B
                        | Self::CpsB21DefPokonyan
                        | Self::CpsB21Bt7Qd22B
                        | Self::CpsB21DefTn2292
                        | Self::CpsB21DefTk263B
                        | Self::CpsB21Qs3Ps63B
                        | Self::CpsB21Qs4Mb63B
                        | Self::CpsB21Qs5Mb63B,
                    CpsProtectionProfile::MameCpsBTable
                )
                | (Self::CpsB01Lw621, CpsProtectionProfile::CpsB01NoProtection)
                | (
                    Self::CpsB21DefCp1b1f,
                    CpsProtectionProfile::Mach215ProgramCipher
                )
        )
    }
}

/// Optional cabinet or board peripherals outside the ordinary digital control surface.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CpsOptionalPeripheralProfile {
    None,
    /// Developer media without an exact registered layout cannot claim peripheral behavior.
    Unverified,
}

/// Runtime behavior declared by a registered CPS-1 media layout.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CpsRuntimeProfile {
    pub clocks: CpsClockProfile,
    pub input: CpsInputProfile,
    pub audio_board: CpsAudioBoardProfile,
    pub eeprom: CpsEepromProfile,
    pub protection: CpsProtectionProfile,
    pub optional_peripherals: CpsOptionalPeripheralProfile,
    pub video: CpsVideoProfile,
    pub display_rotation: CpsDisplayRotation,
    pub dip_switches: [u8; 3],
}

impl CpsRuntimeProfile {
    /// Returns whether every declared device can be represented by the current fixed CPS-1 core.
    ///
    /// This is intentionally stricter than media recognition. New clock domains, input shapes,
    /// protection behaviors, EEPROMs, or optional peripherals remain execution-ineligible until
    /// their runtime implementation is added here deliberately.
    pub fn is_supported_by_current_core(self) -> bool {
        let standard_clocks_supported =
            crate::cpu::main_cpu_clock_is_supported(self.clocks.main_cpu_hz)
                && self.clocks.pixel_hz == crate::cpu::PIXEL_CLOCK_HZ
                && self.clocks.audio_cpu_hz == crate::sound::Z80_CLOCK_HZ
                && self.clocks.ym2151_hz == crate::sound::YM2151_CLOCK_HZ
                && u64::from(self.clocks.msm6295_hz) == crate::sound::MSM6295_CLOCK_HZ;
        let qsound_clocks_supported = self.clocks == CPS1_QSOUND_CLOCK_PROFILE;
        let clocks_are_supported = standard_clocks_supported || qsound_clocks_supported;
        let input_is_supported = self.input.is_supported_by_current_core();
        let protection_matches_video = self.video.has_compatible_protection(self.protection);

        clocks_are_supported
            && input_is_supported
            && matches!(
                self.audio_board,
                CpsAudioBoardProfile::Ym2151Msm6295 | CpsAudioBoardProfile::QSound
            )
            && matches!(
                self.eeprom,
                CpsEepromProfile::NotPresent
                    | CpsEepromProfile::Eeprom93C46EightBit
                    | CpsEepromProfile::Eeprom93C46SixteenBitOnCpsB
            )
            && protection_matches_video
            && matches!(
                self.optional_peripherals,
                CpsOptionalPeripheralProfile::None
            )
    }
}

/// Conservative defaults for explicit developer cartridges without a registered layout.
pub const DEFAULT_CPS_RUNTIME_PROFILE: CpsRuntimeProfile = CpsRuntimeProfile {
    clocks: CPS1_STANDARD_CLOCK_PROFILE,
    input: CPS1_TWO_PLAYER_SIX_BUTTON_INPUT,
    audio_board: CpsAudioBoardProfile::Ym2151Msm6295,
    eeprom: CpsEepromProfile::Unverified,
    protection: CpsProtectionProfile::Unverified,
    optional_peripherals: CpsOptionalPeripheralProfile::Unverified,
    video: CpsVideoProfile::CpsB11Stf29,
    display_rotation: CpsDisplayRotation::None,
    dip_switches: [0xff; 3],
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CpsLayout {
    pub id: &'static str,
    /// Player-facing title for this exact registered layout.
    ///
    /// `id` remains the stable internal/media identity used for archive selection, package
    /// bindings, and compatibility checks. Presentation consumers must use this title instead
    /// of exposing an unexplained set ID such as `sf2`.
    pub title: &'static str,
    /// Canonical parent set identity used by MAME-compatible split and merged storage.
    pub parent: Option<&'static str>,
    pub board: &'static str,
    pub member_scope: CpsArchiveMemberScope,
    pub runtime_profile: CpsRuntimeProfile,
    pub regions: &'static [RegionSpec],
    pub files: &'static [RomFileSpec],
}

impl CpsLayout {
    pub fn region(&self, region: RomRegion) -> Option<&RegionSpec> {
        self.regions.iter().find(|spec| spec.region == region)
    }
}
