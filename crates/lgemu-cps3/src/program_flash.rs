//! Bounded MBM29F016A-style program-SIMM flash state for CPS-3 research sessions.
//!
//! This deliberately models only the command and array behavior registered in
//! `contracts/arcade-hardware-source-evidence-v1.json`. It has no host persistence, physical
//! timing, RY/BY pin, polling, protection-voltage, suspend/resume, or product-facing surface.

use std::{fmt, sync::Arc};
mod state;
pub(crate) use state::Cps3ProgramFlashState;

use crate::media::{Cps3InstalledMedia, Cps3SimmLocation};

/// One MBM29F016A x8 device contains 2 MiB of array storage.
pub(crate) const CPS3_PROGRAM_FLASH_CHIP_BYTE_LEN: usize = 0x0020_0000;
/// One MBM29F016A erase sector contains 64 KiB.
pub(crate) const CPS3_PROGRAM_FLASH_SECTOR_BYTE_LEN: usize = 0x0001_0000;
const CPS3_PROGRAM_FLASH_SECTOR_COUNT: usize =
    CPS3_PROGRAM_FLASH_CHIP_BYTE_LEN / CPS3_PROGRAM_FLASH_SECTOR_BYTE_LEN;
const CPS3_PROGRAM_FLASH_LANE_COUNT: usize = 4;
const CPS3_PROGRAM_FLASH_SIMM_BYTE_LEN: usize =
    CPS3_PROGRAM_FLASH_CHIP_BYTE_LEN * CPS3_PROGRAM_FLASH_LANE_COUNT;
const CPS3_PROGRAM_FLASH_MAX_TRANSACTION_BYTE_LEN: usize = 16;
const CPS3_PROGRAM_FLASH_UNLOCK_FIRST_ADDRESS: usize = 0x555;
const CPS3_PROGRAM_FLASH_UNLOCK_SECOND_ADDRESS: usize = 0x2aa;

#[derive(
    Clone, Copy, Debug, PartialEq, Eq, langameos_codec::SchemaWrite, langameos_codec::SchemaRead,
)]
#[wincode(crate = "langameos_codec::__wincode")]
enum Cps3ProgramFlashReadMode {
    Array,
    Autoselect,
}

#[derive(
    Clone, Copy, Debug, PartialEq, Eq, langameos_codec::SchemaWrite, langameos_codec::SchemaRead,
)]
#[wincode(crate = "langameos_codec::__wincode")]
enum Cps3ProgramFlashCommandStage {
    Read,
    UnlockFirst,
    UnlockSecond,
    Program,
    EraseUnlockFirst,
    EraseUnlockSecond,
    EraseConfirm,
}

#[derive(
    Clone, Copy, Debug, PartialEq, Eq, langameos_codec::SchemaWrite, langameos_codec::SchemaRead,
)]
#[wincode(crate = "langameos_codec::__wincode")]
struct Cps3ProgramFlashLaneState {
    read_mode: Cps3ProgramFlashReadMode,
    command_stage: Cps3ProgramFlashCommandStage,
}

impl Default for Cps3ProgramFlashLaneState {
    fn default() -> Self {
        Self {
            read_mode: Cps3ProgramFlashReadMode::Array,
            command_stage: Cps3ProgramFlashCommandStage::Read,
        }
    }
}

#[derive(Debug, Clone, langameos_codec::SchemaWrite, langameos_codec::SchemaRead)]
#[wincode(crate = "langameos_codec::__wincode")]
enum Cps3ProgramFlashSector {
    Base,
    Erased,
    Owned(Box<[u8]>),
}

/// Immutable backing is deliberately separate from the mutable sector overlay. Production
/// research sessions retain the verified installed-media allocation through `Arc`; only sectors
/// whose bytes change receive a private copy.
#[derive(Clone)]
enum Cps3ProgramFlashBacking {
    InstalledMedia {
        media: Arc<Cps3InstalledMedia>,
        locations: [Cps3SimmLocation; CPS3_PROGRAM_FLASH_LANE_COUNT],
    },
    #[cfg(test)]
    TestLanes([Box<[u8]>; CPS3_PROGRAM_FLASH_LANE_COUNT]),
}

