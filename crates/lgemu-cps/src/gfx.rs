use crate::romdb::CpsVideoProfile;
use serde::{Deserialize, Serialize};
use std::ops::Range;

pub const FRAME_WIDTH: usize = 384;
pub const FRAME_HEIGHT: usize = 224;
pub(crate) const GFX_RAM_SIZE: usize = 0x30000;

const CPS_REGISTER_BYTES: usize = 0x40;
const CPS_ADDRESS_MASK: usize = 0x3ffff;
const OBJ_RAM_BYTES: usize = 0x800;
const PALETTE_PAGE_WORDS: usize = 0x200;
const PALETTE_PAGES: usize = 6;
const SCREEN_X_START: usize = 64;
const SCREEN_Y_START: usize = 16;
const FRAME_PIXELS: usize = FRAME_WIDTH * FRAME_HEIGHT;
const SPRITE_OCCUPIED_PRIORITY: u8 = 0x1f;

const CPS_A_OBJ_BASE: u8 = 0x00;
const CPS_A_SCROLL1_BASE: u8 = 0x02;
const CPS_A_SCROLL2_BASE: u8 = 0x04;
const CPS_A_SCROLL3_BASE: u8 = 0x06;
const CPS_A_OTHER_BASE: u8 = 0x08;
const CPS_A_PALETTE_BASE: u8 = 0x0a;
const CPS_A_SCROLL1_X: u8 = 0x0c;
const CPS_A_SCROLL1_Y: u8 = 0x0e;
const CPS_A_SCROLL2_X: u8 = 0x10;
const CPS_A_SCROLL2_Y: u8 = 0x12;
const CPS_A_SCROLL3_X: u8 = 0x14;
const CPS_A_SCROLL3_Y: u8 = 0x16;
const CPS_A_STARS1_X: u8 = 0x18;
const CPS_A_STARS1_Y: u8 = 0x1a;
const CPS_A_STARS2_X: u8 = 0x1c;
const CPS_A_STARS2_Y: u8 = 0x1e;
const CPS_A_ROWSCROLL_OFFSET: u8 = 0x20;

