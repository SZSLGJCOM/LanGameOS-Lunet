//! Explicit CPS-3 security opcode-view preparation.
//!
//! This module has no game identifier, filename inference, ROM database, or driver table. A
//! caller supplies a key and an exact profile that names the boot device and the physical lanes
//! for program SIMMs 1 and 2. The profile then derives a separate CPU program view while leaving
//! the immutable installed-media data view untouched.

use std::{fmt, sync::Arc};

use crate::{
    Cps3InstalledMedia, Cps3MemoryMapError, Cps3MemoryRegion, Cps3OpcodeImage, Cps3ProgramViews,
    Cps3ProgramViewsError, Cps3RawDataMapping, Cps3RawDataSource, Cps3SimmLocation, Cps3SimmSlot,
    memory::{AddressRange, mapped_range},
    program_flash::{CPS3_PROGRAM_FLASH_CHIP_BYTE_LEN, Cps3ProgramFlash, Cps3ProgramFlashError},
};

/// Canonical CPS-3 boot-flash mapping start.
pub const CPS3_BOOT_FLASH_BASE_ADDRESS: u32 = 0x0000_0000;
/// Physical byte width of the CPS-3 boot-ROM aperture.
///
/// The security-profile path admits boot media only inside this fixed ROM
/// aperture. Direct [`Cps3ProgramViews`] construction remains available for
/// deliberately synthetic research fixtures and is not a physical-media
/// admission path.
pub const CPS3_BOOT_FLASH_PHYSICAL_APERTURE_BYTES: usize = 0x0008_0000;
/// Canonical CPS-3 program SIMM 1 mapping start.
pub const CPS3_SIMM1_BASE_ADDRESS: u32 = 0x0600_0000;
/// Canonical CPS-3 program SIMM 2 mapping start.
pub const CPS3_SIMM2_BASE_ADDRESS: u32 = 0x0680_0000;

/// Caller-provided CPS-3 security material.
///
/// Its values deliberately have no implicit association with a title, archive, or ROM identity.
/// `Debug` redacts the material so incidental diagnostics do not print it.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Cps3SecurityKey {
    address_key: u32,
    transform_key: u32,
}

impl Cps3SecurityKey {
    pub const fn new(address_key: u32, transform_key: u32) -> Self {
        Self {
            address_key,
            transform_key,
        }
    }

    /// Produces the address-dependent XOR mask for one aligned big-endian dword.
    pub fn mask_for_dword(self, address: u32) -> Result<u32, Cps3SecurityError> {
        if address & 3 != 0 {
            return Err(Cps3SecurityError::UnalignedDwordAddress { address });
        }

        Ok(self.mask_for_aligned_dword(address))
    }

    pub(crate) fn mask_for_aligned_dword(self, address: u32) -> u32 {
        let keyed_address = address ^ self.address_key;
        let lower_address = keyed_address as u16;
        let upper_address = (keyed_address >> 16) as u16;
        let lower_key = self.transform_key as u16;
        let upper_key = (self.transform_key >> 16) as u16;

        let first = security_round(lower_address ^ u16::MAX, lower_key);
        let second = security_round(first ^ upper_address ^ u16::MAX, upper_key);
        let repeated_half = second ^ lower_address ^ lower_key;
        u32::from(repeated_half) | (u32::from(repeated_half) << 16)
    }
}

impl fmt::Debug for Cps3SecurityKey {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("Cps3SecurityKey { redacted: true }")
    }
}

/// One physical program device accepted by the bounded security stage.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cps3SecurityDevice {
    BootFlash,
    Simm1,
    Simm2,
}

impl Cps3SecurityDevice {
    pub const fn base_address(self) -> u32 {
        match self {
            Self::BootFlash => CPS3_BOOT_FLASH_BASE_ADDRESS,
            Self::Simm1 => CPS3_SIMM1_BASE_ADDRESS,
            Self::Simm2 => CPS3_SIMM2_BASE_ADDRESS,
        }
    }

    const fn simm_slot(self) -> Option<u8> {
        match self {
            Self::BootFlash => None,
            Self::Simm1 => Some(1),
            Self::Simm2 => Some(2),
        }
    }
}

impl fmt::Display for Cps3SecurityDevice {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::BootFlash => "boot flash",
            Self::Simm1 => "program SIMM 1",
            Self::Simm2 => "program SIMM 2",
        })
    }
}

