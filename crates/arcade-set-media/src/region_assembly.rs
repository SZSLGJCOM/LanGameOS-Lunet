//! Bounded, explicit assembly of verified ROM roles into board regions.
//!
//! This module does not know board identities, archive layouts, transforms,
//! BIOS discovery, or runtime dispatch. A caller declares every direct copy;
//! gaps, overlaps, and implicit fill are rejected.

use std::collections::{BTreeMap, HashSet};

use sha2::{Digest, Sha256};

use super::{validate_identifier, ResolvedArcadeSet};

pub const MAX_REGION_ASSEMBLY_REGIONS: usize = 64;
pub const MAX_REGION_COPY_SEGMENTS: usize = 4_096;
pub const MAX_REGION_ASSEMBLY_REGION_BYTES: u64 = 512 * 1024 * 1024;
pub const MAX_REGION_ASSEMBLY_TOTAL_BYTES: u64 = 512 * 1024 * 1024;
const COPY_CANCELLATION_GRANULARITY: usize = 64 * 1024;

/// Resource bounds for one complete assembly operation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ArcadeRegionAssemblyLimits {
    pub max_regions: usize,
    pub max_copy_segments: usize,
    pub max_region_bytes: u64,
    pub max_total_bytes: u64,
}

impl Default for ArcadeRegionAssemblyLimits {
    fn default() -> Self {
        Self {
            max_regions: MAX_REGION_ASSEMBLY_REGIONS,
            max_copy_segments: MAX_REGION_COPY_SEGMENTS,
            max_region_bytes: MAX_REGION_ASSEMBLY_REGION_BYTES,
            max_total_bytes: MAX_REGION_ASSEMBLY_TOTAL_BYTES,
        }
    }
}

/// Source-code-only contract for the regions of one board profile.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArcadeRegionAssemblyPlan {
    pub regions: Vec<ArcadeRegionPlan>,
}

/// One destination region, fully covered by direct copy segments.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArcadeRegionPlan {
    /// Stable board-region role, never an archive member path.
    pub id: String,
    pub size: u64,
    pub copies: Vec<ArcadeRegionCopySegment>,
}

/// One direct byte-for-byte source-role to destination mapping.
///
/// There is intentionally no default byte swap, interleave, decrypt, fill, or
/// overwrite rule. A future board that needs one must own its explicit
/// transform contract.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArcadeRegionCopySegment {
    /// Stable ID from a resolved RomRequirement.
    pub source_rom_id: String,
    pub source_offset: u64,
    pub destination_offset: u64,
    pub length: u64,
}

/// One fully assembled region. Board boundaries must project this result when
/// they cannot expose raw media.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedArcadeRegion {
    pub id: String,
    pub bytes: Vec<u8>,
    pub sha256: [u8; 32],
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedArcadeRegions {
    pub regions: Vec<ResolvedArcadeRegion>,
}

impl ArcadeRegionAssemblyPlan {
    /// Validates all output geometry before source bytes are read or buffers
    /// are allocated.
    pub fn validate(&self, limits: ArcadeRegionAssemblyLimits) -> Result<(), String> {
        validate_limits(limits)?;
        if self.regions.is_empty() {
            return Err("Arcade region assembly plan must declare at least one region".to_string());
        }
        if self.regions.len() > limits.max_regions {
            return Err(format!(
                "Arcade region assembly plan declares more than {} regions",
                limits.max_regions
            ));
        }

        let mut ids = HashSet::with_capacity(self.regions.len());
        let mut total_bytes = 0_u64;
        let mut copy_count = 0_usize;
        for region in &self.regions {
            validate_identifier(&region.id, "region role")?;
            if !ids.insert(region.id.as_str()) {
                return Err(format!("Arcade region assembly repeats role {}", region.id));
            }
            if region.size == 0 || region.size > limits.max_region_bytes {
                return Err(format!(
                    "Arcade region {} size must be 1-{}",
                    region.id, limits.max_region_bytes
                ));
            }
            total_bytes = total_bytes
                .checked_add(region.size)
                .ok_or_else(|| "Arcade region assembly total size overflows".to_string())?;
            if total_bytes > limits.max_total_bytes {
                return Err(format!(
                    "Arcade region assembly bytes exceed {}",
                    limits.max_total_bytes
                ));
            }
            copy_count = copy_count
                .checked_add(region.copies.len())
                .ok_or_else(|| "Arcade region assembly segment count overflows".to_string())?;
            if copy_count > limits.max_copy_segments {
                return Err(format!(
                    "Arcade region assembly declares more than {} copy segments",
                    limits.max_copy_segments
                ));
            }
            validate_region(region)?;
        }
        Ok(())
    }