impl fmt::Debug for Cps3ProgramFlashBacking {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InstalledMedia { locations, .. } => formatter
                .debug_struct("Cps3ProgramFlashBacking")
                .field("kind", &"installed_media")
                .field("locations", locations)
                .field("contents", &"<redacted>")
                .finish(),
            #[cfg(test)]
            Self::TestLanes(_) => formatter
                .debug_struct("Cps3ProgramFlashBacking")
                .field("kind", &"test_lanes")
                .field("contents", &"<redacted>")
                .finish(),
        }
    }
}

impl Cps3ProgramFlashBacking {
    fn lane_bytes(&self, lane: usize) -> Option<&[u8]> {
        match self {
            Self::InstalledMedia { media, locations } => locations
                .get(lane)
                .and_then(|location| media.simm_lane(*location))
                .map(|member| member.bytes()),
            #[cfg(test)]
            Self::TestLanes(lanes) => lanes.get(lane).map(|bytes| bytes.as_ref()),
        }
    }
}

#[derive(Clone, langameos_codec::SchemaWrite, langameos_codec::SchemaRead)]
#[wincode(crate = "langameos_codec::__wincode")]
struct Cps3ProgramFlashLane {
    sectors: Vec<Cps3ProgramFlashSector>,
    state: Cps3ProgramFlashLaneState,
}

impl fmt::Debug for Cps3ProgramFlashLane {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut erased_sector_count = 0_usize;
        let mut owned_sector_count = 0_usize;
        for sector in &self.sectors {
            match sector {
                Cps3ProgramFlashSector::Base => {}
                Cps3ProgramFlashSector::Erased => erased_sector_count += 1,
                Cps3ProgramFlashSector::Owned(_) => owned_sector_count += 1,
            }
        }
        formatter
            .debug_struct("Cps3ProgramFlashLane")
            .field("byte_len", &CPS3_PROGRAM_FLASH_CHIP_BYTE_LEN)
            .field("sector_count", &self.sectors.len())
            .field("erased_sector_count", &erased_sector_count)
            .field("owned_sector_count", &owned_sector_count)
            .field("read_mode", &self.state.read_mode)
            .field("command_stage", &self.state.command_stage)
            .finish()
    }
}

impl Cps3ProgramFlashLane {
    fn new(lane: u8) -> Result<Self, Cps3ProgramFlashError> {
        let mut sectors = Vec::new();
        sectors
            .try_reserve_exact(CPS3_PROGRAM_FLASH_SECTOR_COUNT)
            .map_err(|_| Cps3ProgramFlashError::OverlayAllocationFailed { lane, sector: 0 })?;
        for _ in 0..CPS3_PROGRAM_FLASH_SECTOR_COUNT {
            sectors.push(Cps3ProgramFlashSector::Base);
        }

        Ok(Self {
            sectors,
            state: Cps3ProgramFlashLaneState::default(),
        })
    }

    fn sector_index(chip_offset: usize) -> Option<usize> {
        (chip_offset < CPS3_PROGRAM_FLASH_CHIP_BYTE_LEN)
            .then_some(chip_offset / CPS3_PROGRAM_FLASH_SECTOR_BYTE_LEN)
    }

    fn read_array_byte(&self, base: &[u8], chip_offset: usize) -> Option<u8> {
        let sector = Self::sector_index(chip_offset)?;
        let sector_offset = chip_offset % CPS3_PROGRAM_FLASH_SECTOR_BYTE_LEN;
        match self.sectors.get(sector)? {
            Cps3ProgramFlashSector::Base => base.get(chip_offset).copied(),
            Cps3ProgramFlashSector::Erased => Some(u8::MAX),
            Cps3ProgramFlashSector::Owned(bytes) => bytes.get(sector_offset).copied(),
        }
    }

    fn read_byte(&self, base: &[u8], chip_offset: usize) -> Option<u8> {
        match self.state.read_mode {
            Cps3ProgramFlashReadMode::Array => self.read_array_byte(base, chip_offset),
            Cps3ProgramFlashReadMode::Autoselect => Some(match chip_offset & 0xff {
                0 => 0x04,
                1 => 0xad,
                2 => 0x00,
                _ => 0x00,
            }),
        }
    }