/// The explicitly selected CPU program-view treatment for one physical program range.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cps3SecurityTransform {
    /// Apply the CPS-3 address-dependent XOR mask to each big-endian dword.
    AddressMaskXor,
    /// Mask instruction fetches like [`Self::AddressMaskXor`], but let ordinary CPU operand reads
    /// see the raw device bytes.
    ///
    /// This matches Second Impact, which runs from a "dead" security cart: MAME models it as
    /// `altEncryption = 1`, where opcode fetches use the masked copy while data reads through the
    /// program flash return raw bytes (for example the plain `CAP-3GA-1` ID at 0x067f_ffe0 that
    /// the BIOS compares before starting the game).
    AddressMaskXorOpcodesOnly,
    /// Expose the selected bytes to the CPU without a transform.
    ///
    /// This is never inferred from a title or media name; a caller must choose it explicitly.
    Raw,
}

/// One exact physical-device range in a caller-owned security profile.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cps3SecurityRange {
    device: Cps3SecurityDevice,
    base_address: u32,
    byte_len: usize,
    transform: Cps3SecurityTransform,
    range: AddressRange,
}

impl Cps3SecurityRange {
    /// Creates a dword-aligned range at the device's canonical main-CPU address.
    pub fn new(
        device: Cps3SecurityDevice,
        base_address: u32,
        byte_len: usize,
        transform: Cps3SecurityTransform,
    ) -> Result<Self, Cps3SecurityError> {
        let expected_base_address = device.base_address();
        if base_address != expected_base_address {
            return Err(Cps3SecurityError::NonCanonicalDeviceBase {
                device,
                base_address,
                expected_base_address,
            });
        }
        if byte_len == 0 {
            return Err(Cps3SecurityError::EmptyDeviceRange { device });
        }
        if !byte_len.is_multiple_of(4) {
            return Err(Cps3SecurityError::NonDwordDeviceRange { device, byte_len });
        }
        if device == Cps3SecurityDevice::BootFlash
            && byte_len > CPS3_BOOT_FLASH_PHYSICAL_APERTURE_BYTES
        {
            return Err(Cps3SecurityError::BootFlashRangeExceedsPhysicalAperture {
                byte_len,
                physical_aperture_bytes: CPS3_BOOT_FLASH_PHYSICAL_APERTURE_BYTES,
            });
        }

        let range =
            mapped_range(Cps3MemoryRegion::Program, base_address, byte_len).map_err(|reason| {
                Cps3SecurityError::InvalidDeviceRange {
                    device,
                    base_address,
                    byte_len,
                    reason,
                }
            })?;
        Ok(Self {
            device,
            base_address,
            byte_len,
            transform,
            range,
        })
    }

    pub const fn device(&self) -> Cps3SecurityDevice {
        self.device
    }

    pub const fn base_address(&self) -> u32 {
        self.base_address
    }

    pub const fn byte_len(&self) -> usize {
        self.byte_len
    }

    pub const fn transform(&self) -> Cps3SecurityTransform {
        self.transform
    }
}

/// An exact four-lane program-SIMM mapping in big-endian dword lane order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cps3SecuritySimmRange {
    range: Cps3SecurityRange,
    slot: Cps3SimmSlot,
    lanes: [Cps3SimmLocation; 4],
}

impl Cps3SecuritySimmRange {
    /// Binds a SIMM 1 or SIMM 2 range to explicit lane 0, 1, 2, and 3 sources.
    pub fn new(
        range: Cps3SecurityRange,
        lanes: [Cps3SimmLocation; 4],
    ) -> Result<Self, Cps3SecurityError> {
        let device = range.device();
        let expected_slot = device
            .simm_slot()
            .ok_or(Cps3SecurityError::SimmRangeUsesBootDevice { device })?;
        let slot = Cps3SimmSlot::new(expected_slot)
            .map_err(|_| Cps3SecurityError::SimmRangeUsesBootDevice { device })?;

        for (index, location) in lanes.iter().enumerate() {
            let expected_lane = index as u8;
            if location.slot() != expected_slot || location.lane() != expected_lane {
                return Err(Cps3SecurityError::InvalidSimmLaneSelection {
                    device,
                    location: *location,
                    expected_slot,
                    expected_lane,
                });
            }
        }

        Ok(Self { range, slot, lanes })
    }

    pub fn range(&self) -> &Cps3SecurityRange {
        &self.range
    }

