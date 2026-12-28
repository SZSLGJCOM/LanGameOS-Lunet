mod captcomm;
mod cawing;
mod cps1_1941;
mod dino;
mod dynwar;
mod ffight;
mod forgottn;
mod ghouls;
mod knights;
mod kod;
mod mbombrd;
mod megaman;
mod mercs;
mod msword;
mod mtwins;
mod nemo;
mod pang3;
mod pnickj;
mod pokonyan;
mod punisher;
mod qad;
mod qtono2j;
mod sf2;
mod sf2ce;
mod sf2hf;
mod slammast;
mod strider;
mod three_wonders;
mod unsquad;
mod varth;
mod willow;
mod wof;
mod wofch;

pub use captcomm::{
    CAPTCOMM_LAYOUT, CAPTCOMMJ_LAYOUT, CAPTCOMMJR1_LAYOUT, CAPTCOMMR1_LAYOUT, CAPTCOMMU_LAYOUT,
};
pub use cawing::CAWING_LAYOUT;
pub use cps1_1941::{CPS1_1941_LAYOUT, CPS1_1941R1_LAYOUT, CPS1_1941U_LAYOUT};
pub use dino::{DINO_LAYOUT, DINOA_LAYOUT, DINOJ_LAYOUT, DINOU_LAYOUT};
pub use dynwar::DYNWAR_LAYOUT;
pub use ffight::{FFIGHT_LAYOUT, FFIGHTU_LAYOUT};
pub use forgottn::FORGOTTN_LAYOUT;
pub use ghouls::GHOULS_LAYOUT;
pub use knights::{KNIGHTS_LAYOUT, KNIGHTSJ_LAYOUT, KNIGHTSU_LAYOUT};
pub use kod::{KOD_LAYOUT, KODU_LAYOUT};
pub use mbombrd::MBOMBRD_LAYOUT;
pub use megaman::MEGAMAN_LAYOUT;
pub use mercs::{MERCS_LAYOUT, MERCSU_LAYOUT, MERCSUR1_LAYOUT};
pub use msword::{MSWORD_LAYOUT, MSWORDR1_LAYOUT, MSWORDU_LAYOUT};
pub use mtwins::MTWINS_LAYOUT;
pub use nemo::{NEMO_LAYOUT, NEMOR1_LAYOUT};
pub use pang3::PANG3_LAYOUT;
pub use pnickj::PNICKJ_LAYOUT;
pub use pokonyan::POKONYAN_LAYOUT;
pub use punisher::{PUNISHER_LAYOUT, PUNISHERH_LAYOUT};
pub use qad::QAD_LAYOUT;
pub use qtono2j::QTONO2J_LAYOUT;
pub use sf2::{SF2_LAYOUT, SF2UA_LAYOUT};
pub use sf2ce::{SF2CE_LAYOUT, SF2CEEA_LAYOUT, SF2CET_LAYOUT, SF2CEUA_LAYOUT, SF2CEUC_LAYOUT};
pub use sf2hf::{SF2HF_LAYOUT, SF2HFU_LAYOUT};
pub use slammast::{SLAMMAST_LAYOUT, SLAMMASTU_LAYOUT};
pub use strider::STRIDER_LAYOUT;
pub use three_wonders::{THREE_WONDERS_LAYOUT, THREE_WONDERSU_LAYOUT};
pub use unsquad::UNSQUAD_LAYOUT;
pub use varth::{VARTH_LAYOUT, VARTHR1_LAYOUT};
pub use willow::{WILLOW_LAYOUT, WILLOWU_LAYOUT, WILLOWUO_LAYOUT};
pub use wof::{WOF_LAYOUT, WOFU_LAYOUT};
pub use wofch::WOFCH_LAYOUT;

use super::CpsLayout;

pub(super) const LAYOUTS: &[&CpsLayout] = &[
    &CAPTCOMM_LAYOUT,
    &CAPTCOMMJR1_LAYOUT,
    &CAPTCOMMR1_LAYOUT,
    &CAPTCOMMJ_LAYOUT,
    &CAPTCOMMU_LAYOUT,
    &CPS1_1941_LAYOUT,
    &CPS1_1941R1_LAYOUT,
    &CPS1_1941U_LAYOUT,
    &DINO_LAYOUT,
    &DINOJ_LAYOUT,
    &DINOA_LAYOUT,
    &DINOU_LAYOUT,
    &FFIGHT_LAYOUT,
    &FFIGHTU_LAYOUT,
    &GHOULS_LAYOUT,
    &KNIGHTS_LAYOUT,
    &KNIGHTSJ_LAYOUT,
    &KNIGHTSU_LAYOUT,
    &SF2_LAYOUT,
    &SF2UA_LAYOUT,
    &SF2CE_LAYOUT,
    &SF2CET_LAYOUT,
    &SF2CEUC_LAYOUT,
    &SF2CEEA_LAYOUT,
    &SF2CEUA_LAYOUT,
    &STRIDER_LAYOUT,
    &DYNWAR_LAYOUT,
    &UNSQUAD_LAYOUT,
    &MERCS_LAYOUT,
    &MERCSUR1_LAYOUT,
    &MERCSU_LAYOUT,
    &MSWORD_LAYOUT,
    &MSWORDR1_LAYOUT,
    &MSWORDU_LAYOUT,
    &MTWINS_LAYOUT,
    &NEMO_LAYOUT,
    &NEMOR1_LAYOUT,
    &CAWING_LAYOUT,
    &KOD_LAYOUT,
    &KODU_LAYOUT,
    &VARTH_LAYOUT,
    &VARTHR1_LAYOUT,
    &SF2HF_LAYOUT,
    &SF2HFU_LAYOUT,
    &MEGAMAN_LAYOUT,
    &PNICKJ_LAYOUT,
    &POKONYAN_LAYOUT,
    &THREE_WONDERS_LAYOUT,
    &THREE_WONDERSU_LAYOUT,
    &WILLOW_LAYOUT,
    &WILLOWUO_LAYOUT,
    &WILLOWU_LAYOUT,
    &WOF_LAYOUT,
    &WOFU_LAYOUT,
    &FORGOTTN_LAYOUT,
    &PANG3_LAYOUT,
    &QAD_LAYOUT,
    &QTONO2J_LAYOUT,
    &WOFCH_LAYOUT,
    &PUNISHER_LAYOUT,
    &PUNISHERH_LAYOUT,
    &SLAMMAST_LAYOUT,
    &SLAMMASTU_LAYOUT,
    &MBOMBRD_LAYOUT,
];
