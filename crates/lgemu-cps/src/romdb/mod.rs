mod assembler;
mod model;
mod sets;

use std::collections::HashMap;

pub(crate) use assembler::{ArchiveRomFile, assemble_layout};
pub use model::{
    CPS1_12MHZ_CLOCK_PROFILE, CPS1_FOUR_PLAYER_THREE_BUTTON_INPUT,
    CPS1_FOUR_PLAYER_TWO_BUTTON_INPUT, CPS1_QSOUND_CLOCK_PROFILE, CPS1_STANDARD_CLOCK_PROFILE,
    CPS1_THREE_PLAYER_TWO_BUTTON_INPUT, CPS1_TWO_PLAYER_CHANGER_SIX_BUTTON_INPUT,
    CPS1_TWO_PLAYER_ONE_BUTTON_INPUT, CPS1_TWO_PLAYER_QUIZ_FOUR_BUTTON_INPUT,
    CPS1_TWO_PLAYER_SIX_BUTTON_INPUT, CPS1_TWO_PLAYER_THREE_BUTTON_INPUT,
    CPS1_TWO_PLAYER_TWO_BUTTON_INPUT, CpsArchiveMemberScope, CpsAudioBoardProfile, CpsClockProfile,
    CpsDisplayRotation, CpsEepromProfile, CpsExtraButtonProfile, CpsInputProfile,
    CpsJoystickProfile, CpsLayout, CpsOptionalPeripheralProfile, CpsProtectionProfile,
    CpsRuntimeProfile, CpsVideoProfile, DEFAULT_CPS_RUNTIME_PROFILE, LoadSpan, RegionSpec,
    RomFileSpec, RomRegion,
};
pub use sets::{
    CAPTCOMM_LAYOUT, CAPTCOMMJ_LAYOUT, CAPTCOMMJR1_LAYOUT, CAPTCOMMR1_LAYOUT, CAPTCOMMU_LAYOUT,
    CAWING_LAYOUT, CPS1_1941_LAYOUT, CPS1_1941R1_LAYOUT, CPS1_1941U_LAYOUT, DINO_LAYOUT,
    DINOA_LAYOUT, DINOJ_LAYOUT, DINOU_LAYOUT, DYNWAR_LAYOUT, FFIGHT_LAYOUT, FFIGHTU_LAYOUT,
    FORGOTTN_LAYOUT, GHOULS_LAYOUT, KNIGHTS_LAYOUT, KNIGHTSJ_LAYOUT, KNIGHTSU_LAYOUT, KOD_LAYOUT,
    KODU_LAYOUT, MBOMBRD_LAYOUT, MEGAMAN_LAYOUT, MERCS_LAYOUT, MERCSU_LAYOUT, MERCSUR1_LAYOUT,
    MSWORD_LAYOUT, MSWORDR1_LAYOUT, MSWORDU_LAYOUT, MTWINS_LAYOUT, NEMO_LAYOUT, NEMOR1_LAYOUT,
    PANG3_LAYOUT, PNICKJ_LAYOUT, POKONYAN_LAYOUT, PUNISHER_LAYOUT, PUNISHERH_LAYOUT, QAD_LAYOUT,
    QTONO2J_LAYOUT, SF2_LAYOUT, SF2CE_LAYOUT, SF2CEEA_LAYOUT, SF2CET_LAYOUT, SF2CEUA_LAYOUT,
    SF2CEUC_LAYOUT, SF2HF_LAYOUT, SF2HFU_LAYOUT, SF2UA_LAYOUT, SLAMMAST_LAYOUT, SLAMMASTU_LAYOUT,
    STRIDER_LAYOUT, THREE_WONDERS_LAYOUT, THREE_WONDERSU_LAYOUT, UNSQUAD_LAYOUT, VARTH_LAYOUT,
    VARTHR1_LAYOUT, WILLOW_LAYOUT, WILLOWU_LAYOUT, WILLOWUO_LAYOUT, WOF_LAYOUT, WOFCH_LAYOUT,
    WOFU_LAYOUT,
};

pub fn layout_by_id(id: &str) -> Option<&'static CpsLayout> {
    sets::LAYOUTS
        .iter()
        .copied()
        .find(|layout| layout.id.eq_ignore_ascii_case(id))
}

/// Returns every exact CPS-1 media layout in stable compiled order.
///
/// Player launch support is decided by the registered layout and its current
/// runtime profile. Development assessment is maintained separately and never
/// authorizes or blocks this lookup.
pub const fn registered_layouts() -> &'static [&'static CpsLayout] {
    sets::LAYOUTS
}