    pub const fn slot(&self) -> Cps3SimmSlot {
        self.slot
    }

    pub const fn lanes(&self) -> &[Cps3SimmLocation; 4] {
        &self.lanes
    }
}

/// A complete, caller-owned CPS-3 boot and program-SIMM security profile.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cps3SecurityProfile {
    key: Cps3SecurityKey,
    boot_flash: Cps3SecurityRange,
    simm1: Cps3SecuritySimmRange,
    simm2: Option<Cps3SecuritySimmRange>,
}

impl Cps3SecurityProfile {
    /// Creates a profile without looking up a game, archive, or external database.
    ///
    /// Boot flash and SIMM 1 are required. SIMM 2 is optional because some installed media has
    /// only one program SIMM.
    pub fn new(
        key: Cps3SecurityKey,
        boot_flash: Cps3SecurityRange,
        simm1: Cps3SecuritySimmRange,
        simm2: Option<Cps3SecuritySimmRange>,
    ) -> Result<Self, Cps3SecurityError> {
        if boot_flash.device() != Cps3SecurityDevice::BootFlash {
            return Err(Cps3SecurityError::UnexpectedProfileDevice {
                expected: Cps3SecurityDevice::BootFlash,
                actual: boot_flash.device(),
            });
        }
        if simm1.range.device() != Cps3SecurityDevice::Simm1 {
            return Err(Cps3SecurityError::UnexpectedProfileDevice {
                expected: Cps3SecurityDevice::Simm1,
                actual: simm1.range.device(),
            });
        }
        if let Some(simm2) = &simm2
            && simm2.range.device() != Cps3SecurityDevice::Simm2
        {
            return Err(Cps3SecurityError::UnexpectedProfileDevice {
                expected: Cps3SecurityDevice::Simm2,
                actual: simm2.range.device(),
            });
        }

        let mut ranges = vec![&boot_flash, &simm1.range];
        if let Some(simm2) = &simm2 {
            ranges.push(&simm2.range);
        }
        for (index, first) in ranges.iter().enumerate() {
            if let Some(second) = ranges[..index]
                .iter()
                .find(|second| first.range.overlaps(second.range))
            {
                return Err(Cps3SecurityError::OverlappingDeviceRanges {
                    first: second.device(),
                    second: first.device(),
                });
            }
        }

        Ok(Self {
            key,
            boot_flash,
            simm1,
            simm2,
        })
    }

    pub fn boot_flash(&self) -> &Cps3SecurityRange {
        &self.boot_flash
    }

    pub fn simm1(&self) -> &Cps3SecuritySimmRange {
        &self.simm1
    }

    pub fn simm2(&self) -> Option<&Cps3SecuritySimmRange> {
        self.simm2.as_ref()
    }

    /// Builds raw-data and CPU program views from one already resolved installed-media image.
    ///
    /// Raw inspection remains backed by the supplied boot flash and physical lane bytes. The
    /// separately prepared program images are used for both CPU fetches and data accesses to
    /// those mapped program devices. This is media preparation, not a boot, video, audio, input,
    /// CHD, SCSI, or playability operation.
    pub fn prepare_program_views(
        &self,
        installed_media: Cps3InstalledMedia,
    ) -> Result<Cps3ProgramViews, Cps3SecurityError> {
        let boot_opcode =
            self.prepare_contiguous_opcode(&self.boot_flash, installed_media.boot_flash().bytes())?;
        let simm1_opcode = self.prepare_simm_opcode(&installed_media, &self.simm1)?;
        let simm2_opcode = self
            .simm2
            .as_ref()
            .map(|simm2| self.prepare_simm_opcode(&installed_media, simm2))
            .transpose()?;

        let mut raw_mappings = Vec::with_capacity(2 + usize::from(simm2_opcode.is_some()));
        raw_mappings.push(Cps3RawDataMapping::new(
            Cps3RawDataSource::BootFlash,
            self.boot_flash.base_address(),
        ));
        raw_mappings.push(Cps3RawDataMapping::new(
            Cps3RawDataSource::SimmSlot(self.simm1.slot()),
            self.simm1.range().base_address(),
        ));
        if let Some(simm2) = &self.simm2 {
            raw_mappings.push(Cps3RawDataMapping::new(
                Cps3RawDataSource::SimmSlot(simm2.slot()),
                simm2.range().base_address(),
            ));
        }

        let mut opcode_images = Vec::with_capacity(2 + usize::from(simm2_opcode.is_some()));
        opcode_images.push(boot_opcode);
        opcode_images.push(simm1_opcode);
        if let Some(simm2_opcode) = simm2_opcode {
            opcode_images.push(simm2_opcode);
        }

        let views =
            Cps3ProgramViews::from_installed_media(installed_media, raw_mappings, opcode_images)
                .map_err(Cps3SecurityError::ProgramViews)?;
        Ok(views.with_cps3_cache_ram_opcode_view(self.key))
    }

