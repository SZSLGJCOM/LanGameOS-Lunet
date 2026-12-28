use std::collections::{BTreeMap, HashMap, HashSet};

use arcade_set_media::ResolvedArcadeSet;
use sha2::{Digest, Sha256};

use crate::{
    NEOGEO_MVS_RESEARCH_PLATFORM_ID, NeoGeoMvsCartridge, NeoGeoMvsCartridgeError,
    NeoGeoMvsCartridgeManifest, NeoGeoMvsCartridgeRegion, NeoGeoMvsCartridgeRegionImage,
    NeoGeoMvsCartridgeRegionPlan, NeoGeoMvsLoadByteOrder, NeoGeoMvsLoadTransform,
    NeoGeoMvsRegionLoad, NeoGeoMvsRegionLoadSource, cartridge::hash_component,
};

const ASSEMBLY_CANCELLATION_GRANULARITY: usize = 64 * 1024;

pub(crate) fn assemble_cartridge<F>(
    manifest: &NeoGeoMvsCartridgeManifest,
    resolved_set: ResolvedArcadeSet,
    mut should_cancel: F,
) -> Result<NeoGeoMvsCartridge, NeoGeoMvsCartridgeError>
where
    F: FnMut() -> bool,
{
    manifest.validate()?;
    if should_cancel() {
        return Err(NeoGeoMvsCartridgeError::AssemblyCancelled);
    }

    let ResolvedArcadeSet {
        selected_set_id,
        board_id,
        roms,
        disks,
        content_identity_sha256,
    } = resolved_set;
    if board_id != NEOGEO_MVS_RESEARCH_PLATFORM_ID {
        return Err(NeoGeoMvsCartridgeError::ResolvedBoardMismatch {
            expected: NEOGEO_MVS_RESEARCH_PLATFORM_ID.to_owned(),
            actual: board_id,
        });
    }
    if selected_set_id != manifest.selected_set_id() {
        return Err(NeoGeoMvsCartridgeError::ResolvedSetMismatch {
            expected: manifest.selected_set_id().to_owned(),
            actual: selected_set_id,
        });
    }
    if !disks.is_empty() {
        return Err(NeoGeoMvsCartridgeError::ResolvedSetContainsDisks { count: disks.len() });
    }

    let expected_roles = manifest
        .set_manifest
        .roms
        .iter()
        .map(|requirement| requirement.id.as_str())
        .collect::<HashSet<_>>();
    let mut sources = HashMap::with_capacity(roms.len());
    for rom in roms {
        if !expected_roles.contains(rom.id.as_str()) {
            return Err(NeoGeoMvsCartridgeError::UnexpectedResolvedRomRole { role: rom.id });
        }
        if sources.insert(rom.id.clone(), rom.bytes).is_some() {
            return Err(NeoGeoMvsCartridgeError::DuplicateResolvedRomRole { role: rom.id });
        }
    }
    for expected_role in expected_roles {
        if !sources.contains_key(expected_role) {
            return Err(NeoGeoMvsCartridgeError::MissingResolvedRomRole {
                role: expected_role.to_owned(),
            });
        }
    }

    let plans = manifest
        .regions
        .iter()
        .map(|plan| (plan.region, plan))
        .collect::<BTreeMap<_, _>>();
    let mut regions = BTreeMap::new();
    for region in NeoGeoMvsCartridgeRegion::ALL {
        let Some(plan) = plans.get(&region).copied() else {
            continue;
        };
        if should_cancel() {
            return Err(NeoGeoMvsCartridgeError::AssemblyCancelled);
        }
        let image = assemble_region(plan, &sources, &regions, &mut should_cancel)?;
        regions.insert(region, image);
    }

    if should_cancel() {
        return Err(NeoGeoMvsCartridgeError::AssemblyCancelled);
    }
    let assembly_fingerprint_sha256 = manifest.fingerprint_sha256();
    let cartridge_identity_sha256 = cartridge_identity(
        manifest.selected_set_id(),
        content_identity_sha256,
        assembly_fingerprint_sha256,
        &regions,
    );
    Ok(NeoGeoMvsCartridge::new(
        manifest.selected_set_id().to_owned(),
        content_identity_sha256,
        assembly_fingerprint_sha256,
        cartridge_identity_sha256,
        regions,
    ))
}

