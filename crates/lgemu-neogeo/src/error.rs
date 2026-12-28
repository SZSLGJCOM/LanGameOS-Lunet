use std::fmt;

use crate::NeoGeoMvsCartridgeRegion;

/// Failure while binding verified Arcade-set roles into one MVS cartridge.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NeoGeoMvsCartridgeError {
    InvalidManifest {
        reason: String,
    },
    MediaResolution {
        reason: String,
    },
    AssemblyCancelled,
    ResolvedBoardMismatch {
        expected: String,
        actual: String,
    },
    ResolvedSetMismatch {
        expected: String,
        actual: String,
    },
    ResolvedSetContainsDisks {
        count: usize,
    },
    DuplicateResolvedRomRole {
        role: String,
    },
    MissingResolvedRomRole {
        role: String,
    },
    UnexpectedResolvedRomRole {
        role: String,
    },
    SourceRangeOutOfBounds {
        region: NeoGeoMvsCartridgeRegion,
        source: String,
        source_offset: u64,
        length: u64,
        available: u64,
    },
    SourceRegionUnavailable {
        region: NeoGeoMvsCartridgeRegion,
        source_region: NeoGeoMvsCartridgeRegion,
    },
    SourceRegionUninitialized {
        region: NeoGeoMvsCartridgeRegion,
        source_region: NeoGeoMvsCartridgeRegion,
        offset: u64,
    },
    DestinationRangeOutOfBounds {
        region: NeoGeoMvsCartridgeRegion,
        destination_offset: u64,
        length: u64,
        region_size: u64,
    },
    DestinationOverlap {
        region: NeoGeoMvsCartridgeRegion,
        offset: u64,
    },
    RegionIncomplete {
        region: NeoGeoMvsCartridgeRegion,
        first_missing_offset: u64,
    },
    RegionAllocationFailed {
        region: NeoGeoMvsCartridgeRegion,
        bytes: u64,
    },
}

impl fmt::Display for NeoGeoMvsCartridgeError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidManifest { reason } => {
                write!(
                    formatter,
                    "invalid Neo Geo MVS cartridge manifest: {reason}"
                )
            }
            Self::MediaResolution { reason } => {
                write!(
                    formatter,
                    "resolving Neo Geo MVS cartridge media failed: {reason}"
                )
            }
            Self::AssemblyCancelled => {
                formatter.write_str("Neo Geo MVS cartridge assembly was cancelled")
            }
            Self::ResolvedBoardMismatch { expected, actual } => write!(
                formatter,
                "resolved Arcade board identity '{actual}' does not match Neo Geo MVS '{expected}'"
            ),
            Self::ResolvedSetMismatch { expected, actual } => write!(
                formatter,
                "resolved Arcade set identity '{actual}' does not match MVS cartridge set '{expected}'"
            ),
            Self::ResolvedSetContainsDisks { count } => write!(
                formatter,
                "Neo Geo MVS cartridge media cannot contain {count} resolved disk dependencies"
            ),
            Self::DuplicateResolvedRomRole { role } => {
                write!(
                    formatter,
                    "resolved Arcade set repeats MVS ROM role '{role}'"
                )
            }
            Self::MissingResolvedRomRole { role } => {
                write!(
                    formatter,
                    "resolved Arcade set is missing MVS ROM role '{role}'"
                )
            }
            Self::UnexpectedResolvedRomRole { role } => {
                write!(
                    formatter,
                    "resolved Arcade set exposes undeclared MVS ROM role '{role}'"
                )
            }
            Self::SourceRangeOutOfBounds {
                region,
                source,
                source_offset,
                length,
                available,
            } => write!(
                formatter,
                "MVS {} region reads {length:#x} bytes at {source_offset:#x} from {source}, whose available length is {available:#x}",
                region.as_str()
            ),
            Self::SourceRegionUnavailable {
                region,
                source_region,
            } => write!(
                formatter,
                "MVS {} region references unavailable earlier {} region",
                region.as_str(),
                source_region.as_str()
            ),
            Self::SourceRegionUninitialized {
                region,
                source_region,
                offset,
            } => write!(
                formatter,
                "MVS {} region copies uninitialized {} byte at {offset:#x}",
                region.as_str(),
                source_region.as_str()
            ),
            Self::DestinationRangeOutOfBounds {
                region,
                destination_offset,
                length,
                region_size,
            } => write!(
                formatter,
                "MVS {} region writes {length:#x} bytes at {destination_offset:#x}, outside its {region_size:#x}-byte manifest aperture",
                region.as_str()
            ),
            Self::DestinationOverlap { region, offset } => write!(
                formatter,
                "MVS {} region writes destination byte {offset:#x} more than once",
                region.as_str()
            ),
            Self::RegionIncomplete {
                region,
                first_missing_offset,
            } => write!(
                formatter,
                "MVS {} region leaves byte {first_missing_offset:#x} without an explicit load or fill",
                region.as_str()
            ),
            Self::RegionAllocationFailed { region, bytes } => write!(
                formatter,
                "could not allocate the {bytes:#x}-byte MVS {} region",
                region.as_str()
            ),
        }
    }
}

impl std::error::Error for NeoGeoMvsCartridgeError {}