    /// Builds a research-only view with session-local, command-driven program-SIMM flash.
    ///
    /// This preserves the public static preparation path above. The boot flash remains a static
    /// read-only opcode image; only explicitly selected complete SIMMs use copy-on-write flash
    /// overlays and derive their CPU bytes from the current raw dword at read time.
    pub(crate) fn prepare_program_flash_views(
        &self,
        installed_media: Cps3InstalledMedia,
    ) -> Result<Cps3ProgramViews, Cps3SecurityError> {
        let installed_media = Arc::new(installed_media);
        let boot_opcode =
            self.prepare_contiguous_opcode(&self.boot_flash, installed_media.boot_flash().bytes())?;

        let mut raw_mappings = Vec::with_capacity(2 + usize::from(self.simm2.is_some()));
        raw_mappings.push(Cps3RawDataMapping::new(
            Cps3RawDataSource::BootFlash,
            self.boot_flash.base_address(),
        ));
        raw_mappings.push(Cps3RawDataMapping::new(
            Cps3RawDataSource::SimmSlot(self.simm1.slot()),
            self.simm1.range().base_address(),
        ));
        if let Some(simm2) = &self.simm2 {
            raw_mappings.push(Cps3RawDataMapping::new(
                Cps3RawDataSource::SimmSlot(simm2.slot()),
                simm2.range().base_address(),
            ));
        }

        let mut views = Cps3ProgramViews::from_shared_installed_media(
            Arc::clone(&installed_media),
            raw_mappings,
            vec![boot_opcode],
        )
        .map_err(Cps3SecurityError::ProgramViews)?;
        self.attach_program_flash(&mut views, &installed_media, &self.simm1)?;
        if let Some(simm2) = &self.simm2 {
            self.attach_program_flash(&mut views, &installed_media, simm2)?;
        }
        Ok(views.with_cps3_cache_ram_opcode_view(self.key))
    }

    fn attach_program_flash(
        &self,
        views: &mut Cps3ProgramViews,
        installed_media: &Arc<Cps3InstalledMedia>,
        simm: &Cps3SecuritySimmRange,
    ) -> Result<(), Cps3SecurityError> {
        let expected_byte_len = CPS3_PROGRAM_FLASH_CHIP_BYTE_LEN * 4;
        validate_media_length(simm.range(), expected_byte_len)?;
        let flash = Cps3ProgramFlash::from_installed_media(
            simm.range().base_address(),
            Arc::clone(installed_media),
            *simm.lanes(),
        )
        .map_err(|error| self.map_program_flash_construction_error(simm, error))?;
        views
            .attach_program_flash(flash, simm.range().transform(), self.key)
            .map_err(Cps3SecurityError::ProgramViews)
    }

    fn map_program_flash_construction_error(
        &self,
        simm: &Cps3SecuritySimmRange,
        error: Cps3ProgramFlashError,
    ) -> Cps3SecurityError {
        match error {
            Cps3ProgramFlashError::MissingInstalledLane { location, .. } => {
                Cps3SecurityError::MissingSimmLane {
                    device: simm.range().device(),
                    location,
                }
            }
            Cps3ProgramFlashError::BackingLaneUnavailable { lane } => simm
                .lanes()
                .get(usize::from(lane))
                .copied()
                .map(|location| Cps3SecurityError::MissingSimmLane {
                    device: simm.range().device(),
                    location,
                })
                .unwrap_or(Cps3SecurityError::ProgramFlashOverlayInitializationFailed {
                    device: simm.range().device(),
                }),
            Cps3ProgramFlashError::InvalidLaneByteLength { lane, byte_len } => simm
                .lanes()
                .get(usize::from(lane))
                .copied()
                .map(|location| Cps3SecurityError::SimmLaneLengthMismatch {
                    device: simm.range().device(),
                    expected_location: simm.lanes()[0],
                    expected_byte_len: CPS3_PROGRAM_FLASH_CHIP_BYTE_LEN,
                    location,
                    byte_len,
                })
                .unwrap_or(Cps3SecurityError::ProgramFlashOverlayInitializationFailed {
                    device: simm.range().device(),
                }),
            Cps3ProgramFlashError::InvalidChipOffset { .. }
            | Cps3ProgramFlashError::InvalidTransactionByteLength { .. }
            | Cps3ProgramFlashError::TransactionOutsideProgramSimm { .. }
            | Cps3ProgramFlashError::TransactionPlanningAllocationFailed { .. }
            | Cps3ProgramFlashError::OverlayAllocationFailed { .. }
            | Cps3ProgramFlashError::MultipleArrayOperationsInTransaction { .. }
            | Cps3ProgramFlashError::ProgramRequiresErase { .. } => {
                Cps3SecurityError::ProgramFlashOverlayInitializationFailed {
                    device: simm.range().device(),
                }
            }
        }
    }