fn assemble_region<F>(
    plan: &NeoGeoMvsCartridgeRegionPlan,
    sources: &HashMap<String, Vec<u8>>,
    completed_regions: &BTreeMap<NeoGeoMvsCartridgeRegion, NeoGeoMvsCartridgeRegionImage>,
    should_cancel: &mut F,
) -> Result<NeoGeoMvsCartridgeRegionImage, NeoGeoMvsCartridgeError>
where
    F: FnMut() -> bool,
{
    let mut output = RegionBuffer::new(plan.region, plan.size)?;
    for load in &plan.loads {
        if should_cancel() {
            return Err(NeoGeoMvsCartridgeError::AssemblyCancelled);
        }
        match &load.source {
            NeoGeoMvsRegionLoadSource::RomRole { id } => {
                let source = sources.get(id).ok_or_else(|| {
                    NeoGeoMvsCartridgeError::MissingResolvedRomRole { role: id.clone() }
                })?;
                output.apply_source(source, format!("ROM role '{id}'"), load, should_cancel)?;
            }
            NeoGeoMvsRegionLoadSource::Region { region } if *region == plan.region => {
                let source = output.copy_initialized_source(load)?;
                output.apply_source(
                    &source,
                    format!("{} region", region.as_str()),
                    load,
                    should_cancel,
                )?;
            }
            NeoGeoMvsRegionLoadSource::Region { region } => {
                let source = completed_regions.get(region).ok_or(
                    NeoGeoMvsCartridgeError::SourceRegionUnavailable {
                        region: plan.region,
                        source_region: *region,
                    },
                )?;
                output.apply_source(
                    source.bytes(),
                    format!("{} region", region.as_str()),
                    load,
                    should_cancel,
                )?;
            }
            NeoGeoMvsRegionLoadSource::Fill { value } => {
                output.apply_fill(*value, load, should_cancel)?;
            }
        }
    }
    output.finish(should_cancel)
}

pub(crate) fn cartridge_identity(
    selected_set_id: &str,
    source_content_identity_sha256: [u8; 32],
    assembly_fingerprint_sha256: [u8; 32],
    regions: &BTreeMap<NeoGeoMvsCartridgeRegion, NeoGeoMvsCartridgeRegionImage>,
) -> [u8; 32] {
    let mut digest = Sha256::new();
    digest.update(b"langameos.neogeo-mvs.cartridge.v1\0");
    hash_component(&mut digest, selected_set_id.as_bytes());
    digest.update(source_content_identity_sha256);
    digest.update(assembly_fingerprint_sha256);
    for (region, image) in regions {
        digest.update(b"region\0");
        hash_component(&mut digest, region.as_str().as_bytes());
        digest.update((image.len() as u64).to_le_bytes());
        digest.update(image.sha256());
    }
    digest.finalize().into()
}

struct RegionBuffer {
    region: NeoGeoMvsCartridgeRegion,
    bytes: Vec<u8>,
    written: Vec<bool>,
}

impl RegionBuffer {
    fn new(region: NeoGeoMvsCartridgeRegion, size: u64) -> Result<Self, NeoGeoMvsCartridgeError> {
        let byte_len =
            usize::try_from(size).map_err(|_| NeoGeoMvsCartridgeError::RegionAllocationFailed {
                region,
                bytes: size,
            })?;
        let mut bytes = Vec::new();
        bytes.try_reserve_exact(byte_len).map_err(|_| {
            NeoGeoMvsCartridgeError::RegionAllocationFailed {
                region,
                bytes: size,
            }
        })?;
        bytes.resize(byte_len, 0);
        let mut written = Vec::new();
        written.try_reserve_exact(byte_len).map_err(|_| {
            NeoGeoMvsCartridgeError::RegionAllocationFailed {
                region,
                bytes: size,
            }
        })?;
        written.resize(byte_len, false);
        Ok(Self {
            region,
            bytes,
            written,
        })
    }

