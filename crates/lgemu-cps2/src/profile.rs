//! Approved CPS-2 set profiles.
//!
//! A candidate archive and a region manifest describe bytes. A profile is the separately reviewed
//! board contract that says which exact set, hardware revision, inputs, protection mode, and fully
//! populated regions may cross into opcode preparation.

use crate::input::Cps2InputLayout;
use crate::regions::{
    CPS2_MAX_AUDIO_CPU_BYTES, CPS2_MAX_GRAPHICS_BYTES, CPS2_MAX_MAIN_CPU_BYTES,
    CPS2_MAX_QSOUND_SAMPLE_BYTES, Cps2ProgramProtection, Cps2Region, Cps2RegionCoverage,
    Cps2RegionManifest, Cps2RegionRange, Cps2RegionSizes, validate_set_id,
};
use sha2::{Digest, Sha256};

pub const CPS2_APPROVED_SET_PROFILE_CONTRACT_ID: &str = "langameos.cps2.approved-set-profile.v1";

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct Cps2BoardRevision(String);

impl Cps2BoardRevision {
    pub fn new(value: impl Into<String>) -> Result<Self, String> {
        let value = value.into();
        validate_revision_identifier("board revision", &value)?;
        Ok(Self(value))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Cps2InputCapabilities {
    players: u8,
    action_buttons_per_player: u8,
    coin_slots: u8,
    service_credit: bool,
    test_switch: bool,
}

impl Cps2InputCapabilities {
    pub const fn for_layout(layout: Cps2InputLayout) -> Self {
        Self {
            players: layout.players(),
            action_buttons_per_player: layout.action_buttons_per_player(),
            coin_slots: layout.coin_slots(),
            service_credit: true,
            test_switch: true,
        }
    }

    pub fn new(
        players: u8,
        action_buttons_per_player: u8,
        coin_slots: u8,
        service_credit: bool,
        test_switch: bool,
    ) -> Result<Self, String> {
        if !(1..=4).contains(&players) {
            return Err("CPS-2 approved profile must expose 1-4 players".to_owned());
        }
        if !(1..=6).contains(&action_buttons_per_player) {
            return Err(
                "CPS-2 approved profile must expose 1-6 action buttons per player".to_owned(),
            );
        }
        if !(1..=2).contains(&coin_slots) {
            return Err("CPS-2 approved profile coin slots must be within 1..=2".to_owned());
        }
        Ok(Self {
            players,
            action_buttons_per_player,
            coin_slots,
            service_credit,
            test_switch,
        })
    }

    pub const fn players(self) -> u8 {
        self.players
    }

    pub const fn action_buttons_per_player(self) -> u8 {
        self.action_buttons_per_player
    }

    pub const fn coin_slots(self) -> u8 {
        self.coin_slots
    }

    pub const fn supports_service_credit(self) -> bool {
        self.service_credit
    }

    pub const fn has_test_switch(self) -> bool {
        self.test_switch
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Cps2RequiredRegion {
    bytes: usize,
    coverage: Cps2RegionCoverage,
}

impl Cps2RequiredRegion {
    pub const fn complete(bytes: usize) -> Self {
        Self {
            bytes,
            coverage: Cps2RegionCoverage::Complete,
        }
    }

    pub fn exact_ranges(bytes: usize, ranges: Vec<Cps2RegionRange>) -> Self {
        Self {
            bytes,
            coverage: Cps2RegionCoverage::ExactRanges(ranges),
        }
    }

    pub const fn bytes(&self) -> usize {
        self.bytes
    }

    pub const fn coverage(&self) -> &Cps2RegionCoverage {
        &self.coverage
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Cps2RequiredRegions {
    main_cpu: Cps2RequiredRegion,
    graphics: Cps2RequiredRegion,
    audio_cpu: Cps2RequiredRegion,
    qsound_samples: Cps2RequiredRegion,
}

impl Cps2RequiredRegions {
    pub const fn complete(sizes: Cps2RegionSizes) -> Self {
        Self {
            main_cpu: Cps2RequiredRegion::complete(sizes.main_cpu),
            graphics: Cps2RequiredRegion::complete(sizes.graphics),
            audio_cpu: Cps2RequiredRegion::complete(sizes.audio_cpu),
            qsound_samples: Cps2RequiredRegion::complete(sizes.qsound_samples),
        }
    }

    pub const fn new(
        main_cpu: Cps2RequiredRegion,
        graphics: Cps2RequiredRegion,
        audio_cpu: Cps2RequiredRegion,
        qsound_samples: Cps2RequiredRegion,
    ) -> Self {
        Self {
            main_cpu,
            graphics,
            audio_cpu,
            qsound_samples,
        }
    }

    pub const fn main_cpu(&self) -> &Cps2RequiredRegion {
        &self.main_cpu
    }

    pub const fn graphics(&self) -> &Cps2RequiredRegion {
        &self.graphics
    }

    pub const fn audio_cpu(&self) -> &Cps2RequiredRegion {
        &self.audio_cpu
    }

    pub const fn qsound_samples(&self) -> &Cps2RequiredRegion {
        &self.qsound_samples
    }

    pub const fn sizes(&self) -> Cps2RegionSizes {
        Cps2RegionSizes {
            main_cpu: self.main_cpu.bytes,
            graphics: self.graphics.bytes,
            audio_cpu: self.audio_cpu.bytes,
            qsound_samples: self.qsound_samples.bytes,
        }
    }

    pub const fn region(&self, region: Cps2Region) -> &Cps2RequiredRegion {
        match region {
            Cps2Region::MainCpu => &self.main_cpu,
            Cps2Region::Graphics => &self.graphics,
            Cps2Region::AudioCpu => &self.audio_cpu,
            Cps2Region::QSoundSamples => &self.qsound_samples,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Cps2ApprovedSetProfile {
    profile_id: String,
    profile_revision: u32,
    selected_set_id: String,
    approved_content_identity_sha256: [u8; 32],
    board_revision: Cps2BoardRevision,
    input_capabilities: Cps2InputCapabilities,
    program_protection: Cps2ProgramProtection,
    required_regions: Cps2RequiredRegions,
    profile_identity_sha256: [u8; 32],
}

impl Cps2ApprovedSetProfile {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        profile_id: impl Into<String>,
        profile_revision: u32,
        selected_set_id: impl Into<String>,
        approved_content_identity_sha256: [u8; 32],
        board_revision: Cps2BoardRevision,
        input_capabilities: Cps2InputCapabilities,
        program_protection: Cps2ProgramProtection,
        required_regions: Cps2RequiredRegions,
    ) -> Result<Self, String> {
        let profile_id = profile_id.into();
        let selected_set_id = selected_set_id.into();
        validate_revision_identifier("approved profile id", &profile_id)?;
        if profile_revision == 0 {
            return Err("CPS-2 approved profile revision must be non-zero".to_owned());
        }
        validate_set_id(&selected_set_id)?;
        validate_required_regions(&required_regions)?;

        let profile_identity_sha256 = profile_identity_sha256(
            &profile_id,
            profile_revision,
            &selected_set_id,
            approved_content_identity_sha256,
            &board_revision,
            input_capabilities,
            program_protection,
            &required_regions,
        );
        Ok(Self {
            profile_id,
            profile_revision,
            selected_set_id,
            approved_content_identity_sha256,
            board_revision,
            input_capabilities,
            program_protection,
            required_regions,
            profile_identity_sha256,
        })
    }

    pub fn profile_id(&self) -> &str {
        &self.profile_id
    }

    pub const fn profile_revision(&self) -> u32 {
        self.profile_revision
    }

    pub fn selected_set_id(&self) -> &str {
        &self.selected_set_id
    }

    /// Exact candidate-media identity approved by this profile. The identity
    /// commits to the archive bytes, selected set, and selected-key digest.
    pub const fn approved_content_identity_sha256(&self) -> [u8; 32] {
        self.approved_content_identity_sha256
    }

    pub fn board_revision(&self) -> &Cps2BoardRevision {
        &self.board_revision
    }

    pub const fn input_capabilities(&self) -> Cps2InputCapabilities {
        self.input_capabilities
    }

    pub const fn program_protection(&self) -> Cps2ProgramProtection {
        self.program_protection
    }

    pub const fn required_regions(&self) -> &Cps2RequiredRegions {
        &self.required_regions
    }

    pub const fn profile_identity_sha256(&self) -> [u8; 32] {
        self.profile_identity_sha256
    }

    pub(crate) fn validate_manifest(&self, manifest: &Cps2RegionManifest) -> Result<(), String> {
        if manifest.selected_set_id != self.selected_set_id {
            return Err(format!(
                "CPS-2 approved profile selects {}, but region manifest selects {}",
                self.selected_set_id, manifest.selected_set_id
            ));
        }
        if manifest.program_protection != self.program_protection {
            return Err(
                "CPS-2 region manifest protection mode does not match its approved profile"
                    .to_owned(),
            );
        }
        if manifest.sizes != self.required_regions.sizes() {
            return Err("CPS-2 region manifest sizes do not match its approved profile".to_owned());
        }
        Ok(())
    }
}

pub(crate) fn validate_required_regions(regions: &Cps2RequiredRegions) -> Result<(), String> {
    for (label, required, limit) in [
        ("main CPU", &regions.main_cpu, CPS2_MAX_MAIN_CPU_BYTES),
        ("graphics", &regions.graphics, CPS2_MAX_GRAPHICS_BYTES),
        ("audio CPU", &regions.audio_cpu, CPS2_MAX_AUDIO_CPU_BYTES),
        (
            "QSound samples",
            &regions.qsound_samples,
            CPS2_MAX_QSOUND_SAMPLE_BYTES,
        ),
    ] {
        if required.bytes == 0 || required.bytes > limit {
            return Err(format!(
                "CPS-2 approved profile {label} size {} is outside 1..={limit}",
                required.bytes
            ));
        }
        validate_coverage(label, required)?;
    }
    validate_main_cpu_aperture(regions.main_cpu())?;
    Ok(())
}

fn validate_main_cpu_aperture(required: &Cps2RequiredRegion) -> Result<(), String> {
    let Cps2RegionCoverage::ExactRanges(ranges) = required.coverage() else {
        return Ok(());
    };

    // An approved profile may model a larger board code aperture than its fitted program ROM,
    // but not arbitrary executable holes. The only safe non-complete shape is a single loaded
    // prefix from address zero; `RegionBuffer` deterministically initializes the unpopulated tail.
    let [loaded_prefix] = ranges.as_slice() else {
        return Err(
            "CPS-2 approved main CPU aperture must use one contiguous loaded prefix".to_owned(),
        );
    };
    if loaded_prefix.start() != 0 {
        return Err("CPS-2 approved main CPU aperture must begin at address zero".to_owned());
    }
    Ok(())
}

fn validate_coverage(label: &str, required: &Cps2RequiredRegion) -> Result<(), String> {
    let Cps2RegionCoverage::ExactRanges(ranges) = &required.coverage else {
        return Ok(());
    };
    if ranges.is_empty() {
        return Err(format!(
            "CPS-2 approved profile {label} coverage has no required ranges"
        ));
    }
    let mut previous_end = None;
    for range in ranges {
        if range.end() > required.bytes {
            return Err(format!(
                "CPS-2 approved profile {label} coverage exceeds its declared size"
            ));
        }
        if previous_end.is_some_and(|end| range.start() <= end) {
            return Err(format!(
                "CPS-2 approved profile {label} coverage ranges overlap or are not canonical"
            ));
        }
        previous_end = Some(range.end());
    }
    Ok(())
}

pub(crate) fn validate_revision_identifier(label: &str, value: &str) -> Result<(), String> {
    if value.is_empty()
        || value.len() > 128
        || !value.bytes().all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'.' | b'_' | b'-')
        })
    {
        return Err(format!(
            "CPS-2 {label} must be 1-128 canonical lowercase ASCII bytes"
        ));
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn profile_identity_sha256(
    profile_id: &str,
    profile_revision: u32,
    selected_set_id: &str,
    approved_content_identity_sha256: [u8; 32],
    board_revision: &Cps2BoardRevision,
    inputs: Cps2InputCapabilities,
    protection: Cps2ProgramProtection,
    regions: &Cps2RequiredRegions,
) -> [u8; 32] {
    let mut digest = Sha256::new();
    digest.update(CPS2_APPROVED_SET_PROFILE_CONTRACT_ID.as_bytes());
    digest.update([0]);
    update_string(&mut digest, profile_id);
    digest.update(profile_revision.to_le_bytes());
    update_string(&mut digest, selected_set_id);
    digest.update(approved_content_identity_sha256);
    update_string(&mut digest, board_revision.as_str());
    digest.update([
        inputs.players,
        inputs.action_buttons_per_player,
        inputs.coin_slots,
        u8::from(inputs.service_credit),
        u8::from(inputs.test_switch),
        match protection {
            Cps2ProgramProtection::EncryptedOpcodes => 0,
            Cps2ProgramProtection::PlaintextOpcodes => 1,
        },
    ]);
    for region in [
        &regions.main_cpu,
        &regions.graphics,
        &regions.audio_cpu,
        &regions.qsound_samples,
    ] {
        digest.update((region.bytes as u64).to_le_bytes());
        match &region.coverage {
            Cps2RegionCoverage::Complete => digest.update([1]),
            Cps2RegionCoverage::ExactRanges(ranges) => {
                digest.update([2]);
                digest.update((ranges.len() as u64).to_le_bytes());
                for range in ranges {
                    digest.update((range.start() as u64).to_le_bytes());
                    digest.update((range.bytes() as u64).to_le_bytes());
                }
            }
        }
    }
    digest.finalize().into()
}

fn update_string(digest: &mut Sha256, value: &str) {
    digest.update((value.len() as u64).to_le_bytes());
    digest.update(value.as_bytes());
}

#[cfg(test)]
mod tests {
    use super::*;

    fn required_regions(main_cpu: Cps2RequiredRegion) -> Cps2RequiredRegions {
        Cps2RequiredRegions::new(
            main_cpu,
            Cps2RequiredRegion::complete(1),
            Cps2RequiredRegion::complete(1),
            Cps2RequiredRegion::complete(1),
        )
    }

    #[test]
    fn approved_main_cpu_aperture_may_have_an_explicit_loaded_prefix() {
        let regions = required_regions(Cps2RequiredRegion::exact_ranges(
            4,
            vec![Cps2RegionRange::new(0, 2).unwrap()],
        ));

        validate_required_regions(&regions).unwrap();
    }

    #[test]
    fn approved_main_cpu_aperture_rejects_discontinuous_or_offset_coverage() {
        let discontinuous = required_regions(Cps2RequiredRegion::exact_ranges(
            4,
            vec![
                Cps2RegionRange::new(0, 1).unwrap(),
                Cps2RegionRange::new(2, 1).unwrap(),
            ],
        ));
        let offset = required_regions(Cps2RequiredRegion::exact_ranges(
            4,
            vec![Cps2RegionRange::new(1, 2).unwrap()],
        ));

        assert!(
            validate_required_regions(&discontinuous)
                .unwrap_err()
                .contains("one contiguous loaded prefix")
        );
        assert!(
            validate_required_regions(&offset)
                .unwrap_err()
                .contains("begin at address zero")
        );
    }
}