/// CPS-A hard-wires star fetches at `ROMA[22:20] = 0b100`.
const STAR_ROMA_REGION: usize = 0b100 << 20;
/// One 16x512 star field occupies 8 KiB inside that region.
const STAR_LAYER_SPAN: usize = 0x2000;
const STAR_FIELD_MASK: usize = 0x1ff;
/// APD position `0x0f` leaves the backdrop pixel untouched.
const STAR_TRANSPARENT_POSITION: u8 = 0x0f;
const CPS_A_VIDEO_CONTROL: u8 = 0x22;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
enum CpsBoard {
    CpsB11,
    CpsB17,
    /// CPS-B-05 registers paired with the YI24B graphics mapper.
    CpsB05Yi24B,
    /// CPS-B-21 BT1 registers paired with the RT24B graphics mapper.
    CpsB21Rt24B,
    /// CPS-B-03 registers paired with the WL24B graphics mapper.
    CpsB03Wl24B,
    /// CPS-B-04 registers paired with the S224B graphics mapper.
    CpsB04S224B,
    /// CPS-B-21 BT4 registers paired with the KR63B graphics mapper.
    CpsB21Bt4Kr63B,
    /// CPS-B-21 BT3 registers paired with the CC63B graphics mapper.
    CpsB21Bt3Cc63B,
    /// CPS-B-21 QSound QS1 registers paired with the TK263B graphics mapper.
    CpsB21Qs1Tk263B,
    /// CPS-B-21 QSound QS2 registers paired with the CD63B graphics mapper.
    CpsB21Qs2Cd63B,
    /// CPS-B-01 registers paired with the ST24M1 graphics mapper (Strider).
    CpsB01St24M1,
    /// CPS-B-01 registers paired with the DM620 graphics mapper (Ghouls'n Ghosts).
    CpsB01Dm620,
    /// CPS-B-21 default registers paired with the S9263B graphics mapper (sf2ce).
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum GfxType {
    Sprite,
    Scroll1,
    Scroll2,
    Scroll3,
}

impl GfxType {
    const fn address_shift(self) -> u32 {
        match self {
            Self::Sprite | Self::Scroll2 => 1,
            Self::Scroll1 => 0,
            Self::Scroll3 => 3,
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct CpsBMultiplicationRegisters {
    factor_a: u8,
    factor_b: u8,
    product_high: u8,
    product_low: u8,
}

/// One graphics-code route selected by the board PAL.
///
/// `start` and `end` are expressed after the tile type's address shift. `bank` selects a
/// physically assembled graphics bank and remains independent of the tile's byte geometry.
#[derive(Debug, Clone, Copy)]
struct CpsGfxRoute {
    gfx_type: GfxType,
    start: usize,
    end: usize,
    bank: usize,
}

/// Board-local graphics routing definition shared by every layer decoder.
#[derive(Debug, Clone, Copy)]
struct CpsGfxMapper {
    bank_units: usize,
    bank_mask: usize,
    /// Per-bank `(base, mask)` pairs for PALs whose banks differ in size (MAME's non-uniform
    /// `bank_sizes`). When present it replaces the uniform `bank_units`/`bank_mask` arithmetic.
    variable_banks: Option<&'static [(usize, usize)]>,
    routes: &'static [CpsGfxRoute],
}

impl CpsGfxMapper {
    fn map_tile_code(self, gfx_type: GfxType, code: usize) -> Option<usize> {
        let shift = gfx_type.address_shift();
        let shifted = code.checked_shl(shift)?;
        let route = self.routes.iter().copied().find(|route| {
            route.gfx_type == gfx_type && (route.start..=route.end).contains(&shifted)
        })?;
        let (bank_base, bank_mask) = match self.variable_banks {
            Some(banks) => *banks.get(route.bank)?,
            None => (route.bank.checked_mul(self.bank_units)?, self.bank_mask),
        };
        bank_base
            .checked_add(shifted & bank_mask)
            .and_then(|mapped| mapped.checked_shr(shift))
    }
}

#[derive(Debug, Clone, Copy)]
struct CpsBConfig {
    id_address: Option<u8>,
    id_value: u16,
    multiplication: Option<CpsBMultiplicationRegisters>,
    layer_control: u8,
    /// `None` marks a B-board without that priority-mask register; it reads as mask zero.
    priority: [Option<u8>; 4],
    palette_control: u8,
    layer_enable_masks: [u16; 5],
    in2_address: Option<u8>,
    gfx_mapper: CpsGfxMapper,
}

const CPS_STF29_GFX_ROUTES: &[CpsGfxRoute] = &[
    CpsGfxRoute {
        gfx_type: GfxType::Sprite,
        start: 0x00000,
        end: 0x07fff,
        bank: 0,
    },
    CpsGfxRoute {
        gfx_type: GfxType::Sprite,
        start: 0x08000,
        end: 0x0ffff,
        bank: 1,
    },
    CpsGfxRoute {
        gfx_type: GfxType::Sprite,
        start: 0x10000,
        end: 0x11fff,
        bank: 2,
    },
    CpsGfxRoute {
        gfx_type: GfxType::Scroll3,
        start: 0x02000,
        end: 0x03fff,
        bank: 2,
    },
    CpsGfxRoute {
        gfx_type: GfxType::Scroll1,
        start: 0x04000,
        end: 0x04fff,
        bank: 2,
    },
    CpsGfxRoute {
        gfx_type: GfxType::Scroll2,
        start: 0x05000,
        end: 0x07fff,
        bank: 2,
    },
];

const CPS_YI24B_GFX_ROUTES: &[CpsGfxRoute] = &[
    CpsGfxRoute {
        gfx_type: GfxType::Sprite,
        start: 0x0000,
        end: 0x1fff,
        bank: 0,
    },
    CpsGfxRoute {
        gfx_type: GfxType::Scroll3,
        start: 0x2000,
        end: 0x3fff,
        bank: 0,
    },
    CpsGfxRoute {
        gfx_type: GfxType::Scroll1,
        start: 0x4000,
        end: 0x47ff,
        bank: 0,
    },
    CpsGfxRoute {
        gfx_type: GfxType::Scroll2,
        start: 0x4800,
        end: 0x7fff,
        bank: 0,
    },
];

/// RT24B has two populated physical graphics banks. Its other PAL bank outputs are inactive.
const CPS_RT24B_GFX_ROUTES: &[CpsGfxRoute] = &[
    CpsGfxRoute {
        gfx_type: GfxType::Sprite,
        start: 0x0000,
        end: 0x53ff,
        bank: 0,
    },
    CpsGfxRoute {
        gfx_type: GfxType::Scroll1,
        start: 0x5400,
        end: 0x6fff,
        bank: 0,
    },
    CpsGfxRoute {
        gfx_type: GfxType::Scroll3,
        start: 0x7000,
        end: 0x7fff,
        bank: 0,
    },
    CpsGfxRoute {
        gfx_type: GfxType::Scroll3,
        start: 0x0000,
        end: 0x3fff,
        bank: 1,
    },
    CpsGfxRoute {
        gfx_type: GfxType::Scroll2,
        start: 0x2800,
        end: 0x7fff,
        bank: 1,
    },
    CpsGfxRoute {
        gfx_type: GfxType::Sprite,
        start: 0x5400,
        end: 0x7fff,
        bank: 1,
    },
];

/// WL24B exposes a low word-wide graphics bank and a high byte-wide graphics bank.
///
/// The archive assembler materializes both into the board's CPS graphics address space; the
/// PAL then selects the physical bank independently for each tile source.
const CPS_WL24B_GFX_ROUTES: &[CpsGfxRoute] = &[
    CpsGfxRoute {
        gfx_type: GfxType::Sprite,
        start: 0x0000,
        end: 0x4fff,
        bank: 0,
    },
    CpsGfxRoute {
        gfx_type: GfxType::Scroll3,
        start: 0x5000,
        end: 0x6fff,
        bank: 0,
    },
    CpsGfxRoute {
        gfx_type: GfxType::Scroll1,
        start: 0x7000,
        end: 0x7fff,
        bank: 0,
    },
    CpsGfxRoute {
        gfx_type: GfxType::Scroll2,
        start: 0x0000,
        end: 0x3fff,
        bank: 1,
    },
];

/// TK263B and CD63B both expose the two physical CPS graphics banks at the
/// same logical ranges. Their unused PAL-pin differences do not affect any
/// CPS graphics code route for the exact WOF/Dino boards.
const CPS_QSOUND_TWO_BANK_GFX_ROUTES: &[CpsGfxRoute] = &[
    CpsGfxRoute {
        gfx_type: GfxType::Sprite,
        start: 0x0000,
        end: 0x7fff,
        bank: 0,
    },
    CpsGfxRoute {
        gfx_type: GfxType::Scroll1,
        start: 0x0000,
        end: 0x7fff,
        bank: 0,
    },
    CpsGfxRoute {
        gfx_type: GfxType::Scroll2,
        start: 0x0000,
        end: 0x7fff,
        bank: 0,
    },
    CpsGfxRoute {
        gfx_type: GfxType::Scroll3,
        start: 0x0000,
        end: 0x7fff,
        bank: 0,
    },
    CpsGfxRoute {
        gfx_type: GfxType::Sprite,
        start: 0x08000,
        end: 0x0ffff,
        bank: 1,
    },
    CpsGfxRoute {
        gfx_type: GfxType::Scroll1,
        start: 0x08000,
        end: 0x0ffff,
        bank: 1,
    },
    CpsGfxRoute {
        gfx_type: GfxType::Scroll2,
        start: 0x08000,
        end: 0x0ffff,
        bank: 1,
    },
    CpsGfxRoute {
        gfx_type: GfxType::Scroll3,
        start: 0x08000,
        end: 0x0ffff,
        bank: 1,
    },
];

/// ST24M1 PAL routing (MAME `mapper_ST24M1`, verified from a PAL dump): bank 0 carries sprites
/// and Scroll2, bank 1 carries Scroll3 and Scroll1. Star-field fetches are not modeled.
const CPS_ST24M1_GFX_ROUTES: &[CpsGfxRoute] = &[
    CpsGfxRoute {
        gfx_type: GfxType::Sprite,
        start: 0x00000,
        end: 0x04fff,
        bank: 0,
    },
    CpsGfxRoute {
        gfx_type: GfxType::Scroll2,
        start: 0x04000,
        end: 0x07fff,
        bank: 0,
    },
    CpsGfxRoute {
        gfx_type: GfxType::Scroll3,
        start: 0x00000,
        end: 0x07fff,
        bank: 1,
    },
    CpsGfxRoute {
        gfx_type: GfxType::Scroll1,
        start: 0x07000,
        end: 0x07fff,
        bank: 1,
    },
];

const CPS_ST24M1_GFX_MAPPER: CpsGfxMapper = CpsGfxMapper {
    bank_units: 0x8000,
    bank_mask: 0x7fff,
    variable_banks: None,
    routes: CPS_ST24M1_GFX_ROUTES,
};

/// DM620 PAL routing (MAME `mapper_DM620`, verified from a PAL dump): banks of 0x8000, 0x2000
/// and 0x2000 tile units. The final catch-all routes everything else to bank 0, so route order
/// matters and is preserved by the first-match lookup.
const CPS_DM620_GFX_ROUTES: &[CpsGfxRoute] = &[
    CpsGfxRoute {
        gfx_type: GfxType::Scroll3,
        start: 0x8000,
        end: 0xbfff,
        bank: 1,
    },
    CpsGfxRoute {
        gfx_type: GfxType::Sprite,
        start: 0x2000,
        end: 0x3fff,
        bank: 2,
    },
    CpsGfxRoute {
        gfx_type: GfxType::Sprite,
        start: 0x00000,
        end: 0x1ffff,
        bank: 0,
    },
    CpsGfxRoute {
        gfx_type: GfxType::Scroll1,
        start: 0x00000,
        end: 0x1ffff,
        bank: 0,
    },
    CpsGfxRoute {
        gfx_type: GfxType::Scroll2,
        start: 0x00000,
        end: 0x1ffff,
        bank: 0,
    },
    CpsGfxRoute {
        gfx_type: GfxType::Scroll3,
        start: 0x00000,
        end: 0x1ffff,
        bank: 0,
    },
];

const CPS_DM620_GFX_MAPPER: CpsGfxMapper = CpsGfxMapper {
    bank_units: 0x8000,
    bank_mask: 0x7fff,
    variable_banks: Some(&[(0x0000, 0x7fff), (0x8000, 0x1fff), (0xa000, 0x1fff)]),
    routes: CPS_DM620_GFX_ROUTES,
};

const CPS_STF29_GFX_MAPPER: CpsGfxMapper = CpsGfxMapper {
    bank_units: 0x8000,
    bank_mask: 0x7fff,
    variable_banks: None,
    routes: CPS_STF29_GFX_ROUTES,
};

const CPS_YI24B_GFX_MAPPER: CpsGfxMapper = CpsGfxMapper {
    bank_units: 0x8000,
    bank_mask: 0x7fff,
    variable_banks: None,
    routes: CPS_YI24B_GFX_ROUTES,
};

/// S224B is a single populated physical graphics bank (Final Fight family).
const CPS_S224B_GFX_ROUTES: &[CpsGfxRoute] = &[
    CpsGfxRoute {
        gfx_type: GfxType::Sprite,
        start: 0x0000,
        end: 0x43ff,
        bank: 0,
    },
    CpsGfxRoute {
        gfx_type: GfxType::Scroll1,
        start: 0x4400,
        end: 0x4bff,
        bank: 0,
    },
    CpsGfxRoute {
        gfx_type: GfxType::Scroll3,
        start: 0x4c00,
        end: 0x5fff,
        bank: 0,
    },
    CpsGfxRoute {
        gfx_type: GfxType::Scroll2,
        start: 0x6000,
        end: 0x7fff,
        bank: 0,
    },
];

const CPS_S224B_GFX_MAPPER: CpsGfxMapper = CpsGfxMapper {
    bank_units: 0x8000,
    bank_mask: 0x7fff,
    variable_banks: None,
    routes: CPS_S224B_GFX_ROUTES,
};

/// KR63B exposes two physical CPS graphics banks (Knights of the Round).
const CPS_KR63B_GFX_ROUTES: &[CpsGfxRoute] = &[
    CpsGfxRoute {
        gfx_type: GfxType::Sprite,
        start: 0x0000,
        end: 0x7fff,
        bank: 0,
    },
    CpsGfxRoute {
        gfx_type: GfxType::Scroll2,
        start: 0x0000,
        end: 0x7fff,
        bank: 0,
    },
    CpsGfxRoute {
        gfx_type: GfxType::Scroll1,
        start: 0x8000,
        end: 0x9fff,
        bank: 1,
    },
    CpsGfxRoute {
        gfx_type: GfxType::Sprite,
        start: 0x8000,
        end: 0xcfff,
        bank: 1,
    },
    CpsGfxRoute {
        gfx_type: GfxType::Scroll2,
        start: 0x8000,
        end: 0xcfff,
        bank: 1,
    },
    CpsGfxRoute {
        gfx_type: GfxType::Scroll3,
        start: 0xd000,
        end: 0xffff,
        bank: 1,
    },
];

const CPS_KR63B_GFX_MAPPER: CpsGfxMapper = CpsGfxMapper {
    bank_units: 0x8000,
    bank_mask: 0x7fff,
    variable_banks: None,
    routes: CPS_KR63B_GFX_ROUTES,
};

/// CC63B exposes two physical CPS graphics banks (Captain Commando).
const CPS_CC63B_GFX_ROUTES: &[CpsGfxRoute] = &[
    CpsGfxRoute {
        gfx_type: GfxType::Sprite,
        start: 0x0000,
        end: 0x7fff,
        bank: 0,
    },
    CpsGfxRoute {
        gfx_type: GfxType::Scroll2,
        start: 0x0000,
        end: 0x7fff,
        bank: 0,
    },
    CpsGfxRoute {
        gfx_type: GfxType::Sprite,
        start: 0x8000,
        end: 0xffff,
        bank: 1,
    },
    CpsGfxRoute {
        gfx_type: GfxType::Scroll1,
        start: 0x8000,
        end: 0xffff,
        bank: 1,
    },
    CpsGfxRoute {
        gfx_type: GfxType::Scroll2,
        start: 0x8000,
        end: 0xffff,
        bank: 1,
    },
    CpsGfxRoute {
        gfx_type: GfxType::Scroll3,
        start: 0x8000,
        end: 0xffff,
        bank: 1,
    },
];

const CPS_CC63B_GFX_MAPPER: CpsGfxMapper = CpsGfxMapper {
    bank_units: 0x8000,
    bank_mask: 0x7fff,
    variable_banks: None,
    routes: CPS_CC63B_GFX_ROUTES,
};

const CPS_RT24B_GFX_MAPPER: CpsGfxMapper = CpsGfxMapper {
    bank_units: 0x8000,
    bank_mask: 0x7fff,
    variable_banks: None,
    routes: CPS_RT24B_GFX_ROUTES,
};

const CPS_WL24B_GFX_MAPPER: CpsGfxMapper = CpsGfxMapper {
    bank_units: 0x8000,
    bank_mask: 0x7fff,
    variable_banks: None,
    routes: CPS_WL24B_GFX_ROUTES,
};

const CPS_TK263B_GFX_MAPPER: CpsGfxMapper = CpsGfxMapper {
    bank_units: 0x8000,
    bank_mask: 0x7fff,
    variable_banks: None,
    routes: CPS_QSOUND_TWO_BANK_GFX_ROUTES,
};

const CPS_CD63B_GFX_MAPPER: CpsGfxMapper = CpsGfxMapper {
    bank_units: 0x8000,
    bank_mask: 0x7fff,
    variable_banks: None,
    routes: CPS_QSOUND_TWO_BANK_GFX_ROUTES,
};

const CPS_B_11: CpsBConfig = CpsBConfig {
    id_address: Some(0x32),
    id_value: 0x0401,
    multiplication: None,
    layer_control: 0x26,
    priority: [Some(0x28), Some(0x2a), Some(0x2c), Some(0x2e)],
    palette_control: 0x30,
    layer_enable_masks: [0x08, 0x10, 0x20, 0x00, 0x00],
    in2_address: Some(0x36),
    gfx_mapper: CPS_STF29_GFX_MAPPER,
};

/// CPS-B-01 register placement (MAME `CPS_B_01`): no identity port, no multiplier.
const CPS_B_01_ST24M1: CpsBConfig = CpsBConfig {
    id_address: None,
    id_value: 0,
    multiplication: None,
    layer_control: 0x26,
    priority: [Some(0x28), Some(0x2a), Some(0x2c), Some(0x2e)],
    palette_control: 0x30,
    layer_enable_masks: [0x02, 0x04, 0x08, 0x30, 0x30],
    in2_address: None,
    gfx_mapper: CPS_ST24M1_GFX_MAPPER,
};

/// CPS-B-01 registers paired with the DM620 PAL (Ghouls'n Ghosts).
const CPS_B_01_DM620: CpsBConfig = CpsBConfig {
    gfx_mapper: CPS_DM620_GFX_MAPPER,
    ..CPS_B_01_ST24M1
};

/// CPS-B-21 default wiring (MAME `CPS_B_21_DEF`) paired with S9263B, whose PAL routes match
/// STF29. The identity port reads 0xffff, identical to an unmapped register.
const CPS_B_21_DEF_S9263B: CpsBConfig = CpsBConfig {
    id_address: None,
    id_value: 0,
    multiplication: Some(CpsBMultiplicationRegisters {
        factor_a: 0x00,
        factor_b: 0x02,
        product_high: 0x06,
        product_low: 0x04,
    }),
    layer_control: 0x26,
    priority: [Some(0x28), Some(0x2a), Some(0x2c), Some(0x2e)],
    palette_control: 0x30,
    layer_enable_masks: [0x02, 0x04, 0x08, 0x30, 0x30],
    in2_address: Some(0x36),
    gfx_mapper: CPS_STF29_GFX_MAPPER,
};

/// MAME `mapper_TK24B1` routes (generated from the MAME table; star fetches omitted).
const CPS_B02_TK24B1_GFX_ROUTES: &[CpsGfxRoute] = &[
    CpsGfxRoute {
        gfx_type: GfxType::Sprite,
        start: 0x0,
        end: 0x5fff,
        bank: 0,
    },
    CpsGfxRoute {
        gfx_type: GfxType::Scroll1,
        start: 0x6000,
        end: 0x7fff,
        bank: 0,
    },
    CpsGfxRoute {
        gfx_type: GfxType::Scroll2,
        start: 0x4000,
        end: 0x7fff,
        bank: 1,
    },
    CpsGfxRoute {
        gfx_type: GfxType::Scroll3,
        start: 0x0,
        end: 0x3fff,
        bank: 1,
    },
];

/// MAME `CPS_B_02` register placement paired with `mapper_TK24B1` (dynwar).
const CPS_B02_TK24B1: CpsBConfig = CpsBConfig {
    id_address: Some(0x20),
    id_value: 0x2,
    multiplication: None,
    layer_control: 0x2c,
    priority: [Some(0x2a), Some(0x28), Some(0x26), Some(0x24)],
    palette_control: 0x22,
    layer_enable_masks: [0x2, 0x4, 0x8, 0x0, 0x0],
    in2_address: None,
    gfx_mapper: CpsGfxMapper {
        bank_units: 0x8000,
        bank_mask: 0x7fff,
        variable_banks: Some(&[
            (0x0, 0x7fff),
            (0x8000, 0x7fff),
            (0x10000, 0x0),
            (0x10000, 0x0),
        ]),
        routes: CPS_B02_TK24B1_GFX_ROUTES,
    },
};

/// MAME `mapper_AR24B` routes (generated from the MAME table; star fetches omitted).
const CPS_B11_AR24_B_GFX_ROUTES: &[CpsGfxRoute] = &[
    CpsGfxRoute {
        gfx_type: GfxType::Sprite,
        start: 0x0,
        end: 0x2fff,
        bank: 0,
    },
    CpsGfxRoute {
        gfx_type: GfxType::Scroll1,
        start: 0x3000,
        end: 0x3fff,
        bank: 0,
    },
    CpsGfxRoute {
        gfx_type: GfxType::Scroll2,
        start: 0x4000,
        end: 0x5fff,
        bank: 0,
    },
    CpsGfxRoute {
        gfx_type: GfxType::Scroll3,
        start: 0x6000,
        end: 0x7fff,
        bank: 0,
    },
];

/// MAME `CPS_B_11` register placement paired with `mapper_AR24B` (unsquad).
const CPS_B11_AR24_B: CpsBConfig = CpsBConfig {
    id_address: Some(0x32),
    id_value: 0x401,
    multiplication: None,
    layer_control: 0x26,
    priority: [Some(0x28), Some(0x2a), Some(0x2c), Some(0x2e)],
    palette_control: 0x30,
    layer_enable_masks: [0x8, 0x10, 0x20, 0x0, 0x0],
    in2_address: None,
    gfx_mapper: CpsGfxMapper {
        bank_units: 0x8000,
        bank_mask: 0x7fff,
        variable_banks: Some(&[(0x0, 0x7fff), (0x8000, 0x0), (0x8000, 0x0), (0x8000, 0x0)]),
        routes: CPS_B11_AR24_B_GFX_ROUTES,
    },
};

/// MAME `mapper_O224B` routes (generated from the MAME table; star fetches omitted).
const CPS_B12_O224_B_GFX_ROUTES: &[CpsGfxRoute] = &[
    CpsGfxRoute {
        gfx_type: GfxType::Scroll1,
        start: 0x0,
        end: 0xbff,
        bank: 0,
    },
    CpsGfxRoute {
        gfx_type: GfxType::Scroll2,
        start: 0xc00,
        end: 0x3bff,
        bank: 0,
    },
    CpsGfxRoute {
        gfx_type: GfxType::Scroll3,
        start: 0x3c00,
        end: 0x4bff,
        bank: 0,
    },
    CpsGfxRoute {
        gfx_type: GfxType::Sprite,
        start: 0x4c00,
        end: 0x7fff,
        bank: 0,
    },
    CpsGfxRoute {
        gfx_type: GfxType::Sprite,
        start: 0x8000,
        end: 0xa7ff,
        bank: 1,
    },
    CpsGfxRoute {
        gfx_type: GfxType::Scroll2,
        start: 0xa800,
        end: 0xb7ff,
        bank: 1,
    },
    CpsGfxRoute {
        gfx_type: GfxType::Scroll3,
        start: 0xb800,
        end: 0xbfff,
        bank: 1,
    },
];

/// MAME `CPS_B_12` register placement paired with `mapper_O224B` (mercs).
const CPS_B12_O224_B: CpsBConfig = CpsBConfig {
    id_address: Some(0x20),
    id_value: 0x402,
    multiplication: None,
    layer_control: 0x2c,
    priority: [Some(0x2a), Some(0x28), Some(0x26), Some(0x24)],
    palette_control: 0x22,
    layer_enable_masks: [0x2, 0x4, 0x8, 0x0, 0x0],
    in2_address: Some(0x36),
    gfx_mapper: CpsGfxMapper {
        bank_units: 0x8000,
        bank_mask: 0x7fff,
        variable_banks: Some(&[
            (0x0, 0x7fff),
            (0x8000, 0x3fff),
            (0xc000, 0x0),
            (0xc000, 0x0),
        ]),
        routes: CPS_B12_O224_B_GFX_ROUTES,
    },
};

/// MAME `mapper_MS24B` routes (generated from the MAME table; star fetches omitted).
const CPS_B13_MS24_B_GFX_ROUTES: &[CpsGfxRoute] = &[
    CpsGfxRoute {
        gfx_type: GfxType::Sprite,
        start: 0x0,
        end: 0x3fff,
        bank: 0,
    },
    CpsGfxRoute {
        gfx_type: GfxType::Scroll1,
        start: 0x4000,
        end: 0x4fff,
        bank: 0,
    },
    CpsGfxRoute {
        gfx_type: GfxType::Scroll2,
        start: 0x5000,
        end: 0x6fff,
        bank: 0,
    },
    CpsGfxRoute {
        gfx_type: GfxType::Scroll3,
        start: 0x7000,
        end: 0x7fff,
        bank: 0,
    },
];

/// MAME `CPS_B_13` register placement paired with `mapper_MS24B` (msword).
const CPS_B13_MS24_B: CpsBConfig = CpsBConfig {
    id_address: Some(0x2e),
    id_value: 0x403,
    multiplication: None,
    layer_control: 0x22,
    priority: [Some(0x24), Some(0x26), Some(0x28), Some(0x2a)],
    palette_control: 0x2c,
    layer_enable_masks: [0x20, 0x2, 0x4, 0x0, 0x0],
    in2_address: None,
    gfx_mapper: CpsGfxMapper {
        bank_units: 0x8000,
        bank_mask: 0x7fff,
        variable_banks: Some(&[(0x0, 0x7fff), (0x8000, 0x0), (0x8000, 0x0), (0x8000, 0x0)]),
        routes: CPS_B13_MS24_B_GFX_ROUTES,
    },
};

/// MAME `mapper_CK24B` routes (generated from the MAME table; star fetches omitted).
const CPS_B14_CK24_B_GFX_ROUTES: &[CpsGfxRoute] = &[
    CpsGfxRoute {
        gfx_type: GfxType::Sprite,
        start: 0x0,
        end: 0x2fff,
        bank: 0,
    },
    CpsGfxRoute {
        gfx_type: GfxType::Scroll1,
        start: 0x3000,
        end: 0x3fff,
        bank: 0,
    },
    CpsGfxRoute {
        gfx_type: GfxType::Scroll2,
        start: 0x4000,
        end: 0x6fff,
        bank: 0,
    },
    CpsGfxRoute {
        gfx_type: GfxType::Scroll3,
        start: 0x7000,
        end: 0x7fff,
        bank: 0,
    },
];

/// MAME `CPS_B_14` register placement paired with `mapper_CK24B` (mtwins).
const CPS_B14_CK24_B: CpsBConfig = CpsBConfig {
    id_address: Some(0x1e),
    id_value: 0x404,
    multiplication: None,
    layer_control: 0x12,
    priority: [Some(0x14), Some(0x16), Some(0x18), Some(0x1a)],
    palette_control: 0x1c,
    layer_enable_masks: [0x8, 0x20, 0x10, 0x0, 0x0],
    in2_address: None,
    gfx_mapper: CpsGfxMapper {
        bank_units: 0x8000,
        bank_mask: 0x7fff,
        variable_banks: Some(&[(0x0, 0x7fff), (0x8000, 0x0), (0x8000, 0x0), (0x8000, 0x0)]),
        routes: CPS_B14_CK24_B_GFX_ROUTES,
    },
};

/// MAME `mapper_NM24B` routes (generated from the MAME table; star fetches omitted).
const CPS_B15_NM24_B_GFX_ROUTES: &[CpsGfxRoute] = &[
    CpsGfxRoute {
        gfx_type: GfxType::Sprite,
        start: 0x0,
        end: 0x3fff,
        bank: 0,
    },
    CpsGfxRoute {
        gfx_type: GfxType::Scroll2,
        start: 0x0,
        end: 0x3fff,
        bank: 0,
    },
    CpsGfxRoute {
        gfx_type: GfxType::Scroll1,
        start: 0x4000,
        end: 0x47ff,
        bank: 0,
    },
    CpsGfxRoute {
        gfx_type: GfxType::Sprite,
        start: 0x4800,
        end: 0x67ff,
        bank: 0,
    },
    CpsGfxRoute {
        gfx_type: GfxType::Scroll2,
        start: 0x4800,
        end: 0x67ff,
        bank: 0,
    },
    CpsGfxRoute {
        gfx_type: GfxType::Scroll3,
        start: 0x6800,
        end: 0x7fff,
        bank: 0,
    },
];

/// MAME `CPS_B_15` register placement paired with `mapper_NM24B` (nemo).
const CPS_B15_NM24_B: CpsBConfig = CpsBConfig {
    id_address: Some(0xe),
    id_value: 0x405,
    multiplication: None,
    layer_control: 0x2,
    priority: [Some(0x4), Some(0x6), Some(0x8), Some(0xa)],
    palette_control: 0xc,
    layer_enable_masks: [0x4, 0x2, 0x20, 0x0, 0x0],
    in2_address: None,
    gfx_mapper: CpsGfxMapper {
        bank_units: 0x8000,
        bank_mask: 0x7fff,
        variable_banks: Some(&[(0x0, 0x7fff), (0x8000, 0x0), (0x8000, 0x0), (0x8000, 0x0)]),
        routes: CPS_B15_NM24_B_GFX_ROUTES,
    },
};

/// MAME `mapper_CA24B` routes (generated from the MAME table; star fetches omitted).
const CPS_B16_CA24_B_GFX_ROUTES: &[CpsGfxRoute] = &[
    CpsGfxRoute {
        gfx_type: GfxType::Sprite,
        start: 0x0,
        end: 0x2fff,
        bank: 0,
    },
    CpsGfxRoute {
        gfx_type: GfxType::Scroll2,
        start: 0x0,
        end: 0x2fff,
        bank: 0,
    },
    CpsGfxRoute {
        gfx_type: GfxType::Scroll3,
        start: 0x3000,
        end: 0x4fff,
        bank: 0,
    },
    CpsGfxRoute {
        gfx_type: GfxType::Scroll1,
        start: 0x5000,
        end: 0x57ff,
        bank: 0,
    },
    CpsGfxRoute {
        gfx_type: GfxType::Sprite,
        start: 0x5800,
        end: 0x7fff,
        bank: 0,
    },
    CpsGfxRoute {
        gfx_type: GfxType::Scroll2,
        start: 0x5800,
        end: 0x7fff,
        bank: 0,
    },
];

/// MAME `CPS_B_16` register placement paired with `mapper_CA24B` (cawing).
const CPS_B16_CA24_B: CpsBConfig = CpsBConfig {
    id_address: Some(0x0),
    id_value: 0x406,
    multiplication: None,
    layer_control: 0xc,
    priority: [Some(0xa), Some(0x8), Some(0x6), Some(0x4)],
    palette_control: 0x2,
    layer_enable_masks: [0x10, 0xa, 0xa, 0x0, 0x0],
    in2_address: None,
    gfx_mapper: CpsGfxMapper {
        bank_units: 0x8000,
        bank_mask: 0x7fff,
        variable_banks: Some(&[(0x0, 0x7fff), (0x8000, 0x0), (0x8000, 0x0), (0x8000, 0x0)]),
        routes: CPS_B16_CA24_B_GFX_ROUTES,
    },
};

/// MAME `mapper_KD29B` routes (generated from the MAME table; star fetches omitted).
const CPS_B21_BT2_KD29_B_GFX_ROUTES: &[CpsGfxRoute] = &[
    CpsGfxRoute {
        gfx_type: GfxType::Sprite,
        start: 0x0,
        end: 0x7fff,
        bank: 0,
    },
    CpsGfxRoute {
        gfx_type: GfxType::Sprite,
        start: 0x8000,
        end: 0x8fff,
        bank: 1,
    },
    CpsGfxRoute {
        gfx_type: GfxType::Scroll2,
        start: 0x9000,
        end: 0xbfff,
        bank: 1,
    },
    CpsGfxRoute {
        gfx_type: GfxType::Scroll1,
        start: 0xc000,
        end: 0xd7ff,
        bank: 1,
    },
    CpsGfxRoute {
        gfx_type: GfxType::Scroll3,
        start: 0xd800,
        end: 0xffff,
        bank: 1,
    },
];

/// MAME `CPS_B_21_BT2` register placement paired with `mapper_KD29B` (kod).
const CPS_B21_BT2_KD29_B: CpsBConfig = CpsBConfig {
    id_address: None,
    id_value: 0,
    multiplication: Some(CpsBMultiplicationRegisters {
        factor_a: 0x1e,
        factor_b: 0x1c,
        product_high: 0x18,
        product_low: 0x1a,
    }),
    layer_control: 0x20,
    priority: [Some(0x2e), Some(0x2c), Some(0x2a), Some(0x28)],
    palette_control: 0x30,
    layer_enable_masks: [0x30, 0x8, 0x30, 0x0, 0x0],
    in2_address: Some(0x36),
    gfx_mapper: CpsGfxMapper {
        bank_units: 0x8000,
        bank_mask: 0x7fff,
        variable_banks: Some(&[
            (0x0, 0x7fff),
            (0x8000, 0x7fff),
            (0x10000, 0x0),
            (0x10000, 0x0),
        ]),
        routes: CPS_B21_BT2_KD29_B_GFX_ROUTES,
    },
};

/// MAME `mapper_VA24B` routes (generated from the MAME table; star fetches omitted).
const CPS_B04_VA24_B_GFX_ROUTES: &[CpsGfxRoute] = &[
    CpsGfxRoute {
        gfx_type: GfxType::Sprite,
        start: 0x0,
        end: 0x7fff,
        bank: 0,
    },
    CpsGfxRoute {
        gfx_type: GfxType::Scroll1,
        start: 0x0,
        end: 0x7fff,
        bank: 0,
    },
    CpsGfxRoute {
        gfx_type: GfxType::Scroll2,
        start: 0x0,
        end: 0x7fff,
        bank: 0,
    },
    CpsGfxRoute {
        gfx_type: GfxType::Scroll3,
        start: 0x0,
        end: 0x7fff,
        bank: 0,
    },
];

/// MAME `CPS_B_04` register placement paired with `mapper_VA24B` (varth).
const CPS_B04_VA24_B: CpsBConfig = CpsBConfig {
    id_address: Some(0x20),
    id_value: 0x4,
    multiplication: None,
    layer_control: 0x2e,
    priority: [Some(0x26), Some(0x30), Some(0x28), Some(0x32)],
    palette_control: 0x2a,
    layer_enable_masks: [0x2, 0x4, 0x8, 0x0, 0x0],
    in2_address: None,
    gfx_mapper: CpsGfxMapper {
        bank_units: 0x8000,
        bank_mask: 0x7fff,
        variable_banks: Some(&[(0x0, 0x7fff), (0x8000, 0x0), (0x8000, 0x0), (0x8000, 0x0)]),
        routes: CPS_B04_VA24_B_GFX_ROUTES,
    },
};

/// MAME `mapper_RCM63B` routes (generated from the MAME table; star fetches omitted).
const CPS_B21_DEF_RCM63_B_GFX_ROUTES: &[CpsGfxRoute] = &[
    CpsGfxRoute {
        gfx_type: GfxType::Sprite,
        start: 0x0,
        end: 0x7fff,
        bank: 0,
    },
    CpsGfxRoute {
        gfx_type: GfxType::Scroll1,
        start: 0x0,
        end: 0x7fff,
        bank: 0,
    },
    CpsGfxRoute {
        gfx_type: GfxType::Scroll2,
        start: 0x0,
        end: 0x7fff,
        bank: 0,
    },
    CpsGfxRoute {
        gfx_type: GfxType::Scroll3,
        start: 0x0,
        end: 0x7fff,
        bank: 0,
    },
    CpsGfxRoute {
        gfx_type: GfxType::Sprite,
        start: 0x8000,
        end: 0xffff,
        bank: 1,
    },
    CpsGfxRoute {
        gfx_type: GfxType::Scroll1,
        start: 0x8000,
        end: 0xffff,
        bank: 1,
    },
    CpsGfxRoute {
        gfx_type: GfxType::Scroll2,
        start: 0x8000,
        end: 0xffff,
        bank: 1,
    },
    CpsGfxRoute {
        gfx_type: GfxType::Scroll3,
        start: 0x8000,
        end: 0xffff,
        bank: 1,
    },
    CpsGfxRoute {
        gfx_type: GfxType::Sprite,
        start: 0x10000,
        end: 0x17fff,
        bank: 2,
    },
    CpsGfxRoute {
        gfx_type: GfxType::Scroll1,
        start: 0x10000,
        end: 0x17fff,
        bank: 2,
    },
    CpsGfxRoute {
        gfx_type: GfxType::Scroll2,
        start: 0x10000,
        end: 0x17fff,
        bank: 2,
    },
    CpsGfxRoute {
        gfx_type: GfxType::Scroll3,
        start: 0x10000,
        end: 0x17fff,
        bank: 2,
    },
    CpsGfxRoute {
        gfx_type: GfxType::Sprite,
        start: 0x18000,
        end: 0x1ffff,
        bank: 3,
    },
    CpsGfxRoute {
        gfx_type: GfxType::Scroll1,
        start: 0x18000,
        end: 0x1ffff,
        bank: 3,
    },
    CpsGfxRoute {
        gfx_type: GfxType::Scroll2,
        start: 0x18000,
        end: 0x1ffff,
        bank: 3,
    },
    CpsGfxRoute {
        gfx_type: GfxType::Scroll3,
        start: 0x18000,
        end: 0x1ffff,
        bank: 3,
    },
];

/// MAME `CPS_B_21_DEF` register placement paired with `mapper_RCM63B` (megaman).
const CPS_B21_DEF_RCM63_B: CpsBConfig = CpsBConfig {
    id_address: None,
    id_value: 0,
    multiplication: Some(CpsBMultiplicationRegisters {
        factor_a: 0x0,
        factor_b: 0x2,
        product_high: 0x6,
        product_low: 0x4,
    }),
    layer_control: 0x26,
    priority: [Some(0x28), Some(0x2a), Some(0x2c), Some(0x2e)],
    palette_control: 0x30,
    layer_enable_masks: [0x2, 0x4, 0x8, 0x30, 0x30],
    in2_address: None,
    gfx_mapper: CpsGfxMapper {
        bank_units: 0x8000,
        bank_mask: 0x7fff,
        variable_banks: Some(&[
            (0x0, 0x7fff),
            (0x8000, 0x7fff),
            (0x10000, 0x7fff),
            (0x18000, 0x7fff),
        ]),
        routes: CPS_B21_DEF_RCM63_B_GFX_ROUTES,
    },
};

/// MAME `mapper_PKB10B` routes (generated from the MAME table; star fetches omitted).
const CPS_B21_DEF_PKB10_B_GFX_ROUTES: &[CpsGfxRoute] = &[
    CpsGfxRoute {
        gfx_type: GfxType::Scroll1,
        start: 0x0,
        end: 0xfff,
        bank: 0,
    },
    CpsGfxRoute {
        gfx_type: GfxType::Sprite,
        start: 0x1000,
        end: 0x5fff,
        bank: 0,
    },
    CpsGfxRoute {
        gfx_type: GfxType::Scroll2,
        start: 0x1000,
        end: 0x5fff,
        bank: 0,
    },
    CpsGfxRoute {
        gfx_type: GfxType::Scroll3,
        start: 0x6000,
        end: 0x7fff,
        bank: 0,
    },
];

/// MAME `CPS_B_21_DEF` register placement paired with `mapper_PKB10B` (pnickj).
const CPS_B21_DEF_PKB10_B: CpsBConfig = CpsBConfig {
    id_address: None,
    id_value: 0,
    multiplication: Some(CpsBMultiplicationRegisters {
        factor_a: 0x0,
        factor_b: 0x2,
        product_high: 0x6,
        product_low: 0x4,
    }),
    layer_control: 0x26,
    priority: [Some(0x28), Some(0x2a), Some(0x2c), Some(0x2e)],
    palette_control: 0x30,
    layer_enable_masks: [0x2, 0x4, 0x8, 0x30, 0x30],
    in2_address: None,
    gfx_mapper: CpsGfxMapper {
        bank_units: 0x8000,
        bank_mask: 0x7fff,
        variable_banks: Some(&[(0x0, 0x7fff), (0x8000, 0x0), (0x8000, 0x0), (0x8000, 0x0)]),
        routes: CPS_B21_DEF_PKB10_B_GFX_ROUTES,
    },
};

/// MAME `mapper_pokonyan` routes (generated from the MAME table; star fetches omitted).
const CPS_B21_DEF_POKONYAN_GFX_ROUTES: &[CpsGfxRoute] = &[
    CpsGfxRoute {
        gfx_type: GfxType::Sprite,
        start: 0x0,
        end: 0x2fff,
        bank: 0,
    },
    CpsGfxRoute {
        gfx_type: GfxType::Scroll1,
        start: 0x7000,
        end: 0x7fff,
        bank: 0,
    },
    CpsGfxRoute {
        gfx_type: GfxType::Scroll3,
        start: 0x3000,
        end: 0x3fff,
        bank: 0,
    },
    CpsGfxRoute {
        gfx_type: GfxType::Scroll2,
        start: 0x4000,
        end: 0x6fff,
        bank: 0,
    },
];

/// MAME `CPS_B_21_DEF` register placement paired with `mapper_pokonyan` (pokonyan).
const CPS_B21_DEF_POKONYAN: CpsBConfig = CpsBConfig {
    id_address: None,
    id_value: 0,
    multiplication: Some(CpsBMultiplicationRegisters {
        factor_a: 0x0,
        factor_b: 0x2,
        product_high: 0x6,
        product_low: 0x4,
    }),
    layer_control: 0x26,
    priority: [Some(0x28), Some(0x2a), Some(0x2c), Some(0x2e)],
    palette_control: 0x30,
    layer_enable_masks: [0x2, 0x4, 0x8, 0x30, 0x30],
    in2_address: Some(0x36),
    gfx_mapper: CpsGfxMapper {
        bank_units: 0x8000,
        bank_mask: 0x7fff,
        variable_banks: Some(&[
            (0x0, 0x7fff),
            (0x8000, 0x7fff),
            (0x10000, 0x7fff),
            (0x18000, 0x0),
        ]),
        routes: CPS_B21_DEF_POKONYAN_GFX_ROUTES,
    },
};

const CPS_B_17: CpsBConfig = CpsBConfig {
    id_address: Some(0x08),
    id_value: 0x0407,
    multiplication: None,
    layer_control: 0x14,
    priority: [Some(0x12), Some(0x10), Some(0x0e), Some(0x0c)],
    palette_control: 0x0a,
    layer_enable_masks: [0x08, 0x14, 0x02, 0x00, 0x00],
    in2_address: Some(0x36),
    gfx_mapper: CPS_STF29_GFX_MAPPER,
};

/// CPS-B-05 register placement used by the YI24B profile.
const CPS_B_05_YI24B: CpsBConfig = CpsBConfig {
    id_address: Some(0x20),
    id_value: 0x0005,
    multiplication: None,
    layer_control: 0x28,
    priority: [Some(0x2a), Some(0x2c), Some(0x2e), Some(0x30)],
    palette_control: 0x32,
    layer_enable_masks: [0x02, 0x08, 0x20, 0x14, 0x14],
    in2_address: Some(0x36),
    gfx_mapper: CPS_YI24B_GFX_MAPPER,
};

/// CPS-B-21 BT1 behavior used by Three Wonders: identity plus two-factor multiplication.
const CPS_B_21_RT24B: CpsBConfig = CpsBConfig {
    id_address: Some(0x32),
    id_value: 0x0800,
    multiplication: Some(CpsBMultiplicationRegisters {
        factor_a: 0x0e,
        factor_b: 0x0c,
        product_high: 0x08,
        product_low: 0x0a,
    }),
    layer_control: 0x28,
    priority: [Some(0x26), Some(0x24), Some(0x22), Some(0x20)],
    palette_control: 0x30,
    layer_enable_masks: [0x20, 0x04, 0x08, 0x12, 0x12],
    in2_address: None,
    gfx_mapper: CPS_RT24B_GFX_MAPPER,
};

/// CPS-B-04 register placement paired with the S224B graphics PAL (Final Fight).
const CPS_B_04_S224B: CpsBConfig = CpsBConfig {
    id_address: Some(0x20),
    id_value: 0x0004,
    multiplication: None,
    layer_control: 0x2e,
    priority: [Some(0x26), Some(0x30), Some(0x28), Some(0x32)],
    palette_control: 0x2a,
    layer_enable_masks: [0x02, 0x04, 0x08, 0x00, 0x00],
    in2_address: None,
    gfx_mapper: CPS_S224B_GFX_MAPPER,
};

/// CPS-B-21 BT4 multiply wiring paired with KR63B (Knights of the Round).
const CPS_B_21_BT4_KR63B: CpsBConfig = CpsBConfig {
    id_address: None,
    id_value: 0,
    multiplication: Some(CpsBMultiplicationRegisters {
        factor_a: 0x06,
        factor_b: 0x04,
        product_high: 0x00,
        product_low: 0x02,
    }),
    layer_control: 0x28,
    priority: [Some(0x26), Some(0x24), Some(0x22), Some(0x20)],
    palette_control: 0x30,
    layer_enable_masks: [0x20, 0x10, 0x02, 0x00, 0x00],
    in2_address: Some(0x36),
    gfx_mapper: CPS_KR63B_GFX_MAPPER,
};

/// CPS-B-21 BT3 multiply wiring paired with CC63B (Captain Commando).
const CPS_B_21_BT3_CC63B: CpsBConfig = CpsBConfig {
    id_address: None,
    id_value: 0,
    multiplication: Some(CpsBMultiplicationRegisters {
        factor_a: 0x06,
        factor_b: 0x04,
        product_high: 0x00,
        product_low: 0x02,
    }),
    layer_control: 0x20,
    priority: [Some(0x2e), Some(0x2c), Some(0x2a), Some(0x28)],
    palette_control: 0x30,
    layer_enable_masks: [0x20, 0x12, 0x12, 0x00, 0x00],
    in2_address: Some(0x36),
    gfx_mapper: CPS_CC63B_GFX_MAPPER,
};

/// CPS-B-03 register placement paired with the WL24B graphics PAL.
const CPS_B_03_WL24B: CpsBConfig = CpsBConfig {
    id_address: Some(0x24),
    id_value: 0x0003,
    multiplication: None,
    layer_control: 0x30,
    priority: [Some(0x2e), Some(0x2c), Some(0x2a), Some(0x28)],
    palette_control: 0x26,
    layer_enable_masks: [0x20, 0x10, 0x08, 0x00, 0x00],
    in2_address: None,
    gfx_mapper: CPS_WL24B_GFX_MAPPER,
};

/// CPS-B-21 QS1 register routing used by the TK263B QSound board.
const CPS_B_21_QS1_TK263B: CpsBConfig = CpsBConfig {
    id_address: None,
    id_value: 0,
    multiplication: None,
    layer_control: 0x22,
    priority: [Some(0x24), Some(0x26), Some(0x28), Some(0x2a)],
    palette_control: 0x2c,
    layer_enable_masks: [0x10, 0x08, 0x04, 0x00, 0x00],
    in2_address: None,
    gfx_mapper: CPS_TK263B_GFX_MAPPER,
};

/// CPS-B-21 QS2 register routing used by the CD63B QSound board.
const CPS_B_21_QS2_CD63B: CpsBConfig = CpsBConfig {
    id_address: None,
    id_value: 0,
    multiplication: None,
    layer_control: 0x0a,
    priority: [Some(0x0c), Some(0x0e), Some(0x00), Some(0x02)],
    palette_control: 0x04,
    layer_enable_masks: [0x16, 0x16, 0x16, 0x00, 0x00],
    in2_address: None,
    gfx_mapper: CPS_CD63B_GFX_MAPPER,
};

/// MAME `mapper_LW621` routes (PAL dump): sprites and Scroll1 on bank 0, Scroll2/Scroll3 on bank 1.
/// Star-field fetches are not modeled.
const CPS_LW621_GFX_ROUTES: &[CpsGfxRoute] = &[
    CpsGfxRoute {
        gfx_type: GfxType::Sprite,
        start: 0x0,
        end: 0x7fff,
        bank: 0,
    },
    CpsGfxRoute {
        gfx_type: GfxType::Scroll1,
        start: 0x0,
        end: 0x1ffff,
        bank: 0,
    },
    CpsGfxRoute {
        gfx_type: GfxType::Scroll2,
        start: 0x0,
        end: 0x1ffff,
        bank: 1,
    },
    CpsGfxRoute {
        gfx_type: GfxType::Scroll3,
        start: 0x0,
        end: 0x1ffff,
        bank: 1,
    },
];

/// MAME `mapper_QD22B` routes: one 0x4000-unit bank shared by every layer.
const CPS_QD22B_GFX_ROUTES: &[CpsGfxRoute] = &[
    CpsGfxRoute {
        gfx_type: GfxType::Sprite,
        start: 0x0,
        end: 0x3fff,
        bank: 0,
    },
    CpsGfxRoute {
        gfx_type: GfxType::Scroll1,
        start: 0x0,
        end: 0x3fff,
        bank: 0,
    },
    CpsGfxRoute {
        gfx_type: GfxType::Scroll2,
        start: 0x0,
        end: 0x3fff,
        bank: 0,
    },
    CpsGfxRoute {
        gfx_type: GfxType::Scroll3,
        start: 0x0,
        end: 0x3fff,
        bank: 0,
    },
];

/// MAME `mapper_CP1B1F` routes: one 0x10000-unit bank shared by every layer.
const CPS_CP1B1F_GFX_ROUTES: &[CpsGfxRoute] = &[
    CpsGfxRoute {
        gfx_type: GfxType::Sprite,
        start: 0x0,
        end: 0xffff,
        bank: 0,
    },
    CpsGfxRoute {
        gfx_type: GfxType::Scroll1,
        start: 0x0,
        end: 0xffff,
        bank: 0,
    },
    CpsGfxRoute {
        gfx_type: GfxType::Scroll2,
        start: 0x0,
        end: 0xffff,
        bank: 0,
    },
    CpsGfxRoute {
        gfx_type: GfxType::Scroll3,
        start: 0x0,
        end: 0xffff,
        bank: 0,
    },
];

/// MAME `mapper_TN2292` / `mapper_MB63B` routes: three 0x8000-unit banks shared by every layer.
const CPS_THREE_BANK_GFX_ROUTES: &[CpsGfxRoute] = &[
    CpsGfxRoute {
        gfx_type: GfxType::Sprite,
        start: 0x0,
        end: 0x7fff,
        bank: 0,
    },
    CpsGfxRoute {
        gfx_type: GfxType::Scroll1,
        start: 0x0,
        end: 0x7fff,
        bank: 0,
    },
    CpsGfxRoute {
        gfx_type: GfxType::Scroll2,
        start: 0x0,
        end: 0x7fff,
        bank: 0,
    },
    CpsGfxRoute {
        gfx_type: GfxType::Scroll3,
        start: 0x0,
        end: 0x7fff,
        bank: 0,
    },
    CpsGfxRoute {
        gfx_type: GfxType::Sprite,
        start: 0x8000,
        end: 0xffff,
        bank: 1,
    },
    CpsGfxRoute {
        gfx_type: GfxType::Scroll1,
        start: 0x8000,
        end: 0xffff,
        bank: 1,
    },
    CpsGfxRoute {
        gfx_type: GfxType::Scroll2,
        start: 0x8000,
        end: 0xffff,
        bank: 1,
    },
    CpsGfxRoute {
        gfx_type: GfxType::Scroll3,
        start: 0x8000,
        end: 0xffff,
        bank: 1,
    },
    CpsGfxRoute {
        gfx_type: GfxType::Sprite,
        start: 0x10000,
        end: 0x17fff,
        bank: 2,
    },
    CpsGfxRoute {
        gfx_type: GfxType::Scroll1,
        start: 0x10000,
        end: 0x17fff,
        bank: 2,
    },
    CpsGfxRoute {
        gfx_type: GfxType::Scroll2,
        start: 0x10000,
        end: 0x17fff,
        bank: 2,
    },
    CpsGfxRoute {
        gfx_type: GfxType::Scroll3,
        start: 0x10000,
        end: 0x17fff,
        bank: 2,
    },
];

const fn uniform_mapper(bank_units: usize, routes: &'static [CpsGfxRoute]) -> CpsGfxMapper {
    CpsGfxMapper {
        bank_units,
        bank_mask: bank_units - 1,
        variable_banks: None,
        routes,
    }
}

/// MAME `CPS_B_01` + `mapper_LW621` (forgottn).
const CPS_B01_LW621: CpsBConfig = CpsBConfig {
    gfx_mapper: uniform_mapper(0x8000, CPS_LW621_GFX_ROUTES),
    ..CPS_B_01_ST24M1
};

/// MAME `CPS_B_21_BT7` + `mapper_QD22B` (qad). The B-board defines no priority-mask registers,
/// so every tile pen stays behind sprites; extra inputs are read at 0x36.
const CPS_B21_BT7_QD22B: CpsBConfig = CpsBConfig {
    id_address: None,
    id_value: 0,
    multiplication: None,
    layer_control: 0x2c,
    priority: [None; 4],
    palette_control: 0x12,
    layer_enable_masks: [0x14, 0x02, 0x14, 0x00, 0x00],
    in2_address: Some(0x36),
    gfx_mapper: uniform_mapper(0x4000, CPS_QD22B_GFX_ROUTES),
};

/// MAME `CPS_B_21_DEF` + `mapper_TN2292` (qtono2j); extra inputs at 0x36.
const CPS_B21_DEF_TN2292: CpsBConfig = CpsBConfig {
    gfx_mapper: uniform_mapper(0x8000, CPS_THREE_BANK_GFX_ROUTES),
    ..CPS_B_21_DEF_S9263B
};

/// MAME `CPS_B_21_DEF` + `mapper_CP1B1F` (pang3). No extra input port; the Mach215 EEPROM
/// window at register 0x3a is handled by the bus.
const CPS_B21_DEF_CP1B1F: CpsBConfig = CpsBConfig {
    in2_address: None,
    gfx_mapper: uniform_mapper(0x10000, CPS_CP1B1F_GFX_ROUTES),
    ..CPS_B_21_DEF_S9263B
};

/// MAME `CPS_B_21_DEF` + `mapper_TK263B` (wofch).
const CPS_B21_DEF_TK263B: CpsBConfig = CpsBConfig {
    in2_address: None,
    gfx_mapper: CPS_TK263B_GFX_MAPPER,
    ..CPS_B_21_DEF_S9263B
};

/// MAME `CPS_B_21_QS3` + `mapper_PS63B` (punisher).
const CPS_B21_QS3_PS63B: CpsBConfig = CpsBConfig {
    id_address: Some(0x0e),
    id_value: 0x0c00,
    multiplication: None,
    layer_control: 0x12,
    priority: [Some(0x14), Some(0x16), Some(0x08), Some(0x0a)],
    palette_control: 0x0c,
    layer_enable_masks: [0x04, 0x02, 0x20, 0x00, 0x00],
    in2_address: None,
    gfx_mapper: CPS_TK263B_GFX_MAPPER,
};

/// MAME `CPS_B_21_QS4` + `mapper_MB63B` (slammast).
const CPS_B21_QS4_MB63B: CpsBConfig = CpsBConfig {
    id_address: Some(0x2e),
    id_value: 0x0c01,
    multiplication: None,
    layer_control: 0x16,
    priority: [Some(0x00), Some(0x02), Some(0x28), Some(0x2a)],
    palette_control: 0x2c,
    layer_enable_masks: [0x04, 0x08, 0x10, 0x00, 0x00],
    in2_address: None,
    gfx_mapper: uniform_mapper(0x8000, CPS_THREE_BANK_GFX_ROUTES),
};

/// MAME `CPS_B_21_QS5` + `mapper_MB63B` (mbombrd).
const CPS_B21_QS5_MB63B: CpsBConfig = CpsBConfig {
    id_address: Some(0x1e),
    id_value: 0x0c02,
    layer_control: 0x2a,
    priority: [Some(0x2c), Some(0x2e), Some(0x30), Some(0x32)],
    palette_control: 0x1c,
    ..CPS_B21_QS4_MB63B
};

#[derive(Debug, Clone, Copy)]
struct ObjSprite {
    tile: u16,
    x: u16,
    y: u16,
    color: u8,
    flip_x: bool,
    flip_y: bool,
    width_tiles: u8,
    height_tiles: u8,
}

/// Test-only capacity and scheduling facts for the active video profile.
///
/// This is a diagnostic of the implementation's selected decoder, not a declaration of a
/// board's actual graphics wiring or priority behavior.
#[cfg(test)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CpsResearchVideoDecodeSnapshot {
    pub gfx_rom_bytes: usize,
    pub video_profile: CpsVideoProfile,
    pub layer_control: u16,
    pub layer_enable: u8,
    pub layer_order: [u8; 4],
    pub scheduled_scroll_layers: [bool; 3],
    pub scroll_tile_bases: [u16; 3],
    pub scroll_offsets: [(u16, u16); 3],
    pub object_base: u16,
    pub palette_base: u16,
    pub first_scroll_sample_offsets: [Option<usize>; 3],
    pub first_scroll_sample_fits: [bool; 3],
}

/// One opaque scroll-layer sample from the active product renderer's palette path.
///
/// This is test-only local-media instrumentation. It exposes only the derived tile, palette, and
/// pen selection needed to diagnose a renderer mismatch; it neither persists nor exports ROM
/// content.
#[cfg(test)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct CpsResearchScrollPalettePixel {
    pub tile_code: u16,
    pub tile_attribute: u16,
    pub mapped_code: usize,
    pub pen: u8,
    pub palette_group: u8,
    pub palette_index: usize,
    pub palette_word: u16,
}

/// Test-only rendering counters for the unverified 1941 direct-code comparison.
///
/// These counters describe the current renderer's behavior only. They deliberately do not
/// encode a board profile, graphics wiring, or production compatibility decision.
#[cfg(test)]
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct CpsResearch1941DirectCodeRenderSnapshot {
    pub scroll1: CpsResearchTileRenderCounters,
    pub scroll2: CpsResearchTileRenderCounters,
    pub scroll3: CpsResearchTileRenderCounters,
    pub sprite: CpsResearchTileRenderCounters,
    /// Opaque sprite samples rejected by the current priority bitmap.
    pub priority_rejected_pixels: u64,
    /// Layer write operations, including pixels later covered by another layer.
    pub pixels_written: u64,
}

/// Per-source counters collected by the test-only 1941 comparison renderer.
#[cfg(test)]
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct CpsResearchTileRenderCounters {
    /// Calls to the candidate decoder. Scroll layers currently look up a code per sampled pixel.
    pub code_lookups: u64,
    pub minimum_code: Option<usize>,
    pub maximum_code: Option<usize>,
    /// Always zero for this direct-code candidate; retained to make the route explicit.
    pub mapper_misses: u64,
    pub sampled_pixels: u64,
    pub source_out_of_range_pixels: u64,
    /// Samples whose source reaches the non-interleaved 1941 tail, for which neither candidate
    /// asserts a lane layout.
    pub unmodeled_tail_pixels: u64,
    pub transparent_pen_pixels: u64,
    pub opaque_pen_pixels: u64,
}

#[cfg(test)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TilePixelSample {
    Pen(usize),
    SourceOutOfRange,
    UnmodeledTail,
}

/// Byte-lane interpretations compared only by the local 1941 research renderer.
///
/// Both variants operate only within the byte-audited, `group=2/stride=8` portion of the
/// research image. They are counterfactual sampling choices, not CPS board declarations.
#[cfg(test)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CpsResearch1941PixelLayout {
    /// Four sequential bytes encode the four pen planes for one eight-pixel half.
    HMajor,
    /// Alternating bytes encode the four pen planes; adjacent bytes select the half.
    PMajor,
    /// H-major planes with a standalone 32-byte 8×8 character geometry.
    ///
    /// This differs from `HMajor` only for Scroll1's 8×8 path: it removes the inherited paired
    /// half selector and uses four source bytes per row. It is a direct comparison candidate, not
    /// a promotion of the geometry into a board profile.
    HMajorCompact8,
    /// P-major counterexample with the same standalone 32-byte 8×8 character geometry.
    PMajorCompact8,
    /// H-major planes with compact 8×8 geometry and a full-image source boundary.
    ///
    /// This is restricted to tile-sheet inspection of the local archive's linearly loaded tail.
    /// It does not assert that the tail shares the interleaved region's wiring or that any CPS
    /// layer is allowed to route there.
    HMajorCompact8FullImage,
    /// Each source byte contains two complete four-bit pens, with the high nibble first.
    ///
    /// Unlike the plane candidates, an 8×8 character occupies 32 bytes and one row occupies four
    /// bytes. This is a byte-packing counterfactual only; it does not establish a CPS board
    /// graphics declaration.
    PackedNibblesHighFirst,
    /// Same packed-byte counterfactual with the two pixels in each source byte reversed.
    PackedNibblesLowFirst,
}

