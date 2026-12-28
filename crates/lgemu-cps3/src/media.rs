//! Explicit, path-preserving CPS-3 installed-media adaptation.
//!
//! This module consumes [`arcade_set_media::ResolvedArcadeSet`], whose archive members have
//! already been bounded and verified by the shared Arcade media layer. It intentionally requires
//! a caller-owned manifest for every boot-flash and SIMM lane. In particular, it never derives a
//! lane from a basename, a title, a CRC, a hash database, or an external driver table.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt;

use arcade_set_media::{ResolvedArcadeSet, ResolvedRom};

/// The only installed-media mode supported by this foundation.
///
/// A preinstalled image contains the caller-selected boot flash and SIMM chip contents already.
/// CD installation, SCSI, and CHD access are intentionally outside this type.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cps3InstallMode {
    Preinstalled,
}

/// An exact member identity within an explicitly named resolved Arcade archive.
///
/// `member_path` is deliberately retained verbatim. The caller must supply the full archive
/// path, including any directory prefix; this type never falls back to a filename-only lookup.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Cps3ArchiveMember {
    archive_id: String,
    member_path: String,
}

impl Cps3ArchiveMember {
    /// Creates a path-preserving archive member reference.
    pub fn new(
        archive_id: impl Into<String>,
        member_path: impl Into<String>,
    ) -> Result<Self, Cps3InstalledMediaError> {
        let archive_id = archive_id.into();
        let member_path = member_path.into();
        validate_archive_id(&archive_id)?;
        validate_member_path(&member_path)?;
        Ok(Self {
            archive_id,
            member_path,
        })
    }

    pub fn archive_id(&self) -> &str {
        &self.archive_id
    }

    pub fn member_path(&self) -> &str {
        &self.member_path
    }
}

impl fmt::Display for Cps3ArchiveMember {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}/{}", self.archive_id, self.member_path)
    }
}

/// The physical location of one explicitly declared CPS-3 SIMM lane.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Cps3SimmLocation {
    slot: u8,
    lane: u8,
}

impl Cps3SimmLocation {
    /// CPS-3 exposes seven SIMM slots with up to eight byte lanes per slot.
    pub fn new(slot: u8, lane: u8) -> Result<Self, Cps3InstalledMediaError> {
        if !(1..=7).contains(&slot) {
            return Err(Cps3InstalledMediaError::InvalidSimmSlot { slot });
        }
        if lane > 7 {
            return Err(Cps3InstalledMediaError::InvalidSimmLane { lane });
        }
        Ok(Self { slot, lane })
    }

    pub const fn slot(self) -> u8 {
        self.slot
    }

    pub const fn lane(self) -> u8 {
        self.lane
    }
}

impl fmt::Display for Cps3SimmLocation {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "SIMM {} lane {}", self.slot, self.lane)
    }
}

/// The physical identity of one CPS-3 SIMM connector.
///
/// A slot is distinct from an individual flash lane. Code that needs a complete program SIMM
/// must still select and validate every required lane explicitly.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Cps3SimmSlot {
    slot: u8,
}

impl Cps3SimmSlot {
    pub fn new(slot: u8) -> Result<Self, Cps3InstalledMediaError> {
        if !(1..=7).contains(&slot) {
            return Err(Cps3InstalledMediaError::InvalidSimmSlot { slot });
        }
        Ok(Self { slot })
    }

    pub const fn slot(self) -> u8 {
        self.slot
    }
}

impl fmt::Display for Cps3SimmSlot {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "SIMM {}", self.slot)
    }
}

/// One manifest binding from a physical SIMM location to an exact archive member.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cps3SimmLaneMember {
    location: Cps3SimmLocation,
    source: Cps3ArchiveMember,
}

impl Cps3SimmLaneMember {
    pub fn new(location: Cps3SimmLocation, source: Cps3ArchiveMember) -> Self {
        Self { location, source }
    }

    pub const fn location(&self) -> Cps3SimmLocation {
        self.location
    }

    pub fn source(&self) -> &Cps3ArchiveMember {
        &self.source
    }
}