    /// A canonical digest of region IDs and direct-copy geometry.
    ///
    /// It deliberately excludes media bytes. A published board result must
    /// bind this digest and the resolved set content identity together.
    pub fn fingerprint_sha256(&self) -> [u8; 32] {
        let mut digest = Sha256::new();
        digest.update(b"langame.arcade-region-assembly-plan.v1\0");
        let mut regions = self.regions.iter().collect::<Vec<_>>();
        regions.sort_by(|left, right| left.id.cmp(&right.id));
        for region in regions {
            digest.update(b"region\0");
            hash_component(&mut digest, region.id.as_bytes());
            digest.update(region.size.to_le_bytes());
            let mut copies = region.copies.iter().collect::<Vec<_>>();
            copies.sort_by(|left, right| {
                left.destination_offset
                    .cmp(&right.destination_offset)
                    .then_with(|| left.source_rom_id.cmp(&right.source_rom_id))
                    .then_with(|| left.source_offset.cmp(&right.source_offset))
                    .then_with(|| left.length.cmp(&right.length))
            });
            for copy in copies {
                digest.update(b"copy\0");
                hash_component(&mut digest, copy.source_rom_id.as_bytes());
                digest.update(copy.source_offset.to_le_bytes());
                digest.update(copy.destination_offset.to_le_bytes());
                digest.update(copy.length.to_le_bytes());
            }
        }
        digest.finalize().into()
    }
}

/// Assembles regions from already verified ROM roles.
///
/// The operation neither identifies media nor selects/authorizes a board. A
/// cancellation discards all incomplete local output.
pub fn assemble_regions<F>(
    set: &ResolvedArcadeSet,
    plan: &ArcadeRegionAssemblyPlan,
    limits: ArcadeRegionAssemblyLimits,
    mut should_cancel: F,
) -> Result<ResolvedArcadeRegions, String>
where
    F: FnMut() -> bool,
{
    plan.validate(limits)?;
    if should_cancel() {
        return Err("Arcade region assembly was cancelled".to_string());
    }

    let mut sources = BTreeMap::new();
    for rom in &set.roms {
        if sources
            .insert(rom.id.as_str(), rom.bytes.as_slice())
            .is_some()
        {
            return Err(format!("resolved Arcade set repeats ROM role {}", rom.id));
        }
    }
    validate_copy_sources(plan, &sources)?;

    let mut regions = Vec::with_capacity(plan.regions.len());
    for region in &plan.regions {
        if should_cancel() {
            return Err("Arcade region assembly was cancelled".to_string());
        }
        let size = usize::try_from(region.size)
            .map_err(|_| format!("Arcade region {} does not fit this platform", region.id))?;
        let mut bytes = vec![0; size];

        for copy in &region.copies {
            let source = sources.get(copy.source_rom_id.as_str()).ok_or_else(|| {
                format!(
                    "Arcade region {} references unresolved ROM role {}",
                    region.id, copy.source_rom_id
                )
            })?;
            copy_segment(region, copy, source, &mut bytes, &mut should_cancel)?;
        }
        regions.push(ResolvedArcadeRegion {
            id: region.id.clone(),
            sha256: digest_region(&bytes, &mut should_cancel)?,
            bytes,
        });
    }
    Ok(ResolvedArcadeRegions { regions })
}

fn validate_copy_sources(
    plan: &ArcadeRegionAssemblyPlan,
    sources: &BTreeMap<&str, &[u8]>,
) -> Result<(), String> {
    for region in &plan.regions {
        for copy in &region.copies {
            let source = sources.get(copy.source_rom_id.as_str()).ok_or_else(|| {
                format!(
                    "Arcade region {} references unresolved ROM role {}",
                    region.id, copy.source_rom_id
                )
            })?;
            let source_end = copy
                .source_offset
                .checked_add(copy.length)
                .ok_or_else(|| copy_range_error(region, "source"))?;
            if source_end > source.len() as u64 {
                return Err(format!(
                    "Arcade region {} copy exceeds ROM role {}",
                    region.id, copy.source_rom_id
                ));
            }
        }
    }
    Ok(())
}