/// Returns the canonical root layout for a group of layouts that have already passed complete
/// CPS-1 archive validation.
///
/// A merged parent archive may contain both a parent set and one or more clones. That group is
/// safe to auto-select only when every validated layout resolves to the same registered parent
/// lineage and the root layout is itself among the validated layouts. The archive filename and
/// compiled registry order never participate in that decision.
pub fn canonical_root_layout_for_verified_layouts(
    layouts: &[&'static CpsLayout],
) -> Option<&'static CpsLayout> {
    // Callers normally receive registry references from the archive validator, but the public
    // manifest constants can be referenced independently too. Resolve by registered ID before
    // comparing lineage so constant promotion cannot turn one semantic layout into several
    // pointer-distinct values.
    let first = layout_by_id(layouts.first()?.id)?;
    let root = root_layout(first)?;
    for &candidate in layouts {
        let layout = layout_by_id(candidate.id)?;
        let layout_root = root_layout(layout)?;
        if !std::ptr::eq(layout_root, root) {
            return None;
        }
    }
    layouts
        .iter()
        .any(|layout| layout.id.eq_ignore_ascii_case(root.id))
        .then_some(root)
}

fn root_layout(layout: &'static CpsLayout) -> Option<&'static CpsLayout> {
    let mut current = layout;
    // The registry is finite. Capping traversal by its size makes an invalid future parent cycle
    // fail closed rather than turning selection into an unbounded loop.
    for _ in 0..=sets::LAYOUTS.len() {
        let Some(parent_id) = current.parent else {
            return Some(current);
        };
        current = layout_by_id(parent_id)?;
    }
    None
}

pub(crate) fn runtime_profile_for_layout(layout_id: Option<&str>) -> CpsRuntimeProfile {
    layout_id
        .and_then(layout_by_id)
        .map(|layout| layout.runtime_profile)
        .unwrap_or(DEFAULT_CPS_RUNTIME_PROFILE)
}

/// Reports whether at least one supported layout has a complete, unique filename inventory.
/// Unlike [`match_layout_inventory`], this remains true for a merged archive containing several
/// complete sets so callers can route it to the strict archive-stem-aware loader.
pub fn has_layout_inventory_candidate(file_names: &[String]) -> bool {
    !matching_layout_inventories(file_names).is_empty()
}

/// Matches a complete, unambiguous filename inventory. This does not validate ROM content.
pub fn match_layout_inventory(file_names: &[String]) -> Option<&'static CpsLayout> {
    let matches = matching_layout_inventories(file_names);
    (matches.len() == 1).then(|| matches[0])
}

pub(crate) fn matching_layout_inventories(file_names: &[String]) -> Vec<&'static CpsLayout> {
    let unique_basename_counts =
        inventory_counts(file_names, CpsArchiveMemberScope::UniqueBasename);
    let root_exact_counts = inventory_counts(file_names, CpsArchiveMemberScope::RootExact);
    sets::LAYOUTS
        .iter()
        .copied()
        .filter(|layout| {
            let counts = match layout.member_scope {
                CpsArchiveMemberScope::UniqueBasename => &unique_basename_counts,
                CpsArchiveMemberScope::RootExact => &root_exact_counts,
            };
            layout_matches_inventory(layout, counts)
        })
        .collect()
}

fn inventory_counts(file_names: &[String], scope: CpsArchiveMemberScope) -> HashMap<String, usize> {
    file_names
        .iter()
        .filter_map(|name| normalized_member_name(scope, name))
        .fold(HashMap::new(), |mut counts, name| {
            *counts.entry(name).or_insert(0usize) += 1;
            counts
        })
}

fn layout_matches_inventory(layout: &CpsLayout, counts: &HashMap<String, usize>) -> bool {
    layout.files.iter().all(|file| {
        normalized_member_name(layout.member_scope, file.name)
            .and_then(|name| counts.get(&name).copied())
            == Some(1)
    })
}

pub(crate) fn layout_member_matches(
    layout: &CpsLayout,
    declared_name: &str,
    archive_member_name: &str,
) -> bool {
    match layout.member_scope {
        CpsArchiveMemberScope::UniqueBasename => {
            rom_basename(archive_member_name).eq_ignore_ascii_case(declared_name)
        }
        CpsArchiveMemberScope::RootExact => {
            !archive_member_name.contains('/')
                && !archive_member_name.contains('\\')
                && archive_member_name.eq_ignore_ascii_case(declared_name)
        }
    }
}

