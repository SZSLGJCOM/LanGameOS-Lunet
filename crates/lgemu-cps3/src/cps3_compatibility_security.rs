//! Reviewed CPS-3 security-family bindings for exact, original arcade set identifiers.
//!
//! This module owns only per-family compatibility data.  It does not inspect archives, infer a
//! key from ROM contents, or admit bootleg no-encryption paths.  A concrete media profile must
//! still bind one exact set and its physical devices before it can prepare opcode views.

use crate::{Cps3SecurityKey, Cps3SecurityTransform};

/// One original CPS-3 security family with a reviewed address/transform configuration.
///
/// The compatibility values were transcribed from the authorized CPS-3 reference review.  The
/// emulator implements its transform independently and does not embed a third-party driver or
/// runtime.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Cps3SetSecurityFamily {
    RedEarth,
    StreetFighterIiiNewGeneration,
    StreetFighterIiiSecondImpact,
    JoJosVenture,
    StreetFighterIiiThirdStrike,
    JoJosBizarreAdventure,
}

impl Cps3SetSecurityFamily {
    pub(crate) const fn security_key(self) -> Cps3SecurityKey {
        match self {
            Self::RedEarth => Cps3SecurityKey::new(0x9e30_0ab1, 0xa175_b82c),
            Self::StreetFighterIiiNewGeneration => Cps3SecurityKey::new(0xb5fe_053e, 0xfc03_925a),
            Self::StreetFighterIiiSecondImpact => Cps3SecurityKey::new(0, 0),
            Self::JoJosVenture => Cps3SecurityKey::new(0x0220_3ee3, 0x0130_1972),
            Self::StreetFighterIiiThirdStrike => Cps3SecurityKey::new(0xa554_32b4, 0x0c12_9981),
            Self::JoJosBizarreAdventure => Cps3SecurityKey::new(0x2332_3ee3, 0x0302_1972),
        }
    }

    /// CPU treatment for the installed program SIMMs.
    ///
    /// Every reviewed family masks program-SIMM opcodes with its key. Second Impact's zero key
    /// still yields a non-zero address mask: its SIMM entry at 0x0600_0ea0 only decodes to the
    /// SH-2 prologue `2fe6 2fd6 4f22` once masked (raw words fault at 0x0600_0ea4, opcode 0xf9fb).
    /// Its operand reads stay raw, though (MAME `altEncryption = 1`): the BIOS compares the plain
    /// `CAP-3GA-` ID at 0x067f_ffe0 and otherwise shows "Not enough memory is installed".
    pub(crate) const fn program_simm_transform(self) -> Cps3SecurityTransform {
        match self {
            Self::StreetFighterIiiSecondImpact => Cps3SecurityTransform::AddressMaskXorOpcodesOnly,
            _ => Cps3SecurityTransform::AddressMaskXor,
        }
    }
}