/// A caller-owned declaration of a complete preinstalled CPS-3 media image.
///
/// The manifest is intentionally typed rather than inferred. A caller may discover candidates
/// outside this crate, but must choose every full member path and SIMM location explicitly before
/// calling [`Cps3InstalledMedia::from_resolved_set`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cps3InstalledMediaManifest {
    mode: Cps3InstallMode,
    boot_flash: Cps3ArchiveMember,
    simm_lanes: Vec<Cps3SimmLaneMember>,
}

impl Cps3InstalledMediaManifest {
    pub fn preinstalled(
        boot_flash: Cps3ArchiveMember,
        simm_lanes: Vec<Cps3SimmLaneMember>,
    ) -> Self {
        Self {
            mode: Cps3InstallMode::Preinstalled,
            boot_flash,
            simm_lanes,
        }
    }

    pub const fn mode(&self) -> Cps3InstallMode {
        self.mode
    }

    pub fn boot_flash(&self) -> &Cps3ArchiveMember {
        &self.boot_flash
    }

    pub fn simm_lanes(&self) -> &[Cps3SimmLaneMember] {
        &self.simm_lanes
    }

    fn validate(&self) -> Result<(), Cps3InstalledMediaError> {
        if self.simm_lanes.is_empty() {
            return Err(Cps3InstalledMediaError::NoSimmLanes);
        }

        let mut locations = HashSet::with_capacity(self.simm_lanes.len());
        let mut sources = HashSet::with_capacity(self.simm_lanes.len() + 1);
        sources.insert(self.boot_flash.clone());
        for lane in &self.simm_lanes {
            if !locations.insert(lane.location) {
                return Err(Cps3InstalledMediaError::DuplicateSimmLocation {
                    location: lane.location,
                });
            }
            if !sources.insert(lane.source.clone()) {
                return Err(Cps3InstalledMediaError::DuplicateMemberAssignment {
                    source: lane.source.clone(),
                });
            }
        }
        Ok(())
    }
}

/// A verified media member preserved for later CPS-3 board assembly.
///
/// This is storage only. A caller must not treat the bytes as a [`crate::Cps3ProgramImage`] until
/// a future security and board-mapping layer produces a valid executable view.
#[derive(Clone, PartialEq, Eq)]
pub struct Cps3InstalledMediaMember {
    source: Cps3ArchiveMember,
    bytes: Box<[u8]>,
    sha256: String,
    crc32: u32,
}

impl fmt::Debug for Cps3InstalledMediaMember {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Cps3InstalledMediaMember")
            .field("source", &self.source)
            .field("byte_len", &self.bytes.len())
            .field("contents", &"<redacted>")
            .field("identity", &"<redacted>")
            .finish()
    }
}

impl Cps3InstalledMediaMember {
    pub fn source(&self) -> &Cps3ArchiveMember {
        &self.source
    }

    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    pub fn sha256(&self) -> &str {
        &self.sha256
    }

    pub const fn crc32(&self) -> u32 {
        self.crc32
    }

    /// Transfers the verified storage bytes to a later, explicitly selected board stage.
    pub fn into_bytes(self) -> Box<[u8]> {
        self.bytes
    }
}

/// Explicit CPS-3 boot-flash and SIMM-lane storage assembled from a verified Arcade set.
#[derive(Clone, PartialEq, Eq)]
pub struct Cps3InstalledMedia {
    mode: Cps3InstallMode,
    content_identity_sha256: [u8; 32],
    boot_flash: Cps3InstalledMediaMember,
    simm_lanes: BTreeMap<Cps3SimmLocation, Cps3InstalledMediaMember>,
}

impl fmt::Debug for Cps3InstalledMedia {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Cps3InstalledMedia")
            .field("mode", &self.mode)
            .field("content_identity", &"<redacted>")
            .field("boot_flash", &self.boot_flash)
            .field("simm_lanes", &self.simm_lanes)
            .finish()
    }
}

