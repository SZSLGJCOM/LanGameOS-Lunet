//! Board-owned CPS-2 ROM-region assembly.
//!
//! The candidate-media parser proves which immutable ZIP snapshot was selected. This module
//! applies an explicit, independently reviewed placement manifest to that snapshot. It does not
//! infer a board layout from filenames and never reopens a filesystem path.

use crate::Cps2Media;
use crate::profile::Cps2RequiredRegions;
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::io::{Cursor, Read};
use std::sync::Arc;
use zip::ZipArchive;

pub const CPS2_REGION_CONTRACT_ID: &str = "langameos.cps2.regions.v2";
/// Versioned research-media identity domain for the assembled main-CPU data
/// and opcode views. Version 3 preserves `WordSwap16` bytes in the data view;
/// there is intentionally no compatibility adapter for the former v2 view.
pub const CPS2_MAIN_CPU_VIEW_CONTRACT_ID: &str = "langameos.cps2.main-cpu-views.v3";
pub const CPS2_MAX_MAIN_CPU_BYTES: usize = 4 * 1024 * 1024;
pub const CPS2_MAX_GRAPHICS_BYTES: usize = 64 * 1024 * 1024;
pub const CPS2_MAX_AUDIO_CPU_BYTES: usize = 512 * 1024;
pub const CPS2_MAX_QSOUND_SAMPLE_BYTES: usize = 16 * 1024 * 1024;
pub const CPS2_MAX_MANIFEST_MEMBERS: usize = 128;
pub const CPS2_MAX_LOADS_PER_MEMBER: usize = 16;

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum Cps2Region {
    MainCpu,
    Graphics,
    AudioCpu,
    QSoundSamples,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Cps2RegionRange {
    start: usize,
    bytes: usize,
}

impl Cps2RegionRange {
    pub fn new(start: usize, bytes: usize) -> Result<Self, String> {
        if bytes == 0 || start.checked_add(bytes).is_none() {
            return Err("CPS-2 required region range must be non-empty and bounded".to_owned());
        }
        Ok(Self { start, bytes })
    }

    pub const fn start(self) -> usize {
        self.start
    }

    pub const fn bytes(self) -> usize {
        self.bytes
    }

    pub const fn end(self) -> usize {
        self.start + self.bytes
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Cps2RegionCoverage {
    /// Every byte in the declared region must be supplied exactly once.
    Complete,
    /// Only these canonical, non-overlapping ranges may be populated. This represents real board
    /// address holes such as the CPS-2 Z80 bank window without treating undeclared bytes as ROM.
    ExactRanges(Vec<Cps2RegionRange>),
}

/// How the main CPU program must be presented on the 68000 instruction bus.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Cps2ProgramProtection {
    /// Original CPS-2 program: data stays raw while opcode fetches require the selected board key.
    EncryptedOpcodes,
    /// Explicitly reviewed decrypted/Phoenix-style program image. This must never be inferred from
    /// a filename or from the presence of a generic key entry.
    PlaintextOpcodes,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Cps2LoadTransform {
    /// Copy bytes without changing their order.
    Direct,
    /// Swap the two bytes of every 16-bit word while copying.
    WordSwap16,
    /// Copy each 16-bit source word and advance by `stride_bytes` in the destination.
    InterleaveWord16 { stride_bytes: u8 },
    /// Copy each source byte and advance by `stride_bytes` in the destination.
    ///
    /// CPS-2 SIMM boards use this for byte-addressed 64-bit graphics lanes and
    /// 16-bit QSound sample lanes.
    InterleaveByte { stride_bytes: u8 },
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Cps2RomLoad {
    pub source_offset: u64,
    pub length: u64,
    pub region: Cps2Region,
    pub destination_offset: u64,
    pub transform: Cps2LoadTransform,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Cps2RomMember {
    pub member_path: String,
    pub bytes: u64,
    pub sha256: [u8; 32],
    pub loads: Vec<Cps2RomLoad>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Cps2RegionSizes {
    pub main_cpu: usize,
    pub graphics: usize,
    pub audio_cpu: usize,
    pub qsound_samples: usize,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Cps2RegionManifest {
    pub contract: String,
    pub selected_set_id: String,
    pub program_protection: Cps2ProgramProtection,
    pub sizes: Cps2RegionSizes,
    pub members: Vec<Cps2RomMember>,
}

impl Cps2RegionManifest {
    pub fn validate(&self) -> Result<(), String> {
        if self.contract != CPS2_REGION_CONTRACT_ID {
            return Err("unsupported CPS-2 region contract".to_owned());
        }
        validate_set_id(&self.selected_set_id)?;
        validate_region_size(
            "main CPU",
            self.sizes.main_cpu,
            CPS2_MAX_MAIN_CPU_BYTES,
            true,
        )?;
        validate_region_size(
            "graphics",
            self.sizes.graphics,
            CPS2_MAX_GRAPHICS_BYTES,
            false,
        )?;
        validate_region_size(
            "audio CPU",
            self.sizes.audio_cpu,
            CPS2_MAX_AUDIO_CPU_BYTES,
            false,
        )?;
        validate_region_size(
            "QSound samples",
            self.sizes.qsound_samples,
            CPS2_MAX_QSOUND_SAMPLE_BYTES,
            false,
        )?;
        if self.members.is_empty() || self.members.len() > CPS2_MAX_MANIFEST_MEMBERS {
            return Err(format!(
                "CPS-2 region manifest must contain 1-{CPS2_MAX_MANIFEST_MEMBERS} members"
            ));
        }

        let mut paths = HashSet::with_capacity(self.members.len());
        for member in &self.members {
            validate_member_path(&member.member_path)?;
            let normalized = normalize_member_path(&member.member_path);
            if !paths.insert(normalized) {
                return Err(format!(
                    "CPS-2 region manifest repeats member {}",
                    member.member_path
                ));
            }
            if member.bytes == 0 || member.bytes > 64 * 1024 * 1024 {
                return Err(format!(
                    "CPS-2 member {} has an invalid declared size",
                    member.member_path
                ));
            }
            if member.loads.is_empty() || member.loads.len() > CPS2_MAX_LOADS_PER_MEMBER {
                return Err(format!(
                    "CPS-2 member {} must declare 1-{CPS2_MAX_LOADS_PER_MEMBER} loads",
                    member.member_path
                ));
            }
            for load in &member.loads {
                validate_load(member, load, self.sizes)?;
            }
        }
        Ok(())
    }
}

#[derive(Clone, Debug)]
pub struct Cps2BoardMedia {
    pub(crate) selected_set_id: String,
    pub(crate) program_protection: Cps2ProgramProtection,
    /// Raw bytes visible to ordinary 68000 data reads and exception-vector reads.
    pub(crate) main_cpu_data: Arc<[u8]>,
    /// Bytes visible to reset-vector and instruction-stream reads. Public media assembly never
    /// creates this view: it is available only through the crate-controlled fixture boundary.
    pub(crate) main_cpu_opcodes: Option<Arc<[u8]>>,
    pub(crate) graphics: Arc<[u8]>,
    pub(crate) audio_cpu: Arc<[u8]>,
    pub(crate) qsound_samples: Arc<[u8]>,
    pub(crate) identity_sha256: [u8; 32],
}

impl Cps2BoardMedia {
    /// Assembles physical research media only. It never grants an instruction-stream view, even
    /// when a caller labels a manifest `PlaintextOpcodes`; that view is crate-controlled and
    /// limited to self-authored fixture evidence.
    pub fn assemble(media: &Cps2Media, manifest: &Cps2RegionManifest) -> Result<Self, String> {
        Self::assemble_internal(media, manifest, None)
    }

    pub(crate) fn assemble_approved(
        media: &Cps2Media,
        manifest: &Cps2RegionManifest,
        required_regions: &Cps2RequiredRegions,
    ) -> Result<Self, String> {
        Self::assemble_internal(media, manifest, Some(required_regions))
    }

    pub fn selected_set_id(&self) -> &str {
        &self.selected_set_id
    }

    pub const fn program_protection(&self) -> Cps2ProgramProtection {
        self.program_protection
    }

    /// Returns region byte counts without exposing raw ROM or key material.
    pub fn region_sizes(&self) -> Cps2RegionSizes {
        Cps2RegionSizes {
            main_cpu: self.main_cpu_data.len(),
            graphics: self.graphics.len(),
            audio_cpu: self.audio_cpu.len(),
            qsound_samples: self.qsound_samples.len(),
        }
    }

    /// Whether crate-controlled code has attached an opcode view.
    pub const fn has_opcode_view(&self) -> bool {
        self.main_cpu_opcodes.is_some()
    }

    pub const fn identity_sha256(&self) -> [u8; 32] {
        self.identity_sha256
    }

    fn assemble_internal(
        media: &Cps2Media,
        manifest: &Cps2RegionManifest,
        required_regions: Option<&Cps2RequiredRegions>,
    ) -> Result<Self, String> {
        manifest.validate()?;
        if manifest.selected_set_id != media.selected_set_id() {
            return Err(format!(
                "CPS-2 region manifest selects {}, but media selects {}",
                manifest.selected_set_id,
                media.selected_set_id()
            ));
        }

        let entries = read_required_members(media, manifest)?;
        let mut regions = MutableRegions::new(manifest.sizes);
        for member in &manifest.members {
            let normalized = normalize_member_path(&member.member_path);
            let bytes = entries.get(&normalized).ok_or_else(|| {
                format!("verified CPS-2 member {} disappeared", member.member_path)
            })?;
            for load in &member.loads {
                regions.apply(&member.member_path, bytes, load)?;
            }
        }
        if let Some(required) = required_regions {
            regions
                .main_cpu
                .require_coverage("main CPU", required.main_cpu().coverage())?;
            regions
                .graphics
                .require_coverage("graphics", required.graphics().coverage())?;
            regions
                .audio_cpu
                .require_coverage("audio CPU", required.audio_cpu().coverage())?;
            regions
                .qsound_samples
                .require_coverage("QSound samples", required.qsound_samples().coverage())?;
        } else {
            // A public manifest has no independently reviewed board aperture. Do not permit a
            // caller to turn an omitted executable byte into a zero-filled instruction by merely
            // declaring a larger main-CPU region.
            regions
                .main_cpu
                .require_fully_written("main CPU executable")?;
        }

        // The declared load transform is the complete physical-to-board
        // mapping. In particular, a `WordSwap16` program load must stay
        // swapped in the data view: exception vectors are data-bus reads and
        // therefore cannot be repaired by an opcode-only view later.
        let main_cpu_data: Arc<[u8]> = regions.main_cpu.bytes.into();
        // A region manifest describes physical bytes only. Treating a public manifest label as
        // an instruction-stream approval would let callers bypass the fixture/executable
        // boundary by relabelling arbitrary media as plaintext.
        let main_cpu_opcodes = None;
        let graphics: Arc<[u8]> = regions.graphics.bytes.into();
        let audio_cpu: Arc<[u8]> = regions.audio_cpu.bytes.into();
        let qsound_samples: Arc<[u8]> = regions.qsound_samples.bytes.into();
        let identity_sha256 = assembled_identity(
            media,
            manifest,
            &main_cpu_data,
            main_cpu_opcodes.as_deref(),
            &graphics,
            &audio_cpu,
            &qsound_samples,
        );
        Ok(Self {
            selected_set_id: manifest.selected_set_id.clone(),
            program_protection: manifest.program_protection,
            main_cpu_data,
            main_cpu_opcodes,
            graphics,
            audio_cpu,
            qsound_samples,
            identity_sha256,
        })
    }
}

struct RegionBuffer {
    bytes: Vec<u8>,
    written: Vec<bool>,
}

impl RegionBuffer {
    fn new(bytes: usize) -> Self {
        Self {
            bytes: vec![0; bytes],
            written: vec![false; bytes],
        }
    }

    fn write_byte(&mut self, offset: usize, value: u8, label: &str) -> Result<(), String> {
        let destination = self
            .bytes
            .get_mut(offset)
            .ok_or_else(|| format!("CPS-2 load for {label} exceeds its destination region"))?;
        let written = self
            .written
            .get_mut(offset)
            .ok_or_else(|| format!("CPS-2 load for {label} exceeds its written bitmap"))?;
        if *written {
            return Err(format!(
                "CPS-2 load for {label} overlaps destination byte {offset:#x}"
            ));
        }
        *destination = value;
        *written = true;
        Ok(())
    }

    fn require_fully_written(&self, label: &str) -> Result<(), String> {
        let Some(first_gap) = self.written.iter().position(|written| !written) else {
            return Ok(());
        };
        Err(format!(
            "CPS-2 {label} region contains an undeclared byte at {first_gap:#x}"
        ))
    }

    fn require_coverage(&self, label: &str, coverage: &Cps2RegionCoverage) -> Result<(), String> {
        match coverage {
            Cps2RegionCoverage::Complete => self.require_fully_written(label),
            Cps2RegionCoverage::ExactRanges(ranges) => {
                let mut range_index = 0usize;
                for (offset, written) in self.written.iter().copied().enumerate() {
                    while range_index < ranges.len() && offset >= ranges[range_index].end() {
                        range_index += 1;
                    }
                    let required = range_index < ranges.len()
                        && offset >= ranges[range_index].start()
                        && offset < ranges[range_index].end();
                    if required && !written {
                        return Err(format!(
                            "CPS-2 {label} region contains an undeclared required byte at {offset:#x}"
                        ));
                    }
                    if !required && written {
                        return Err(format!(
                            "CPS-2 {label} region writes outside approved coverage at {offset:#x}"
                        ));
                    }
                }
                Ok(())
            }
        }
    }
}

struct MutableRegions {
    main_cpu: RegionBuffer,
    graphics: RegionBuffer,
    audio_cpu: RegionBuffer,
    qsound_samples: RegionBuffer,
}

impl MutableRegions {
    fn new(sizes: Cps2RegionSizes) -> Self {
        Self {
            main_cpu: RegionBuffer::new(sizes.main_cpu),
            graphics: RegionBuffer::new(sizes.graphics),
            audio_cpu: RegionBuffer::new(sizes.audio_cpu),
            qsound_samples: RegionBuffer::new(sizes.qsound_samples),
        }
    }

    fn apply(
        &mut self,
        member_path: &str,
        member: &[u8],
        load: &Cps2RomLoad,
    ) -> Result<(), String> {
        let start = usize::try_from(load.source_offset)
            .map_err(|_| format!("CPS-2 source offset overflows for {member_path}"))?;
        let length = usize::try_from(load.length)
            .map_err(|_| format!("CPS-2 source length overflows for {member_path}"))?;
        let end = start
            .checked_add(length)
            .ok_or_else(|| format!("CPS-2 source range overflows for {member_path}"))?;
        let source = member
            .get(start..end)
            .ok_or_else(|| format!("CPS-2 source range exceeds {member_path}"))?;
        let destination_offset = usize::try_from(load.destination_offset)
            .map_err(|_| format!("CPS-2 destination offset overflows for {member_path}"))?;
        let destination = match load.region {
            Cps2Region::MainCpu => &mut self.main_cpu,
            Cps2Region::Graphics => &mut self.graphics,
            Cps2Region::AudioCpu => &mut self.audio_cpu,
            Cps2Region::QSoundSamples => &mut self.qsound_samples,
        };

        match load.transform {
            Cps2LoadTransform::Direct => {
                for (index, value) in source.iter().copied().enumerate() {
                    destination.write_byte(destination_offset + index, value, member_path)?;
                }
            }
            Cps2LoadTransform::WordSwap16 => {
                for (word, source) in source.as_chunks::<2>().0.iter().enumerate() {
                    let target = destination_offset + word * 2;
                    destination.write_byte(target, source[1], member_path)?;
                    destination.write_byte(target + 1, source[0], member_path)?;
                }
            }
            Cps2LoadTransform::InterleaveWord16 { stride_bytes } => {
                let stride = usize::from(stride_bytes);
                for (word, source) in source.as_chunks::<2>().0.iter().enumerate() {
                    let target = destination_offset + word * stride;
                    destination.write_byte(target, source[0], member_path)?;
                    destination.write_byte(target + 1, source[1], member_path)?;
                }
            }
            Cps2LoadTransform::InterleaveByte { stride_bytes } => {
                let stride = usize::from(stride_bytes);
                for (index, value) in source.iter().copied().enumerate() {
                    let target = destination_offset + index * stride;
                    destination.write_byte(target, value, member_path)?;
                }
            }
        }
        Ok(())
    }
}

fn read_required_members(
    media: &Cps2Media,
    manifest: &Cps2RegionManifest,
) -> Result<HashMap<String, Vec<u8>>, String> {
    let mut requested = HashMap::with_capacity(manifest.members.len());
    for member in &manifest.members {
        requested.insert(normalize_member_path(&member.member_path), member);
    }

    let cursor = Cursor::new(media.archive_snapshot());
    let mut archive = ZipArchive::new(cursor)
        .map_err(|error| format!("verified CPS-2 snapshot is no longer a ZIP: {error}"))?;
    let mut resolved = HashMap::with_capacity(requested.len());
    for index in 0..archive.len() {
        let file = archive
            .by_index(index)
            .map_err(|error| format!("failed to inspect verified CPS-2 entry {index}: {error}"))?;
        if file.is_dir() {
            continue;
        }
        let normalized = normalize_member_path(file.name());
        let Some(spec) = requested.get(&normalized) else {
            continue;
        };
        if file.size() != spec.bytes {
            return Err(format!(
                "CPS-2 member {} is {} bytes; manifest declares {}",
                spec.member_path,
                file.size(),
                spec.bytes
            ));
        }
        let capacity = usize::try_from(spec.bytes)
            .map_err(|_| format!("CPS-2 member {} is too large", spec.member_path))?;
        let mut bytes = Vec::with_capacity(capacity);
        file.take(spec.bytes.saturating_add(1))
            .read_to_end(&mut bytes)
            .map_err(|error| {
                format!("failed to read CPS-2 member {}: {error}", spec.member_path)
            })?;
        if bytes.len() as u64 != spec.bytes {
            return Err(format!(
                "CPS-2 member {} extracted to {} bytes; expected {}",
                spec.member_path,
                bytes.len(),
                spec.bytes
            ));
        }
        let actual: [u8; 32] = Sha256::digest(&bytes).into();
        if actual != spec.sha256 {
            return Err(format!(
                "CPS-2 member {} SHA-256 does not match its region manifest",
                spec.member_path
            ));
        }
        if resolved.insert(normalized, bytes).is_some() {
            return Err(format!(
                "CPS-2 snapshot ambiguously repeats member {}",
                spec.member_path
            ));
        }
    }

    for member in &manifest.members {
        if !resolved.contains_key(&normalize_member_path(&member.member_path)) {
            return Err(format!(
                "CPS-2 snapshot is missing required member {}",
                member.member_path
            ));
        }
    }
    Ok(resolved)
}

fn validate_load(
    member: &Cps2RomMember,
    load: &Cps2RomLoad,
    sizes: Cps2RegionSizes,
) -> Result<(), String> {
    if load.length == 0 {
        return Err(format!(
            "CPS-2 member {} has an empty load",
            member.member_path
        ));
    }
    let source_end = load
        .source_offset
        .checked_add(load.length)
        .ok_or_else(|| format!("CPS-2 source range overflows for {}", member.member_path))?;
    if source_end > member.bytes {
        return Err(format!(
            "CPS-2 source range exceeds declared member {}",
            member.member_path
        ));
    }
    let region_bytes = region_size(sizes, load.region) as u64;
    let destination_end = match load.transform {
        Cps2LoadTransform::Direct => load.destination_offset.checked_add(load.length),
        Cps2LoadTransform::WordSwap16 => {
            if !load.length.is_multiple_of(2) || !load.destination_offset.is_multiple_of(2) {
                return Err(format!(
                    "CPS-2 16-bit load for {} is not word aligned",
                    member.member_path
                ));
            }
            load.destination_offset.checked_add(load.length)
        }
        Cps2LoadTransform::InterleaveWord16 { stride_bytes } => {
            let stride = u64::from(stride_bytes);
            if !load.length.is_multiple_of(2)
                || !load.destination_offset.is_multiple_of(2)
                || stride < 2
                || !stride.is_multiple_of(2)
            {
                return Err(format!(
                    "CPS-2 interleaved load for {} has invalid word geometry",
                    member.member_path
                ));
            }
            let words = load.length / 2;
            load.destination_offset
                .checked_add((words - 1).saturating_mul(stride))
                .and_then(|value| value.checked_add(2))
        }
        Cps2LoadTransform::InterleaveByte { stride_bytes } => {
            let stride = u64::from(stride_bytes);
            if stride == 0 {
                return Err(format!(
                    "CPS-2 byte-interleaved load for {} has a zero stride",
                    member.member_path
                ));
            }
            load.destination_offset
                .checked_add(
                    load.length
                        .checked_sub(1)
                        .and_then(|bytes| bytes.checked_mul(stride))
                        .ok_or_else(|| {
                            format!(
                                "CPS-2 byte-interleaved geometry overflows for {}",
                                member.member_path
                            )
                        })?,
                )
                .and_then(|value| value.checked_add(1))
        }
    }
    .ok_or_else(|| {
        format!(
            "CPS-2 destination range overflows for {}",
            member.member_path
        )
    })?;
    if destination_end > region_bytes {
        return Err(format!(
            "CPS-2 destination range exceeds {:?} for {}",
            load.region, member.member_path
        ));
    }
    Ok(())
}

fn region_size(sizes: Cps2RegionSizes, region: Cps2Region) -> usize {
    match region {
        Cps2Region::MainCpu => sizes.main_cpu,
        Cps2Region::Graphics => sizes.graphics,
        Cps2Region::AudioCpu => sizes.audio_cpu,
        Cps2Region::QSoundSamples => sizes.qsound_samples,
    }
}

fn validate_region_size(
    label: &str,
    actual: usize,
    limit: usize,
    required: bool,
) -> Result<(), String> {
    if actual > limit || (required && actual == 0) {
        return Err(format!(
            "CPS-2 {label} region size {actual} is outside the supported limit {limit}"
        ));
    }
    Ok(())
}

pub(crate) fn validate_set_id(value: &str) -> Result<(), String> {
    if value.is_empty()
        || value.len() > 64
        || !value.bytes().all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'_' | b'-')
        })
    {
        return Err("CPS-2 selected set identity is not canonical lowercase ASCII".to_owned());
    }
    Ok(())
}

fn validate_member_path(value: &str) -> Result<(), String> {
    if value.is_empty()
        || value.len() > 1_024
        || !value.is_ascii()
        || value.chars().any(char::is_control)
    {
        return Err("CPS-2 member path is empty, too long, or not printable ASCII".to_owned());
    }
    let normalized = value.replace('\\', "/");
    if normalized.starts_with('/')
        || normalized.contains(':')
        || normalized
            .split('/')
            .any(|component| component.is_empty() || component == "." || component == "..")
    {
        return Err(format!("CPS-2 member path is unsafe: {value}"));
    }
    Ok(())
}

fn normalize_member_path(value: &str) -> String {
    value.replace('\\', "/").to_ascii_lowercase()
}

fn assembled_identity(
    media: &Cps2Media,
    manifest: &Cps2RegionManifest,
    main_cpu_data: &[u8],
    main_cpu_opcodes: Option<&[u8]>,
    graphics: &[u8],
    audio_cpu: &[u8],
    qsound_samples: &[u8],
) -> [u8; 32] {
    let mut digest = Sha256::new();
    digest.update(CPS2_REGION_CONTRACT_ID.as_bytes());
    digest.update([0]);
    digest.update(media.identity().identity_sha256());
    digest.update((manifest.selected_set_id.len() as u64).to_le_bytes());
    digest.update(manifest.selected_set_id.as_bytes());
    digest.update([match manifest.program_protection {
        Cps2ProgramProtection::EncryptedOpcodes => 0,
        Cps2ProgramProtection::PlaintextOpcodes => 1,
    }]);
    digest.update(CPS2_MAIN_CPU_VIEW_CONTRACT_ID.as_bytes());
    digest.update([0]);
    digest.update((main_cpu_data.len() as u64).to_le_bytes());
    digest.update(Sha256::digest(main_cpu_data));
    match main_cpu_opcodes {
        Some(opcodes) => {
            digest.update([1]);
            digest.update((opcodes.len() as u64).to_le_bytes());
            digest.update(Sha256::digest(opcodes));
        }
        None => digest.update([0]),
    }
    for region in [graphics, audio_cpu, qsound_samples] {
        digest.update((region.len() as u64).to_le_bytes());
        digest.update(Sha256::digest(region));
    }
    digest.finalize().into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Cps2ContentManifest;
    use std::io::Write;
    use zip::write::SimpleFileOptions as FileOptions;

    #[test]
    fn public_manifest_assembly_preserves_main_cpu_word_swap_and_direct_data() {
        let archive = archive(&[
            ("game.key", &[0x5a; 20]),
            ("program.03", &[0x10, 0x11, 0x12, 0x13]),
            ("program.04", &[0x14, 0x15, 0x16, 0x17]),
            ("gfx.13m", &[0x20, 0x21, 0x22, 0x23]),
            ("sound.01", &[0x30, 0x31, 0x32, 0x33]),
        ]);
        let media = candidate_media("game", &archive);
        let manifest = Cps2RegionManifest {
            contract: CPS2_REGION_CONTRACT_ID.to_owned(),
            selected_set_id: "game".to_owned(),
            program_protection: Cps2ProgramProtection::PlaintextOpcodes,
            sizes: Cps2RegionSizes {
                main_cpu: 8,
                graphics: 10,
                audio_cpu: 8,
                qsound_samples: 0,
            },
            members: vec![
                member(
                    "program.03",
                    &[0x10, 0x11, 0x12, 0x13],
                    vec![load(
                        0,
                        4,
                        Cps2Region::MainCpu,
                        0,
                        Cps2LoadTransform::WordSwap16,
                    )],
                ),
                member(
                    "program.04",
                    &[0x14, 0x15, 0x16, 0x17],
                    vec![load(
                        0,
                        4,
                        Cps2Region::MainCpu,
                        4,
                        Cps2LoadTransform::Direct,
                    )],
                ),
                member(
                    "gfx.13m",
                    &[0x20, 0x21, 0x22, 0x23],
                    vec![load(
                        0,
                        4,
                        Cps2Region::Graphics,
                        0,
                        Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
                    )],
                ),
                member(
                    "sound.01",
                    &[0x30, 0x31, 0x32, 0x33],
                    vec![
                        load(0, 2, Cps2Region::AudioCpu, 0, Cps2LoadTransform::Direct),
                        load(2, 2, Cps2Region::AudioCpu, 6, Cps2LoadTransform::Direct),
                    ],
                ),
            ],
        };

        let board = Cps2BoardMedia::assemble(&media, &manifest).unwrap();

        assert_eq!(
            &*board.main_cpu_data,
            &[0x11, 0x10, 0x13, 0x12, 0x14, 0x15, 0x16, 0x17]
        );
        assert!(board.main_cpu_opcodes.is_none());
        assert_eq!(
            &*board.graphics,
            &[0x20, 0x21, 0, 0, 0, 0, 0, 0, 0x22, 0x23]
        );
        assert_eq!(&*board.audio_cpu, &[0x30, 0x31, 0, 0, 0, 0, 0x32, 0x33]);
        assert_ne!(board.identity_sha256, [0; 32]);
    }

    #[test]
    fn public_manifest_assembly_preserves_byte_interleave_lanes() {
        let archive = archive(&[
            ("game.key", &[0x5a; 20]),
            ("program.03", &[0x10]),
            ("gfx-lane-0.bin", &[0x20, 0x21]),
            ("gfx-lane-1.bin", &[0x30, 0x31]),
        ]);
        let media = candidate_media("game", &archive);
        let manifest = Cps2RegionManifest {
            contract: CPS2_REGION_CONTRACT_ID.to_owned(),
            selected_set_id: "game".to_owned(),
            program_protection: Cps2ProgramProtection::EncryptedOpcodes,
            sizes: Cps2RegionSizes {
                main_cpu: 1,
                graphics: 8,
                audio_cpu: 0,
                qsound_samples: 0,
            },
            members: vec![
                member(
                    "program.03",
                    &[0x10],
                    vec![load(
                        0,
                        1,
                        Cps2Region::MainCpu,
                        0,
                        Cps2LoadTransform::Direct,
                    )],
                ),
                member(
                    "gfx-lane-0.bin",
                    &[0x20, 0x21],
                    vec![load(
                        0,
                        2,
                        Cps2Region::Graphics,
                        0,
                        Cps2LoadTransform::InterleaveByte { stride_bytes: 4 },
                    )],
                ),
                member(
                    "gfx-lane-1.bin",
                    &[0x30, 0x31],
                    vec![load(
                        0,
                        2,
                        Cps2Region::Graphics,
                        1,
                        Cps2LoadTransform::InterleaveByte { stride_bytes: 4 },
                    )],
                ),
            ],
        };

        let board = Cps2BoardMedia::assemble(&media, &manifest).unwrap();

        assert_eq!(&*board.graphics, &[0x20, 0x30, 0, 0, 0x21, 0x31, 0, 0]);
    }

    #[test]
    fn main_cpu_view_v3_identity_distinguishes_word_swapped_and_direct_layouts() {
        let archive = archive(&[
            ("game.key", &[0x5a; 20]),
            ("program.03", &[0x10, 0x11, 0x12, 0x13]),
        ]);
        let media = candidate_media("game", &archive);
        let manifest = Cps2RegionManifest {
            contract: CPS2_REGION_CONTRACT_ID.to_owned(),
            selected_set_id: "game".to_owned(),
            program_protection: Cps2ProgramProtection::EncryptedOpcodes,
            sizes: Cps2RegionSizes {
                main_cpu: 4,
                graphics: 0,
                audio_cpu: 0,
                qsound_samples: 0,
            },
            members: vec![member(
                "program.03",
                &[0x10, 0x11, 0x12, 0x13],
                vec![load(
                    0,
                    4,
                    Cps2Region::MainCpu,
                    0,
                    Cps2LoadTransform::WordSwap16,
                )],
            )],
        };
        let mut direct_manifest = manifest.clone();
        direct_manifest.members[0].loads[0].transform = Cps2LoadTransform::Direct;

        let word_swapped = Cps2BoardMedia::assemble(&media, &manifest).unwrap();
        let direct = Cps2BoardMedia::assemble(&media, &direct_manifest).unwrap();

        assert_eq!(
            CPS2_MAIN_CPU_VIEW_CONTRACT_ID,
            "langameos.cps2.main-cpu-views.v3"
        );
        assert_eq!(&*word_swapped.main_cpu_data, &[0x11, 0x10, 0x13, 0x12]);
        assert_eq!(&*direct.main_cpu_data, &[0x10, 0x11, 0x12, 0x13]);
        assert_ne!(word_swapped.identity_sha256, direct.identity_sha256);
    }

    #[test]
    fn encrypted_manifest_keeps_executable_opcode_view_unavailable() {
        let archive = archive(&[("game.key", &[0x5a; 20]), ("program.03", &[1, 2, 3, 4])]);
        let media = candidate_media("game", &archive);
        let manifest = Cps2RegionManifest {
            contract: CPS2_REGION_CONTRACT_ID.to_owned(),
            selected_set_id: "game".to_owned(),
            program_protection: Cps2ProgramProtection::EncryptedOpcodes,
            sizes: Cps2RegionSizes {
                main_cpu: 4,
                graphics: 0,
                audio_cpu: 0,
                qsound_samples: 0,
            },
            members: vec![member(
                "program.03",
                &[1, 2, 3, 4],
                vec![load(
                    0,
                    4,
                    Cps2Region::MainCpu,
                    0,
                    Cps2LoadTransform::Direct,
                )],
            )],
        };

        let board = Cps2BoardMedia::assemble(&media, &manifest).unwrap();

        assert_eq!(&*board.main_cpu_data, &[1, 2, 3, 4]);
        assert!(board.main_cpu_opcodes.is_none());
    }

    #[test]
    fn assembled_identity_commits_to_opcode_view_availability_and_bytes() {
        let archive = archive(&[("game.key", &[0x5a; 20]), ("program.03", &[1, 2, 3, 4])]);
        let media = candidate_media("game", &archive);
        let manifest = Cps2RegionManifest {
            contract: CPS2_REGION_CONTRACT_ID.to_owned(),
            selected_set_id: "game".to_owned(),
            program_protection: Cps2ProgramProtection::PlaintextOpcodes,
            sizes: Cps2RegionSizes {
                main_cpu: 4,
                graphics: 0,
                audio_cpu: 0,
                qsound_samples: 0,
            },
            members: vec![member(
                "program.03",
                &[1, 2, 3, 4],
                vec![load(
                    0,
                    4,
                    Cps2Region::MainCpu,
                    0,
                    Cps2LoadTransform::Direct,
                )],
            )],
        };
        let data = [1, 2, 3, 4];
        let first_opcodes = [5, 6, 7, 8];
        let second_opcodes = [5, 6, 7, 9];

        let first = assembled_identity(
            &media,
            &manifest,
            &data,
            Some(&first_opcodes),
            &[],
            &[],
            &[],
        );
        let second = assembled_identity(
            &media,
            &manifest,
            &data,
            Some(&second_opcodes),
            &[],
            &[],
            &[],
        );
        let unavailable = assembled_identity(&media, &manifest, &data, None, &[], &[], &[]);

        assert_ne!(first, second);
        assert_ne!(first, unavailable);
    }

    #[test]
    fn overlapping_destination_loads_are_rejected() {
        let archive = archive(&[("game.key", &[0x5a; 20]), ("program.03", &[1, 2, 3, 4])]);
        let media = candidate_media("game", &archive);
        let manifest = Cps2RegionManifest {
            contract: CPS2_REGION_CONTRACT_ID.to_owned(),
            selected_set_id: "game".to_owned(),
            program_protection: Cps2ProgramProtection::PlaintextOpcodes,
            sizes: Cps2RegionSizes {
                main_cpu: 4,
                graphics: 0,
                audio_cpu: 0,
                qsound_samples: 0,
            },
            members: vec![member(
                "program.03",
                &[1, 2, 3, 4],
                vec![
                    load(0, 2, Cps2Region::MainCpu, 0, Cps2LoadTransform::Direct),
                    load(2, 2, Cps2Region::MainCpu, 1, Cps2LoadTransform::Direct),
                ],
            )],
        };

        let error = Cps2BoardMedia::assemble(&media, &manifest).unwrap_err();

        assert!(error.contains("overlaps"), "{error}");
    }

    #[test]
    fn executable_region_gaps_are_rejected_instead_of_becoming_zero_opcodes() {
        let archive = archive(&[("game.key", &[0x5a; 20]), ("program.03", &[1, 2])]);
        let media = candidate_media("game", &archive);
        let manifest = Cps2RegionManifest {
            contract: CPS2_REGION_CONTRACT_ID.to_owned(),
            selected_set_id: "game".to_owned(),
            program_protection: Cps2ProgramProtection::PlaintextOpcodes,
            sizes: Cps2RegionSizes {
                main_cpu: 4,
                graphics: 0,
                audio_cpu: 0,
                qsound_samples: 0,
            },
            members: vec![member(
                "program.03",
                &[1, 2],
                vec![load(
                    0,
                    2,
                    Cps2Region::MainCpu,
                    0,
                    Cps2LoadTransform::Direct,
                )],
            )],
        };

        let error = Cps2BoardMedia::assemble(&media, &manifest).unwrap_err();

        assert!(error.contains("undeclared byte at 0x2"), "{error}");
    }

    #[test]
    fn approved_main_cpu_aperture_allows_only_its_explicit_physical_coverage() {
        use crate::profile::Cps2RequiredRegion;

        let archive = archive(&[("game.key", &[0x5a; 20]), ("program.03", &[1, 2])]);
        let media = candidate_media("game", &archive);
        let manifest = Cps2RegionManifest {
            contract: CPS2_REGION_CONTRACT_ID.to_owned(),
            selected_set_id: "game".to_owned(),
            program_protection: Cps2ProgramProtection::EncryptedOpcodes,
            sizes: Cps2RegionSizes {
                main_cpu: 4,
                graphics: 0,
                audio_cpu: 0,
                qsound_samples: 0,
            },
            members: vec![member(
                "program.03",
                &[1, 2],
                vec![load(
                    0,
                    2,
                    Cps2Region::MainCpu,
                    0,
                    Cps2LoadTransform::Direct,
                )],
            )],
        };
        let required = Cps2RequiredRegions::new(
            Cps2RequiredRegion::exact_ranges(4, vec![Cps2RegionRange::new(0, 2).unwrap()]),
            Cps2RequiredRegion::complete(0),
            Cps2RequiredRegion::complete(0),
            Cps2RequiredRegion::complete(0),
        );

        let board = Cps2BoardMedia::assemble_approved(&media, &manifest, &required).unwrap();

        assert_eq!(&*board.main_cpu_data, &[1, 2, 0, 0]);
    }

    #[test]
    fn member_digest_and_selected_set_are_enforced() {
        let archive = archive(&[("game.key", &[0x5a; 20]), ("program.03", &[1, 2])]);
        let media = candidate_media("game", &archive);
        let mut manifest = Cps2RegionManifest {
            contract: CPS2_REGION_CONTRACT_ID.to_owned(),
            selected_set_id: "other".to_owned(),
            program_protection: Cps2ProgramProtection::PlaintextOpcodes,
            sizes: Cps2RegionSizes {
                main_cpu: 2,
                graphics: 0,
                audio_cpu: 0,
                qsound_samples: 0,
            },
            members: vec![member(
                "program.03",
                &[1, 2],
                vec![load(
                    0,
                    2,
                    Cps2Region::MainCpu,
                    0,
                    Cps2LoadTransform::Direct,
                )],
            )],
        };
        assert!(
            Cps2BoardMedia::assemble(&media, &manifest)
                .unwrap_err()
                .contains("media selects")
        );

        manifest.selected_set_id = "game".to_owned();
        manifest.members[0].sha256 = [0; 32];
        assert!(
            Cps2BoardMedia::assemble(&media, &manifest)
                .unwrap_err()
                .contains("SHA-256")
        );
    }

    #[test]
    fn exact_coverage_accepts_profiled_address_holes_and_rejects_other_writes() {
        let coverage = Cps2RegionCoverage::ExactRanges(vec![
            Cps2RegionRange::new(0, 2).unwrap(),
            Cps2RegionRange::new(4, 2).unwrap(),
        ]);
        let mut admitted = RegionBuffer::new(8);
        for offset in [0, 1, 4, 5] {
            admitted.write_byte(offset, 0x5a, "fixture").unwrap();
        }
        admitted.require_coverage("audio CPU", &coverage).unwrap();

        let mut outside = admitted;
        outside.write_byte(3, 0x5a, "fixture").unwrap();
        let error = outside
            .require_coverage("audio CPU", &coverage)
            .unwrap_err();
        assert!(
            error.contains("outside approved coverage at 0x3"),
            "{error}"
        );
    }

    fn archive(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
        for (name, bytes) in entries {
            writer.start_file(*name, FileOptions::default()).unwrap();
            writer.write_all(bytes).unwrap();
        }
        writer.finish().unwrap().into_inner()
    }

    fn candidate_media(selected_set_id: &str, archive: &[u8]) -> Cps2Media {
        let manifest = Cps2ContentManifest::new(
            selected_set_id,
            archive.len() as u64,
            Sha256::digest(archive).into(),
        )
        .unwrap();
        Cps2Media::parse_candidate_from_reader(Cursor::new(archive), &manifest).unwrap()
    }

    fn member(path: &str, bytes: &[u8], loads: Vec<Cps2RomLoad>) -> Cps2RomMember {
        Cps2RomMember {
            member_path: path.to_owned(),
            bytes: bytes.len() as u64,
            sha256: Sha256::digest(bytes).into(),
            loads,
        }
    }

    fn load(
        source_offset: u64,
        length: u64,
        region: Cps2Region,
        destination_offset: u64,
        transform: Cps2LoadTransform,
    ) -> Cps2RomLoad {
        Cps2RomLoad {
            source_offset,
            length,
            region,
            destination_offset,
            transform,
        }
    }
}