/// Resolves the reviewed original-CPS-3 family for one exact MAME-compatible set identifier.
///
/// Unsupported names, including CPS3 multi-game bootlegs, intentionally return `None`; callers
/// must never substitute another family's configuration as a fallback.
pub(crate) fn cps3_security_family_for_set_id(set_id: &str) -> Option<Cps3SetSecurityFamily> {
    match set_id {
        "redearth" | "warzard" | "redearthn" | "redearthr1" | "warzardr1" | "redearthnr1" => {
            Some(Cps3SetSecurityFamily::RedEarth)
        }
        "sfiii" | "sfiiiu" | "sfiiia" | "sfiiij" | "sfiiih" | "sfiiin" | "sfiiina" => {
            Some(Cps3SetSecurityFamily::StreetFighterIiiNewGeneration)
        }
        "sfiii2" | "sfiii2j" | "sfiii2h" | "sfiii2a" | "sfiii2n" => {
            Some(Cps3SetSecurityFamily::StreetFighterIiiSecondImpact)
        }
        "jojo" | "jojou" | "jojoa" | "jojoj" | "jojon" | "jojor1" | "jojour1" | "jojoar1"
        | "jojojr1" | "jojonr1" | "jojor2" | "jojour2" | "jojoar2" | "jojojr2" | "jojonr2" => {
            Some(Cps3SetSecurityFamily::JoJosVenture)
        }
        "sfiii3" | "sfiii3u" | "sfiii3j" | "sfiii3n" | "sfiii3na" | "sfiii3r1" | "sfiii3ur1"
        | "sfiii3jr1" | "sfiii3nr1" | "sfiii3nar1" => {
            Some(Cps3SetSecurityFamily::StreetFighterIiiThirdStrike)
        }
        "jojoba" | "jojoban" | "jojobar1" | "jojobajr1" | "jojobanr1" | "jojobaner1"
        | "jojobar2" | "jojobajr2" | "jojobanr2" | "jojobaner2" => {
            Some(Cps3SetSecurityFamily::JoJosBizarreAdventure)
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::{Cps3SetSecurityFamily, cps3_security_family_for_set_id};
    use crate::Cps3SecurityTransform;

    #[test]
    fn approved_original_families_bind_exact_set_ids() {
        assert_eq!(
            cps3_security_family_for_set_id("redearthn"),
            Some(Cps3SetSecurityFamily::RedEarth)
        );
        assert_eq!(
            cps3_security_family_for_set_id("sfiiin"),
            Some(Cps3SetSecurityFamily::StreetFighterIiiNewGeneration)
        );
        assert_eq!(
            cps3_security_family_for_set_id("sfiii2n"),
            Some(Cps3SetSecurityFamily::StreetFighterIiiSecondImpact)
        );
        assert_eq!(
            cps3_security_family_for_set_id("jojon"),
            Some(Cps3SetSecurityFamily::JoJosVenture)
        );
        assert_eq!(
            cps3_security_family_for_set_id("sfiii3n"),
            Some(Cps3SetSecurityFamily::StreetFighterIiiThirdStrike)
        );
        assert_eq!(
            cps3_security_family_for_set_id("jojoban"),
            Some(Cps3SetSecurityFamily::JoJosBizarreAdventure)
        );
    }

    #[test]
    fn reviewed_family_bindings_produce_distinct_reference_masks() {
        const PROBE_ADDRESS: u32 = 0x0600_0000;

        assert_eq!(
            Cps3SetSecurityFamily::RedEarth
                .security_key()
                .mask_for_dword(PROBE_ADDRESS)
                .expect("the aligned fixed probe address is valid"),
            0xdca7_dca7
        );
        assert_eq!(
            Cps3SetSecurityFamily::StreetFighterIiiNewGeneration
                .security_key()
                .mask_for_dword(PROBE_ADDRESS)
                .expect("the aligned fixed probe address is valid"),
            0x9523_9523
        );
        assert_eq!(
            Cps3SetSecurityFamily::StreetFighterIiiSecondImpact
                .security_key()
                .mask_for_dword(PROBE_ADDRESS)
                .expect("the aligned fixed probe address is valid"),
            0xfb36_fb36
        );
        assert_eq!(
            Cps3SetSecurityFamily::JoJosVenture
                .security_key()
                .mask_for_dword(PROBE_ADDRESS)
                .expect("the aligned fixed probe address is valid"),
            0xbbbf_bbbf
        );
        assert_eq!(
            Cps3SetSecurityFamily::StreetFighterIiiThirdStrike
                .security_key()
                .mask_for_dword(PROBE_ADDRESS)
                .expect("the aligned fixed probe address is valid"),
            0x4f11_4f11
        );
        assert_eq!(
            Cps3SetSecurityFamily::JoJosBizarreAdventure
                .security_key()
                .mask_for_dword(PROBE_ADDRESS)
                .expect("the aligned fixed probe address is valid"),
            0xd569_d569
        );
    }

    #[test]
    fn second_impact_masks_only_program_simm_opcodes() {
        assert_eq!(
            Cps3SetSecurityFamily::StreetFighterIiiSecondImpact.program_simm_transform(),
            Cps3SecurityTransform::AddressMaskXorOpcodesOnly
        );
        assert_eq!(
            Cps3SetSecurityFamily::StreetFighterIiiThirdStrike.program_simm_transform(),
            Cps3SecurityTransform::AddressMaskXor
        );
    }

    #[test]
    fn bootlegs_and_unknown_sets_do_not_receive_a_fallback_security_family() {
        assert_eq!(cps3_security_family_for_set_id("cps3boot"), None);
        assert_eq!(cps3_security_family_for_set_id("unknown"), None);
    }
}