    fn prepare_contiguous_opcode(
        &self,
        range: &Cps3SecurityRange,
        raw_bytes: &[u8],
    ) -> Result<Cps3OpcodeImage, Cps3SecurityError> {
        validate_media_length(range, raw_bytes.len())?;
        let mut opcode_bytes = reserve_bytes(range.device(), raw_bytes.len())?;
        opcode_bytes.extend_from_slice(raw_bytes);
        self.apply_transform(range, &mut opcode_bytes)?;
        Cps3OpcodeImage::from_board_bytes(range.base_address(), opcode_bytes).map_err(|reason| {
            Cps3SecurityError::OpcodeImage {
                device: range.device(),
                reason,
            }
        })
    }

    fn prepare_simm_opcode(
        &self,
        installed_media: &Cps3InstalledMedia,
        simm: &Cps3SecuritySimmRange,
    ) -> Result<Cps3OpcodeImage, Cps3SecurityError> {
        let range = simm.range();
        let lanes = simm.lanes();
        let first = required_simm_lane(installed_media, range.device(), lanes[0])?;
        let expected_lane_byte_len = first.len();
        let second = required_simm_lane(installed_media, range.device(), lanes[1])?;
        let third = required_simm_lane(installed_media, range.device(), lanes[2])?;
        let fourth = required_simm_lane(installed_media, range.device(), lanes[3])?;
        for (location, bytes) in [(lanes[1], second), (lanes[2], third), (lanes[3], fourth)] {
            if bytes.len() != expected_lane_byte_len {
                return Err(Cps3SecurityError::SimmLaneLengthMismatch {
                    device: range.device(),
                    expected_location: lanes[0],
                    expected_byte_len: expected_lane_byte_len,
                    location,
                    byte_len: bytes.len(),
                });
            }
        }

        let byte_len = expected_lane_byte_len.checked_mul(4).ok_or(
            Cps3SecurityError::InterleavedSimmLengthOverflow {
                device: range.device(),
                lane_byte_len: expected_lane_byte_len,
            },
        )?;
        validate_media_length(range, byte_len)?;

        let mut opcode_bytes = reserve_bytes(range.device(), byte_len)?;
        for index in 0..expected_lane_byte_len {
            opcode_bytes.extend_from_slice(&[
                first[index],
                second[index],
                third[index],
                fourth[index],
            ]);
        }
        self.apply_transform(range, &mut opcode_bytes)?;
        Cps3OpcodeImage::from_board_bytes(range.base_address(), opcode_bytes).map_err(|reason| {
            Cps3SecurityError::OpcodeImage {
                device: range.device(),
                reason,
            }
        })
    }

    fn apply_transform(
        &self,
        range: &Cps3SecurityRange,
        opcode_bytes: &mut [u8],
    ) -> Result<(), Cps3SecurityError> {
        if range.transform() == Cps3SecurityTransform::Raw {
            return Ok(());
        }

        for (word_index, bytes) in opcode_bytes.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let word_offset = u64::try_from(word_index)
                .ok()
                .and_then(|word_index| word_index.checked_mul(4))
                .ok_or(Cps3SecurityError::SecurityAddressOverflow {
                    device: range.device(),
                })?;
            let address = u64::from(range.base_address())
                .checked_add(word_offset)
                .and_then(|address| u32::try_from(address).ok())
                .ok_or(Cps3SecurityError::SecurityAddressOverflow {
                    device: range.device(),
                })?;
            let raw_word = u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
            let opcode_word = raw_word ^ self.key.mask_for_dword(address)?;
            bytes.copy_from_slice(&opcode_word.to_be_bytes());
        }
        Ok(())
    }
}