    fn apply_source<F>(
        &mut self,
        source: &[u8],
        source_label: String,
        load: &NeoGeoMvsRegionLoad,
        should_cancel: &mut F,
    ) -> Result<(), NeoGeoMvsCartridgeError>
    where
        F: FnMut() -> bool,
    {
        let source = source_slice(
            self.region,
            &source_label,
            source,
            load.source_offset,
            load.length,
        )?;
        let (destination, _) = self.destination_span(load)?;
        match load.transform {
            NeoGeoMvsLoadTransform::Direct => {
                for (index, value) in source.iter().copied().enumerate() {
                    self.check_cancel(index, should_cancel)?;
                    self.write_byte(destination + index, value)?;
                }
            }
            NeoGeoMvsLoadTransform::WordSwap16 => {
                let (words, remainder) = source.as_chunks::<2>();
                debug_assert!(remainder.is_empty());
                for (index, bytes) in words.iter().enumerate() {
                    self.check_cancel(index.saturating_mul(2), should_cancel)?;
                    let destination = destination + index.saturating_mul(2);
                    self.write_byte(destination, bytes[1])?;
                    self.write_byte(destination + 1, bytes[0])?;
                }
            }
            NeoGeoMvsLoadTransform::Interleave {
                unit_bytes,
                stride_bytes,
                byte_order,
            } => {
                let unit = usize::from(unit_bytes);
                let stride = usize::from(stride_bytes);
                for (index, bytes) in source.chunks_exact(unit).enumerate() {
                    self.check_cancel(index.saturating_mul(unit), should_cancel)?;
                    let destination = destination
                        .checked_add(index.checked_mul(stride).ok_or_else(|| {
                            self.destination_error(load.destination_offset, load.length)
                        })?)
                        .ok_or_else(|| {
                            self.destination_error(load.destination_offset, load.length)
                        })?;
                    match byte_order {
                        NeoGeoMvsLoadByteOrder::Native => {
                            for (lane, value) in bytes.iter().copied().enumerate() {
                                self.write_byte(destination + lane, value)?;
                            }
                        }
                        NeoGeoMvsLoadByteOrder::Swap16 => {
                            self.write_byte(destination, bytes[1])?;
                            self.write_byte(destination + 1, bytes[0])?;
                        }
                    }
                }
            }
        }
        Ok(())
    }

    fn apply_fill<F>(
        &mut self,
        value: u8,
        load: &NeoGeoMvsRegionLoad,
        should_cancel: &mut F,
    ) -> Result<(), NeoGeoMvsCartridgeError>
    where
        F: FnMut() -> bool,
    {
        let (destination, _) = self.destination_span(load)?;
        let length = usize::try_from(load.length)
            .map_err(|_| self.destination_error(load.destination_offset, load.length))?;
        for index in 0..length {
            self.check_cancel(index, should_cancel)?;
            self.write_byte(destination + index, value)?;
        }
        Ok(())
    }

    fn copy_initialized_source(
        &self,
        load: &NeoGeoMvsRegionLoad,
    ) -> Result<Vec<u8>, NeoGeoMvsCartridgeError> {
        let range = source_range(
            self.region,
            format!("{} region", self.region.as_str()),
            &self.bytes,
            load.source_offset,
            load.length,
        )?;
        if let Some(relative_offset) = self.written[range.clone()]
            .iter()
            .position(|written| !*written)
        {
            return Err(NeoGeoMvsCartridgeError::SourceRegionUninitialized {
                region: self.region,
                source_region: self.region,
                offset: load.source_offset + relative_offset as u64,
            });
        }
        Ok(self.bytes[range].to_vec())
    }

    fn destination_span(
        &self,
        load: &NeoGeoMvsRegionLoad,
    ) -> Result<(usize, usize), NeoGeoMvsCartridgeError> {
        let span = match load.transform {
            NeoGeoMvsLoadTransform::Direct | NeoGeoMvsLoadTransform::WordSwap16 => load.length,
            NeoGeoMvsLoadTransform::Interleave {
                unit_bytes,
                stride_bytes,
                ..
            } => {
                let unit_count = load.length / u64::from(unit_bytes);
                let last_unit_offset = unit_count
                    .checked_sub(1)
                    .and_then(|count| count.checked_mul(u64::from(stride_bytes)))
                    .ok_or_else(|| self.destination_error(load.destination_offset, load.length))?;
                last_unit_offset
                    .checked_add(u64::from(unit_bytes))
                    .ok_or_else(|| self.destination_error(load.destination_offset, load.length))?
            }
        };
        let end = load
            .destination_offset
            .checked_add(span)
            .ok_or_else(|| self.destination_error(load.destination_offset, span))?;
        if end > self.bytes.len() as u64 {
            return Err(self.destination_error(load.destination_offset, span));
        }
        let destination = usize::try_from(load.destination_offset)
            .map_err(|_| self.destination_error(load.destination_offset, span))?;
        let end = usize::try_from(end)
            .map_err(|_| self.destination_error(load.destination_offset, span))?;
        Ok((destination, end))
    }