    fn validate_program(
        &self,
        base: &[u8],
        chip_offset: usize,
        value: u8,
        address: u32,
        lane: u8,
    ) -> Result<(), Cps3ProgramFlashError> {
        let current = self
            .read_array_byte(base, chip_offset)
            .ok_or(Cps3ProgramFlashError::InvalidChipOffset { lane, chip_offset })?;
        if current & value != value {
            return Err(Cps3ProgramFlashError::ProgramRequiresErase { address, lane });
        }
        Ok(())
    }

    /// Creates a copy-on-write sector only when the transaction first changes a base or erased
    /// sector. An already private sector does not allocate again.
    fn prepare_owned_sector(
        &self,
        base: &[u8],
        chip_offset: usize,
        lane: u8,
    ) -> Result<Option<Box<[u8]>>, Cps3ProgramFlashError> {
        let sector = Self::sector_index(chip_offset)
            .ok_or(Cps3ProgramFlashError::InvalidChipOffset { lane, chip_offset })?;
        let start = sector * CPS3_PROGRAM_FLASH_SECTOR_BYTE_LEN;
        let end = start + CPS3_PROGRAM_FLASH_SECTOR_BYTE_LEN;
        let source = match self.sectors.get(sector) {
            Some(Cps3ProgramFlashSector::Base) => Some(
                base.get(start..end)
                    .ok_or(Cps3ProgramFlashError::BackingLaneUnavailable { lane })?,
            ),
            Some(Cps3ProgramFlashSector::Erased) => None,
            Some(Cps3ProgramFlashSector::Owned(_)) => return Ok(None),
            None => return Err(Cps3ProgramFlashError::InvalidChipOffset { lane, chip_offset }),
        };

        let mut bytes = Vec::new();
        bytes
            .try_reserve_exact(CPS3_PROGRAM_FLASH_SECTOR_BYTE_LEN)
            .map_err(|_| Cps3ProgramFlashError::OverlayAllocationFailed { lane, sector })?;
        match source {
            Some(source) => bytes.extend_from_slice(source),
            None => bytes.resize(CPS3_PROGRAM_FLASH_SECTOR_BYTE_LEN, u8::MAX),
        }
        Ok(Some(bytes.into_boxed_slice()))
    }

    fn commit_program(
        &mut self,
        chip_offset: usize,
        value: u8,
        prepared_sector: Option<Box<[u8]>>,
    ) {
        let Some(sector) = Self::sector_index(chip_offset) else {
            debug_assert!(false, "program actions are range-checked before commit");
            return;
        };
        let sector_offset = chip_offset % CPS3_PROGRAM_FLASH_SECTOR_BYTE_LEN;
        if let Some(prepared_sector) = prepared_sector {
            let Some(entry) = self.sectors.get_mut(sector) else {
                debug_assert!(false, "program actions target an existing flash sector");
                return;
            };
            *entry = Cps3ProgramFlashSector::Owned(prepared_sector);
        }
        let Some(Cps3ProgramFlashSector::Owned(bytes)) = self.sectors.get_mut(sector) else {
            debug_assert!(
                false,
                "program preparation creates a private sector before commit"
            );
            return;
        };
        let Some(byte) = bytes.get_mut(sector_offset) else {
            debug_assert!(false, "program actions target bytes within their sector");
            return;
        };
        *byte = value;
    }

    fn erase_sector(&mut self, chip_offset: usize) {
        let Some(sector) = Self::sector_index(chip_offset) else {
            debug_assert!(false, "erase actions are range-checked before commit");
            return;
        };
        let Some(entry) = self.sectors.get_mut(sector) else {
            debug_assert!(false, "erase actions target an existing flash sector");
            return;
        };
        *entry = Cps3ProgramFlashSector::Erased;
    }

    fn erase_chip(&mut self) {
        self.sectors.fill(Cps3ProgramFlashSector::Erased);
    }
}