impl Cps3InstalledMedia {
    /// Adapts one resolved Arcade set using a fully explicit preinstalled-media manifest.
    ///
    /// Every manifest reference must match exactly one resolved member by both archive identity
    /// and complete member path. Missing and duplicate candidates are rejected; a basename is
    /// never considered a match.
    pub fn from_resolved_set(
        resolved_set: ResolvedArcadeSet,
        manifest: &Cps3InstalledMediaManifest,
    ) -> Result<Self, Cps3InstalledMediaError> {
        manifest.validate()?;

        let ResolvedArcadeSet {
            roms,
            content_identity_sha256,
            ..
        } = resolved_set;
        let mut members = ResolvedMemberCatalog::from_roms(roms);
        let boot_flash = members.take_boot(manifest.boot_flash())?;

        let mut simm_lanes = BTreeMap::new();
        for lane in manifest.simm_lanes() {
            let media = members.take_simm(lane.location(), lane.source())?;
            simm_lanes.insert(lane.location(), media);
        }

        Ok(Self {
            mode: manifest.mode(),
            content_identity_sha256,
            boot_flash,
            simm_lanes,
        })
    }

    pub const fn mode(&self) -> Cps3InstallMode {
        self.mode
    }

    pub const fn content_identity_sha256(&self) -> &[u8; 32] {
        &self.content_identity_sha256
    }

    pub fn boot_flash(&self) -> &Cps3InstalledMediaMember {
        &self.boot_flash
    }

    pub fn simm_lane(&self, location: Cps3SimmLocation) -> Option<&Cps3InstalledMediaMember> {
        self.simm_lanes.get(&location)
    }

    pub fn simm_lanes(
        &self,
    ) -> impl ExactSizeIterator<Item = (Cps3SimmLocation, &Cps3InstalledMediaMember)> + '_ {
        self.simm_lanes
            .iter()
            .map(|(location, member)| (*location, member))
    }
}

#[derive(Debug, Default)]
struct ResolvedMemberCatalog {
    members: HashMap<Cps3ArchiveMember, Vec<ResolvedRom>>,
}

impl ResolvedMemberCatalog {
    fn from_roms(roms: Vec<ResolvedRom>) -> Self {
        let mut members = HashMap::with_capacity(roms.len());
        for rom in roms {
            let source = Cps3ArchiveMember {
                archive_id: rom.source_archive_id.clone(),
                member_path: rom.source_member_path.clone(),
            };
            members.entry(source).or_insert_with(Vec::new).push(rom);
        }
        Self { members }
    }

    fn take_boot(
        &mut self,
        source: &Cps3ArchiveMember,
    ) -> Result<Cps3InstalledMediaMember, Cps3InstalledMediaError> {
        self.take(source).map_err(|error| match error {
            TakeMemberError::Missing => Cps3InstalledMediaError::MissingBootMember {
                source: source.clone(),
            },
            TakeMemberError::Ambiguous { matches } => {
                Cps3InstalledMediaError::AmbiguousBootMember {
                    source: source.clone(),
                    matches,
                }
            }
        })
    }

    fn take_simm(
        &mut self,
        location: Cps3SimmLocation,
        source: &Cps3ArchiveMember,
    ) -> Result<Cps3InstalledMediaMember, Cps3InstalledMediaError> {
        self.take(source).map_err(|error| match error {
            TakeMemberError::Missing => Cps3InstalledMediaError::MissingSimmMember {
                location,
                source: source.clone(),
            },
            TakeMemberError::Ambiguous { matches } => {
                Cps3InstalledMediaError::AmbiguousSimmMember {
                    location,
                    source: source.clone(),
                    matches,
                }
            }
        })
    }