fn copy_segment<F>(
    region: &ArcadeRegionPlan,
    copy: &ArcadeRegionCopySegment,
    source: &[u8],
    destination: &mut [u8],
    should_cancel: &mut F,
) -> Result<(), String>
where
    F: FnMut() -> bool,
{
    let source_start = usize::try_from(copy.source_offset)
        .map_err(|_| copy_platform_error(region, "source offset"))?;
    let destination_start = usize::try_from(copy.destination_offset)
        .map_err(|_| copy_platform_error(region, "destination offset"))?;
    let length = usize::try_from(copy.length).map_err(|_| copy_platform_error(region, "length"))?;
    let source_end = source_start
        .checked_add(length)
        .ok_or_else(|| copy_range_error(region, "source"))?;
    let destination_end = destination_start
        .checked_add(length)
        .ok_or_else(|| copy_range_error(region, "destination"))?;
    let source = source.get(source_start..source_end).ok_or_else(|| {
        format!(
            "Arcade region {} copy exceeds ROM role {}",
            region.id, copy.source_rom_id
        )
    })?;
    let destination = destination
        .get_mut(destination_start..destination_end)
        .ok_or_else(|| copy_range_error(region, "destination"))?;

    for offset in (0..length).step_by(COPY_CANCELLATION_GRANULARITY) {
        if should_cancel() {
            return Err("Arcade region assembly was cancelled".to_string());
        }
        let end = (offset + COPY_CANCELLATION_GRANULARITY).min(length);
        destination[offset..end].copy_from_slice(&source[offset..end]);
    }
    Ok(())
}

fn validate_limits(limits: ArcadeRegionAssemblyLimits) -> Result<(), String> {
    if limits.max_regions == 0
        || limits.max_copy_segments == 0
        || limits.max_region_bytes == 0
        || limits.max_total_bytes == 0
    {
        return Err(
            "Arcade region assembly region, segment, and byte limits must be non-zero".to_string(),
        );
    }
    if limits.max_regions > MAX_REGION_ASSEMBLY_REGIONS
        || limits.max_copy_segments > MAX_REGION_COPY_SEGMENTS
        || limits.max_region_bytes > MAX_REGION_ASSEMBLY_REGION_BYTES
        || limits.max_total_bytes > MAX_REGION_ASSEMBLY_TOTAL_BYTES
    {
        return Err("Arcade region assembly limits exceed the hard safety caps".to_string());
    }
    Ok(())
}

fn validate_region(region: &ArcadeRegionPlan) -> Result<(), String> {
    if region.copies.is_empty() {
        return Err(format!(
            "Arcade region {} must declare at least one copy segment",
            region.id
        ));
    }

    let mut destination_ranges = Vec::with_capacity(region.copies.len());
    for copy in &region.copies {
        validate_identifier(&copy.source_rom_id, "region copy source ROM")?;
        if copy.length == 0 {
            return Err(format!(
                "Arcade region {} copy length must be non-zero",
                region.id
            ));
        }
        copy.source_offset
            .checked_add(copy.length)
            .ok_or_else(|| copy_range_error(region, "source"))?;
        let destination_end = copy
            .destination_offset
            .checked_add(copy.length)
            .ok_or_else(|| copy_range_error(region, "destination"))?;
        if destination_end > region.size {
            return Err(format!(
                "Arcade region {} copy exceeds destination region",
                region.id
            ));
        }
        destination_ranges.push((copy.destination_offset, destination_end));
    }

    destination_ranges.sort_unstable();
    let mut expected_start = 0_u64;
    for (start, end) in destination_ranges {
        if start < expected_start {
            return Err(format!(
                "Arcade region {} has overlapping copy segments",
                region.id
            ));
        }
        if start > expected_start {
            return Err(format!(
                "Arcade region {} does not cover destination byte {}",
                region.id, expected_start
            ));
        }
        expected_start = end;
    }
    if expected_start != region.size {
        return Err(format!(
            "Arcade region {} does not cover destination byte {}",
            region.id, expected_start
        ));
    }
    Ok(())
}

fn copy_platform_error(region: &ArcadeRegionPlan, field: &str) -> String {
    format!(
        "Arcade region {} copy {} does not fit this platform",
        region.id, field
    )
}

fn copy_range_error(region: &ArcadeRegionPlan, side: &str) -> String {
    format!("Arcade region {} copy {} range overflows", region.id, side)
}

fn digest_region<F>(bytes: &[u8], should_cancel: &mut F) -> Result<[u8; 32], String>
where
    F: FnMut() -> bool,
{
    let mut digest = Sha256::new();
    for chunk in bytes.chunks(COPY_CANCELLATION_GRANULARITY) {
        if should_cancel() {
            return Err("Arcade region assembly was cancelled".to_string());
        }
        digest.update(chunk);
    }
    Ok(digest.finalize().into())
}