/// A session-local, four-lane program-SIMM flash device.
#[derive(Clone)]
pub(crate) struct Cps3ProgramFlash {
    base_address: u32,
    backing: Cps3ProgramFlashBacking,
    lanes: [Cps3ProgramFlashLane; CPS3_PROGRAM_FLASH_LANE_COUNT],
}

impl fmt::Debug for Cps3ProgramFlash {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Cps3ProgramFlash")
            .field("base_address", &self.base_address)
            .field("byte_len", &CPS3_PROGRAM_FLASH_SIMM_BYTE_LEN)
            .field("backing", &self.backing)
            .field("lanes", &self.lanes)
            .finish()
    }
}

impl Cps3ProgramFlash {
    /// Attaches a complete, explicit four-lane program SIMM without copying immutable ROM media.
    pub(crate) fn from_installed_media(
        base_address: u32,
        media: Arc<Cps3InstalledMedia>,
        locations: [Cps3SimmLocation; CPS3_PROGRAM_FLASH_LANE_COUNT],
    ) -> Result<Self, Cps3ProgramFlashError> {
        for (lane, location) in locations.iter().copied().enumerate() {
            if media.simm_lane(location).is_none() {
                return Err(Cps3ProgramFlashError::MissingInstalledLane {
                    lane: lane as u8,
                    location,
                });
            }
        }
        Self::new(
            base_address,
            Cps3ProgramFlashBacking::InstalledMedia { media, locations },
        )
    }

    #[cfg(test)]
    pub(crate) fn from_test_lanes(
        base_address: u32,
        lanes: [Vec<u8>; CPS3_PROGRAM_FLASH_LANE_COUNT],
    ) -> Result<Self, Cps3ProgramFlashError> {
        let [lane0, lane1, lane2, lane3] = lanes;
        Self::new(
            base_address,
            Cps3ProgramFlashBacking::TestLanes([
                lane0.into_boxed_slice(),
                lane1.into_boxed_slice(),
                lane2.into_boxed_slice(),
                lane3.into_boxed_slice(),
            ]),
        )
    }

    fn new(
        base_address: u32,
        backing: Cps3ProgramFlashBacking,
    ) -> Result<Self, Cps3ProgramFlashError> {
        for lane in 0..CPS3_PROGRAM_FLASH_LANE_COUNT {
            let bytes = backing
                .lane_bytes(lane)
                .ok_or(Cps3ProgramFlashError::BackingLaneUnavailable { lane: lane as u8 })?;
            if bytes.len() != CPS3_PROGRAM_FLASH_CHIP_BYTE_LEN {
                return Err(Cps3ProgramFlashError::InvalidLaneByteLength {
                    lane: lane as u8,
                    byte_len: bytes.len(),
                });
            }
        }

        Ok(Self {
            base_address,
            backing,
            lanes: [
                Cps3ProgramFlashLane::new(0)?,
                Cps3ProgramFlashLane::new(1)?,
                Cps3ProgramFlashLane::new(2)?,
                Cps3ProgramFlashLane::new(3)?,
            ],
        })
    }

    pub(crate) const fn base_address(&self) -> u32 {
        self.base_address
    }

    /// Current array contents of every lane (research: persisting a CD install).
    pub(crate) fn dump_lanes(&self) -> Vec<(Cps3SimmLocation, Vec<u8>)> {
        #[allow(irrefutable_let_patterns)]
        let Cps3ProgramFlashBacking::InstalledMedia { locations, .. } = &self.backing else {
            return Vec::new();
        };
        (0..CPS3_PROGRAM_FLASH_LANE_COUNT)
            .filter_map(|lane| {
                let base = self.backing.lane_bytes(lane)?;
                let state = &self.lanes[lane];
                let bytes = (0..CPS3_PROGRAM_FLASH_CHIP_BYTE_LEN)
                    .map(|offset| state.read_array_byte(base, offset).unwrap_or(u8::MAX))
                    .collect();
                Some((locations[lane], bytes))
            })
            .collect()
    }

    pub(crate) const fn byte_len(&self) -> usize {
        CPS3_PROGRAM_FLASH_SIMM_BYTE_LEN
    }