fn normalized_member_name(scope: CpsArchiveMemberScope, name: &str) -> Option<String> {
    match scope {
        CpsArchiveMemberScope::UniqueBasename => Some(rom_basename(name).to_ascii_lowercase()),
        CpsArchiveMemberScope::RootExact => {
            (!name.contains('/') && !name.contains('\\')).then(|| name.to_ascii_lowercase())
        }
    }
}

pub(crate) fn rom_basename(name: &str) -> &str {
    name.rsplit(['/', '\\']).next().unwrap_or(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sf2_manifest_matches_declared_parent_contract() {
        assert_eq!(SF2_LAYOUT.id, "sf2");
        assert_eq!(SF2_LAYOUT.title, "Street Fighter II");
        assert_eq!(SF2_LAYOUT.parent, None);
        assert_eq!(SF2_LAYOUT.board, "90629B-3");
        assert_eq!(
            SF2_LAYOUT.member_scope,
            CpsArchiveMemberScope::UniqueBasename
        );
        assert_eq!(
            SF2_LAYOUT.runtime_profile,
            CpsRuntimeProfile {
                clocks: CPS1_STANDARD_CLOCK_PROFILE,
                input: CPS1_TWO_PLAYER_SIX_BUTTON_INPUT,
                audio_board: CpsAudioBoardProfile::Ym2151Msm6295,
                eeprom: CpsEepromProfile::NotPresent,
                protection: CpsProtectionProfile::CpsB11IdentityOnly,
                optional_peripherals: CpsOptionalPeripheralProfile::None,
                video: CpsVideoProfile::CpsB11Stf29,
                display_rotation: CpsDisplayRotation::None,
                dip_switches: [0xff, 0xfc, 0x9f],
            }
        );
        assert_eq!(SF2_LAYOUT.region(RomRegion::Program).unwrap().len, 0x400000);
        assert_eq!(SF2_LAYOUT.region(RomRegion::Gfx).unwrap().len, 0x600000);
        assert_eq!(SF2_LAYOUT.region(RomRegion::AudioCpu).unwrap().len, 0x18000);
        assert_eq!(SF2_LAYOUT.region(RomRegion::Oki).unwrap().len, 0x40000);
        assert_eq!(SF2_LAYOUT.files.len(), 23);
        assert!(SF2_LAYOUT.files.iter().all(|file| {
            file.sha1.is_some_and(|digest| {
                digest.len() == 40 && digest.bytes().all(|byte| byte.is_ascii_hexdigit())
            })
        }));
        assert_eq!(
            SF2_LAYOUT
                .files
                .iter()
                .filter(|file| file.loads[0].region == RomRegion::Program)
                .count(),
            8
        );
        assert_eq!(
            SF2_LAYOUT
                .files
                .iter()
                .filter(|file| file.loads[0].region == RomRegion::Gfx)
                .count(),
            12
        );
    }

    #[test]
    fn detects_complete_case_insensitive_nested_sf2_set() {
        let names: Vec<String> = SF2_LAYOUT
            .files
            .iter()
            .map(|file| format!("roms/{}", file.name.to_ascii_uppercase()))
            .collect();
        assert_eq!(
            match_layout_inventory(&names).map(|layout| layout.id),
            Some("sf2")
        );
    }

    #[test]
    fn detection_requires_every_runtime_rom_and_unique_basenames() {
        let mut names: Vec<String> = SF2_LAYOUT
            .files
            .iter()
            .map(|file| file.name.to_owned())
            .collect();
        names.pop();
        assert!(match_layout_inventory(&names).is_none());

        names.push("sf2_19.12c".to_owned());
        names.push("duplicate/sf2_19.12c".to_owned());
        assert!(match_layout_inventory(&names).is_none());
    }

    #[test]
    fn sf2_and_sf2ua_do_not_alias_each_other() {
        let sf2: Vec<String> = SF2_LAYOUT
            .files
            .iter()
            .map(|file| file.name.to_owned())
            .collect();
        let sf2ua: Vec<String> = SF2UA_LAYOUT
            .files
            .iter()
            .map(|file| file.name.to_owned())
            .collect();
        assert_eq!(
            match_layout_inventory(&sf2).map(|layout| layout.id),
            Some("sf2")
        );
        assert_eq!(
            match_layout_inventory(&sf2ua).map(|layout| layout.id),
            Some("sf2ua")
        );
        assert_eq!(SF2UA_LAYOUT.board, "90629B-2");
        assert_eq!(SF2UA_LAYOUT.parent, Some("sf2"));
        assert_eq!(
            SF2UA_LAYOUT.runtime_profile.clocks,
            CPS1_STANDARD_CLOCK_PROFILE
        );
        assert_eq!(
            SF2UA_LAYOUT.runtime_profile.input,
            CPS1_TWO_PLAYER_SIX_BUTTON_INPUT
        );
        assert_eq!(
            SF2UA_LAYOUT.runtime_profile.audio_board,
            CpsAudioBoardProfile::Ym2151Msm6295
        );
        assert_eq!(
            SF2UA_LAYOUT.runtime_profile.eeprom,
            CpsEepromProfile::NotPresent
        );
        assert_eq!(
            SF2UA_LAYOUT.runtime_profile.protection,
            CpsProtectionProfile::CpsB17IdentityOnly
        );
        assert_eq!(
            SF2UA_LAYOUT.runtime_profile.optional_peripherals,
            CpsOptionalPeripheralProfile::None
        );
        assert_eq!(
            SF2UA_LAYOUT.runtime_profile.video,
            CpsVideoProfile::CpsB17Stf29
        );
    }

    #[test]
    fn merged_inventory_is_a_candidate_but_requires_archive_identity_to_disambiguate() {
        let mut merged: Vec<String> = SF2_LAYOUT
            .files
            .iter()
            .chain(SF2UA_LAYOUT.files.iter())
            .map(|file| file.name.to_owned())
            .collect();
        merged.sort();
        merged.dedup();

        assert!(has_layout_inventory_candidate(&merged));
        assert!(match_layout_inventory(&merged).is_none());
    }

    #[test]
    fn layout_lookup_is_case_insensitive() {
        assert_eq!(layout_by_id("SF2").map(|layout| layout.id), Some("sf2"));
        assert_eq!(layout_by_id("Sf2Ua").map(|layout| layout.id), Some("sf2ua"));
        assert_eq!(
            layout_by_id("3WONDERS").map(|layout| layout.id),
            Some("3wonders")
        );
        assert!(layout_by_id("unsupported").is_none());
    }

    #[test]
    fn registered_layouts_keep_player_titles_separate_from_stable_set_ids() {
        assert_eq!(
            layout_by_id("sf2").map(|layout| layout.title),
            Some("Street Fighter II")
        );
        assert_eq!(
            layout_by_id("sf2ua").map(|layout| layout.title),
            Some("Street Fighter II (US)")
        );
        assert_eq!(
            layout_by_id("3wonders").map(|layout| layout.title),
            Some("Three Wonders (World 910520)")
        );
    }

    #[test]
    fn three_wonders_inventory_requires_its_complete_audited_member_set() {
        let names = THREE_WONDERS_LAYOUT
            .files
            .iter()
            .map(|file| file.name.to_ascii_uppercase())
            .collect::<Vec<_>>();
        assert_eq!(
            match_layout_inventory(&names).map(|layout| layout.id),
            Some("3wonders")
        );

        let nested = names
            .iter()
            .map(|name| format!("3wondersr1/{name}"))
            .collect::<Vec<_>>();
        assert_eq!(
            match_layout_inventory(&nested).map(|layout| layout.id),
            None,
            "the root profile must not bind a clone subdirectory"
        );
    }

    #[test]
    fn canonical_root_selection_requires_one_matched_parent_lineage() {
        assert_eq!(
            canonical_root_layout_for_verified_layouts(&[&SF2_LAYOUT, &SF2UA_LAYOUT])
                .map(|layout| layout.id),
            Some("sf2")
        );
        assert_eq!(
            canonical_root_layout_for_verified_layouts(&[&SF2UA_LAYOUT]),
            None,
            "a clone-only archive cannot claim its absent parent as a selected layout"
        );
        assert_eq!(
            canonical_root_layout_for_verified_layouts(&[&SF2_LAYOUT, &CPS1_1941_LAYOUT]),
            None,
            "unrelated roots must remain an explicit player choice"
        );
    }

    #[test]
    fn member_scope_distinguishes_unique_basenames_from_root_members() {
        assert!(layout_member_matches(
            &SF2_LAYOUT,
            "sf2_19.12c",
            "nested/SF2_19.12C"
        ));

        let root_layout = CpsLayout {
            member_scope: CpsArchiveMemberScope::RootExact,
            ..SF2_LAYOUT
        };
        assert!(layout_member_matches(
            &root_layout,
            "sf2_19.12c",
            "SF2_19.12C"
        ));
        assert!(!layout_member_matches(
            &root_layout,
            "sf2_19.12c",
            "nested/SF2_19.12C"
        ));
    }

    #[test]
    fn unregistered_layouts_use_the_conservative_runtime_profile() {
        assert_eq!(
            runtime_profile_for_layout(Some("unregistered")),
            DEFAULT_CPS_RUNTIME_PROFILE
        );
    }
}