fn hash_component(digest: &mut Sha256, value: &[u8]) {
    digest.update((value.len() as u64).to_le_bytes());
    digest.update(value);
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use sha2::{Digest, Sha256};

    use super::*;
    use crate::{ResolvedArcadeSet, ResolvedRom};

    #[test]
    fn complete_direct_copies_assemble_only_verified_rom_roles() {
        let plan = plan(
            vec![copy("program_a", 0, 0, 2), copy("program_b", 1, 2, 3)],
            5,
        );
        let assembled = assemble_regions(
            &set_with_roms(),
            &plan,
            ArcadeRegionAssemblyLimits::default(),
            || false,
        )
        .unwrap();

        assert_eq!(assembled.regions[0].id, "maincpu");
        assert_eq!(assembled.regions[0].bytes, b"ab567");
        let expected_sha256: [u8; 32] = Sha256::digest(b"ab567").into();
        assert_eq!(assembled.regions[0].sha256, expected_sha256);
    }

    #[test]
    fn plan_rejects_gaps_and_overlaps_before_assembly() {
        let gap = plan(
            vec![copy("program_a", 0, 0, 2), copy("program_b", 0, 3, 1)],
            4,
        );
        assert!(gap
            .validate(ArcadeRegionAssemblyLimits::default())
            .unwrap_err()
            .contains("does not cover destination byte 2"));

        let overlap = plan(
            vec![copy("program_a", 0, 0, 3), copy("program_b", 0, 2, 2)],
            4,
        );
        assert!(overlap
            .validate(ArcadeRegionAssemblyLimits::default())
            .unwrap_err()
            .contains("overlapping copy segments"));
    }

    #[test]
    fn assembly_rejects_unknown_roles_and_discards_cancelled_output() {
        let unknown = plan(vec![copy("missing", 0, 0, 2)], 2);
        assert!(assemble_regions(
            &set_with_roms(),
            &unknown,
            ArcadeRegionAssemblyLimits::default(),
            || false,
        )
        .unwrap_err()
        .contains("references unresolved ROM role"));

        let checks = Cell::new(0_u8);
        let error = assemble_regions(
            &set_with_roms(),
            &plan(vec![copy("program_a", 0, 0, 2)], 2),
            ArcadeRegionAssemblyLimits::default(),
            || {
                let next = checks.get() + 1;
                checks.set(next);
                next >= 4
            },
        )
        .unwrap_err();
        assert_eq!(error, "Arcade region assembly was cancelled");
    }

    #[test]
    fn assembly_rejects_source_range_before_creating_destination_regions() {
        let plan = plan(vec![copy("program_a", 3, 0, 2)], 2);

        let error = assemble_regions(
            &set_with_roms(),
            &plan,
            ArcadeRegionAssemblyLimits::default(),
            || false,
        )
        .unwrap_err();

        assert!(error.contains("exceeds ROM role program_a"), "{error}");
    }

    #[test]
    fn structurally_equivalent_plans_have_one_canonical_fingerprint() {
        let plan = ArcadeRegionAssemblyPlan {
            regions: vec![
                ArcadeRegionPlan {
                    id: "maincpu".to_string(),
                    size: 2,
                    copies: vec![copy("program_a", 0, 0, 2)],
                },
                ArcadeRegionPlan {
                    id: "soundcpu".to_string(),
                    size: 2,
                    copies: vec![copy("program_b", 0, 0, 2)],
                },
            ],
        };
        let reordered = ArcadeRegionAssemblyPlan {
            regions: plan.regions.iter().cloned().rev().collect(),
        };
        assert_eq!(plan.fingerprint_sha256(), reordered.fingerprint_sha256());
    }

    fn plan(copies: Vec<ArcadeRegionCopySegment>, size: u64) -> ArcadeRegionAssemblyPlan {
        ArcadeRegionAssemblyPlan {
            regions: vec![ArcadeRegionPlan {
                id: "maincpu".to_string(),
                size,
                copies,
            }],
        }
    }

    fn copy(
        source_rom_id: &str,
        source_offset: u64,
        destination_offset: u64,
        length: u64,
    ) -> ArcadeRegionCopySegment {
        ArcadeRegionCopySegment {
            source_rom_id: source_rom_id.to_string(),
            source_offset,
            destination_offset,
            length,
        }
    }

    fn set_with_roms() -> ResolvedArcadeSet {
        ResolvedArcadeSet {
            selected_set_id: "candidate".to_string(),
            board_id: "research_board".to_string(),
            roms: vec![
                resolved_rom("program_a", b"abcd"),
                resolved_rom("program_b", b"4567"),
            ],
            disks: Vec::new(),
            content_identity_sha256: [7; 32],
        }
    }

    fn resolved_rom(id: &str, bytes: &[u8]) -> ResolvedRom {
        ResolvedRom {
            id: id.to_string(),
            bytes: bytes.to_vec(),
            sha256: hex::encode(Sha256::digest(bytes)),
            crc32: 0,
            source_archive_id: "selected".to_string(),
            source_member_path: format!("{id}.bin"),
        }
    }
}