    /// Reads the flash device's present data response, including the command-local autoselect
    /// response when a lane has entered that mode.
    pub(crate) fn read_data_byte(&self, address: u32) -> Option<u8> {
        let (lane, chip_offset) = self.decode_address(address)?;
        let base = self.backing.lane_bytes(lane)?;
        self.lanes.get(lane)?.read_byte(base, chip_offset)
    }

    #[cfg(test)]
    pub(crate) fn read_array_byte(&self, address: u32) -> Option<u8> {
        self.read_data_byte(address)
    }

    /// Applies one complete CPU or DMAC byte group only after every selected lane validates.
    pub(crate) fn write_transaction(
        &mut self,
        address: u32,
        bytes: &[u8],
    ) -> Result<(), Cps3ProgramFlashError> {
        if bytes.is_empty() || bytes.len() > CPS3_PROGRAM_FLASH_MAX_TRANSACTION_BYTE_LEN {
            return Err(Cps3ProgramFlashError::InvalidTransactionByteLength {
                byte_len: bytes.len(),
            });
        }
        let last_offset = u32::try_from(bytes.len() - 1).map_err(|_| {
            Cps3ProgramFlashError::InvalidTransactionByteLength {
                byte_len: bytes.len(),
            }
        })?;
        let last_address = address.checked_add(last_offset).ok_or(
            Cps3ProgramFlashError::TransactionOutsideProgramSimm {
                address,
                byte_len: bytes.len(),
            },
        )?;
        if self.decode_address(address).is_none() || self.decode_address(last_address).is_none() {
            return Err(Cps3ProgramFlashError::TransactionOutsideProgramSimm {
                address,
                byte_len: bytes.len(),
            });
        }

        let mut selected_lanes = [false; CPS3_PROGRAM_FLASH_LANE_COUNT];
        for offset in 0..bytes.len() {
            let byte_address = address
                .checked_add(u32::try_from(offset).map_err(|_| {
                    Cps3ProgramFlashError::InvalidTransactionByteLength {
                        byte_len: bytes.len(),
                    }
                })?)
                .ok_or(Cps3ProgramFlashError::TransactionOutsideProgramSimm {
                    address,
                    byte_len: bytes.len(),
                })?;
            let (lane, _) = self.decode_address(byte_address).ok_or(
                Cps3ProgramFlashError::TransactionOutsideProgramSimm {
                    address,
                    byte_len: bytes.len(),
                },
            )?;
            selected_lanes[lane] = true;
        }

        let mut lane_states: [Cps3ProgramFlashLaneState; CPS3_PROGRAM_FLASH_LANE_COUNT] =
            std::array::from_fn(|lane| self.lanes[lane].state);
        let mut actions = Vec::new();
        actions.try_reserve_exact(bytes.len()).map_err(|_| {
            Cps3ProgramFlashError::TransactionPlanningAllocationFailed {
                byte_len: bytes.len(),
            }
        })?;

        for (offset, value) in bytes.iter().copied().enumerate() {
            let byte_address = address
                .checked_add(u32::try_from(offset).map_err(|_| {
                    Cps3ProgramFlashError::InvalidTransactionByteLength {
                        byte_len: bytes.len(),
                    }
                })?)
                .ok_or(Cps3ProgramFlashError::TransactionOutsideProgramSimm {
                    address,
                    byte_len: bytes.len(),
                })?;
            let (lane, chip_offset) = self.decode_address(byte_address).ok_or(
                Cps3ProgramFlashError::TransactionOutsideProgramSimm {
                    address,
                    byte_len: bytes.len(),
                },
            )?;
            let (next_state, action) = match self.preview_lane_write(
                lane,
                lane_states[lane],
                chip_offset,
                value,
                byte_address,
            ) {
                Ok(preview) => preview,
                Err(error) => {
                    self.reset_selected_program_stages(selected_lanes);
                    return Err(error);
                }
            };
            lane_states[lane] = next_state;
            if let Some(action) = action {
                if actions
                    .iter()
                    .any(|existing: &Cps3ProgramFlashAction| existing.lane() == action.lane())
                {
                    self.reset_selected_program_stages(selected_lanes);
                    return Err(
                        Cps3ProgramFlashError::MultipleArrayOperationsInTransaction {
                            lane: action.lane(),
                        },
                    );
                }
                actions.push(action);
            }
        }

        let mut prepared_pages = Vec::new();
        if prepared_pages.try_reserve_exact(actions.len()).is_err() {
            self.reset_selected_program_stages(selected_lanes);
            return Err(Cps3ProgramFlashError::TransactionPlanningAllocationFailed {
                byte_len: bytes.len(),
            });
        }
        for (action_index, action) in actions.iter().enumerate() {
            if let Cps3ProgramFlashAction::Program {
                lane, chip_offset, ..
            } = action
            {
                let lane_u8 = *lane as u8;
                let Some(base) = self.backing.lane_bytes(*lane) else {
                    self.reset_selected_program_stages(selected_lanes);
                    return Err(Cps3ProgramFlashError::BackingLaneUnavailable { lane: lane_u8 });
                };
                let Some(flash_lane) = self.lanes.get(*lane) else {
                    self.reset_selected_program_stages(selected_lanes);
                    return Err(Cps3ProgramFlashError::BackingLaneUnavailable { lane: lane_u8 });
                };
                let page = match flash_lane.prepare_owned_sector(base, *chip_offset, lane_u8) {
                    Ok(page) => page,
                    Err(error) => {
                        self.reset_selected_program_stages(selected_lanes);
                        return Err(error);
                    }
                };
                if let Some(page) = page {
                    prepared_pages.push((action_index, page));
                }
            }
        }

        for (action_index, action) in actions.iter().enumerate() {
            let prepared_page_index = prepared_pages
                .iter()
                .position(|(prepared_action_index, _)| *prepared_action_index == action_index);
            let prepared_page =
                prepared_page_index.map(|index| prepared_pages.swap_remove(index).1);
            match *action {
                Cps3ProgramFlashAction::Program {
                    lane,
                    chip_offset,
                    value,
                } => {
                    if let Some(flash_lane) = self.lanes.get_mut(lane) {
                        flash_lane.commit_program(chip_offset, value, prepared_page);
                    } else {
                        debug_assert!(false, "validated program action selected a valid lane");
                    }
                }
                Cps3ProgramFlashAction::EraseSector { lane, chip_offset } => {
                    if let Some(flash_lane) = self.lanes.get_mut(lane) {
                        flash_lane.erase_sector(chip_offset);
                    } else {
                        debug_assert!(false, "validated erase action selected a valid lane");
                    }
                }
                Cps3ProgramFlashAction::EraseChip { lane } => {
                    if let Some(flash_lane) = self.lanes.get_mut(lane) {
                        flash_lane.erase_chip();
                    } else {
                        debug_assert!(false, "validated erase action selected a valid lane");
                    }
                }
            }
        }
        for (lane, state) in self.lanes.iter_mut().zip(lane_states) {
            lane.state = state;
        }
        Ok(())
    }