/// Immutable candidate selection plus its bounded local observation sink.
///
/// This is deliberately test-only: it keeps the counterfactual renderer's diagnostics out of
/// the product rendering API while giving each scroll-layer pass one coherent context.
#[cfg(test)]
struct CpsResearch1941DirectCodeRenderContext<'a> {
    pixel_layout: CpsResearch1941PixelLayout,
    observation: &'a mut CpsResearch1941DirectCodeRenderSnapshot,
}

#[cfg(test)]
const RESEARCH_1941_INTERLEAVED_GFX_BYTES: usize = 0x20_0000;

#[cfg(test)]
impl CpsResearch1941DirectCodeRenderSnapshot {
    fn counters_mut(&mut self, gfx_type: GfxType) -> &mut CpsResearchTileRenderCounters {
        match gfx_type {
            GfxType::Scroll1 => &mut self.scroll1,
            GfxType::Scroll2 => &mut self.scroll2,
            GfxType::Scroll3 => &mut self.scroll3,
            GfxType::Sprite => &mut self.sprite,
        }
    }
}

#[cfg(test)]
impl CpsResearch1941DirectCodeRenderSnapshot {
    fn observe_tile_lookup(&mut self, gfx_type: GfxType, code: usize, mapped_code: Option<usize>) {
        let counters = self.counters_mut(gfx_type);
        counters.code_lookups = counters.code_lookups.saturating_add(1);
        counters.minimum_code = Some(
            counters
                .minimum_code
                .map_or(code, |minimum| minimum.min(code)),
        );
        counters.maximum_code = Some(
            counters
                .maximum_code
                .map_or(code, |maximum| maximum.max(code)),
        );
        if mapped_code.is_none() {
            counters.mapper_misses = counters.mapper_misses.saturating_add(1);
        }
    }

