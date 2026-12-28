//! Bounded MBM29F016A-style graphics-SIMM flash for the CPS-3 0x04200000 window.
//!
//! Behavior follows the Fujitsu MBM29F016A public datasheet command set already registered in
//! `contracts/arcade-hardware-source-evidence-v1.json` and the CPS-3 board's even/odd lane window
//! (two x8 chips per banked pair). This has no host persistence, RY/BY pin, timing, or product
//! surface, and it does not copy any competitor flash implementation.

use std::{fmt, sync::Arc};
mod state;
pub(crate) use state::Cps3GraphicsFlashState;

use crate::media::{Cps3InstalledMedia, Cps3SimmLocation};
use crate::program_flash::{CPS3_PROGRAM_FLASH_CHIP_BYTE_LEN, CPS3_PROGRAM_FLASH_SECTOR_BYTE_LEN};

const CPS3_GRAPHICS_FLASH_BANKS_PER_SIMM_SLOT: u32 = 8;
const CPS3_GRAPHICS_FLASH_PAIR_HALF_BYTE_LEN: u32 = 0x0020_0000;
const CPS3_GRAPHICS_FLASH_BASE_ADDRESS: u32 = 0x0420_0000;
const CPS3_GRAPHICS_FLASH_END_EXCLUSIVE_ADDRESS: u32 = 0x0440_0000;

const CPS3_GRAPHICS_FLASH_LANES_PER_PAIR: usize = 2;
const CPS3_GRAPHICS_FLASH_MAX_TRANSACTION_BYTE_LEN: usize = 16;
const CPS3_GRAPHICS_FLASH_UNLOCK_FIRST_ADDRESS: usize = 0x555;
const CPS3_GRAPHICS_FLASH_UNLOCK_SECOND_ADDRESS: usize = 0x2aa;
/// Byte driven onto the data bus when the selected bank's SIMM pair socket is empty.
///
/// Undriven lanes read high and writes are not latched. Inferred from the reference
/// emulator's observable behavior (unpopulated pairs read all ones); not measured on hardware.
const CPS3_GRAPHICS_FLASH_OPEN_BUS_BYTE: u8 = 0xff;

/// Physical target of one byte in the banked graphics-flash window.
enum Cps3GraphicsFlashTarget {
    /// The bank selects a valid SIMM socket whose lane pair is not installed.
    Unpopulated,
    Chip {
        pair: usize,
        lane: usize,
        chip_offset: usize,
    },
}

#[derive(
    Clone, Copy, Debug, PartialEq, Eq, langameos_codec::SchemaWrite, langameos_codec::SchemaRead,
)]
#[wincode(crate = "langameos_codec::__wincode")]
enum Cps3GraphicsFlashReadMode {
    Array,
    Autoselect,
}

#[derive(
    Clone, Copy, Debug, PartialEq, Eq, langameos_codec::SchemaWrite, langameos_codec::SchemaRead,
)]
#[wincode(crate = "langameos_codec::__wincode")]
enum Cps3GraphicsFlashCommandStage {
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
struct Cps3GraphicsFlashLaneState {
    read_mode: Cps3GraphicsFlashReadMode,
    command_stage: Cps3GraphicsFlashCommandStage,
}

impl Default for Cps3GraphicsFlashLaneState {
    fn default() -> Self {
        Self {
            read_mode: Cps3GraphicsFlashReadMode::Array,
            command_stage: Cps3GraphicsFlashCommandStage::Read,
        }
    }
}

#[derive(Debug, Clone, langameos_codec::SchemaWrite, langameos_codec::SchemaRead)]
#[wincode(crate = "langameos_codec::__wincode")]
enum Cps3GraphicsFlashSector {
    Base,
    Erased,
    Owned(Box<[u8]>),
}

#[derive(Clone, langameos_codec::SchemaWrite, langameos_codec::SchemaRead)]
#[wincode(crate = "langameos_codec::__wincode")]
struct Cps3GraphicsFlashLane {
    sectors: Vec<Cps3GraphicsFlashSector>,
    state: Cps3GraphicsFlashLaneState,
    chip_byte_len: usize,
}

impl fmt::Debug for Cps3GraphicsFlashLane {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Cps3GraphicsFlashLane")
            .field("chip_byte_len", &self.chip_byte_len)
            .field("sector_count", &self.sectors.len())
            .field("read_mode", &self.state.read_mode)
            .field("command_stage", &self.state.command_stage)
            .finish()
    }
}