/// A failure while validating or preparing explicit CPS-3 security opcode views.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Cps3SecurityError {
    UnalignedDwordAddress {
        address: u32,
    },
    NonCanonicalDeviceBase {
        device: Cps3SecurityDevice,
        base_address: u32,
        expected_base_address: u32,
    },
    EmptyDeviceRange {
        device: Cps3SecurityDevice,
    },
    NonDwordDeviceRange {
        device: Cps3SecurityDevice,
        byte_len: usize,
    },
    BootFlashRangeExceedsPhysicalAperture {
        byte_len: usize,
        physical_aperture_bytes: usize,
    },
    InvalidDeviceRange {
        device: Cps3SecurityDevice,
        base_address: u32,
        byte_len: usize,
        reason: Cps3MemoryMapError,
    },
    SimmRangeUsesBootDevice {
        device: Cps3SecurityDevice,
    },
    InvalidSimmLaneSelection {
        device: Cps3SecurityDevice,
        location: Cps3SimmLocation,
        expected_slot: u8,
        expected_lane: u8,
    },
    UnexpectedProfileDevice {
        expected: Cps3SecurityDevice,
        actual: Cps3SecurityDevice,
    },
    OverlappingDeviceRanges {
        first: Cps3SecurityDevice,
        second: Cps3SecurityDevice,
    },
    MissingSimmLane {
        device: Cps3SecurityDevice,
        location: Cps3SimmLocation,
    },
    SimmLaneLengthMismatch {
        device: Cps3SecurityDevice,
        expected_location: Cps3SimmLocation,
        expected_byte_len: usize,
        location: Cps3SimmLocation,
        byte_len: usize,
    },
    InterleavedSimmLengthOverflow {
        device: Cps3SecurityDevice,
        lane_byte_len: usize,
    },
    MediaLengthMismatch {
        device: Cps3SecurityDevice,
        expected_byte_len: usize,
        actual_byte_len: usize,
    },
    OpcodeAllocationFailed {
        device: Cps3SecurityDevice,
        byte_len: usize,
    },
    SecurityAddressOverflow {
        device: Cps3SecurityDevice,
    },
    OpcodeImage {
        device: Cps3SecurityDevice,
        reason: Cps3MemoryMapError,
    },
    ProgramFlashOverlayInitializationFailed {
        device: Cps3SecurityDevice,
    },
    ProgramViews(Cps3ProgramViewsError),
}