    fn take(
        &mut self,
        source: &Cps3ArchiveMember,
    ) -> Result<Cps3InstalledMediaMember, TakeMemberError> {
        let Some(matches) = self.members.remove(source) else {
            return Err(TakeMemberError::Missing);
        };
        let count = matches.len();
        if count != 1 {
            return Err(TakeMemberError::Ambiguous { matches: count });
        }
        let mut entries = matches.into_iter();
        let Some(rom) = entries.next() else {
            return Err(TakeMemberError::Missing);
        };
        Ok(Cps3InstalledMediaMember {
            source: source.clone(),
            bytes: rom.bytes.into_boxed_slice(),
            sha256: rom.sha256,
            crc32: rom.crc32,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TakeMemberError {
    Missing,
    Ambiguous { matches: usize },
}

/// Errors raised while binding explicit CPS-3 storage locations to resolved Arcade media.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Cps3InstalledMediaError {
    InvalidArchiveId {
        archive_id: String,
    },
    UnsafeMemberPath {
        member_path: String,
    },
    InvalidSimmSlot {
        slot: u8,
    },
    InvalidSimmLane {
        lane: u8,
    },
    NoSimmLanes,
    DuplicateSimmLocation {
        location: Cps3SimmLocation,
    },
    DuplicateMemberAssignment {
        source: Cps3ArchiveMember,
    },
    MissingBootMember {
        source: Cps3ArchiveMember,
    },
    AmbiguousBootMember {
        source: Cps3ArchiveMember,
        matches: usize,
    },
    MissingSimmMember {
        location: Cps3SimmLocation,
        source: Cps3ArchiveMember,
    },
    AmbiguousSimmMember {
        location: Cps3SimmLocation,
        source: Cps3ArchiveMember,
        matches: usize,
    },
}

impl fmt::Display for Cps3InstalledMediaError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidArchiveId { archive_id } => {
                write!(formatter, "CPS-3 archive identity is invalid: {archive_id}")
            }
            Self::UnsafeMemberPath { member_path } => {
                write!(
                    formatter,
                    "CPS-3 archive member path is unsafe: {member_path}"
                )
            }
            Self::InvalidSimmSlot { slot } => {
                write!(formatter, "CPS-3 SIMM slot {slot} is outside 1-7")
            }
            Self::InvalidSimmLane { lane } => {
                write!(formatter, "CPS-3 SIMM lane {lane} is outside 0-7")
            }
            Self::NoSimmLanes => {
                formatter.write_str("CPS-3 preinstalled media declares no SIMM lanes")
            }
            Self::DuplicateSimmLocation { location } => {
                write!(
                    formatter,
                    "CPS-3 manifest assigns {location} more than once"
                )
            }
            Self::DuplicateMemberAssignment { source } => {
                write!(
                    formatter,
                    "CPS-3 manifest assigns {source} to more than one device"
                )
            }
            Self::MissingBootMember { source } => {
                write!(formatter, "CPS-3 boot flash {source} was not resolved")
            }
            Self::AmbiguousBootMember { source, matches } => write!(
                formatter,
                "CPS-3 boot flash {source} resolved to {matches} members; refusing to choose"
            ),
            Self::MissingSimmMember { location, source } => {
                write!(
                    formatter,
                    "CPS-3 {location} source {source} was not resolved"
                )
            }
            Self::AmbiguousSimmMember {
                location,
                source,
                matches,
            } => write!(
                formatter,
                "CPS-3 {location} source {source} resolved to {matches} members; refusing to choose"
            ),
        }
    }
}

impl std::error::Error for Cps3InstalledMediaError {}

fn validate_archive_id(archive_id: &str) -> Result<(), Cps3InstalledMediaError> {
    if archive_id.is_empty()
        || archive_id.len() > 48
        || !archive_id
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_')
    {
        return Err(Cps3InstalledMediaError::InvalidArchiveId {
            archive_id: archive_id.to_owned(),
        });
    }
    Ok(())
}

fn validate_member_path(member_path: &str) -> Result<(), Cps3InstalledMediaError> {
    if member_path.is_empty() || member_path.chars().any(char::is_control) {
        return Err(Cps3InstalledMediaError::UnsafeMemberPath {
            member_path: member_path.to_owned(),
        });
    }
    let normalized = member_path.replace('\\', "/");
    if normalized.starts_with('/')
        || normalized.contains(':')
        || normalized
            .split('/')
            .any(|part| part.is_empty() || matches!(part, "." | ".."))
    {
        return Err(Cps3InstalledMediaError::UnsafeMemberPath {
            member_path: member_path.to_owned(),
        });
    }
    Ok(())
}