    /// A terminal array command completes the selected lanes' command cycle even when its array
    /// mutation is rejected as one atomic group. Leaving `Program` latched would reinterpret the
    /// next unlock sequence as data and make a later valid transaction nondeterministic.
    fn reset_selected_program_stages(
        &mut self,
        selected_lanes: [bool; CPS3_PROGRAM_FLASH_LANE_COUNT],
    ) {
        for (lane, selected) in self.lanes.iter_mut().zip(selected_lanes) {
            if selected && lane.state.command_stage == Cps3ProgramFlashCommandStage::Program {
                lane.state = Cps3ProgramFlashLaneState::default();
            }
        }
    }

    fn decode_address(&self, address: u32) -> Option<(usize, usize)> {
        let relative = usize::try_from(address.checked_sub(self.base_address)?).ok()?;
        if relative >= CPS3_PROGRAM_FLASH_SIMM_BYTE_LEN {
            return None;
        }
        Some((relative & 3, relative / 4))
    }

    fn preview_lane_write(
        &self,
        lane: usize,
        state: Cps3ProgramFlashLaneState,
        chip_offset: usize,
        value: u8,
        address: u32,
    ) -> Result<(Cps3ProgramFlashLaneState, Option<Cps3ProgramFlashAction>), Cps3ProgramFlashError>
    {
        let lane_u8 = lane as u8;
        let base = self
            .backing
            .lane_bytes(lane)
            .ok_or(Cps3ProgramFlashError::BackingLaneUnavailable { lane: lane_u8 })?;
        let flash_lane = self
            .lanes
            .get(lane)
            .ok_or(Cps3ProgramFlashError::BackingLaneUnavailable { lane: lane_u8 })?;
        let command_address = chip_offset & 0x7ff;
        if state.command_stage == Cps3ProgramFlashCommandStage::Program {
            flash_lane.validate_program(base, chip_offset, value, address, lane_u8)?;
            return Ok((
                Cps3ProgramFlashLaneState::default(),
                Some(Cps3ProgramFlashAction::Program {
                    lane,
                    chip_offset,
                    value,
                }),
            ));
        }
        if value == 0xf0 {
            return Ok((Cps3ProgramFlashLaneState::default(), None));
        }
        if state.read_mode == Cps3ProgramFlashReadMode::Autoselect {
            return Ok((Cps3ProgramFlashLaneState::default(), None));
        }

        let next = match state.command_stage {
            Cps3ProgramFlashCommandStage::Read => {
                if command_address == CPS3_PROGRAM_FLASH_UNLOCK_FIRST_ADDRESS && value == 0xaa {
                    Cps3ProgramFlashLaneState {
                        read_mode: Cps3ProgramFlashReadMode::Array,
                        command_stage: Cps3ProgramFlashCommandStage::UnlockFirst,
                    }
                } else {
                    Cps3ProgramFlashLaneState::default()
                }
            }
            Cps3ProgramFlashCommandStage::UnlockFirst => {
                if command_address == CPS3_PROGRAM_FLASH_UNLOCK_SECOND_ADDRESS && value == 0x55 {
                    Cps3ProgramFlashLaneState {
                        read_mode: Cps3ProgramFlashReadMode::Array,
                        command_stage: Cps3ProgramFlashCommandStage::UnlockSecond,
                    }
                } else {
                    Cps3ProgramFlashLaneState::default()
                }
            }
            Cps3ProgramFlashCommandStage::UnlockSecond => {
                if command_address != CPS3_PROGRAM_FLASH_UNLOCK_FIRST_ADDRESS {
                    Cps3ProgramFlashLaneState::default()
                } else {
                    match value {
                        0x90 => Cps3ProgramFlashLaneState {
                            read_mode: Cps3ProgramFlashReadMode::Autoselect,
                            command_stage: Cps3ProgramFlashCommandStage::Read,
                        },
                        0xa0 => Cps3ProgramFlashLaneState {
                            read_mode: Cps3ProgramFlashReadMode::Array,
                            command_stage: Cps3ProgramFlashCommandStage::Program,
                        },
                        0x80 => Cps3ProgramFlashLaneState {
                            read_mode: Cps3ProgramFlashReadMode::Array,
                            command_stage: Cps3ProgramFlashCommandStage::EraseUnlockFirst,
                        },
                        _ => Cps3ProgramFlashLaneState::default(),
                    }
                }
            }
            Cps3ProgramFlashCommandStage::EraseUnlockFirst => {
                if command_address == CPS3_PROGRAM_FLASH_UNLOCK_FIRST_ADDRESS && value == 0xaa {
                    Cps3ProgramFlashLaneState {
                        read_mode: Cps3ProgramFlashReadMode::Array,
                        command_stage: Cps3ProgramFlashCommandStage::EraseUnlockSecond,
                    }
                } else {
                    Cps3ProgramFlashLaneState::default()
                }
            }
            Cps3ProgramFlashCommandStage::EraseUnlockSecond => {
                if command_address == CPS3_PROGRAM_FLASH_UNLOCK_SECOND_ADDRESS && value == 0x55 {
                    Cps3ProgramFlashLaneState {
                        read_mode: Cps3ProgramFlashReadMode::Array,
                        command_stage: Cps3ProgramFlashCommandStage::EraseConfirm,
                    }
                } else {
                    Cps3ProgramFlashLaneState::default()
                }
            }
            Cps3ProgramFlashCommandStage::EraseConfirm => match value {
                0x10 if command_address == CPS3_PROGRAM_FLASH_UNLOCK_FIRST_ADDRESS => {
                    return Ok((
                        Cps3ProgramFlashLaneState::default(),
                        Some(Cps3ProgramFlashAction::EraseChip { lane }),
                    ));
                }
                0x30 => {
                    return Ok((
                        Cps3ProgramFlashLaneState::default(),
                        Some(Cps3ProgramFlashAction::EraseSector { lane, chip_offset }),
                    ));
                }
                _ => Cps3ProgramFlashLaneState::default(),
            },
            Cps3ProgramFlashCommandStage::Program => Cps3ProgramFlashLaneState::default(),
        };
        Ok((next, None))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Cps3ProgramFlashAction {
    Program {
        lane: usize,
        chip_offset: usize,
        value: u8,
    },
    EraseSector {
        lane: usize,
        chip_offset: usize,
    },
    EraseChip {
        lane: usize,
    },
}

impl Cps3ProgramFlashAction {
    const fn lane(self) -> usize {
        match self {
            Self::Program { lane, .. }
            | Self::EraseSector { lane, .. }
            | Self::EraseChip { lane } => lane,
        }
    }
}

/// A failure at the session-local program-SIMM flash boundary.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Cps3ProgramFlashError {
    MissingInstalledLane {
        lane: u8,
        location: Cps3SimmLocation,
    },
    BackingLaneUnavailable {
        lane: u8,
    },
    InvalidLaneByteLength {
        lane: u8,
        byte_len: usize,
    },
    InvalidChipOffset {
        lane: u8,
        chip_offset: usize,
    },
    InvalidTransactionByteLength {
        byte_len: usize,
    },
    TransactionOutsideProgramSimm {
        address: u32,
        byte_len: usize,
    },
    TransactionPlanningAllocationFailed {
        byte_len: usize,
    },
    OverlayAllocationFailed {
        lane: u8,
        sector: usize,
    },
    MultipleArrayOperationsInTransaction {
        lane: usize,
    },
    ProgramRequiresErase {
        address: u32,
        lane: u8,
    },
}

impl fmt::Display for Cps3ProgramFlashError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingInstalledLane { lane, location } => write!(
                formatter,
                "program-SIMM flash lane {lane} requires missing installed {location}"
            ),
            Self::BackingLaneUnavailable { lane } => write!(
                formatter,
                "program-SIMM flash lane {lane} lost its immutable backing"
            ),
            Self::InvalidLaneByteLength { lane, byte_len } => write!(
                formatter,
                "program-SIMM flash lane {lane} has {byte_len} bytes, not the required device capacity"
            ),
            Self::InvalidChipOffset { lane, chip_offset } => write!(
                formatter,
                "program-SIMM flash lane {lane} offset {chip_offset:#x} is outside its device capacity"
            ),
            Self::InvalidTransactionByteLength { byte_len } => write!(
                formatter,
                "program-SIMM flash transaction has unsupported byte length {byte_len}"
            ),
            Self::TransactionOutsideProgramSimm { address, byte_len } => write!(
                formatter,
                "program-SIMM flash transaction at {address:#010x} with {byte_len} bytes is outside the selected SIMM"
            ),
            Self::TransactionPlanningAllocationFailed { byte_len } => write!(
                formatter,
                "could not plan a {byte_len}-byte program-SIMM flash transaction"
            ),
            Self::OverlayAllocationFailed { lane, sector } => write!(
                formatter,
                "could not allocate program-SIMM flash overlay for lane {lane} sector {sector}"
            ),
            Self::MultipleArrayOperationsInTransaction { lane } => write!(
                formatter,
                "program-SIMM flash transaction requests multiple array operations on lane {lane}"
            ),
            Self::ProgramRequiresErase { address, lane } => write!(
                formatter,
                "program-SIMM flash lane {lane} needs erase before programming {address:#010x}"
            ),
        }
    }
}

impl std::error::Error for Cps3ProgramFlashError {}