impl Cps3GraphicsFlashLane {
    fn new(lane: u8, chip_byte_len: usize) -> Result<Self, Cps3GraphicsFlashError> {
        if chip_byte_len == 0 || chip_byte_len > CPS3_PROGRAM_FLASH_CHIP_BYTE_LEN {
            return Err(Cps3GraphicsFlashError::InvalidLaneByteLength {
                lane,
                byte_len: chip_byte_len,
            });
        }
        let sector_count = chip_byte_len.div_ceil(CPS3_PROGRAM_FLASH_SECTOR_BYTE_LEN);
        let mut sectors = Vec::new();
        sectors
            .try_reserve_exact(sector_count.max(1))
            .map_err(|_| Cps3GraphicsFlashError::OverlayAllocationFailed { lane, sector: 0 })?;
        for _ in 0..sector_count {
            sectors.push(Cps3GraphicsFlashSector::Base);
        }
        Ok(Self {
            sectors,
            state: Cps3GraphicsFlashLaneState::default(),
            chip_byte_len,
        })
    }

    fn sector_index(&self, chip_offset: usize) -> Option<usize> {
        (chip_offset < self.chip_byte_len)
            .then_some(chip_offset / CPS3_PROGRAM_FLASH_SECTOR_BYTE_LEN)
    }

    fn read_array_byte(&self, base: &[u8], chip_offset: usize) -> Option<u8> {
        let sector = self.sector_index(chip_offset)?;
        let sector_offset = chip_offset % CPS3_PROGRAM_FLASH_SECTOR_BYTE_LEN;
        match self.sectors.get(sector)? {
            Cps3GraphicsFlashSector::Base => base.get(chip_offset).copied(),
            Cps3GraphicsFlashSector::Erased => Some(u8::MAX),
            Cps3GraphicsFlashSector::Owned(bytes) => bytes.get(sector_offset).copied(),
        }
    }