    fn observe_tile_sample(&mut self, gfx_type: GfxType, sample: TilePixelSample) {
        let counters = self.counters_mut(gfx_type);
        counters.sampled_pixels = counters.sampled_pixels.saturating_add(1);
        match sample {
            TilePixelSample::SourceOutOfRange => {
                counters.source_out_of_range_pixels =
                    counters.source_out_of_range_pixels.saturating_add(1);
            }
            TilePixelSample::UnmodeledTail => {
                counters.unmodeled_tail_pixels = counters.unmodeled_tail_pixels.saturating_add(1);
            }
            TilePixelSample::Pen(0x0f) => {
                counters.transparent_pen_pixels = counters.transparent_pen_pixels.saturating_add(1);
            }
            TilePixelSample::Pen(_) => {
                counters.opaque_pen_pixels = counters.opaque_pen_pixels.saturating_add(1);
            }
        }
    }

    fn observe_priority_rejection(&mut self) {
        self.priority_rejected_pixels = self.priority_rejected_pixels.saturating_add(1);
    }

    fn observe_pixel_written(&mut self) {
        self.pixels_written = self.pixels_written.saturating_add(1);
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Gfx {
    board: CpsBoard,
    vram: Vec<u8>,
    buffered_obj: Vec<u8>,
    #[serde(with = "crate::serde_helpers")]
    cps_a_mirror: [u8; CPS_REGISTER_BYTES],
    #[serde(with = "crate::serde_helpers")]
    cps_b_mirror: [u8; CPS_REGISTER_BYTES],
    #[serde(default)]
    layer_enable_writes: u32,
    #[serde(skip, default = "new_priority_bitmap")]
    priority_bitmap: Vec<u8>,
}

impl Gfx {
    pub fn new() -> Self {
        Self::new_for_profile(CpsVideoProfile::CpsB11Stf29)
    }

    pub fn new_for_layout(layout_id: Option<&str>) -> Self {
        Self::new_for_profile(crate::romdb::runtime_profile_for_layout(layout_id).video)
    }

    pub(crate) fn new_for_profile(video_profile: CpsVideoProfile) -> Self {
        let board = match video_profile {
            CpsVideoProfile::CpsB11Stf29 => CpsBoard::CpsB11,
            CpsVideoProfile::CpsB17Stf29 => CpsBoard::CpsB17,
            CpsVideoProfile::CpsB05Yi24B => CpsBoard::CpsB05Yi24B,
            CpsVideoProfile::CpsB21Rt24B => CpsBoard::CpsB21Rt24B,
            CpsVideoProfile::CpsB03Wl24B => CpsBoard::CpsB03Wl24B,
            CpsVideoProfile::CpsB04S224B => CpsBoard::CpsB04S224B,
            CpsVideoProfile::CpsB21Bt4Kr63B => CpsBoard::CpsB21Bt4Kr63B,
            CpsVideoProfile::CpsB21Bt3Cc63B => CpsBoard::CpsB21Bt3Cc63B,
            CpsVideoProfile::CpsB21Qs1Tk263B => CpsBoard::CpsB21Qs1Tk263B,
            CpsVideoProfile::CpsB21Qs2Cd63B => CpsBoard::CpsB21Qs2Cd63B,
            CpsVideoProfile::CpsB01St24M1 => CpsBoard::CpsB01St24M1,
            CpsVideoProfile::CpsB01Dm620 => CpsBoard::CpsB01Dm620,
            CpsVideoProfile::CpsB21DefS9263B => CpsBoard::CpsB21DefS9263B,
            CpsVideoProfile::CpsB02Tk24b1 => CpsBoard::CpsB02Tk24b1,
            CpsVideoProfile::CpsB11Ar24B => CpsBoard::CpsB11Ar24B,
            CpsVideoProfile::CpsB12O224B => CpsBoard::CpsB12O224B,
            CpsVideoProfile::CpsB13Ms24B => CpsBoard::CpsB13Ms24B,
            CpsVideoProfile::CpsB14Ck24B => CpsBoard::CpsB14Ck24B,
            CpsVideoProfile::CpsB15Nm24B => CpsBoard::CpsB15Nm24B,
            CpsVideoProfile::CpsB16Ca24B => CpsBoard::CpsB16Ca24B,
            CpsVideoProfile::CpsB21Bt2Kd29B => CpsBoard::CpsB21Bt2Kd29B,
            CpsVideoProfile::CpsB04Va24B => CpsBoard::CpsB04Va24B,
            CpsVideoProfile::CpsB21DefRcm63B => CpsBoard::CpsB21DefRcm63B,
            CpsVideoProfile::CpsB21DefPkb10B => CpsBoard::CpsB21DefPkb10B,
            CpsVideoProfile::CpsB21DefPokonyan => CpsBoard::CpsB21DefPokonyan,
            CpsVideoProfile::CpsB01Lw621 => CpsBoard::CpsB01Lw621,
            CpsVideoProfile::CpsB21Bt7Qd22B => CpsBoard::CpsB21Bt7Qd22B,
            CpsVideoProfile::CpsB21DefTn2292 => CpsBoard::CpsB21DefTn2292,
            CpsVideoProfile::CpsB21DefCp1b1f => CpsBoard::CpsB21DefCp1b1f,
            CpsVideoProfile::CpsB21DefTk263B => CpsBoard::CpsB21DefTk263B,
            CpsVideoProfile::CpsB21Qs3Ps63B => CpsBoard::CpsB21Qs3Ps63B,
            CpsVideoProfile::CpsB21Qs4Mb63B => CpsBoard::CpsB21Qs4Mb63B,
            CpsVideoProfile::CpsB21Qs5Mb63B => CpsBoard::CpsB21Qs5Mb63B,
        };
        Self::new_for_board(board)
    }

    /// Builds the registered B-05/YI24B implementation for crate-local research fixtures.
    ///
    /// The fixture uses the same product implementation as registered 1941 media; it exists only
    /// so diagnostic tests can build a small synthetic board without an external archive.
    #[cfg(test)]
    pub(crate) fn new_cps1_1941_research() -> Self {
        Self::new_for_board(CpsBoard::CpsB05Yi24B)
    }

    fn new_for_board(board: CpsBoard) -> Self {
        let mut gfx = Self {
            board,
            vram: vec![0; GFX_RAM_SIZE],
            buffered_obj: vec![0; OBJ_RAM_BYTES],
            cps_a_mirror: [0; CPS_REGISTER_BYTES],
            cps_b_mirror: [0; CPS_REGISTER_BYTES],
            layer_enable_writes: 0,
            priority_bitmap: new_priority_bitmap(),
        };
        gfx.write_cps_a_word(CPS_A_OBJ_BASE, 0x9200);
        gfx.write_cps_a_word(CPS_A_SCROLL1_BASE, 0x9000);
        gfx.write_cps_a_word(CPS_A_SCROLL2_BASE, 0x9040);
        gfx.write_cps_a_word(CPS_A_SCROLL3_BASE, 0x9080);
        gfx.write_cps_a_word(CPS_A_OTHER_BASE, 0x9100);
        gfx
    }

    fn config(&self) -> &'static CpsBConfig {
        match self.board {
            CpsBoard::CpsB11 => &CPS_B_11,
            CpsBoard::CpsB17 => &CPS_B_17,
            CpsBoard::CpsB05Yi24B => &CPS_B_05_YI24B,
            CpsBoard::CpsB21Rt24B => &CPS_B_21_RT24B,
            CpsBoard::CpsB03Wl24B => &CPS_B_03_WL24B,
            CpsBoard::CpsB04S224B => &CPS_B_04_S224B,
            CpsBoard::CpsB21Bt4Kr63B => &CPS_B_21_BT4_KR63B,
            CpsBoard::CpsB21Bt3Cc63B => &CPS_B_21_BT3_CC63B,
            CpsBoard::CpsB21Qs1Tk263B => &CPS_B_21_QS1_TK263B,
            CpsBoard::CpsB21Qs2Cd63B => &CPS_B_21_QS2_CD63B,
            CpsBoard::CpsB01St24M1 => &CPS_B_01_ST24M1,
            CpsBoard::CpsB01Dm620 => &CPS_B_01_DM620,
            CpsBoard::CpsB21DefS9263B => &CPS_B_21_DEF_S9263B,
            CpsBoard::CpsB02Tk24b1 => &CPS_B02_TK24B1,
            CpsBoard::CpsB11Ar24B => &CPS_B11_AR24_B,
            CpsBoard::CpsB12O224B => &CPS_B12_O224_B,
            CpsBoard::CpsB13Ms24B => &CPS_B13_MS24_B,
            CpsBoard::CpsB14Ck24B => &CPS_B14_CK24_B,
            CpsBoard::CpsB15Nm24B => &CPS_B15_NM24_B,
            CpsBoard::CpsB16Ca24B => &CPS_B16_CA24_B,
            CpsBoard::CpsB21Bt2Kd29B => &CPS_B21_BT2_KD29_B,
            CpsBoard::CpsB04Va24B => &CPS_B04_VA24_B,
            CpsBoard::CpsB21DefRcm63B => &CPS_B21_DEF_RCM63_B,
            CpsBoard::CpsB21DefPkb10B => &CPS_B21_DEF_PKB10_B,
            CpsBoard::CpsB21DefPokonyan => &CPS_B21_DEF_POKONYAN,
            CpsBoard::CpsB01Lw621 => &CPS_B01_LW621,
            CpsBoard::CpsB21Bt7Qd22B => &CPS_B21_BT7_QD22B,
            CpsBoard::CpsB21DefTn2292 => &CPS_B21_DEF_TN2292,
            CpsBoard::CpsB21DefCp1b1f => &CPS_B21_DEF_CP1B1F,
            CpsBoard::CpsB21DefTk263B => &CPS_B21_DEF_TK263B,
            CpsBoard::CpsB21Qs3Ps63B => &CPS_B21_QS3_PS63B,
            CpsBoard::CpsB21Qs4Mb63B => &CPS_B21_QS4_MB63B,
            CpsBoard::CpsB21Qs5Mb63B => &CPS_B21_QS5_MB63B,
        }
    }

    pub(crate) fn video_profile(&self) -> CpsVideoProfile {
        match self.board {
            CpsBoard::CpsB11 => CpsVideoProfile::CpsB11Stf29,
            CpsBoard::CpsB17 => CpsVideoProfile::CpsB17Stf29,
            CpsBoard::CpsB05Yi24B => CpsVideoProfile::CpsB05Yi24B,
            CpsBoard::CpsB21Rt24B => CpsVideoProfile::CpsB21Rt24B,
            CpsBoard::CpsB03Wl24B => CpsVideoProfile::CpsB03Wl24B,
            CpsBoard::CpsB04S224B => CpsVideoProfile::CpsB04S224B,
            CpsBoard::CpsB21Bt4Kr63B => CpsVideoProfile::CpsB21Bt4Kr63B,
            CpsBoard::CpsB21Bt3Cc63B => CpsVideoProfile::CpsB21Bt3Cc63B,
            CpsBoard::CpsB21Qs1Tk263B => CpsVideoProfile::CpsB21Qs1Tk263B,
            CpsBoard::CpsB21Qs2Cd63B => CpsVideoProfile::CpsB21Qs2Cd63B,
            CpsBoard::CpsB01St24M1 => CpsVideoProfile::CpsB01St24M1,
            CpsBoard::CpsB01Dm620 => CpsVideoProfile::CpsB01Dm620,
            CpsBoard::CpsB21DefS9263B => CpsVideoProfile::CpsB21DefS9263B,
            CpsBoard::CpsB02Tk24b1 => CpsVideoProfile::CpsB02Tk24b1,
            CpsBoard::CpsB11Ar24B => CpsVideoProfile::CpsB11Ar24B,
            CpsBoard::CpsB12O224B => CpsVideoProfile::CpsB12O224B,
            CpsBoard::CpsB13Ms24B => CpsVideoProfile::CpsB13Ms24B,
            CpsBoard::CpsB14Ck24B => CpsVideoProfile::CpsB14Ck24B,
            CpsBoard::CpsB15Nm24B => CpsVideoProfile::CpsB15Nm24B,
            CpsBoard::CpsB16Ca24B => CpsVideoProfile::CpsB16Ca24B,
            CpsBoard::CpsB21Bt2Kd29B => CpsVideoProfile::CpsB21Bt2Kd29B,
            CpsBoard::CpsB04Va24B => CpsVideoProfile::CpsB04Va24B,
            CpsBoard::CpsB21DefRcm63B => CpsVideoProfile::CpsB21DefRcm63B,
            CpsBoard::CpsB21DefPkb10B => CpsVideoProfile::CpsB21DefPkb10B,
            CpsBoard::CpsB21DefPokonyan => CpsVideoProfile::CpsB21DefPokonyan,
            CpsBoard::CpsB01Lw621 => CpsVideoProfile::CpsB01Lw621,
            CpsBoard::CpsB21Bt7Qd22B => CpsVideoProfile::CpsB21Bt7Qd22B,
            CpsBoard::CpsB21DefTn2292 => CpsVideoProfile::CpsB21DefTn2292,
            CpsBoard::CpsB21DefCp1b1f => CpsVideoProfile::CpsB21DefCp1b1f,
            CpsBoard::CpsB21DefTk263B => CpsVideoProfile::CpsB21DefTk263B,
            CpsBoard::CpsB21Qs3Ps63B => CpsVideoProfile::CpsB21Qs3Ps63B,
            CpsBoard::CpsB21Qs4Mb63B => CpsVideoProfile::CpsB21Qs4Mb63B,
            CpsBoard::CpsB21Qs5Mb63B => CpsVideoProfile::CpsB21Qs5Mb63B,
        }
    }

    pub(crate) fn validate_dimensions(&self) -> Result<(), String> {
        if self.vram.len() != GFX_RAM_SIZE {
            return Err("CPS save state has invalid graphics RAM dimensions".to_owned());
        }
        if self.buffered_obj.len() != OBJ_RAM_BYTES {
            return Err("CPS save state has invalid object latch dimensions".to_owned());
        }
        if self.priority_bitmap.len() != FRAME_PIXELS {
            return Err("CPS save state has invalid transient video dimensions".to_owned());
        }
        Ok(())
    }

    /// Copies persistent video state without reallocating the destination buffers.
    /// The priority bitmap is render scratch and is deliberately reset instead of
    /// becoming part of a rollback checkpoint.
    pub(crate) fn copy_state_from(&mut self, source: &Self) {
        self.board = source.board;
        self.vram.clone_from(&source.vram);
        self.buffered_obj.clone_from(&source.buffered_obj);
        self.cps_a_mirror = source.cps_a_mirror;
        self.cps_b_mirror = source.cps_b_mirror;
        self.layer_enable_writes = source.layer_enable_writes;
        if self.priority_bitmap.len() != FRAME_PIXELS {
            self.priority_bitmap.resize(FRAME_PIXELS, 0);
        } else {
            self.priority_bitmap.fill(0);
        }
    }

    pub fn vram_byte(&self, offset: usize) -> u8 {
        self.vram.get(offset).copied().unwrap_or(0)
    }

    pub fn write_vram(&mut self, offset: usize, value: u8) {
        if let Some(slot) = self.vram.get_mut(offset) {
            *slot = value;
        }
    }

    pub fn vram_nonzero_bytes(&self) -> u64 {
        self.vram.iter().filter(|&&byte| byte != 0).count() as u64
    }

    pub fn write_cps_a_register(&mut self, reg: u8, value: u8) {
        if let Some(slot) = self.cps_a_mirror.get_mut(reg as usize) {
            *slot = value;
        }
    }

    pub fn read_cps_a_register(&self, reg: u8) -> u8 {
        self.cps_a_mirror.get(reg as usize).copied().unwrap_or(0)
    }

    pub fn write_cps_b_register(&mut self, reg: u8, value: u8) {
        if let Some(slot) = self.cps_b_mirror.get_mut(reg as usize) {
            *slot = value;
            if reg == self.config().layer_control.saturating_add(1) {
                self.layer_enable_writes = self.layer_enable_writes.saturating_add(1);
            }
        }
    }

    pub fn read_cps_b_register(&self, reg: u8) -> u8 {
        let config = self.config();
        if let Some(id_address) = config.id_address {
            if reg == id_address {
                return (config.id_value >> 8) as u8;
            }
            if reg == id_address.saturating_add(1) {
                return config.id_value as u8;
            }
        }
        if let Some(value) = self.read_cps_b_multiplication_register(reg, config.multiplication) {
            return value;
        }
        0xff
    }

    pub fn cps_b_in2_address(&self) -> Option<u8> {
        self.config().in2_address
    }

    pub fn scroll_x(&self, layer: usize) -> u16 {
        match layer {
            0 => self.read_cps_a_word(CPS_A_SCROLL1_X),
            1 => self.read_cps_a_word(CPS_A_SCROLL2_X),
            2 => self.read_cps_a_word(CPS_A_SCROLL3_X),
            _ => 0,
        }
    }

    pub fn scroll_y(&self, layer: usize) -> u16 {
        match layer {
            0 => self.read_cps_a_word(CPS_A_SCROLL1_Y),
            1 => self.read_cps_a_word(CPS_A_SCROLL2_Y),
            2 => self.read_cps_a_word(CPS_A_SCROLL3_Y),
            _ => 0,
        }
    }

    pub fn tile_base(&self, layer: usize) -> u16 {
        let register = match layer {
            0 => CPS_A_SCROLL1_BASE,
            1 => CPS_A_SCROLL2_BASE,
            2 => CPS_A_SCROLL3_BASE,
            _ => return 0,
        };
        (self.base_offset(register, 0x4000) / 0x100) as u16
    }

    pub fn obj_base(&self) -> u16 {
        (self.base_offset(CPS_A_OBJ_BASE, OBJ_RAM_BYTES) / 0x100) as u16
    }

    pub fn palette_base(&self) -> u16 {
        (self.base_offset(CPS_A_PALETTE_BASE, 0x400) / 0x100) as u16
    }

    pub fn star_scroll_x(&self) -> u16 {
        self.star_layer_scroll_x(0)
    }

    pub fn star_scroll_y(&self) -> u16 {
        self.star_layer_scroll_y(0)
    }

    pub fn star_layer_scroll_x(&self, layer: usize) -> u16 {
        let register = match layer {
            0 => CPS_A_STARS1_X,
            1 => CPS_A_STARS2_X,
            _ => return 0,
        };
        self.read_cps_a_word(register)
    }

    pub fn star_layer_scroll_y(&self, layer: usize) -> u16 {
        let register = match layer {
            0 => CPS_A_STARS1_Y,
            1 => CPS_A_STARS2_Y,
            _ => return 0,
        };
        self.read_cps_a_word(register)
    }

    pub fn layer_enable(&self) -> u8 {
        let config = self.config();
        let control = self.read_cps_b_word(config.layer_control);
        let video = self.read_cps_a_word(CPS_A_VIDEO_CONTROL);
        let mut enabled = 0x08;
        if control & config.layer_enable_masks[0] != 0 {
            enabled |= 0x01;
        }
        if control & config.layer_enable_masks[1] != 0 && video & 0x0004 != 0 {
            enabled |= 0x02;
        }
        if control & config.layer_enable_masks[2] != 0 && video & 0x0008 != 0 {
            enabled |= 0x04;
        }
        if control & config.layer_enable_masks[3] != 0 {
            enabled |= 0x10;
        }
        if control & config.layer_enable_masks[4] != 0 {
            enabled |= 0x20;
        }
        enabled
    }

    pub fn layer_enable_writes(&self) -> u32 {
        self.layer_enable_writes
    }

    /// Captures decoder capacity facts for the active profile in an isolated local probe.
    #[cfg(test)]
    pub(crate) fn research_video_decode_snapshot(
        &self,
        gfx_rom_bytes: usize,
    ) -> CpsResearchVideoDecodeSnapshot {
        let layer_order = self.layer_order();
        let first_scroll_sample_offsets = [
            self.first_sample_offset(GfxType::Scroll1, 0x4000, 8),
            self.first_sample_offset(GfxType::Scroll2, 0x2800, 16),
            self.first_sample_offset(GfxType::Scroll3, 0x0400, 32),
        ];
        CpsResearchVideoDecodeSnapshot {
            gfx_rom_bytes,
            video_profile: self.video_profile(),
            layer_control: self.read_cps_b_word(self.config().layer_control),
            layer_enable: self.layer_enable(),
            layer_order,
            scheduled_scroll_layers: [
                layer_order.contains(&1),
                layer_order.contains(&2),
                layer_order.contains(&3),
            ],
            scroll_tile_bases: [self.tile_base(0), self.tile_base(1), self.tile_base(2)],
            scroll_offsets: [
                (self.scroll_x(0), self.scroll_y(0)),
                (self.scroll_x(1), self.scroll_y(1)),
                (self.scroll_x(2), self.scroll_y(2)),
            ],
            object_base: self.obj_base(),
            palette_base: self.palette_base(),
            first_scroll_sample_fits: first_scroll_sample_offsets
                .map(|offset| offset.is_some_and(|offset| offset < gfx_rom_bytes)),
            first_scroll_sample_offsets,
        }
    }

    /// Returns the current palette-copy registers and source window for test-only tracing.
    #[cfg(test)]
    pub(crate) fn research_palette_copy_state(&self) -> (u16, u16, usize, usize) {
        (
            self.read_cps_a_word(CPS_A_PALETTE_BASE),
            self.read_cps_b_word(self.config().palette_control),
            self.base_offset(CPS_A_PALETTE_BASE, 0x400),
            PALETTE_PAGES * PALETTE_PAGE_WORDS * 2,
        )
    }

    /// Samples an opaque scroll-layer pixel through the exact tile and palette-index path used by
    /// [`Self::render_scroll_layer`]. This remains test-only so production rendering has no
    /// diagnostic branch or per-pixel allocation.
    #[cfg(test)]
    pub(crate) fn research_scroll_palette_pixel(
        &self,
        palette: &[u8],
        gfx_rom: &[u8],
        layer: usize,
        screen_x: usize,
        screen_y: usize,
    ) -> Option<CpsResearchScrollPalettePixel> {
        if layer >= 3 || screen_x >= FRAME_WIDTH || screen_y >= FRAME_HEIGHT {
            return None;
        }

        let tile_size = [8usize, 16, 32][layer];
        let gfx_type = [GfxType::Scroll1, GfxType::Scroll2, GfxType::Scroll3][layer];
        let base = self.base_offset(
            [CPS_A_SCROLL1_BASE, CPS_A_SCROLL2_BASE, CPS_A_SCROLL3_BASE][layer],
            0x4000,
        );
        let hardware_y = screen_y + SCREEN_Y_START;
        let scroll_x = if layer == 1 && self.video_control() & 1 != 0 {
            self.scroll_x(layer)
                .wrapping_add(self.rowscroll_value(hardware_y))
        } else {
            self.scroll_x(layer)
        } as usize;
        let map_pixels = tile_size * 64;
        let world_y = (hardware_y + self.scroll_y(layer) as usize) % map_pixels;
        let world_x = (screen_x + SCREEN_X_START + scroll_x) % map_pixels;
        let row = world_y / tile_size;
        let column = world_x / tile_size;
        let entry = base + tilemap_index(layer, column, row) * 4;
        let mut tile_code = read_be16(&self.vram, entry)?;
        if layer == 2 {
            tile_code &= 0x3fff;
        }
        let tile_attribute = read_be16(&self.vram, entry + 2)?;
        let mapped_code = self.map_tile_code(gfx_type, tile_code as usize)?;
        let fine_x = world_x % tile_size;
        let fine_y = world_y % tile_size;
        let sample_x = if tile_attribute & 0x20 != 0 {
            tile_size - 1 - fine_x
        } else {
            fine_x
        };
        let sample_y = if tile_attribute & 0x40 != 0 {
            tile_size - 1 - fine_y
        } else {
            fine_y
        };
        let scroll1_half = usize::from(layer == 0 && tilemap_index(layer, column, row) & 0x20 != 0);
        let pen = sample_tile_pixel(
            gfx_rom,
            mapped_code,
            tile_size,
            scroll1_half,
            sample_x,
            sample_y,
        );
        if pen == 0x0f {
            return None;
        }
        let palette_group = 0x20 + layer * 0x20 + (tile_attribute as usize & 0x1f);
        let palette_index = palette_group * 16 + pen;
        let palette_word = read_be16(palette, palette_index.checked_mul(2)?)?;

        Some(CpsResearchScrollPalettePixel {
            tile_code,
            tile_attribute,
            mapped_code,
            pen: pen as u8,
            palette_group: palette_group as u8,
            palette_index,
            palette_word,
        })
    }

    pub fn layer_priority(&self, layer: usize) -> u8 {
        let wanted = match layer {
            0 => 1,
            1 => 2,
            2 => 3,
            _ => return 0,
        };
        self.layer_order()
            .iter()
            .position(|&entry| entry == wanted)
            .unwrap_or(0) as u8
    }

    pub fn map_width(&self, _layer: usize) -> u8 {
        64
    }

    pub fn priority_mask(&self, group: usize) -> u16 {
        self.config()
            .priority
            .get(group)
            .copied()
            .flatten()
            .map(|register| self.read_cps_b_word(register))
            .unwrap_or(0)
    }

    pub(crate) fn copy_palette_to(&self, palette: &mut [u8]) {
        let base = self.base_offset(CPS_A_PALETTE_BASE, 0x400);
        let control = self.read_cps_b_word(self.config().palette_control) & 0x003f;
        let page_bytes = PALETTE_PAGE_WORDS * 2;
        let Some(first_enabled_page) = (0..PALETTE_PAGES).find(|&page| control & (1 << page) != 0)
        else {
            return;
        };

        for page in first_enabled_page..PALETTE_PAGES {
            if control & (1 << page) != 0 {
                let destination = page * PALETTE_PAGE_WORDS * 2;
                // CPS-A's palette base addresses the first enabled destination page. Gaps after
                // that page still occupy source-page space, so source and destination remain
                // aligned relative to the lowest set CPS-B palette-control bit.
                let source = base.saturating_add((page - first_enabled_page) * page_bytes);
                if let Some(destination) = palette.get_mut(destination..destination + page_bytes) {
                    if let Some(source) = self.vram.get(source..source + page_bytes) {
                        destination.copy_from_slice(source);
                    } else {
                        destination.fill(0);
                    }
                }
            }
        }
    }

    /// Renders one complete visible CPS raster from a stable video-state snapshot.
    ///
    /// The standard CPS-1 console presents this complete raster at vblank before it latches OBJ
    /// RAM for the following frame.  A separately bounded partial-update implementation is
    /// required before any raster-IRQ board can use a line-granular presentation path.
    pub fn render(&mut self, palette: &[u8], gfx_rom: &[u8], framebuffer: &mut [u8]) {
        self.render_rows(palette, gfx_rom, framebuffer, 0, FRAME_HEIGHT, 0x0f);
    }

    /// Renders one hardware scanline for renderer equivalence tests only.
    ///
    /// Standard CPS-1 console execution does not call this path.  It intentionally remains local
    /// to tests so a future verified partial/raster board cannot accidentally inherit a generic
    /// live-VRAM presentation policy.
    #[cfg(test)]
    pub(crate) fn render_hardware_scanline(
        &mut self,
        palette: &[u8],
        gfx_rom: &[u8],
        framebuffer: &mut [u8],
        hardware_scanline: usize,
    ) {
        let Some(screen_y) = hardware_scanline.checked_sub(SCREEN_Y_START) else {
            return;
        };
        if screen_y >= FRAME_HEIGHT {
            return;
        }
        self.render_rows(palette, gfx_rom, framebuffer, screen_y, screen_y + 1, 0x0f);
    }

    fn render_rows(
        &mut self,
        palette: &[u8],
        gfx_rom: &[u8],
        framebuffer: &mut [u8],
        screen_y_start: usize,
        screen_y_end: usize,
        layer_mask: u8,
    ) {
        let screen_y_start = screen_y_start.min(FRAME_HEIGHT);
        let screen_y_end = screen_y_end.min(FRAME_HEIGHT).max(screen_y_start);
        let backdrop = palette_color(palette, 0x0bff);
        for screen_y in screen_y_start..screen_y_end {
            let output_y = if self.video_control() & 0x8000 != 0 {
                FRAME_HEIGHT - 1 - screen_y
            } else {
                screen_y
            };
            let row_start = output_y * FRAME_WIDTH * 4;
            let row_end = row_start + FRAME_WIDTH * 4;
            if let Some(row) = framebuffer.get_mut(row_start..row_end) {
                for pixel in row.as_chunks_mut::<4>().0 {
                    pixel.copy_from_slice(&backdrop);
                }
            }
            let priority_start = screen_y * FRAME_WIDTH;
            let priority_end = priority_start + FRAME_WIDTH;
            if let Some(priority_row) = self.priority_bitmap.get_mut(priority_start..priority_end) {
                priority_row.fill(0);
            }
        }
        if gfx_rom.is_empty() {
            return;
        }

        let enabled = self.layer_enable();
        if enabled & 0x10 != 0 {
            self.render_star_layer(
                0,
                palette,
                gfx_rom,
                framebuffer,
                screen_y_start,
                screen_y_end,
            );
        }
        if enabled & 0x20 != 0 {
            self.render_star_layer(
                1,
                palette,
                gfx_rom,
                framebuffer,
                screen_y_start,
                screen_y_end,
            );
        }
        let order = self.layer_order();
        for slot in 0..order.len() {
            let layer = order[slot];
            if layer_mask & (1 << layer) == 0 {
                continue;
            }
            match layer {
                0 => {
                    self.render_sprites(palette, gfx_rom, framebuffer, screen_y_start, screen_y_end)
                }
                1..=3 if enabled & (1 << (layer - 1)) != 0 => {
                    self.render_scroll_layer(
                        (layer - 1) as usize,
                        // CPS-1 prepares the sprite priority bitmap only for the tile layer
                        // immediately before the OBJ slot. Earlier tile layers have already
                        // been composed and cannot independently mask the later sprite pass.
                        // This mirrors the hardware draw ordering rather than treating every
                        // preceding layer as a persistent sprite mask.
                        order
                            .get(slot + 1)
                            .is_some_and(|&next_layer| next_layer == 0),
                        palette,
                        gfx_rom,
                        framebuffer,
                        screen_y_start..screen_y_end,
                    );
                }
                _ => {}
            }
        }
    }

    /// Composes one 512x512 star field behind the tile and sprite layers.
    ///
    /// CPS-A issues one graphics-ROM lookup every 32 pixels and forms the address as
    /// `ROMA[12] = Y8`, `ROMA[11:8] = star column`, `ROMA[7:0] = Y[7:0]`, with
    /// `ROMA[22:20] = 0b100`. The 8-bit APD word carries a 5-bit horizontal position and a
    /// 3-bit palette id; position `0x0f` is transparent. Palette addresses are `0x800` for
    /// STAR1 and `0xA00` for STAR2 plus `palette_id << 4`.
    ///
    /// Hardware also walks a 16-step or 15-step colour counter every 16 frames. This slice
    /// holds that counter at phase 0 so [`Gfx`] gains no new saved state. Per-game PAL
    /// remapping of the star region is not modeled; fetches use the hard-wired CPS-A address
    /// directly in `gfx_rom`.
    fn render_star_layer(
        &self,
        layer: usize,
        palette: &[u8],
        gfx_rom: &[u8],
        framebuffer: &mut [u8],
        screen_y_start: usize,
        screen_y_end: usize,
    ) {
        let scroll_x = self.star_layer_scroll_x(layer) as usize & STAR_FIELD_MASK;
        let scroll_y = self.star_layer_scroll_y(layer) as usize & STAR_FIELD_MASK;
        let flip_screen = self.video_control() & 0x8000 != 0;
        let mut cached: Option<(usize, usize, u8)> = None;

        for screen_y in screen_y_start..screen_y_end {
            let world_y = (screen_y + SCREEN_Y_START + scroll_y) & STAR_FIELD_MASK;
            let output_y = if flip_screen {
                FRAME_HEIGHT - 1 - screen_y
            } else {
                screen_y
            };
            for screen_x in 0..FRAME_WIDTH {
                let world_x = (screen_x + SCREEN_X_START + scroll_x) & STAR_FIELD_MASK;
                let star_x = world_x >> 5;
                let position = (world_x & 0x1f) as u8;
                let data = match cached {
                    Some((cached_x, cached_y, data))
                        if cached_x == star_x && cached_y == world_y =>
                    {
                        data
                    }
                    _ => {
                        let data = gfx_rom
                            .get(star_rom_offset(layer, star_x, world_y))
                            .copied()
                            .unwrap_or(STAR_TRANSPARENT_POSITION);
                        cached = Some((star_x, world_y, data));
                        data
                    }
                };
                let star_position = data & 0x1f;
                if star_position == STAR_TRANSPARENT_POSITION || star_position != position {
                    continue;
                }
                let palette_id = (data >> 5) & 0x07;
                let palette_index = 0x800 | (layer << 9) | ((palette_id as usize) << 4);
                let output_x = if flip_screen {
                    FRAME_WIDTH - 1 - screen_x
                } else {
                    screen_x
                };
                write_pixel(
                    framebuffer,
                    output_x,
                    output_y,
                    palette_color(palette, palette_index),
                );
            }
        }
    }

    /// Renders a deliberately unverified direct-code comparison image for the local 1941 probe.
    ///
    /// It renders a clone with the observed layer order and never changes the product renderer,
    /// persistent GFX state, or a product-selectable runtime profile.
    #[cfg(test)]
    /// Renders a named, test-only 1941 byte-lane counterfactual against the same live state.
    #[cfg(test)]
    pub(crate) fn render_research_1941_pixel_layout_candidate(
        &self,
        palette: &[u8],
        gfx_rom: &[u8],
        framebuffer: &mut [u8],
        pixel_layout: CpsResearch1941PixelLayout,
    ) -> CpsResearch1941DirectCodeRenderSnapshot {
        self.render_research_1941_pixel_layout_candidate_with_layer_mask(
            palette,
            gfx_rom,
            framebuffer,
            pixel_layout,
            0x0f,
        )
    }

    /// Renders a selected set of layers for local research inspection only.
    ///
    /// Bit 0 selects objects; bits 1, 2, and 3 select Scroll1, Scroll2, and Scroll3. The mask is
    /// not persisted or accepted by any product render entry point.
    #[cfg(test)]
    pub(crate) fn render_research_1941_pixel_layout_candidate_with_layer_mask(
        &self,
        palette: &[u8],
        gfx_rom: &[u8],
        framebuffer: &mut [u8],
        pixel_layout: CpsResearch1941PixelLayout,
        layer_mask: u8,
    ) -> CpsResearch1941DirectCodeRenderSnapshot {
        let mut renderer = self.clone();
        let mut observation = CpsResearch1941DirectCodeRenderSnapshot::default();
        renderer.render_research_1941_direct_code_with_diagnostics(
            palette,
            gfx_rom,
            framebuffer,
            pixel_layout,
            layer_mask,
            &mut observation,
        );
        observation
    }

    /// Draws an unpaletted, test-only grid of decoded 1941 tiles for visual diagnosis.
    ///
    /// The grid contains only derived grayscale pen values and never exposes ROM bytes. It is not
    /// connected to the frame loop, product renderer, serialization, or media admission path.
    #[cfg(test)]
    pub(crate) fn render_research_1941_tile_sheet(
        &self,
        gfx_rom: &[u8],
        framebuffer: &mut [u8],
        pixel_layout: CpsResearch1941PixelLayout,
        tile_size: usize,
        first_code: usize,
    ) {
        for pixel in framebuffer.as_chunks_mut::<4>().0 {
            pixel.copy_from_slice(&[0, 0, 0, 255]);
        }
        if !matches!(tile_size, 8 | 16 | 32) {
            return;
        }
        let columns = FRAME_WIDTH / tile_size;
        let rows = FRAME_HEIGHT / tile_size;
        for tile_y in 0..rows {
            for tile_x in 0..columns {
                let code = first_code
                    .saturating_add(tile_y.saturating_mul(columns))
                    .saturating_add(tile_x);
                for pixel_y in 0..tile_size {
                    for pixel_x in 0..tile_size {
                        let TilePixelSample::Pen(pen) = research_sample_tile_pixel_with_layout(
                            gfx_rom,
                            code,
                            tile_size,
                            0,
                            pixel_x,
                            pixel_y,
                            pixel_layout,
                        ) else {
                            continue;
                        };
                        if pen == 0x0f {
                            continue;
                        }
                        let intensity = (pen as u8).saturating_mul(0x11);
                        write_pixel(
                            framebuffer,
                            tile_x * tile_size + pixel_x,
                            tile_y * tile_size + pixel_y,
                            [intensity, intensity, intensity, 255],
                        );
                    }
                }
            }
        }
    }

    pub fn latch_objects(&mut self) {
        let base = self.base_offset(CPS_A_OBJ_BASE, OBJ_RAM_BYTES);
        if let Some(source) = self.vram.get(base..base.saturating_add(OBJ_RAM_BYTES)) {
            self.buffered_obj.copy_from_slice(source);
        } else {
            self.buffered_obj.fill(0);
        }
    }

    #[cfg(test)]
    pub(crate) fn buffered_obj_byte(&self, offset: usize) -> u8 {
        self.buffered_obj.get(offset).copied().unwrap_or(0)
    }

    fn render_scroll_layer(
        &mut self,
        layer: usize,
        precedes_sprites: bool,
        palette: &[u8],
        gfx_rom: &[u8],
        framebuffer: &mut [u8],
        screen_rows: Range<usize>,
    ) {
        let tile_shift = layer + 3;
        let tile_size = 1usize << tile_shift;
        let tile_mask = tile_size - 1;
        let gfx_type = [GfxType::Scroll1, GfxType::Scroll2, GfxType::Scroll3][layer];
        let base = self.base_offset(
            [CPS_A_SCROLL1_BASE, CPS_A_SCROLL2_BASE, CPS_A_SCROLL3_BASE][layer],
            0x4000,
        );
        let scroll_y = self.scroll_y(layer) as usize;
        let base_scroll_x = self.scroll_x(layer);
        let map_mask = (tile_size << 6) - 1;

        // The video-control word and B-board priority masks are not written while a frame is
        // composed, so resolve them once per layer instead of per pixel.
        let video_control = self.video_control();
        let flip_screen = video_control & 0x8000 != 0;
        let rowscroll_enabled = layer == 1 && video_control & 1 != 0;
        let priority_masks = [0, 1, 2, 3].map(|group| self.priority_mask(group));

        for screen_y in screen_rows {
            let hardware_y = screen_y + SCREEN_Y_START;
            let scroll_x = if rowscroll_enabled {
                base_scroll_x.wrapping_add(self.rowscroll_value(hardware_y))
            } else {
                base_scroll_x
            } as usize;
            let world_y = (hardware_y + scroll_y) & map_mask;
            let row = world_y >> tile_shift;
            let fine_y = world_y & tile_mask;
            let output_y = if flip_screen {
                FRAME_HEIGHT - 1 - screen_y
            } else {
                screen_y
            };
            // The tile-map entry, its attributes and the board PAL routing depend only on the
            // tile, so they are resolved once per tile span instead of once per pixel.
            let mut cached_tile: Option<(usize, Option<(u16, usize)>)> = None;
            // Plane bytes of the current tile's 8-pixel group: (tile index, group, lanes).
            let mut cached_lanes: Option<(usize, usize, Option<[u8; 4]>)> = None;

            for screen_x in 0..FRAME_WIDTH {
                let hardware_x = screen_x + SCREEN_X_START;
                let world_x = (hardware_x + scroll_x) & map_mask;
                let column = world_x >> tile_shift;
                let fine_x = world_x & tile_mask;
                let tile_index = tilemap_index(layer, column, row);
                let tile = match cached_tile {
                    Some((cached_index, tile)) if cached_index == tile_index => tile,
                    _ => {
                        let tile = self.resolve_scroll_tile(layer, gfx_type, base + tile_index * 4);
                        cached_tile = Some((tile_index, tile));
                        tile
                    }
                };
                let Some((attr, mapped_code)) = tile else {
                    continue;
                };
                let sample_x = if attr & 0x20 != 0 {
                    tile_mask - fine_x
                } else {
                    fine_x
                };
                let sample_y = if attr & 0x40 != 0 {
                    tile_mask - fine_y
                } else {
                    fine_y
                };
                let group = sample_x >> 3;
                let lanes = match cached_lanes {
                    Some((cached_index, cached_group, lanes))
                        if cached_index == tile_index && cached_group == group =>
                    {
                        lanes
                    }
                    _ => {
                        let scroll1_half = usize::from(layer == 0 && tile_index & 0x20 != 0);
                        let lanes = tile_row_group_lanes(
                            gfx_rom,
                            mapped_code,
                            tile_size,
                            scroll1_half,
                            group,
                            sample_y,
                        );
                        cached_lanes = Some((tile_index, group, lanes));
                        lanes
                    }
                };
                let pen = lanes.map_or(0x0f, |lanes| pen_from_lanes(lanes, sample_x));
                if pen == 0x0f {
                    continue;
                }
                let color = 0x20 + layer * 0x20 + (attr as usize & 0x1f);
                let output_x = if flip_screen {
                    FRAME_WIDTH - 1 - screen_x
                } else {
                    screen_x
                };
                write_pixel(
                    framebuffer,
                    output_x,
                    output_y,
                    palette_color(palette, color * 16 + pen),
                );
                if precedes_sprites {
                    let group = ((attr >> 7) & 3) as usize;
                    self.priority_bitmap[screen_y * FRAME_WIDTH + screen_x] =
                        u8::from(priority_masks[group] & (1 << pen) != 0);
                }
            }
        }
    }

    /// Resolves one scroll tile-map entry to its attribute word and PAL-routed tile code.
    /// `None` leaves every pixel of that tile untouched, exactly like a failed per-pixel read.
    fn resolve_scroll_tile(
        &self,
        layer: usize,
        gfx_type: GfxType,
        entry: usize,
    ) -> Option<(u16, usize)> {
        let mut code = read_be16(&self.vram, entry)?;
        if layer == 2 {
            code &= 0x3fff;
        }
        let attr = read_be16(&self.vram, entry + 2).unwrap_or(0);
        let mapped_code = self.map_tile_code(gfx_type, code as usize)?;
        Some((attr, mapped_code))
    }

    fn render_sprites(
        &mut self,
        palette: &[u8],
        gfx_rom: &[u8],
        framebuffer: &mut [u8],
        screen_y_start: usize,
        screen_y_end: usize,
    ) {
        let flip_screen = self.video_control() & 0x8000 != 0;
        for entry in (0..OBJ_RAM_BYTES).step_by(8) {
            let attributes = read_be16(&self.buffered_obj, entry + 6).unwrap_or(0xffff);
            if attributes & 0xff00 == 0xff00 {
                break;
            }
            let sprite = ObjSprite {
                x: read_be16(&self.buffered_obj, entry).unwrap_or(0) & 0x01ff,
                y: read_be16(&self.buffered_obj, entry + 2).unwrap_or(0) & 0x01ff,
                tile: read_be16(&self.buffered_obj, entry + 4).unwrap_or(0),
                color: (attributes & 0x1f) as u8,
                flip_x: attributes & 0x20 != 0,
                flip_y: attributes & 0x40 != 0,
                width_tiles: (((attributes >> 8) & 0x0f) + 1) as u8,
                height_tiles: (((attributes >> 12) & 0x0f) + 1) as u8,
            };
            // CPS-1 routes the root OBJ code through the board PAL once. A blocked sprite then
            // advances in the returned physical code space; re-routing every child would discard
            // valid rows that cross a logical PAL-range boundary.
            let Some(mapped_root_code) = self.map_tile_code(GfxType::Sprite, sprite.tile as usize)
            else {
                continue;
            };
            let width = sprite.width_tiles as usize;
            let height = sprite.height_tiles as usize;
            for row in 0..height {
                for column in 0..width {
                    let tile_column = if sprite.flip_x {
                        width - 1 - column
                    } else {
                        column
                    };
                    let tile_row = if sprite.flip_y { height - 1 - row } else { row };
                    let code = (mapped_root_code & !0x0f)
                        + ((mapped_root_code + tile_column) & 0x0f)
                        + 0x10 * tile_row;
                    self.render_sprite_tile(
                        sprite,
                        code,
                        column,
                        row,
                        flip_screen,
                        palette,
                        gfx_rom,
                        framebuffer,
                        screen_y_start,
                        screen_y_end,
                    );
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn render_sprite_tile(
        &mut self,
        sprite: ObjSprite,
        code: usize,
        column: usize,
        row: usize,
        flip_screen: bool,
        palette: &[u8],
        gfx_rom: &[u8],
        framebuffer: &mut [u8],
        screen_y_start: usize,
        screen_y_end: usize,
    ) {
        let base_x = (sprite.x as usize + column * 16) & 0x1ff;
        let base_y = (sprite.y as usize + row * 16) & 0x1ff;
        let palette_base = sprite.color as usize * 16;
        for y in 0..16 {
            let hardware_y = (base_y + y) & 0x1ff;
            if !(SCREEN_Y_START..SCREEN_Y_START + FRAME_HEIGHT).contains(&hardware_y) {
                continue;
            }
            let screen_y = hardware_y - SCREEN_Y_START;
            if !(screen_y_start..screen_y_end).contains(&screen_y) {
                continue;
            }
            let output_y = if flip_screen {
                FRAME_HEIGHT - 1 - screen_y
            } else {
                screen_y
            };
            let sample_y = if sprite.flip_y { 15 - y } else { y };
            // Each of the row's two 8-pixel groups is decoded at most once.
            let mut row_lanes: [Option<Option<[u8; 4]>>; 2] = [None; 2];
            for x in 0..16 {
                let hardware_x = (base_x + x) & 0x1ff;
                if !(SCREEN_X_START..SCREEN_X_START + FRAME_WIDTH).contains(&hardware_x) {
                    continue;
                }
                let sample_x = if sprite.flip_x { 15 - x } else { x };
                let lanes = *row_lanes[sample_x >> 3].get_or_insert_with(|| {
                    tile_row_group_lanes(gfx_rom, code, 16, 0, sample_x >> 3, sample_y)
                });
                let pen = lanes.map_or(0x0f, |lanes| pen_from_lanes(lanes, sample_x));
                if pen == 0x0f {
                    continue;
                }
                let screen_x = hardware_x - SCREEN_X_START;
                let priority_offset = screen_y * FRAME_WIDTH + screen_x;
                if self.priority_bitmap[priority_offset] != 0 {
                    self.priority_bitmap[priority_offset] = SPRITE_OCCUPIED_PRIORITY;
                    continue;
                }
                let output_x = if flip_screen {
                    FRAME_WIDTH - 1 - screen_x
                } else {
                    screen_x
                };
                write_pixel(
                    framebuffer,
                    output_x,
                    output_y,
                    palette_color(palette, palette_base + pen),
                );
                // CPS-1's priority draw path reserves every nontransparent OBJ pixel after it
                // is considered. Later OBJ entries must therefore not repaint an earlier entry.
                self.priority_bitmap[priority_offset] = SPRITE_OCCUPIED_PRIORITY;
            }
        }
    }

    /// Replays the direct-code candidate in a test-only renderer with explicit diagnostics.
    ///
    /// This intentionally stays separate from the product frame loop: collecting observations in
    /// the normal render path would add hooks to a CPU-sensitive hot path and weaken the research
    /// boundary. The candidate follows the current raster behavior but replaces only tile-code
    /// routing with direct code indices.
    #[cfg(test)]
    fn render_research_1941_direct_code_with_diagnostics(
        &mut self,
        palette: &[u8],
        gfx_rom: &[u8],
        framebuffer: &mut [u8],
        pixel_layout: CpsResearch1941PixelLayout,
        layer_mask: u8,
        observation: &mut CpsResearch1941DirectCodeRenderSnapshot,
    ) {
        let backdrop = palette_color(palette, 0x0bff);
        for pixel in framebuffer.as_chunks_mut::<4>().0 {
            pixel.copy_from_slice(&backdrop);
        }
        self.priority_bitmap.fill(0);
        if gfx_rom.is_empty() {
            return;
        }

        let enabled = self.layer_enable();
        let order = self.layer_order();
        for slot in 0..order.len() {
            let layer = order[slot];
            if layer_mask & (1 << layer) == 0 {
                continue;
            }
            match layer {
                0 => self.render_research_1941_direct_code_sprites(
                    palette,
                    gfx_rom,
                    framebuffer,
                    pixel_layout,
                    observation,
                ),
                1..=3 if enabled & (1 << (layer - 1)) != 0 => {
                    let mut context = CpsResearch1941DirectCodeRenderContext {
                        pixel_layout,
                        observation: &mut *observation,
                    };
                    self.render_research_1941_direct_code_scroll_layer(
                        (layer - 1) as usize,
                        order
                            .get(slot + 1)
                            .is_some_and(|&next_layer| next_layer == 0),
                        palette,
                        gfx_rom,
                        framebuffer,
                        &mut context,
                    );
                }
                _ => {}
            }
        }
    }

    #[cfg(test)]
    fn render_research_1941_direct_code_scroll_layer(
        &mut self,
        layer: usize,
        precedes_sprites: bool,
        palette: &[u8],
        gfx_rom: &[u8],
        framebuffer: &mut [u8],
        context: &mut CpsResearch1941DirectCodeRenderContext<'_>,
    ) {
        let tile_size = [8usize, 16, 32][layer];
        let gfx_type = [GfxType::Scroll1, GfxType::Scroll2, GfxType::Scroll3][layer];
        let base = self.base_offset(
            [CPS_A_SCROLL1_BASE, CPS_A_SCROLL2_BASE, CPS_A_SCROLL3_BASE][layer],
            0x4000,
        );
        let scroll_y = self.scroll_y(layer) as usize;
        let base_scroll_x = self.scroll_x(layer);
        let map_pixels = tile_size * 64;

        for screen_y in 0..FRAME_HEIGHT {
            let hardware_y = screen_y + SCREEN_Y_START;
            let scroll_x = if layer == 1 && self.video_control() & 1 != 0 {
                base_scroll_x.wrapping_add(self.rowscroll_value(hardware_y))
            } else {
                base_scroll_x
            } as usize;
            let world_y = (hardware_y + scroll_y) % map_pixels;
            let row = world_y / tile_size;
            let fine_y = world_y % tile_size;

            for screen_x in 0..FRAME_WIDTH {
                let hardware_x = screen_x + SCREEN_X_START;
                let world_x = (hardware_x + scroll_x) % map_pixels;
                let column = world_x / tile_size;
                let fine_x = world_x % tile_size;
                let tile_index = tilemap_index(layer, column, row);
                let entry = base + tile_index * 4;
                let Some(mut code) = read_be16(&self.vram, entry) else {
                    continue;
                };
                if layer == 2 {
                    code &= 0x3fff;
                }
                let attr = read_be16(&self.vram, entry + 2).unwrap_or(0);
                let mapped_code = code as usize;
                context
                    .observation
                    .observe_tile_lookup(gfx_type, mapped_code, Some(mapped_code));
                let sample_x = if attr & 0x20 != 0 {
                    tile_size - 1 - fine_x
                } else {
                    fine_x
                };
                let sample_y = if attr & 0x40 != 0 {
                    tile_size - 1 - fine_y
                } else {
                    fine_y
                };
                let scroll1_half = usize::from(layer == 0 && tile_index & 0x20 != 0);
                let sample = research_sample_tile_pixel_with_layout(
                    gfx_rom,
                    mapped_code,
                    tile_size,
                    scroll1_half,
                    sample_x,
                    sample_y,
                    context.pixel_layout,
                );
                context.observation.observe_tile_sample(gfx_type, sample);
                let TilePixelSample::Pen(pen) = sample else {
                    continue;
                };
                if pen == 0x0f {
                    continue;
                }
                let color = 0x20 + layer * 0x20 + (attr as usize & 0x1f);
                self.write_video_pixel(
                    framebuffer,
                    screen_x,
                    screen_y,
                    palette_color(palette, color * 16 + pen),
                );
                context.observation.observe_pixel_written();
                if precedes_sprites {
                    let group = ((attr >> 7) & 3) as usize;
                    self.priority_bitmap[screen_y * FRAME_WIDTH + screen_x] =
                        u8::from(self.priority_mask(group) & (1 << pen) != 0);
                }
            }
        }
    }

    #[cfg(test)]
    fn render_research_1941_direct_code_sprites(
        &mut self,
        palette: &[u8],
        gfx_rom: &[u8],
        framebuffer: &mut [u8],
        pixel_layout: CpsResearch1941PixelLayout,
        observation: &mut CpsResearch1941DirectCodeRenderSnapshot,
    ) {
        for entry in (0..OBJ_RAM_BYTES).step_by(8) {
            let attributes = read_be16(&self.buffered_obj, entry + 6).unwrap_or(0xffff);
            if attributes & 0xff00 == 0xff00 {
                break;
            }
            let sprite = ObjSprite {
                x: read_be16(&self.buffered_obj, entry).unwrap_or(0) & 0x01ff,
                y: read_be16(&self.buffered_obj, entry + 2).unwrap_or(0) & 0x01ff,
                tile: read_be16(&self.buffered_obj, entry + 4).unwrap_or(0),
                color: (attributes & 0x1f) as u8,
                flip_x: attributes & 0x20 != 0,
                flip_y: attributes & 0x40 != 0,
                width_tiles: (((attributes >> 8) & 0x0f) + 1) as u8,
                height_tiles: (((attributes >> 12) & 0x0f) + 1) as u8,
            };
            let width = sprite.width_tiles as usize;
            let height = sprite.height_tiles as usize;
            for row in 0..height {
                for column in 0..width {
                    let tile_column = if sprite.flip_x {
                        width - 1 - column
                    } else {
                        column
                    };
                    let tile_row = if sprite.flip_y { height - 1 - row } else { row };
                    let code = (sprite.tile as usize & !0x0f)
                        + ((sprite.tile as usize + tile_column) & 0x0f)
                        + 0x10 * tile_row;
                    observation.observe_tile_lookup(GfxType::Sprite, code, Some(code));
                    self.render_research_1941_direct_code_sprite_tile(
                        sprite,
                        code,
                        column,
                        row,
                        palette,
                        gfx_rom,
                        framebuffer,
                        pixel_layout,
                        observation,
                    );
                }
            }
        }
    }

    #[cfg(test)]
    #[allow(clippy::too_many_arguments)]
    fn render_research_1941_direct_code_sprite_tile(
        &mut self,
        sprite: ObjSprite,
        code: usize,
        column: usize,
        row: usize,
        palette: &[u8],
        gfx_rom: &[u8],
        framebuffer: &mut [u8],
        pixel_layout: CpsResearch1941PixelLayout,
        observation: &mut CpsResearch1941DirectCodeRenderSnapshot,
    ) {
        let base_x = (sprite.x as usize + column * 16) & 0x1ff;
        let base_y = (sprite.y as usize + row * 16) & 0x1ff;
        for y in 0..16 {
            let hardware_y = (base_y + y) & 0x1ff;
            if !(SCREEN_Y_START..SCREEN_Y_START + FRAME_HEIGHT).contains(&hardware_y) {
                continue;
            }
            for x in 0..16 {
                let hardware_x = (base_x + x) & 0x1ff;
                if !(SCREEN_X_START..SCREEN_X_START + FRAME_WIDTH).contains(&hardware_x) {
                    continue;
                }
                let sample_x = if sprite.flip_x { 15 - x } else { x };
                let sample_y = if sprite.flip_y { 15 - y } else { y };
                let sample = research_sample_tile_pixel_with_layout(
                    gfx_rom,
                    code,
                    16,
                    0,
                    sample_x,
                    sample_y,
                    pixel_layout,
                );
                observation.observe_tile_sample(GfxType::Sprite, sample);
                let TilePixelSample::Pen(pen) = sample else {
                    continue;
                };
                if pen == 0x0f {
                    continue;
                }
                let screen_x = hardware_x - SCREEN_X_START;
                let screen_y = hardware_y - SCREEN_Y_START;
                let priority_offset = screen_y * FRAME_WIDTH + screen_x;
                if self.priority_bitmap[priority_offset] != 0 {
                    self.priority_bitmap[priority_offset] = SPRITE_OCCUPIED_PRIORITY;
                    observation.observe_priority_rejection();
                    continue;
                }
                self.write_video_pixel(
                    framebuffer,
                    screen_x,
                    screen_y,
                    palette_color(palette, sprite.color as usize * 16 + pen),
                );
                self.priority_bitmap[priority_offset] = SPRITE_OCCUPIED_PRIORITY;
                observation.observe_pixel_written();
            }
        }
    }

    fn rowscroll_value(&self, hardware_y: usize) -> u16 {
        let base = self.base_offset(CPS_A_OTHER_BASE, OBJ_RAM_BYTES);
        let row = (hardware_y + self.read_cps_a_word(CPS_A_ROWSCROLL_OFFSET) as usize) & 0x03ff;
        read_be16(&self.vram, base + row * 2).unwrap_or(0)
    }

    fn video_control(&self) -> u16 {
        self.read_cps_a_word(CPS_A_VIDEO_CONTROL)
    }

    #[cfg(test)]
    fn write_video_pixel(
        &self,
        framebuffer: &mut [u8],
        mut x: usize,
        mut y: usize,
        color: [u8; 4],
    ) {
        if self.video_control() & 0x8000 != 0 {
            x = FRAME_WIDTH - 1 - x;
            y = FRAME_HEIGHT - 1 - y;
        }
        write_pixel(framebuffer, x, y, color);
    }

    fn layer_order(&self) -> [u8; 4] {
        let control = self.read_cps_b_word(self.config().layer_control);
        [
            ((control >> 6) & 3) as u8,
            ((control >> 8) & 3) as u8,
            ((control >> 10) & 3) as u8,
            ((control >> 12) & 3) as u8,
        ]
    }

    fn map_tile_code(&self, gfx_type: GfxType, code: usize) -> Option<usize> {
        self.config().gfx_mapper.map_tile_code(gfx_type, code)
    }

    fn read_cps_b_multiplication_register(
        &self,
        reg: u8,
        registers: Option<CpsBMultiplicationRegisters>,
    ) -> Option<u8> {
        let registers = registers?;
        let product = u32::from(self.read_cps_b_word(registers.factor_a))
            .wrapping_mul(u32::from(self.read_cps_b_word(registers.factor_b)));
        let [byte3, byte2, byte1, byte0] = product.to_be_bytes();
        match reg {
            value if value == registers.product_high => Some(byte3),
            value if value == registers.product_high.saturating_add(1) => Some(byte2),
            value if value == registers.product_low => Some(byte1),
            value if value == registers.product_low.saturating_add(1) => Some(byte0),
            _ => None,
        }
    }

    #[cfg(test)]
    fn first_sample_offset(
        &self,
        gfx_type: GfxType,
        code: usize,
        tile_size: usize,
    ) -> Option<usize> {
        let tile_bytes = match tile_size {
            8 => 64,
            16 => 128,
            32 => 512,
            _ => return None,
        };
        self.map_tile_code(gfx_type, code)
            .and_then(|mapped_code| mapped_code.checked_mul(tile_bytes))
    }

    fn base_offset(&self, register: u8, alignment: usize) -> usize {
        let base = self.read_cps_a_word(register) as usize * 0x100;
        (base & !(alignment - 1)) & CPS_ADDRESS_MASK
    }

    fn read_cps_a_word(&self, register: u8) -> u16 {
        read_register_word(&self.cps_a_mirror, register)
    }

    fn read_cps_b_word(&self, register: u8) -> u16 {
        read_register_word(&self.cps_b_mirror, register)
    }

    fn write_cps_a_word(&mut self, register: u8, value: u16) {
        let [high, low] = value.to_be_bytes();
        self.write_cps_a_register(register, high);
        self.write_cps_a_register(register.saturating_add(1), low);
    }

    #[cfg(test)]
    fn write_cps_b_word(&mut self, register: u8, value: u16) {
        let [high, low] = value.to_be_bytes();
        self.write_cps_b_register(register, high);
        self.write_cps_b_register(register.saturating_add(1), low);
    }
}

impl Default for Gfx {
    fn default() -> Self {
        Self::new()
    }
}

fn read_register_word(registers: &[u8], register: u8) -> u16 {
    let offset = register as usize;
    if offset + 1 >= registers.len() {
        return 0;
    }
    u16::from_be_bytes([registers[offset], registers[offset + 1]])
}

fn new_priority_bitmap() -> Vec<u8> {
    vec![0; FRAME_PIXELS]
}

fn read_be16(data: &[u8], offset: usize) -> Option<u16> {
    let bytes = data.get(offset..offset.checked_add(2)?)?;
    Some(u16::from_be_bytes([bytes[0], bytes[1]]))
}

fn tilemap_index(layer: usize, column: usize, row: usize) -> usize {
    match layer {
        0 => (row & 0x1f) + ((column & 0x3f) << 5) + ((row & 0x20) << 6),
        1 => (row & 0x0f) + ((column & 0x3f) << 4) + ((row & 0x30) << 6),
        2 => (row & 0x07) + ((column & 0x3f) << 3) + ((row & 0x38) << 6),
        _ => 0,
    }
}

#[cfg(test)]
fn map_stf29(gfx_type: GfxType, code: usize) -> Option<usize> {
    CPS_STF29_GFX_MAPPER.map_tile_code(gfx_type, code)
}

#[cfg(test)]
fn map_yi24b(gfx_type: GfxType, code: usize) -> Option<usize> {
    CPS_YI24B_GFX_MAPPER.map_tile_code(gfx_type, code)
}

#[cfg(test)]
fn map_rt24b(gfx_type: GfxType, code: usize) -> Option<usize> {
    CPS_RT24B_GFX_MAPPER.map_tile_code(gfx_type, code)
}

#[cfg(test)]
fn sample_tile_pixel(
    gfx_rom: &[u8],
    tile_index: usize,
    tile_size: usize,
    group_bias: usize,
    x: usize,
    y: usize,
) -> usize {
    if x >= tile_size || y >= tile_size {
        return 0x0f;
    }
    tile_row_group_lanes(gfx_rom, tile_index, tile_size, group_bias, x / 8, y)
        .map_or(0x0f, |lanes| pen_from_lanes(lanes, x))
}

/// The four plane bytes holding pixels `8 * group..8 * group + 8` of row `y` of a tile, or
/// `None` where [`sample_tile_pixel`] reads the transparent pen (unknown size, outside the ROM).
/// Renderers decode a tile row's group once and take every pixel of it with [`pen_from_lanes`].
fn tile_row_group_lanes(
    gfx_rom: &[u8],
    tile_index: usize,
    tile_size: usize,
    group_bias: usize,
    group: usize,
    y: usize,
) -> Option<[u8; 4]> {
    let (tile_bytes, row_bytes) = match tile_size {
        8 => (64, 8),
        16 => (128, 8),
        32 => (512, 16),
        _ => return None,
    };
    let base = tile_index.saturating_mul(tile_bytes);
    let byte_base = base + y * row_bytes + (group + group_bias) * 4;
    if byte_base + 3 >= gfx_rom.len() {
        return None;
    }
    Some([
        gfx_rom[byte_base],
        gfx_rom[byte_base + 1],
        gfx_rom[byte_base + 2],
        gfx_rom[byte_base + 3],
    ])
}

/// Pen of pixel `x` (within its 8-pixel group) from that group's plane bytes.
fn pen_from_lanes(lanes: [u8; 4], x: usize) -> usize {
    let bit = 7 - (x & 7);
    let mut color = 0;
    // Each lane carries the pen bit with the corresponding increasing weight. Reversing this
    // order preserves transparent pen 0x0f but routes every other pixel to the wrong palette
    // entry, which can leave tile geometry plausible while corrupting its colours.
    for (plane, lane) in lanes.into_iter().enumerate() {
        color |= (((lane >> bit) & 1) as usize) << plane;
    }
    color
}

#[cfg(test)]
fn research_sample_tile_pixel(
    gfx_rom: &[u8],
    tile_index: usize,
    tile_size: usize,
    group_bias: usize,
    x: usize,
    y: usize,
) -> TilePixelSample {
    research_sample_tile_pixel_with_layout(
        gfx_rom,
        tile_index,
        tile_size,
        group_bias,
        x,
        y,
        CpsResearch1941PixelLayout::HMajor,
    )
}

#[cfg(test)]
fn research_sample_tile_pixel_with_layout(
    gfx_rom: &[u8],
    tile_index: usize,
    tile_size: usize,
    group_bias: usize,
    x: usize,
    y: usize,
    pixel_layout: CpsResearch1941PixelLayout,
) -> TilePixelSample {
    if x >= tile_size || y >= tile_size {
        return TilePixelSample::SourceOutOfRange;
    }
    let packed_nibbles = matches!(
        pixel_layout,
        CpsResearch1941PixelLayout::PackedNibblesHighFirst
            | CpsResearch1941PixelLayout::PackedNibblesLowFirst
    );
    let compact_8x8 = matches!(
        pixel_layout,
        CpsResearch1941PixelLayout::HMajorCompact8
            | CpsResearch1941PixelLayout::PMajorCompact8
            | CpsResearch1941PixelLayout::HMajorCompact8FullImage
            | CpsResearch1941PixelLayout::PackedNibblesHighFirst
            | CpsResearch1941PixelLayout::PackedNibblesLowFirst
    );
    let (tile_bytes, row_bytes) = match tile_size {
        // The pre-existing plane candidates keep their original 8×8 comparison geometry. The
        // compact and packed candidates intentionally test the alternative 32-byte geometry.
        8 if compact_8x8 => (32, 4),
        8 => (64, 8),
        16 => (128, 8),
        32 => (512, 16),
        _ => return TilePixelSample::SourceOutOfRange,
    };
    let base = tile_index.saturating_mul(tile_bytes);
    let row_base = base.saturating_add(y.saturating_mul(row_bytes));

    if packed_nibbles {
        // The direct-code candidate must not inherit the pre-existing Scroll1 half selector: a
        // packed 8×8 character has one four-byte row, so its code already identifies the whole
        // character. Keeping that selector would silently test a different address hypothesis.
        let source_offset = row_base.saturating_add(x / 2);
        if source_offset >= RESEARCH_1941_INTERLEAVED_GFX_BYTES {
            return TilePixelSample::UnmodeledTail;
        }
        let Some(byte) = gfx_rom.get(source_offset).copied() else {
            return TilePixelSample::SourceOutOfRange;
        };
        let high_nibble_first = matches!(
            pixel_layout,
            CpsResearch1941PixelLayout::PackedNibblesHighFirst
        );
        let select_high_nibble = (x & 1 == 0) == high_nibble_first;
        return TilePixelSample::Pen(if select_high_nibble {
            (byte >> 4) as usize
        } else {
            (byte & 0x0f) as usize
        });
    }

    let group = (x / 8).saturating_add(if compact_8x8 { 0 } else { group_bias });
    let bit = 7 - (x & 7);
    let mut color = 0;
    for plane in 0..4 {
        let lane_offset = match pixel_layout {
            CpsResearch1941PixelLayout::HMajor
            | CpsResearch1941PixelLayout::HMajorCompact8
            | CpsResearch1941PixelLayout::HMajorCompact8FullImage => {
                group.saturating_mul(4).saturating_add(plane)
            }
            CpsResearch1941PixelLayout::PMajor | CpsResearch1941PixelLayout::PMajorCompact8 => {
                (group / 2)
                    .saturating_mul(8)
                    .saturating_add(plane.saturating_mul(2))
                    .saturating_add(group & 1)
            }
            CpsResearch1941PixelLayout::PackedNibblesHighFirst
            | CpsResearch1941PixelLayout::PackedNibblesLowFirst => {
                unreachable!("packed layouts return before plane-lane selection")
            }
        };
        let source_offset = row_base.saturating_add(lane_offset);
        let source_limit = if pixel_layout == CpsResearch1941PixelLayout::HMajorCompact8FullImage {
            gfx_rom.len()
        } else {
            RESEARCH_1941_INTERLEAVED_GFX_BYTES
        };
        if source_offset >= source_limit {
            return TilePixelSample::UnmodeledTail;
        }
        let Some(byte) = gfx_rom.get(source_offset) else {
            return TilePixelSample::SourceOutOfRange;
        };
        color |= (((byte >> bit) & 1) as usize) << plane;
    }
    TilePixelSample::Pen(color)
}

fn palette_color(palette: &[u8], index: usize) -> [u8; 4] {
    let Some(offset) = index.checked_mul(2) else {
        return [0, 0, 0, 255];
    };
    let Some(bytes) = palette.get(offset..offset.saturating_add(2)) else {
        return [0, 0, 0, 255];
    };
    let value = u16::from_be_bytes([bytes[0], bytes[1]]);
    let components = &PALETTE_COMPONENTS[usize::from(value >> 12)];
    [
        components[usize::from((value >> 8) & 0x0f)],
        components[usize::from((value >> 4) & 0x0f)],
        components[usize::from(value & 0x0f)],
        255,
    ]
}

/// `PALETTE_COMPONENTS[brightness][nibble]`: a colour nibble scaled by the palette word's
/// brightness nibble, `nibble * 0x11 * (0x0f + 2 * brightness) / 0x2d`, precomputed because
/// every composed pixel converts a palette word.
const PALETTE_COMPONENTS: [[u8; 16]; 16] = {
    let mut table = [[0; 16]; 16];
    let mut brightness = 0;
    while brightness < 16 {
        let scale = 0x0f + brightness as u32 * 2;
        let mut nibble = 0;
        while nibble < 16 {
            table[brightness][nibble] = ((nibble as u32 * 0x11 * scale) / 0x2d) as u8;
            nibble += 1;
        }
        brightness += 1;
    }
    table
};

fn star_rom_offset(layer: usize, star_x: usize, world_y: usize) -> usize {
    let y = world_y & STAR_FIELD_MASK;
    STAR_ROMA_REGION
        + layer * STAR_LAYER_SPAN
        + ((y & 0x100) << 4)
        + ((star_x & 0x0f) << 8)
        + (y & 0xff)
}

fn write_pixel(framebuffer: &mut [u8], x: usize, y: usize, color: [u8; 4]) {
    let Some(offset) = y
        .checked_mul(FRAME_WIDTH)
        .and_then(|row| row.checked_add(x))
        .and_then(|pixel| pixel.checked_mul(4))
    else {
        return;
    };
    if let Some(pixel) = framebuffer.get_mut(offset..offset.saturating_add(4)) {
        pixel.copy_from_slice(&color);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MAX_GFX_STATE_BYTES: usize = 1024 * 1024;

    #[test]
    fn graphics_ram_uses_the_cps1_192_kib_aperture() {
        let mut gfx = Gfx::new();
        gfx.write_vram(GFX_RAM_SIZE - 1, 0xa5);
        gfx.write_vram(GFX_RAM_SIZE, 0x5a);

        assert_eq!(gfx.vram_byte(GFX_RAM_SIZE - 1), 0xa5);
        assert_eq!(gfx.vram_byte(GFX_RAM_SIZE), 0);
        assert!(gfx.validate_dimensions().is_ok());
    }

    #[test]
    fn transient_priority_storage_is_rebuilt_after_deserialization() {
        let gfx = Gfx::new_for_layout(Some("sf2ua"));
        let encoded = crate::serde_helpers::encode_bounded::<MAX_GFX_STATE_BYTES, _>(&gfx).unwrap();
        let restored: Gfx =
            crate::serde_helpers::decode_bounded::<MAX_GFX_STATE_BYTES, _>(&encoded).unwrap();

        assert_eq!(restored.priority_bitmap.len(), FRAME_PIXELS);
        assert_eq!(restored.buffered_obj.len(), OBJ_RAM_BYTES);
        assert!(restored.validate_dimensions().is_ok());
    }

    #[test]
    fn object_latch_dimension_is_part_of_state_validation() {
        let mut gfx = Gfx::new();
        gfx.buffered_obj.pop();

        assert!(gfx.validate_dimensions().is_err());
    }

    #[test]
    fn cps_a_registers_are_big_endian_and_drive_real_video_state() {
        let mut gfx = Gfx::new();
        gfx.write_cps_a_register(CPS_A_SCROLL2_X, 0x12);
        gfx.write_cps_a_register(CPS_A_SCROLL2_X + 1, 0x34);
        gfx.write_cps_a_register(CPS_A_SCROLL3_BASE, 0x91);
        gfx.write_cps_a_register(CPS_A_SCROLL3_BASE + 1, 0x00);

        assert_eq!(gfx.scroll_x(1), 0x1234);
        assert_eq!(gfx.tile_base(2), 0x0100);
    }

    #[test]
    fn board_specific_cps_b_ids_follow_video_profiles() {
        let sf2 = Gfx::new_for_profile(CpsVideoProfile::CpsB11Stf29);
        let sf2ua = Gfx::new_for_profile(CpsVideoProfile::CpsB17Stf29);
        let cps1_1941 = Gfx::new_for_profile(CpsVideoProfile::CpsB05Yi24B);
        let three_wonders = Gfx::new_for_profile(CpsVideoProfile::CpsB21Rt24B);

        assert_eq!(sf2.read_cps_b_register(0x32), 0x04);
        assert_eq!(sf2.read_cps_b_register(0x33), 0x01);
        assert_eq!(sf2ua.read_cps_b_register(0x08), 0x04);
        assert_eq!(sf2ua.read_cps_b_register(0x09), 0x07);
        assert_eq!(sf2ua.read_cps_b_register(0x32), 0xff);
        assert_eq!(cps1_1941.read_cps_b_register(0x20), 0x00);
        assert_eq!(cps1_1941.read_cps_b_register(0x21), 0x05);
        assert_eq!(cps1_1941.video_profile(), CpsVideoProfile::CpsB05Yi24B);
        assert_eq!(three_wonders.read_cps_b_register(0x32), 0x08);
        assert_eq!(three_wonders.read_cps_b_register(0x33), 0x00);
        assert_eq!(three_wonders.video_profile(), CpsVideoProfile::CpsB21Rt24B);
    }

    #[test]
    fn b21_rt24b_profile_exposes_the_two_factor_multiplication_readback() {
        let mut gfx = Gfx::new_for_profile(CpsVideoProfile::CpsB21Rt24B);
        gfx.write_cps_b_word(0x0e, 0x1234);
        gfx.write_cps_b_word(0x0c, 0x0102);

        assert_eq!(
            u16::from_be_bytes([gfx.read_cps_b_register(0x08), gfx.read_cps_b_register(0x09),]),
            0x0012
        );
        assert_eq!(
            u16::from_be_bytes([gfx.read_cps_b_register(0x0a), gfx.read_cps_b_register(0x0b),]),
            0x5868
        );
        assert_eq!(gfx.cps_b_in2_address(), None);
    }

    #[test]
    fn qsound_profiles_keep_their_distinct_b21_register_and_two_bank_routes() {
        let qs1 = Gfx::new_for_profile(CpsVideoProfile::CpsB21Qs1Tk263B);
        let qs2 = Gfx::new_for_profile(CpsVideoProfile::CpsB21Qs2Cd63B);

        assert_eq!(qs1.video_profile(), CpsVideoProfile::CpsB21Qs1Tk263B);
        assert_eq!(qs2.video_profile(), CpsVideoProfile::CpsB21Qs2Cd63B);
        assert_eq!(qs1.config().layer_control, 0x22);
        assert_eq!(qs2.config().layer_control, 0x0a);
        assert_eq!(qs1.config().palette_control, 0x2c);
        assert_eq!(qs2.config().palette_control, 0x04);
        assert_eq!(qs1.read_cps_b_register(0x00), 0xff);
        assert_eq!(qs2.read_cps_b_register(0x00), 0xff);
        assert_eq!(
            qs1.config()
                .gfx_mapper
                .map_tile_code(GfxType::Sprite, 0x4000),
            Some(0x4000)
        );
        assert_eq!(
            qs2.config()
                .gfx_mapper
                // Scroll3 code units shift by three before PAL routing, so
                // 0x1000 is the first code in the second physical bank.
                .map_tile_code(GfxType::Scroll3, 0x1000),
            Some(0x1000)
        );
    }

    #[test]
    fn b05_yi24b_profile_uses_the_1941_register_placement() {
        let mut gfx = Gfx::new_for_profile(CpsVideoProfile::CpsB05Yi24B);
        gfx.write_cps_a_register(CPS_A_VIDEO_CONTROL + 1, 0x0c);
        gfx.write_cps_b_word(0x28, 0x003a);
        gfx.write_cps_b_word(0x2a, 0x1234);
        gfx.write_cps_b_word(0x32, 0x003f);

        assert_eq!(gfx.read_cps_b_register(0x20), 0x00);
        assert_eq!(gfx.read_cps_b_register(0x21), 0x05);
        assert_eq!(gfx.read_cps_b_register(0x32), 0xff);
        assert_eq!(gfx.layer_enable() & 0x07, 0x07);
        assert_eq!(gfx.layer_enable_writes(), 1);
        assert_eq!(gfx.priority_mask(0), 0x1234);
        assert_eq!(gfx.read_cps_b_word(gfx.config().palette_control), 0x003f);
    }

    #[test]
    fn b05_yi24b_profile_renders_its_mapped_scroll3_tile() {
        let mut gfx = Gfx::new_for_profile(CpsVideoProfile::CpsB05Yi24B);
        gfx.write_cps_a_word(CPS_A_VIDEO_CONTROL, 0x0008);
        // Layer order starts with Scroll3, which has no B-05 layer-enable mask.
        gfx.write_cps_b_word(0x28, 0x00e0);
        let scroll3_base = gfx.base_offset(CPS_A_SCROLL3_BASE, 0x4000);
        let tile_entry = scroll3_base + tilemap_index(2, 2, 0) * 4;
        gfx.write_vram(tile_entry, 0x04);
        gfx.write_vram(tile_entry + 1, 0x00);
        gfx.write_vram(tile_entry + 2, 0);
        gfx.write_vram(tile_entry + 3, 0);

        let mut gfx_rom = vec![0; 0x0400 * 512 + 512];
        // At screen (0, 0), Scroll3 samples tile row 16 and H-major pen plane 0.
        gfx_rom[0x0400 * 512 + 16 * 16] = 0x80;
        let mut palette = vec![0; PALETTE_PAGES * PALETTE_PAGE_WORDS * 2];
        let palette_offset = (0x60 * 16 + 1) * 2;
        palette[palette_offset] = 0x0f;
        let mut framebuffer = vec![0; FRAME_PIXELS * 4];

        gfx.render(&palette, &gfx_rom, &mut framebuffer);

        assert_ne!(&framebuffer[..3], &[0, 0, 0]);
    }

    #[test]
    fn static_raster_matches_the_accumulation_of_visible_hardware_scanlines() {
        let mut full_raster = Gfx::new_for_profile(CpsVideoProfile::CpsB05Yi24B);
        full_raster.write_cps_a_word(CPS_A_VIDEO_CONTROL, 0x0008);
        full_raster.write_cps_b_word(0x28, 0x00e0);
        let scroll3_base = full_raster.base_offset(CPS_A_SCROLL3_BASE, 0x4000);
        let tile_entry = scroll3_base + tilemap_index(2, 2, 0) * 4;
        full_raster.write_vram(tile_entry, 0x04);
        full_raster.write_vram(tile_entry + 1, 0x00);

        let mut gfx_rom = vec![0; 0x0400 * 512 + 512];
        gfx_rom[0x0400 * 512 + 16 * 16] = 0x80;
        let mut palette = vec![0; PALETTE_PAGES * PALETTE_PAGE_WORDS * 2];
        palette[(0x60 * 16 + 1) * 2] = 0x0f;

        let mut complete_frame = vec![0; FRAME_PIXELS * 4];
        full_raster.render(&palette, &gfx_rom, &mut complete_frame);

        let mut scanline_raster = full_raster.clone();
        let mut scanline_frame = vec![0; FRAME_PIXELS * 4];
        for hardware_scanline in SCREEN_Y_START..SCREEN_Y_START + FRAME_HEIGHT {
            scanline_raster.render_hardware_scanline(
                &palette,
                &gfx_rom,
                &mut scanline_frame,
                hardware_scanline,
            );
        }

        assert_eq!(scanline_frame, complete_frame);
    }

    #[test]
    fn scanline_renderer_keeps_earlier_rows_on_their_sampled_palette_state() {
        let mut gfx = Gfx::new();
        let mut palette = vec![0; PALETTE_PAGES * PALETTE_PAGE_WORDS * 2];
        let backdrop_offset = 0x0bff * 2;
        palette[backdrop_offset..backdrop_offset + 2].copy_from_slice(&0xff00_u16.to_be_bytes());
        let first_color = palette_color(&palette, 0x0bff);
        let mut framebuffer = vec![0; FRAME_PIXELS * 4];

        gfx.render_hardware_scanline(&palette, &[], &mut framebuffer, SCREEN_Y_START);

        palette[backdrop_offset..backdrop_offset + 2].copy_from_slice(&0xf00f_u16.to_be_bytes());
        let second_color = palette_color(&palette, 0x0bff);
        gfx.render_hardware_scanline(&palette, &[], &mut framebuffer, SCREEN_Y_START + 1);

        assert_ne!(first_color, second_color);
        assert_eq!(&framebuffer[..4], &first_color);
        assert_eq!(
            &framebuffer[FRAME_WIDTH * 4..FRAME_WIDTH * 4 + 4],
            &second_color
        );
    }

    #[test]
    fn sf2_layer_masks_are_gated_by_video_control() {
        let mut gfx = Gfx::new_for_layout(Some("sf2"));
        gfx.write_cps_b_register(0x26, 0x00);
        gfx.write_cps_b_register(0x27, 0x38);
        gfx.write_cps_a_register(CPS_A_VIDEO_CONTROL, 0x00);
        gfx.write_cps_a_register(CPS_A_VIDEO_CONTROL + 1, 0x0c);

        assert_eq!(gfx.layer_enable() & 0x07, 0x07);
        assert_eq!(gfx.layer_enable_writes(), 1);
    }

    #[test]
    fn sf2ua_uses_cps_b_17_layer_and_palette_registers() {
        let mut gfx = Gfx::new_for_layout(Some("sf2ua"));
        gfx.write_cps_b_register(0x14, 0x00);
        gfx.write_cps_b_register(0x15, 0x1e);
        gfx.write_cps_a_register(CPS_A_VIDEO_CONTROL + 1, 0x0c);
        gfx.write_cps_b_register(0x0a, 0x00);
        gfx.write_cps_b_register(0x0b, 0x3f);
        gfx.write_cps_b_register(0x12, 0x12);
        gfx.write_cps_b_register(0x13, 0x34);

        assert_eq!(gfx.layer_enable() & 0x07, 0x07);
        assert_eq!(gfx.read_cps_b_word(gfx.config().palette_control), 0x003f);
        assert_eq!(gfx.priority_mask(0), 0x1234);
    }

    #[test]
    fn palette_copy_uses_six_0x200_word_pages() {
        let mut gfx = Gfx::new_for_layout(Some("sf2"));
        gfx.write_cps_a_word(CPS_A_PALETTE_BASE, 0x9140);
        gfx.write_cps_b_register(0x30, 0x00);
        gfx.write_cps_b_register(0x31, 0x3f);
        let source = gfx.base_offset(CPS_A_PALETTE_BASE, 0x400);
        for page in 0..PALETTE_PAGES {
            gfx.write_vram(source + page * 0x400, page as u8 + 1);
        }
        let mut palette = vec![0; PALETTE_PAGES * PALETTE_PAGE_WORDS * 2];

        gfx.copy_palette_to(&mut palette);

        for page in 0..PALETTE_PAGES {
            assert_eq!(palette[page * 0x400], page as u8 + 1);
        }
    }

    #[test]
    fn palette_copy_treats_the_base_as_the_first_enabled_destination_page() {
        let mut gfx = Gfx::new_for_layout(Some("sf2"));
        gfx.write_cps_a_word(CPS_A_PALETTE_BASE, 0x9140);
        gfx.write_cps_b_register(0x30, 0x00);
        gfx.write_cps_b_register(0x31, 0x0a);
        let source = gfx.base_offset(CPS_A_PALETTE_BASE, 0x400);
        gfx.write_vram(source, 0x11);
        gfx.write_vram(source + 0x400, 0x22);
        gfx.write_vram(source + 0x800, 0x33);
        let mut palette = vec![0; PALETTE_PAGES * PALETTE_PAGE_WORDS * 2];

        gfx.copy_palette_to(&mut palette);

        assert_eq!(palette[0x400], 0x11);
        assert_eq!(palette[0x800], 0x00);
        assert_eq!(palette[0xc00], 0x33);
    }

    #[test]
    fn tilemap_scanners_match_cps1_column_major_layouts() {
        assert_eq!(tilemap_index(0, 1, 0), 0x20);
        assert_eq!(tilemap_index(0, 0, 0x20), 0x800);
        assert_eq!(tilemap_index(1, 1, 0), 0x10);
        assert_eq!(tilemap_index(2, 1, 0), 0x08);
    }

    #[test]
    fn stf29_mapper_routes_sf2_tile_types_to_verified_banks() {
        assert_eq!(map_stf29(GfxType::Sprite, 0x0000), Some(0));
        assert_eq!(map_stf29(GfxType::Sprite, 0x4000), Some(0x4000));
        assert_eq!(map_stf29(GfxType::Scroll1, 0x4000), Some(0x14000));
        assert_eq!(map_stf29(GfxType::Scroll2, 0x2800), Some(0xa800));
        assert_eq!(map_stf29(GfxType::Scroll3, 0x0400), Some(0x2400));
        assert_eq!(map_stf29(GfxType::Scroll1, 0), None);
        assert_eq!(map_stf29(GfxType::Sprite, 0x1_0000), None);
    }

    #[test]
    fn yi24b_mapper_routes_1941_tile_types_without_cross_layer_aliases() {
        assert_eq!(map_yi24b(GfxType::Sprite, 0x0000), Some(0));
        assert_eq!(map_yi24b(GfxType::Sprite, 0x0fff), Some(0x0fff));
        assert_eq!(map_yi24b(GfxType::Scroll3, 0x0400), Some(0x0400));
        assert_eq!(map_yi24b(GfxType::Scroll1, 0x4000), Some(0x4000));
        assert_eq!(map_yi24b(GfxType::Scroll2, 0x2800), Some(0x2800));
        assert_eq!(map_yi24b(GfxType::Sprite, 0x1000), None);
        assert_eq!(map_yi24b(GfxType::Scroll3, 0x03ff), None);
        assert_eq!(map_yi24b(GfxType::Scroll1, 0x47ff + 1), None);
        assert_eq!(map_yi24b(GfxType::Scroll2, 0x2400 - 1), None);
    }

    #[test]
    fn rt24b_mapper_routes_three_wonders_tile_types_to_their_physical_banks() {
        assert_eq!(map_rt24b(GfxType::Sprite, 0x0000), Some(0));
        assert_eq!(map_rt24b(GfxType::Sprite, 0x29ff), Some(0x29ff));
        assert_eq!(map_rt24b(GfxType::Sprite, 0x2a00), Some(0x6a00));
        assert_eq!(map_rt24b(GfxType::Scroll1, 0x5400), Some(0x5400));
        assert_eq!(map_rt24b(GfxType::Scroll3, 0x0400), Some(0x1400));
        assert_eq!(map_rt24b(GfxType::Scroll3, 0x0e00), Some(0x0e00));
        assert_eq!(map_rt24b(GfxType::Scroll2, 0x1400), Some(0x5400));
        assert_eq!(map_rt24b(GfxType::Scroll1, 0x53ff), None);
        assert_eq!(map_rt24b(GfxType::Scroll2, 0x13ff), None);
        assert_eq!(map_rt24b(GfxType::Sprite, 0x4000), None);
    }

    #[test]
    fn research_video_decode_snapshot_reports_unscheduled_scroll_layers_and_capacity() {
        let mut gfx = Gfx::new();
        gfx.write_cps_b_word(CPS_B_11.layer_control, 0x003e);
        gfx.write_cps_a_word(CPS_A_VIDEO_CONTROL, 0x000c);

        let snapshot = gfx.research_video_decode_snapshot(0x300000);

        assert_eq!(snapshot.video_profile, CpsVideoProfile::CpsB11Stf29);
        assert_eq!(snapshot.layer_control, 0x003e);
        assert_eq!(snapshot.layer_enable & 0x07, 0x07);
        assert_eq!(snapshot.layer_order, [0, 0, 0, 0]);
        assert_eq!(snapshot.scheduled_scroll_layers, [false; 3]);
        assert_eq!(
            snapshot.first_scroll_sample_offsets,
            [Some(0x500000), Some(0x540000), Some(0x480000)]
        );
        assert_eq!(snapshot.first_scroll_sample_fits, [false; 3]);
    }

    #[test]
    fn research_video_decode_snapshot_uses_the_active_b05_mapper() {
        let gfx = Gfx::new_for_profile(CpsVideoProfile::CpsB05Yi24B);

        let snapshot = gfx.research_video_decode_snapshot(0x20_0000);

        assert_eq!(snapshot.video_profile, CpsVideoProfile::CpsB05Yi24B);
        assert_eq!(
            snapshot.first_scroll_sample_offsets,
            [Some(0x10_0000), Some(0x14_0000), Some(0x08_0000)]
        );
        assert_eq!(snapshot.first_scroll_sample_fits, [true; 3]);
    }

    #[test]
    fn tile_sampling_preserves_the_declared_cps1_lane_weights() {
        let mut rom = vec![0; 128];
        rom[0] = 0x80;
        assert_eq!(sample_tile_pixel(&rom, 0, 16, 0, 0, 0), 1);
        rom.fill(0);
        rom[3] = 0x80;
        assert_eq!(sample_tile_pixel(&rom, 0, 16, 0, 0, 0), 8);
    }

    #[test]
    fn cps1_group_stride_sampling_preserves_each_tile_geometry() {
        // `1941` assembles its four GFX ROMs with group=2 and stride=8.  At this point the
        // assembler has already materialized a four-plane, consecutive-byte half-row.  These
        // positions cover the separate Scroll2, Scroll3, and two-half Scroll1 geometries so a
        // future compact-tile or plane-order rewrite cannot silently reintroduce the title
        // corruption fixed in the B-05/YI24B path.
        let mut rom = vec![0; 1024];
        let cases = [
            // 16x16: tile 2, row 9, second 8-pixel half, plane 2.
            (2, 16, 0, 8, 9, 334, 4),
            // 32x32: row 31, fourth 8-pixel half, plane 3.
            (0, 32, 0, 24, 31, 511, 8),
            // 8x8 Scroll1: tile 3, the adjacent tilemap column selects half 1, plane 1.
            (3, 8, 1, 0, 7, 253, 2),
        ];

        for (tile_index, tile_size, group_bias, x, y, physical_byte, expected_pen) in cases {
            rom.fill(0);
            rom[physical_byte] = 0x80;
            assert_eq!(
                sample_tile_pixel(&rom, tile_index, tile_size, group_bias, x, y),
                expected_pen,
                "tile_size={tile_size} tile={tile_index} x={x} y={y}"
            );
        }
    }

    #[test]
    fn palette_component_table_matches_the_brightness_formula_for_every_word() {
        let mut palette = [0_u8; 2];
        for value in 0..=u16::MAX {
            palette.copy_from_slice(&value.to_be_bytes());
            let brightness = 0x0f + u32::from(value >> 12) * 2;
            let component =
                |nibble: u16| ((u32::from(nibble & 0x0f) * 0x11 * brightness) / 0x2d) as u8;
            assert_eq!(
                palette_color(&palette, 0),
                [
                    component(value >> 8),
                    component(value >> 4),
                    component(value),
                    255
                ],
                "palette word {value:#06x}"
            );
        }
    }

    #[test]
    fn group_lanes_yield_the_per_pixel_sampler_pens() {
        let rom: Vec<u8> = (0..0x2000_u32)
            .map(|i| (i.wrapping_mul(0x9e37_79b9) >> 13) as u8)
            .collect();
        for (tile_size, tile_index, group_bias) in [(8, 3, 0), (8, 5, 1), (16, 7, 0), (32, 2, 0)] {
            for y in 0..tile_size {
                for x in 0..tile_size {
                    let lanes =
                        tile_row_group_lanes(&rom, tile_index, tile_size, group_bias, x / 8, y);
                    let base = tile_index * [64, 128, 512][tile_size / 16]
                        + y * if tile_size == 32 { 16 } else { 8 }
                        + (x / 8 + group_bias) * 4;
                    let expected = (0..4).fold(0, |pen, plane| {
                        pen | ((((rom[base + plane] >> (7 - (x & 7))) & 1) as usize) << plane)
                    });
                    assert_eq!(lanes.map(|lanes| pen_from_lanes(lanes, x)), Some(expected));
                    assert_eq!(
                        sample_tile_pixel(&rom, tile_index, tile_size, group_bias, x, y),
                        expected
                    );
                }
            }
        }
        assert_eq!(tile_row_group_lanes(&rom, 0x1000, 16, 0, 0, 0), None);
        assert_eq!(sample_tile_pixel(&rom, 0x1000, 16, 0, 0, 0), 0x0f);
    }

    #[test]
    fn research_sampler_distinguishes_transparent_pen_from_source_range() {
        let mut rom = vec![0; 64];
        assert_eq!(
            research_sample_tile_pixel(&rom, 0, 8, 0, 0, 0),
            TilePixelSample::Pen(0)
        );

        rom[..4].fill(0x80);
        assert_eq!(
            research_sample_tile_pixel(&rom, 0, 8, 0, 0, 0),
            TilePixelSample::Pen(0x0f)
        );
        assert_eq!(
            research_sample_tile_pixel(&rom, 1, 8, 0, 0, 0),
            TilePixelSample::SourceOutOfRange
        );
    }

    #[test]
    fn research_pixel_layout_counterexample_selects_distinct_interleaved_lanes() {
        let mut rom = vec![0; 128];
        rom[1] = 0x80;

        assert_eq!(
            research_sample_tile_pixel_with_layout(
                &rom,
                0,
                16,
                0,
                0,
                0,
                CpsResearch1941PixelLayout::HMajor,
            ),
            TilePixelSample::Pen(2)
        );
        assert_eq!(
            research_sample_tile_pixel_with_layout(
                &rom,
                0,
                16,
                0,
                0,
                0,
                CpsResearch1941PixelLayout::PMajor,
            ),
            TilePixelSample::Pen(0)
        );
        let mut full_image = vec![0; RESEARCH_1941_INTERLEAVED_GFX_BYTES + 4];
        full_image[RESEARCH_1941_INTERLEAVED_GFX_BYTES + 1] = 0x80;
        assert_eq!(
            research_sample_tile_pixel_with_layout(
                &full_image,
                RESEARCH_1941_INTERLEAVED_GFX_BYTES / 32,
                8,
                0,
                0,
                0,
                CpsResearch1941PixelLayout::HMajorCompact8FullImage,
            ),
            TilePixelSample::Pen(2)
        );
        let mut compact_rom = vec![0; 128];
        compact_rom[0] = 0x80;
        assert_eq!(
            research_sample_tile_pixel_with_layout(
                &compact_rom,
                0,
                8,
                1,
                0,
                0,
                CpsResearch1941PixelLayout::HMajorCompact8,
            ),
            TilePixelSample::Pen(1)
        );
        assert_eq!(
            research_sample_tile_pixel_with_layout(
                &compact_rom,
                0,
                8,
                1,
                0,
                0,
                CpsResearch1941PixelLayout::PMajorCompact8,
            ),
            TilePixelSample::Pen(1)
        );
        assert_eq!(
            research_sample_tile_pixel_with_layout(
                &[],
                0x8000,
                8,
                0,
                0,
                0,
                CpsResearch1941PixelLayout::HMajor,
            ),
            TilePixelSample::UnmodeledTail
        );
    }

    #[test]
    fn research_packed_nibble_candidates_preserve_character_geometry_and_pixel_order() {
        let mut rom = vec![0; 128];
        rom[0] = 0xa5;
        rom[32] = 0x3c;

        assert_eq!(
            research_sample_tile_pixel_with_layout(
                &rom,
                0,
                8,
                1,
                0,
                0,
                CpsResearch1941PixelLayout::PackedNibblesHighFirst,
            ),
            TilePixelSample::Pen(0x0a)
        );
        assert_eq!(
            research_sample_tile_pixel_with_layout(
                &rom,
                0,
                8,
                1,
                1,
                0,
                CpsResearch1941PixelLayout::PackedNibblesHighFirst,
            ),
            TilePixelSample::Pen(0x05)
        );
        assert_eq!(
            research_sample_tile_pixel_with_layout(
                &rom,
                0,
                8,
                0,
                0,
                0,
                CpsResearch1941PixelLayout::PackedNibblesLowFirst,
            ),
            TilePixelSample::Pen(0x05)
        );
        assert_eq!(
            research_sample_tile_pixel_with_layout(
                &rom,
                1,
                8,
                0,
                0,
                0,
                CpsResearch1941PixelLayout::PackedNibblesHighFirst,
            ),
            TilePixelSample::Pen(0x03)
        );
    }

    #[test]
    fn research_tile_sheet_emits_derived_pen_intensity_without_palette_state() {
        let gfx = Gfx::new();
        let mut rom = vec![0; 32];
        rom[0] = 0x10;
        let mut framebuffer = vec![0; FRAME_WIDTH * FRAME_HEIGHT * 4];

        gfx.render_research_1941_tile_sheet(
            &rom,
            &mut framebuffer,
            CpsResearch1941PixelLayout::PackedNibblesHighFirst,
            8,
            0,
        );

        assert_eq!(&framebuffer[..4], &[0x11, 0x11, 0x11, 0xff]);
        assert_eq!(&framebuffer[4..8], &[0, 0, 0, 0xff]);
    }

    #[test]
    fn scroll1_alternates_between_the_two_8x8_layout_halves() {
        let mut rom = vec![0; 64];
        rom[4] = 0x80;

        assert_eq!(sample_tile_pixel(&rom, 0, 8, 0, 0, 0), 0);
        assert_eq!(sample_tile_pixel(&rom, 0, 8, 1, 0, 0), 1);
    }

    #[test]
    fn object_ram_is_visible_only_after_the_frame_latch() {
        let mut gfx = Gfx::new();
        let object_base = gfx.base_offset(CPS_A_OBJ_BASE, OBJ_RAM_BYTES);
        gfx.write_vram(object_base, 0x12);
        assert_eq!(gfx.buffered_obj[0], 0);

        gfx.latch_objects();
        assert_eq!(gfx.buffered_obj[0], 0x12);

        gfx.write_vram(object_base, 0x34);
        assert_eq!(gfx.buffered_obj[0], 0x12);
        gfx.latch_objects();
        assert_eq!(gfx.buffered_obj[0], 0x34);
    }

    #[test]
    fn b05_blocked_sprite_expands_after_mapping_its_root_code() {
        let mut gfx = Gfx::new_for_profile(CpsVideoProfile::CpsB05Yi24B);
        let object_base = gfx.base_offset(CPS_A_OBJ_BASE, OBJ_RAM_BYTES);
        for (offset, value) in [
            (0, 0x00),
            (1, 0x40),
            (2, 0x00),
            (3, 0x10),
            (4, 0x0f),
            (5, 0xff),
            // One tile wide, two tiles high. The second physical child is 0x100f.
            (6, 0x10),
            (7, 0x00),
            (14, 0xff),
            (15, 0x00),
        ] {
            gfx.write_vram(object_base + offset, value);
        }
        gfx.latch_objects();

        let mut rom = vec![0; (0x1010 + 1) * 128];
        rom[0x0fff * 128] = 0x80;
        rom[0x100f * 128] = 0x80;
        let mut palette = vec![0; 0x1800];
        palette[2..4].copy_from_slice(&0xf00f_u16.to_be_bytes());
        let sprite_color = palette_color(&palette, 1);
        let mut framebuffer = vec![0; FRAME_PIXELS * 4];

        gfx.render(&palette, &rom, &mut framebuffer);

        assert_eq!(&framebuffer[..4], &sprite_color);
        let second_row = FRAME_WIDTH * 16 * 4;
        assert_eq!(
            &framebuffer[second_row..second_row + 4],
            &sprite_color,
            "the mapped root's second physical block must not be rechecked against YI24B's logical range"
        );
    }

    #[test]
    fn earlier_obj_entry_reserves_its_nontransparent_pixels() {
        let mut gfx = Gfx::new_for_profile(CpsVideoProfile::CpsB05Yi24B);
        let object_base = gfx.base_offset(CPS_A_OBJ_BASE, OBJ_RAM_BYTES);
        for (offset, value) in [
            // First OBJ: red pen 1 at the visible origin.
            (0, 0x00),
            (1, 0x40),
            (2, 0x00),
            (3, 0x10),
            (4, 0x00),
            (5, 0x00),
            (6, 0x00),
            (7, 0x00),
            // Second OBJ occupies the same pixels but carries color 1.
            (8, 0x00),
            (9, 0x40),
            (10, 0x00),
            (11, 0x10),
            (12, 0x00),
            (13, 0x01),
            (14, 0x00),
            (15, 0x01),
            (22, 0xff),
            (23, 0x00),
        ] {
            gfx.write_vram(object_base + offset, value);
        }
        gfx.latch_objects();

        let mut rom = vec![0; 2 * 128];
        rom[0] = 0x80;
        rom[128] = 0x80;
        let mut palette = vec![0; 0x1800];
        palette[2..4].copy_from_slice(&0xf00f_u16.to_be_bytes());
        palette[(0x11 * 2)..(0x11 * 2 + 2)].copy_from_slice(&0xff00_u16.to_be_bytes());
        let first_sprite_color = palette_color(&palette, 1);
        let mut framebuffer = vec![0; FRAME_PIXELS * 4];

        gfx.render(&palette, &rom, &mut framebuffer);

        assert_eq!(
            &framebuffer[..4],
            &first_sprite_color,
            "a later OBJ entry must not repaint a nontransparent pixel reserved by an earlier entry"
        );
    }

    #[test]
    fn priority_masked_tile_pen_stays_in_front_of_sprites() {
        let mut gfx = Gfx::new_for_layout(Some("sf2"));
        gfx.write_cps_b_register(0x26, 0x00);
        gfx.write_cps_b_register(0x27, 0x48); // scroll1, then OBJ; scroll1 enabled
        gfx.write_cps_b_register(0x28, 0x00);
        gfx.write_cps_b_register(0x29, 0x02); // group 0, pen 1 blocks OBJ

        let tile_entry = tilemap_index(0, 8, 2) * 4;
        gfx.write_vram(tile_entry, 0x40);
        gfx.write_vram(tile_entry + 1, 0x00);

        let object_base = gfx.base_offset(CPS_A_OBJ_BASE, OBJ_RAM_BYTES);
        for (offset, value) in [
            (0, 0x00),
            (1, 0x40),
            (2, 0x00),
            (3, 0x10),
            (4, 0x00),
            (5, 0x00),
            (6, 0x00),
            (7, 0x00),
            (14, 0xff),
            (15, 0x00),
        ] {
            gfx.write_vram(object_base + offset, value);
        }
        gfx.latch_objects();

        let mut rom = vec![0; 0x600000];
        rom[0] = 0x80;
        rom[0x14000 * 64] = 0x80;
        let mut palette = vec![0; 0x1800];
        palette[2..4].copy_from_slice(&0xf00f_u16.to_be_bytes());
        palette[0x402..0x404].copy_from_slice(&0xff00_u16.to_be_bytes());
        let mut framebuffer = vec![0; FRAME_PIXELS * 4];

        gfx.render(&palette, &rom, &mut framebuffer);
        assert_eq!(&framebuffer[..4], &[255, 0, 0, 255]);

        gfx.write_cps_b_register(0x29, 0x00);
        gfx.render(&palette, &rom, &mut framebuffer);
        assert_eq!(&framebuffer[..4], &[0, 0, 255, 255]);
    }

    #[test]
    fn only_the_tile_layer_immediately_before_obj_prepares_the_sprite_priority_mask() {
        let mut gfx = Gfx::new_for_layout(Some("sf2"));
        // Layer order is Scroll1, Scroll2, OBJ, OBJ. CPS-1 prepares the
        // sprite priority bitmap from Scroll2 only: Scroll1 has already been
        // composed before the immediately preceding tile layer.
        gfx.write_cps_b_word(CPS_B_11.layer_control, 0x0258);
        gfx.write_cps_b_word(0x28, 0x0002); // Scroll1 group 0, pen 1 blocks OBJ.
        gfx.write_cps_b_word(0x2a, 0x0002); // Scroll2 group 1, pen 1 blocks OBJ.
        gfx.write_cps_a_word(CPS_A_VIDEO_CONTROL, 0x0004);

        let scroll1_entry = tilemap_index(0, 8, 2) * 4;
        gfx.write_vram(scroll1_entry, 0x40);
        gfx.write_vram(scroll1_entry + 1, 0x00);

        let scroll2_base = gfx.base_offset(CPS_A_SCROLL2_BASE, 0x4000);
        let scroll2_entry = scroll2_base + tilemap_index(1, 4, 1) * 4;
        gfx.write_vram(scroll2_entry, 0x28);
        gfx.write_vram(scroll2_entry + 1, 0x00);
        gfx.write_vram(scroll2_entry + 2, 0x00);
        gfx.write_vram(scroll2_entry + 3, 0x80); // group 1

        let object_base = gfx.base_offset(CPS_A_OBJ_BASE, OBJ_RAM_BYTES);
        for (offset, value) in [
            (0, 0x00),
            (1, 0x40),
            (2, 0x00),
            (3, 0x10),
            (4, 0x00),
            (5, 0x00),
            (6, 0x00),
            (7, 0x00),
            (14, 0xff),
            (15, 0x00),
        ] {
            gfx.write_vram(object_base + offset, value);
        }
        gfx.latch_objects();

        let mut rom = vec![0; 0x600000];
        rom[0] = 0x80; // Sprite pen 1.
        rom[0x14000 * 64] = 0x80; // Scroll1 pen 1.
        let scroll2_pixel = 0xa800 * 128;
        rom[scroll2_pixel..scroll2_pixel + 4].fill(0xff); // Scroll2 pen 15 at (0, 0).

        let mut palette = vec![0; 0x1800];
        let sprite_color_offset = 2;
        let scroll1_color_offset = (0x20 * 16 + 1) * 2;
        let scroll2_color_offset = (0x40 * 16 + 1) * 2;
        palette[sprite_color_offset..sprite_color_offset + 2]
            .copy_from_slice(&0xf00f_u16.to_be_bytes());
        palette[scroll1_color_offset..scroll1_color_offset + 2]
            .copy_from_slice(&0xff00_u16.to_be_bytes());
        palette[scroll2_color_offset..scroll2_color_offset + 2]
            .copy_from_slice(&0xf0f0_u16.to_be_bytes());
        let sprite_color = palette_color(&palette, 1);
        let scroll2_color = palette_color(&palette, 0x40 * 16 + 1);
        let mut framebuffer = vec![0; FRAME_PIXELS * 4];

        // A transparent immediate predecessor does not preserve Scroll1's earlier mask.
        gfx.render(&palette, &rom, &mut framebuffer);
        assert_eq!(&framebuffer[..4], &sprite_color);

        // An opaque pen from Scroll2 now becomes the only relevant mask and blocks OBJ.
        rom[scroll2_pixel..scroll2_pixel + 4].fill(0);
        rom[scroll2_pixel] = 0x80;
        gfx.render(&palette, &rom, &mut framebuffer);
        assert_eq!(&framebuffer[..4], &scroll2_color);

        // Clearing the immediate predecessor's mask lets the sprite through again.
        gfx.write_cps_b_word(0x2a, 0x0000);
        gfx.render(&palette, &rom, &mut framebuffer);
        assert_eq!(&framebuffer[..4], &sprite_color);
    }

    #[test]
    fn palette_decoder_applies_cps1_brightness_and_rgb_order() {
        assert_eq!(
            palette_color(&0xffff_u16.to_be_bytes(), 0),
            [255, 255, 255, 255]
        );
        let dim_red = palette_color(&0x0f00_u16.to_be_bytes(), 0);
        assert_eq!(dim_red, [85, 0, 0, 255]);
    }

    #[test]
    fn renderer_uses_pen_0xbff_for_the_backdrop() {
        let mut gfx = Gfx::new();
        let mut palette = vec![0; 0x1800];
        palette[0x17fe..0x1800].copy_from_slice(&0xffff_u16.to_be_bytes());
        let mut framebuffer = vec![0; FRAME_WIDTH * FRAME_HEIGHT * 4];

        gfx.render(&palette, &[], &mut framebuffer);

        assert_eq!(&framebuffer[..4], &[255, 255, 255, 255]);
    }

    #[test]
    fn video_control_bit_15_flips_visible_coordinates() {
        let mut gfx = Gfx::new();
        gfx.write_cps_a_word(CPS_A_VIDEO_CONTROL, 0x8000);
        let mut framebuffer = vec![0; FRAME_PIXELS * 4];

        gfx.write_video_pixel(&mut framebuffer, 0, 0, [1, 2, 3, 255]);

        assert_eq!(&framebuffer[(FRAME_PIXELS - 1) * 4..], &[1, 2, 3, 255]);
        assert_eq!(&framebuffer[..4], &[0, 0, 0, 0]);
    }
}

#[cfg(test)]
#[path = "gfx_starfield_tests.rs"]
mod starfield_tests;