impl fmt::Display for Cps3SecurityError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnalignedDwordAddress { address } => {
                write!(
                    formatter,
                    "CPS-3 security address {address:#010x} is not dword aligned"
                )
            }
            Self::NonCanonicalDeviceBase {
                device,
                base_address,
                expected_base_address,
            } => write!(
                formatter,
                "CPS-3 {device} must map at {expected_base_address:#010x}, not {base_address:#010x}"
            ),
            Self::EmptyDeviceRange { device } => {
                write!(formatter, "CPS-3 {device} security range is empty")
            }
            Self::NonDwordDeviceRange { device, byte_len } => write!(
                formatter,
                "CPS-3 {device} security range has non-dword length {byte_len}"
            ),
            Self::BootFlashRangeExceedsPhysicalAperture {
                byte_len,
                physical_aperture_bytes,
            } => write!(
                formatter,
                "CPS-3 boot flash security range has {byte_len} bytes, exceeding its physical {physical_aperture_bytes}-byte ROM aperture"
            ),
            Self::InvalidDeviceRange {
                device,
                base_address,
                byte_len,
                reason,
            } => write!(
                formatter,
                "CPS-3 {device} range at {base_address:#010x} with {byte_len} bytes is invalid: {reason}"
            ),
            Self::SimmRangeUsesBootDevice { device } => {
                write!(formatter, "CPS-3 {device} cannot use a SIMM lane selection")
            }
            Self::InvalidSimmLaneSelection {
                device,
                location,
                expected_slot,
                expected_lane,
            } => write!(
                formatter,
                "CPS-3 {device} requires SIMM {expected_slot} lane {expected_lane}, not {location}"
            ),
            Self::UnexpectedProfileDevice { expected, actual } => {
                write!(formatter, "CPS-3 profile needs {expected}, not {actual}")
            }
            Self::OverlappingDeviceRanges { first, second } => {
                write!(
                    formatter,
                    "CPS-3 security ranges for {first} and {second} overlap"
                )
            }
            Self::MissingSimmLane { device, location } => {
                write!(formatter, "CPS-3 {device} requires missing {location}")
            }
            Self::SimmLaneLengthMismatch {
                device,
                expected_location,
                expected_byte_len,
                location,
                byte_len,
            } => write!(
                formatter,
                "CPS-3 {device} {location} has {byte_len} bytes; {expected_location} has {expected_byte_len} bytes"
            ),
            Self::InterleavedSimmLengthOverflow {
                device,
                lane_byte_len,
            } => write!(
                formatter,
                "CPS-3 {device} lane length {lane_byte_len} cannot form an interleaved view"
            ),
            Self::MediaLengthMismatch {
                device,
                expected_byte_len,
                actual_byte_len,
            } => write!(
                formatter,
                "CPS-3 {device} profile expects {expected_byte_len} bytes, but media has {actual_byte_len}"
            ),
            Self::OpcodeAllocationFailed { device, byte_len } => write!(
                formatter,
                "could not allocate {byte_len} bytes for CPS-3 {device} opcode view"
            ),
            Self::SecurityAddressOverflow { device } => {
                write!(
                    formatter,
                    "CPS-3 {device} opcode address calculation overflowed"
                )
            }
            Self::OpcodeImage { device, reason } => {
                write!(
                    formatter,
                    "CPS-3 {device} opcode image is invalid: {reason}"
                )
            }
            Self::ProgramFlashOverlayInitializationFailed { device } => write!(
                formatter,
                "could not initialize CPS-3 {device} session-local flash overlay"
            ),
            Self::ProgramViews(reason) => reason.fmt(formatter),
        }
    }
}

impl std::error::Error for Cps3SecurityError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::InvalidDeviceRange { reason, .. } | Self::OpcodeImage { reason, .. } => {
                Some(reason)
            }
            Self::ProgramViews(reason) => Some(reason),
            Self::UnalignedDwordAddress { .. }
            | Self::NonCanonicalDeviceBase { .. }
            | Self::EmptyDeviceRange { .. }
            | Self::NonDwordDeviceRange { .. }
            | Self::BootFlashRangeExceedsPhysicalAperture { .. }
            | Self::SimmRangeUsesBootDevice { .. }
            | Self::InvalidSimmLaneSelection { .. }
            | Self::UnexpectedProfileDevice { .. }
            | Self::OverlappingDeviceRanges { .. }
            | Self::MissingSimmLane { .. }
            | Self::SimmLaneLengthMismatch { .. }
            | Self::InterleavedSimmLengthOverflow { .. }
            | Self::MediaLengthMismatch { .. }
            | Self::OpcodeAllocationFailed { .. }
            | Self::SecurityAddressOverflow { .. }
            | Self::ProgramFlashOverlayInitializationFailed { .. } => None,
        }
    }
}

fn security_round(value: u16, key_component: u16) -> u16 {
    let accumulated = value.wrapping_add(value.rotate_left(2));
    accumulated.rotate_left(4) ^ (accumulated & (value ^ key_component))
}

fn required_simm_lane(
    installed_media: &Cps3InstalledMedia,
    device: Cps3SecurityDevice,
    location: Cps3SimmLocation,
) -> Result<&[u8], Cps3SecurityError> {
    installed_media
        .simm_lane(location)
        .map(|member| member.bytes())
        .ok_or(Cps3SecurityError::MissingSimmLane { device, location })
}

fn validate_media_length(
    range: &Cps3SecurityRange,
    actual_byte_len: usize,
) -> Result<(), Cps3SecurityError> {
    if range.byte_len() != actual_byte_len {
        return Err(Cps3SecurityError::MediaLengthMismatch {
            device: range.device(),
            expected_byte_len: range.byte_len(),
            actual_byte_len,
        });
    }
    Ok(())
}

fn reserve_bytes(
    device: Cps3SecurityDevice,
    byte_len: usize,
) -> Result<Vec<u8>, Cps3SecurityError> {
    let mut bytes = Vec::new();
    bytes
        .try_reserve_exact(byte_len)
        .map_err(|_| Cps3SecurityError::OpcodeAllocationFailed { device, byte_len })?;
    Ok(bytes)
}