    fn read_byte(&self, base: &[u8], chip_offset: usize) -> Option<u8> {
        match self.state.read_mode {
            Cps3GraphicsFlashReadMode::Array => self.read_array_byte(base, chip_offset),
            Cps3GraphicsFlashReadMode::Autoselect => Some(match chip_offset & 0xff {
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
    ) -> Result<(), Cps3GraphicsFlashError> {
        let current = self
            .read_array_byte(base, chip_offset)
            .ok_or(Cps3GraphicsFlashError::InvalidChipOffset { lane, chip_offset })?;
        if current & value != value {
            return Err(Cps3GraphicsFlashError::ProgramRequiresErase { address, lane });
        }
        Ok(())
    }

    fn prepare_owned_sector(
        &self,
        base: &[u8],
        chip_offset: usize,
        lane: u8,
    ) -> Result<Option<Box<[u8]>>, Cps3GraphicsFlashError> {
        let sector = self
            .sector_index(chip_offset)
            .ok_or(Cps3GraphicsFlashError::InvalidChipOffset { lane, chip_offset })?;
        let start = sector * CPS3_PROGRAM_FLASH_SECTOR_BYTE_LEN;
        let end = (start + CPS3_PROGRAM_FLASH_SECTOR_BYTE_LEN).min(self.chip_byte_len);
        let sector_len = end - start;
        let source = match self.sectors.get(sector) {
            Some(Cps3GraphicsFlashSector::Base) => Some(
                base.get(start..end)
                    .ok_or(Cps3GraphicsFlashError::BackingLaneUnavailable { lane })?,
            ),
            Some(Cps3GraphicsFlashSector::Erased) => None,
            Some(Cps3GraphicsFlashSector::Owned(_)) => return Ok(None),
            None => {
                return Err(Cps3GraphicsFlashError::InvalidChipOffset { lane, chip_offset });
            }
        };
        let mut bytes = Vec::new();
        bytes
            .try_reserve_exact(CPS3_PROGRAM_FLASH_SECTOR_BYTE_LEN)
            .map_err(|_| Cps3GraphicsFlashError::OverlayAllocationFailed { lane, sector })?;
        match source {
            Some(source) => {
                bytes.extend_from_slice(source);
                if bytes.len() < CPS3_PROGRAM_FLASH_SECTOR_BYTE_LEN {
                    bytes.resize(CPS3_PROGRAM_FLASH_SECTOR_BYTE_LEN, u8::MAX);
                }
            }
            None => bytes.resize(CPS3_PROGRAM_FLASH_SECTOR_BYTE_LEN, u8::MAX),
        }
        let _ = sector_len;
        Ok(Some(bytes.into_boxed_slice()))
    }

    fn commit_program(
        &mut self,
        chip_offset: usize,
        value: u8,
        prepared_sector: Option<Box<[u8]>>,
    ) {
        let Some(sector) = self.sector_index(chip_offset) else {
            return;
        };
        let sector_offset = chip_offset % CPS3_PROGRAM_FLASH_SECTOR_BYTE_LEN;
        if let Some(prepared_sector) = prepared_sector
            && let Some(entry) = self.sectors.get_mut(sector)
        {
            *entry = Cps3GraphicsFlashSector::Owned(prepared_sector);
        }
        if let Some(Cps3GraphicsFlashSector::Owned(bytes)) = self.sectors.get_mut(sector)
            && let Some(byte) = bytes.get_mut(sector_offset)
        {
            *byte = value;
        }
    }

    fn erase_sector(&mut self, chip_offset: usize) {
        if let Some(sector) = self.sector_index(chip_offset)
            && let Some(entry) = self.sectors.get_mut(sector)
        {
            *entry = Cps3GraphicsFlashSector::Erased;
        }
    }

    fn erase_chip(&mut self) {
        self.sectors.fill(Cps3GraphicsFlashSector::Erased);
    }
}

#[derive(Clone)]
struct Cps3GraphicsFlashPair {
    first_lane: Cps3SimmLocation,
    second_lane: Cps3SimmLocation,
    chip_byte_len: usize,
    lanes: [Cps3GraphicsFlashLane; CPS3_GRAPHICS_FLASH_LANES_PER_PAIR],
}

impl fmt::Debug for Cps3GraphicsFlashPair {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Cps3GraphicsFlashPair")
            .field("first_lane", &self.first_lane)
            .field("second_lane", &self.second_lane)
            .field("chip_byte_len", &self.chip_byte_len)
            .finish()
    }
}

/// Session-local graphics-flash command state for every caller-declared SIMM pair.
#[derive(Debug, Clone)]
pub(crate) struct Cps3GraphicsFlash {
    media: Arc<Cps3InstalledMedia>,
    pairs: Vec<Cps3GraphicsFlashPair>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Cps3GraphicsFlashAction {
    Program {
        pair: usize,
        lane: usize,
        chip_offset: usize,
        value: u8,
    },
    EraseSector {
        pair: usize,
        lane: usize,
        chip_offset: usize,
    },
    EraseChip {
        pair: usize,
        lane: usize,
    },
}

impl Cps3GraphicsFlashAction {
    const fn lane_key(self) -> (usize, usize) {
        match self {
            Self::Program { pair, lane, .. }
            | Self::EraseSector { pair, lane, .. }
            | Self::EraseChip { pair, lane } => (pair, lane),
        }
    }
}

impl Cps3GraphicsFlash {
    pub(crate) fn from_lane_pairs(
        media: Arc<Cps3InstalledMedia>,
        pairs_in: &[(Cps3SimmLocation, Cps3SimmLocation)],
    ) -> Result<Self, Cps3GraphicsFlashError> {
        let mut pairs = Vec::new();
        pairs.try_reserve_exact(pairs_in.len()).map_err(|_| {
            Cps3GraphicsFlashError::PairAllocationFailed {
                pair_count: pairs_in.len(),
            }
        })?;
        for &(first_lane, second_lane) in pairs_in {
            let first = media.simm_lane(first_lane).ok_or(
                Cps3GraphicsFlashError::MissingInstalledLane {
                    location: first_lane,
                },
            )?;
            let second = media.simm_lane(second_lane).ok_or(
                Cps3GraphicsFlashError::MissingInstalledLane {
                    location: second_lane,
                },
            )?;
            if first.bytes().len() != second.bytes().len() {
                return Err(Cps3GraphicsFlashError::UnequalLaneByteLength {
                    first: first_lane,
                    first_byte_len: first.bytes().len(),
                    second: second_lane,
                    second_byte_len: second.bytes().len(),
                });
            }
            let chip_byte_len = first.bytes().len();
            pairs.push(Cps3GraphicsFlashPair {
                first_lane,
                second_lane,
                chip_byte_len,
                lanes: [
                    Cps3GraphicsFlashLane::new(0, chip_byte_len)?,
                    Cps3GraphicsFlashLane::new(1, chip_byte_len)?,
                ],
            });
        }
        Ok(Self { media, pairs })
    }

    /// Current array contents of every lane (research: persisting a CD install).
    pub(crate) fn dump_lanes(&self) -> Vec<(Cps3SimmLocation, Vec<u8>)> {
        let mut out = Vec::new();
        for pair in &self.pairs {
            for (index, location) in [pair.first_lane, pair.second_lane].into_iter().enumerate() {
                let Some(member) = self.media.simm_lane(location) else {
                    continue;
                };
                let base = member.bytes();
                let lane = &pair.lanes[index];
                let bytes = (0..pair.chip_byte_len)
                    .map(|offset| lane.read_array_byte(base, offset).unwrap_or(u8::MAX))
                    .collect();
                out.push((location, bytes));
            }
        }
        out
    }

    pub(crate) fn read_window_u8(
        &self,
        graphics_flash_bank: u32,
        window_offset: u32,
    ) -> Option<u8> {
        let (pair_index, lane, chip_offset) =
            match self.decode_window(graphics_flash_bank, window_offset)? {
                Cps3GraphicsFlashTarget::Unpopulated => {
                    return Some(CPS3_GRAPHICS_FLASH_OPEN_BUS_BYTE);
                }
                Cps3GraphicsFlashTarget::Chip {
                    pair,
                    lane,
                    chip_offset,
                } => (pair, lane, chip_offset),
            };
        let pair = self.pairs.get(pair_index)?;
        let location = if lane == 0 {
            pair.first_lane
        } else {
            pair.second_lane
        };
        let base = self.media.simm_lane(location)?.bytes();
        pair.lanes.get(lane)?.read_byte(base, chip_offset)
    }

    pub(crate) fn write_window_transaction(
        &mut self,
        graphics_flash_bank: u32,
        address: u32,
        bytes: &[u8],
    ) -> Result<(), Cps3GraphicsFlashError> {
        if bytes.is_empty() || bytes.len() > CPS3_GRAPHICS_FLASH_MAX_TRANSACTION_BYTE_LEN {
            return Err(Cps3GraphicsFlashError::InvalidTransactionByteLength {
                byte_len: bytes.len(),
            });
        }
        if !(CPS3_GRAPHICS_FLASH_BASE_ADDRESS..CPS3_GRAPHICS_FLASH_END_EXCLUSIVE_ADDRESS)
            .contains(&address)
        {
            return Err(Cps3GraphicsFlashError::TransactionOutsideWindow {
                address,
                byte_len: bytes.len(),
            });
        }
        let last_offset = u32::try_from(bytes.len() - 1).map_err(|_| {
            Cps3GraphicsFlashError::InvalidTransactionByteLength {
                byte_len: bytes.len(),
            }
        })?;
        let last_address = address.checked_add(last_offset).ok_or(
            Cps3GraphicsFlashError::TransactionOutsideWindow {
                address,
                byte_len: bytes.len(),
            },
        )?;
        if last_address >= CPS3_GRAPHICS_FLASH_END_EXCLUSIVE_ADDRESS {
            return Err(Cps3GraphicsFlashError::TransactionOutsideWindow {
                address,
                byte_len: bytes.len(),
            });
        }

        let mut selected = Vec::new();
        selected.try_reserve_exact(bytes.len()).map_err(|_| {
            Cps3GraphicsFlashError::TransactionPlanningAllocationFailed {
                byte_len: bytes.len(),
            }
        })?;

        let mut lane_states = Vec::new();
        for pair in &self.pairs {
            lane_states.push([pair.lanes[0].state, pair.lanes[1].state]);
        }

        let mut actions = Vec::new();
        actions.try_reserve_exact(bytes.len()).map_err(|_| {
            Cps3GraphicsFlashError::TransactionPlanningAllocationFailed {
                byte_len: bytes.len(),
            }
        })?;

        for (offset, value) in bytes.iter().copied().enumerate() {
            let byte_address = address
                .checked_add(u32::try_from(offset).map_err(|_| {
                    Cps3GraphicsFlashError::InvalidTransactionByteLength {
                        byte_len: bytes.len(),
                    }
                })?)
                .ok_or(Cps3GraphicsFlashError::TransactionOutsideWindow {
                    address,
                    byte_len: bytes.len(),
                })?;
            let window_offset = byte_address - CPS3_GRAPHICS_FLASH_BASE_ADDRESS;
            let (pair_index, lane, chip_offset) = match self
                .decode_window(graphics_flash_bank, window_offset)
                .ok_or(Cps3GraphicsFlashError::BankUnmapped {
                    address: byte_address,
                    graphics_flash_bank,
                })? {
                Cps3GraphicsFlashTarget::Unpopulated => continue,
                Cps3GraphicsFlashTarget::Chip {
                    pair,
                    lane,
                    chip_offset,
                } => (pair, lane, chip_offset),
            };
            selected.push((pair_index, lane));
            let (next_state, action) = match self.preview_lane_write(
                pair_index,
                lane,
                lane_states[pair_index][lane],
                chip_offset,
                value,
                byte_address,
            ) {
                Ok(preview) => preview,
                Err(error) => {
                    self.reset_selected_program_stages(&selected);
                    return Err(error);
                }
            };
            lane_states[pair_index][lane] = next_state;
            if let Some(action) = action {
                if actions.iter().any(|existing: &Cps3GraphicsFlashAction| {
                    existing.lane_key() == action.lane_key()
                }) {
                    self.reset_selected_program_stages(&selected);
                    return Err(
                        Cps3GraphicsFlashError::MultipleArrayOperationsInTransaction {
                            lane: action.lane_key().1 as u8,
                        },
                    );
                }
                actions.push(action);
            }
        }

        let mut prepared_pages = Vec::new();
        if prepared_pages.try_reserve_exact(actions.len()).is_err() {
            self.reset_selected_program_stages(&selected);
            return Err(
                Cps3GraphicsFlashError::TransactionPlanningAllocationFailed {
                    byte_len: bytes.len(),
                },
            );
        }
        for (action_index, action) in actions.iter().enumerate() {
            if let Cps3GraphicsFlashAction::Program {
                pair,
                lane,
                chip_offset,
                ..
            } = *action
            {
                let lane_u8 = lane as u8;
                let Some(flash_pair) = self.pairs.get(pair) else {
                    self.reset_selected_program_stages(&selected);
                    return Err(Cps3GraphicsFlashError::BackingLaneUnavailable { lane: lane_u8 });
                };
                let location = if lane == 0 {
                    flash_pair.first_lane
                } else {
                    flash_pair.second_lane
                };
                let Some(base) = self.media.simm_lane(location).map(|m| m.bytes()) else {
                    self.reset_selected_program_stages(&selected);
                    return Err(Cps3GraphicsFlashError::BackingLaneUnavailable { lane: lane_u8 });
                };
                let page =
                    match flash_pair.lanes[lane].prepare_owned_sector(base, chip_offset, lane_u8) {
                        Ok(page) => page,
                        Err(error) => {
                            self.reset_selected_program_stages(&selected);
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
                Cps3GraphicsFlashAction::Program {
                    pair,
                    lane,
                    chip_offset,
                    value,
                } => {
                    if let Some(flash_pair) = self.pairs.get_mut(pair) {
                        flash_pair.lanes[lane].commit_program(chip_offset, value, prepared_page);
                    }
                }
                Cps3GraphicsFlashAction::EraseSector {
                    pair,
                    lane,
                    chip_offset,
                } => {
                    if let Some(flash_pair) = self.pairs.get_mut(pair) {
                        flash_pair.lanes[lane].erase_sector(chip_offset);
                    }
                }
                Cps3GraphicsFlashAction::EraseChip { pair, lane } => {
                    if let Some(flash_pair) = self.pairs.get_mut(pair) {
                        flash_pair.lanes[lane].erase_chip();
                    }
                }
            }
        }

        for (pair, states) in self.pairs.iter_mut().zip(lane_states) {
            pair.lanes[0].state = states[0];
            pair.lanes[1].state = states[1];
        }
        Ok(())
    }

    fn reset_selected_program_stages(&mut self, selected: &[(usize, usize)]) {
        for &(pair, lane) in selected {
            if let Some(flash_pair) = self.pairs.get_mut(pair)
                && flash_pair.lanes[lane].state.command_stage
                    == Cps3GraphicsFlashCommandStage::Program
            {
                flash_pair.lanes[lane].state = Cps3GraphicsFlashLaneState::default();
            }
        }
    }

    fn decode_window(
        &self,
        graphics_flash_bank: u32,
        window_offset: u32,
    ) -> Option<Cps3GraphicsFlashTarget> {
        if window_offset >= CPS3_GRAPHICS_FLASH_PAIR_HALF_BYTE_LEN {
            return None;
        }
        let simm_slot_offset =
            u8::try_from(graphics_flash_bank / CPS3_GRAPHICS_FLASH_BANKS_PER_SIMM_SLOT).ok()?;
        let simm_slot = simm_slot_offset.checked_add(3)?;
        let first_lane_index =
            u8::try_from(graphics_flash_bank % CPS3_GRAPHICS_FLASH_BANKS_PER_SIMM_SLOT).ok()? & !1;
        let first_lane = Cps3SimmLocation::new(simm_slot, first_lane_index).ok()?;
        let second_lane = Cps3SimmLocation::new(simm_slot, first_lane_index | 1).ok()?;
        let Some(pair_index) = self
            .pairs
            .iter()
            .position(|pair| pair.first_lane == first_lane && pair.second_lane == second_lane)
        else {
            return Some(Cps3GraphicsFlashTarget::Unpopulated);
        };
        let lane = (window_offset & 1) as usize;
        let chip_offset = usize::try_from(
            (graphics_flash_bank & 1)
                .checked_mul(CPS3_GRAPHICS_FLASH_PAIR_HALF_BYTE_LEN / 2)?
                .checked_add(window_offset / 2)?,
        )
        .ok()?;
        let pair = self.pairs.get(pair_index)?;
        if chip_offset >= pair.chip_byte_len {
            return None;
        }
        Some(Cps3GraphicsFlashTarget::Chip {
            pair: pair_index,
            lane,
            chip_offset,
        })
    }

    fn preview_lane_write(
        &self,
        pair_index: usize,
        lane: usize,
        state: Cps3GraphicsFlashLaneState,
        chip_offset: usize,
        value: u8,
        address: u32,
    ) -> Result<(Cps3GraphicsFlashLaneState, Option<Cps3GraphicsFlashAction>), Cps3GraphicsFlashError>
    {
        let lane_u8 = lane as u8;
        let pair = self
            .pairs
            .get(pair_index)
            .ok_or(Cps3GraphicsFlashError::BackingLaneUnavailable { lane: lane_u8 })?;
        let location = if lane == 0 {
            pair.first_lane
        } else {
            pair.second_lane
        };
        let base = self
            .media
            .simm_lane(location)
            .ok_or(Cps3GraphicsFlashError::BackingLaneUnavailable { lane: lane_u8 })?
            .bytes();
        let flash_lane = pair
            .lanes
            .get(lane)
            .ok_or(Cps3GraphicsFlashError::BackingLaneUnavailable { lane: lane_u8 })?;
        let command_address = chip_offset & 0x7ff;
        if state.command_stage == Cps3GraphicsFlashCommandStage::Program {
            flash_lane.validate_program(base, chip_offset, value, address, lane_u8)?;
            return Ok((
                Cps3GraphicsFlashLaneState::default(),
                Some(Cps3GraphicsFlashAction::Program {
                    pair: pair_index,
                    lane,
                    chip_offset,
                    value,
                }),
            ));
        }
        if value == 0xf0 {
            return Ok((Cps3GraphicsFlashLaneState::default(), None));
        }
        if state.read_mode == Cps3GraphicsFlashReadMode::Autoselect {
            return Ok((Cps3GraphicsFlashLaneState::default(), None));
        }

        let next = match state.command_stage {
            Cps3GraphicsFlashCommandStage::Read => {
                if command_address == CPS3_GRAPHICS_FLASH_UNLOCK_FIRST_ADDRESS && value == 0xaa {
                    Cps3GraphicsFlashLaneState {
                        read_mode: Cps3GraphicsFlashReadMode::Array,
                        command_stage: Cps3GraphicsFlashCommandStage::UnlockFirst,
                    }
                } else {
                    Cps3GraphicsFlashLaneState::default()
                }
            }
            Cps3GraphicsFlashCommandStage::UnlockFirst => {
                if command_address == CPS3_GRAPHICS_FLASH_UNLOCK_SECOND_ADDRESS && value == 0x55 {
                    Cps3GraphicsFlashLaneState {
                        read_mode: Cps3GraphicsFlashReadMode::Array,
                        command_stage: Cps3GraphicsFlashCommandStage::UnlockSecond,
                    }
                } else {
                    Cps3GraphicsFlashLaneState::default()
                }
            }
            Cps3GraphicsFlashCommandStage::UnlockSecond => {
                if command_address != CPS3_GRAPHICS_FLASH_UNLOCK_FIRST_ADDRESS {
                    Cps3GraphicsFlashLaneState::default()
                } else {
                    match value {
                        0x90 => Cps3GraphicsFlashLaneState {
                            read_mode: Cps3GraphicsFlashReadMode::Autoselect,
                            command_stage: Cps3GraphicsFlashCommandStage::Read,
                        },
                        0xa0 => Cps3GraphicsFlashLaneState {
                            read_mode: Cps3GraphicsFlashReadMode::Array,
                            command_stage: Cps3GraphicsFlashCommandStage::Program,
                        },
                        0x80 => Cps3GraphicsFlashLaneState {
                            read_mode: Cps3GraphicsFlashReadMode::Array,
                            command_stage: Cps3GraphicsFlashCommandStage::EraseUnlockFirst,
                        },
                        _ => Cps3GraphicsFlashLaneState::default(),
                    }
                }
            }
            Cps3GraphicsFlashCommandStage::EraseUnlockFirst => {
                if command_address == CPS3_GRAPHICS_FLASH_UNLOCK_FIRST_ADDRESS && value == 0xaa {
                    Cps3GraphicsFlashLaneState {
                        read_mode: Cps3GraphicsFlashReadMode::Array,
                        command_stage: Cps3GraphicsFlashCommandStage::EraseUnlockSecond,
                    }
                } else {
                    Cps3GraphicsFlashLaneState::default()
                }
            }
            Cps3GraphicsFlashCommandStage::EraseUnlockSecond => {
                if command_address == CPS3_GRAPHICS_FLASH_UNLOCK_SECOND_ADDRESS && value == 0x55 {
                    Cps3GraphicsFlashLaneState {
                        read_mode: Cps3GraphicsFlashReadMode::Array,
                        command_stage: Cps3GraphicsFlashCommandStage::EraseConfirm,
                    }
                } else {
                    Cps3GraphicsFlashLaneState::default()
                }
            }
            Cps3GraphicsFlashCommandStage::EraseConfirm => match value {
                0x10 if command_address == CPS3_GRAPHICS_FLASH_UNLOCK_FIRST_ADDRESS => {
                    return Ok((
                        Cps3GraphicsFlashLaneState::default(),
                        Some(Cps3GraphicsFlashAction::EraseChip {
                            pair: pair_index,
                            lane,
                        }),
                    ));
                }
                0x30 => {
                    return Ok((
                        Cps3GraphicsFlashLaneState::default(),
                        Some(Cps3GraphicsFlashAction::EraseSector {
                            pair: pair_index,
                            lane,
                            chip_offset,
                        }),
                    ));
                }
                _ => Cps3GraphicsFlashLaneState::default(),
            },
            Cps3GraphicsFlashCommandStage::Program => Cps3GraphicsFlashLaneState::default(),
        };
        Ok((next, None))
    }
}

/// A failure at the session-local graphics-flash boundary.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Cps3GraphicsFlashError {
    MissingInstalledLane {
        location: Cps3SimmLocation,
    },
    UnequalLaneByteLength {
        first: Cps3SimmLocation,
        first_byte_len: usize,
        second: Cps3SimmLocation,
        second_byte_len: usize,
    },
    InvalidLaneByteLength {
        lane: u8,
        byte_len: usize,
    },
    BackingLaneUnavailable {
        lane: u8,
    },
    InvalidChipOffset {
        lane: u8,
        chip_offset: usize,
    },
    InvalidTransactionByteLength {
        byte_len: usize,
    },
    TransactionOutsideWindow {
        address: u32,
        byte_len: usize,
    },
    BankUnmapped {
        address: u32,
        graphics_flash_bank: u32,
    },
    TransactionPlanningAllocationFailed {
        byte_len: usize,
    },
    OverlayAllocationFailed {
        lane: u8,
        sector: usize,
    },
    MultipleArrayOperationsInTransaction {
        lane: u8,
    },
    ProgramRequiresErase {
        address: u32,
        lane: u8,
    },
    PairAllocationFailed {
        pair_count: usize,
    },
}

impl fmt::Display for Cps3GraphicsFlashError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingInstalledLane { location } => write!(
                formatter,
                "graphics-flash requires missing installed {location}"
            ),
            Self::UnequalLaneByteLength {
                first,
                first_byte_len,
                second,
                second_byte_len,
            } => write!(
                formatter,
                "graphics-flash pair {first}/{second} has unequal lane lengths {first_byte_len}/{second_byte_len}"
            ),
            Self::InvalidLaneByteLength { lane, byte_len } => write!(
                formatter,
                "graphics-flash lane {lane} has unsupported byte length {byte_len}"
            ),
            Self::BackingLaneUnavailable { lane } => write!(
                formatter,
                "graphics-flash lane {lane} lost its immutable backing"
            ),
            Self::InvalidChipOffset { lane, chip_offset } => write!(
                formatter,
                "graphics-flash lane {lane} offset {chip_offset:#x} is outside its device capacity"
            ),
            Self::InvalidTransactionByteLength { byte_len } => write!(
                formatter,
                "graphics-flash transaction has unsupported byte length {byte_len}"
            ),
            Self::TransactionOutsideWindow { address, byte_len } => write!(
                formatter,
                "graphics-flash transaction at {address:#010x} with {byte_len} bytes is outside 0x04200000"
            ),
            Self::BankUnmapped {
                address,
                graphics_flash_bank,
            } => write!(
                formatter,
                "graphics-flash address {address:#010x} selects unmapped bank {graphics_flash_bank:#010x}"
            ),
            Self::TransactionPlanningAllocationFailed { byte_len } => write!(
                formatter,
                "could not plan a {byte_len}-byte graphics-flash transaction"
            ),
            Self::OverlayAllocationFailed { lane, sector } => write!(
                formatter,
                "could not allocate graphics-flash overlay for lane {lane} sector {sector}"
            ),
            Self::MultipleArrayOperationsInTransaction { lane } => write!(
                formatter,
                "graphics-flash transaction requests multiple array operations on lane {lane}"
            ),
            Self::ProgramRequiresErase { address, lane } => write!(
                formatter,
                "graphics-flash lane {lane} needs erase before programming {address:#010x}"
            ),
            Self::PairAllocationFailed { pair_count } => write!(
                formatter,
                "could not allocate graphics-flash state for {pair_count} pairs"
            ),
        }
    }
}

impl std::error::Error for Cps3GraphicsFlashError {}