    fn write_byte(&mut self, destination: usize, value: u8) -> Result<(), NeoGeoMvsCartridgeError> {
        let Some(written) = self.written.get_mut(destination) else {
            return Err(self.destination_error(destination as u64, 1));
        };
        if *written {
            return Err(NeoGeoMvsCartridgeError::DestinationOverlap {
                region: self.region,
                offset: destination as u64,
            });
        }
        let Some(slot) = self.bytes.get_mut(destination) else {
            return Err(self.destination_error(destination as u64, 1));
        };
        *slot = value;
        *written = true;
        Ok(())
    }

    fn finish<F>(
        self,
        should_cancel: &mut F,
    ) -> Result<NeoGeoMvsCartridgeRegionImage, NeoGeoMvsCartridgeError>
    where
        F: FnMut() -> bool,
    {
        if let Some(offset) = self.written.iter().position(|written| !*written) {
            return Err(NeoGeoMvsCartridgeError::RegionIncomplete {
                region: self.region,
                first_missing_offset: offset as u64,
            });
        }
        let mut digest = Sha256::new();
        for chunk in self.bytes.chunks(ASSEMBLY_CANCELLATION_GRANULARITY) {
            if should_cancel() {
                return Err(NeoGeoMvsCartridgeError::AssemblyCancelled);
            }
            digest.update(chunk);
        }
        Ok(NeoGeoMvsCartridgeRegionImage::new(
            self.bytes.into_boxed_slice(),
            digest.finalize().into(),
        ))
    }

    fn check_cancel<F>(
        &self,
        index: usize,
        should_cancel: &mut F,
    ) -> Result<(), NeoGeoMvsCartridgeError>
    where
        F: FnMut() -> bool,
    {
        if index.is_multiple_of(ASSEMBLY_CANCELLATION_GRANULARITY) && should_cancel() {
            return Err(NeoGeoMvsCartridgeError::AssemblyCancelled);
        }
        Ok(())
    }

    fn destination_error(&self, destination_offset: u64, length: u64) -> NeoGeoMvsCartridgeError {
        NeoGeoMvsCartridgeError::DestinationRangeOutOfBounds {
            region: self.region,
            destination_offset,
            length,
            region_size: self.bytes.len() as u64,
        }
    }
}

fn source_slice<'a>(
    region: NeoGeoMvsCartridgeRegion,
    source_label: &str,
    source: &'a [u8],
    source_offset: u64,
    length: u64,
) -> Result<&'a [u8], NeoGeoMvsCartridgeError> {
    let range = source_range(region, source_label, source, source_offset, length)?;
    Ok(&source[range])
}

fn source_range(
    region: NeoGeoMvsCartridgeRegion,
    source_label: impl Into<String>,
    source: &[u8],
    source_offset: u64,
    length: u64,
) -> Result<std::ops::Range<usize>, NeoGeoMvsCartridgeError> {
    let source_label = source_label.into();
    let start = usize::try_from(source_offset).map_err(|_| {
        source_range_error(region, &source_label, source_offset, length, source.len())
    })?;
    let length_usize = usize::try_from(length).map_err(|_| {
        source_range_error(region, &source_label, source_offset, length, source.len())
    })?;
    let end = start.checked_add(length_usize).ok_or_else(|| {
        source_range_error(region, &source_label, source_offset, length, source.len())
    })?;
    if end > source.len() {
        return Err(source_range_error(
            region,
            &source_label,
            source_offset,
            length,
            source.len(),
        ));
    }
    Ok(start..end)
}

fn source_range_error(
    region: NeoGeoMvsCartridgeRegion,
    source: &str,
    source_offset: u64,
    length: u64,
    available: usize,
) -> NeoGeoMvsCartridgeError {
    NeoGeoMvsCartridgeError::SourceRangeOutOfBounds {
        region,
        source: source.to_owned(),
        source_offset,
        length,
        available: available as u64,
    }
}
