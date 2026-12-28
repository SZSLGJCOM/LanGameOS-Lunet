//! CPS-3 score-screen byte-lane RAM and write-only register state.

use lgemu_sh2::Sh2Endianness;

pub const CPS3_SCORE_SCREEN_RAM_BASE_ADDRESS: u32 = 0x0504_0000;
pub const CPS3_SCORE_SCREEN_RAM_END_EXCLUSIVE_ADDRESS: u32 = 0x0505_0000;
pub const CPS3_SCORE_SCREEN_REGISTER_BASE_ADDRESS: u32 = 0x0505_0000;
pub const CPS3_SCORE_SCREEN_REGISTER_END_EXCLUSIVE_ADDRESS: u32 = 0x0505_002c;
pub const CPS3_SCORE_SCREEN_RAM_BYTE_LEN: usize = 0x8000;

const CPS3_SCORE_SCREEN_REGISTER_COUNT: usize = 0x16;

/// Last mapped score-screen register write not assigned a known retained effect.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, langameos_codec::SchemaWrite, langameos_codec::SchemaRead,
)]
#[wincode(crate = "langameos_codec::__wincode")]
pub struct Cps3UnknownScoreScreenRegisterWrite {
    offset: u8,
    value: u8,
}

impl Cps3UnknownScoreScreenRegisterWrite {
    pub const fn offset(self) -> u8 {
        self.offset
    }

    pub const fn value(self) -> u8 {
        self.value
    }
}

/// Register-visible score-screen checkpoint with bounded unknown-write diagnostics.
#[derive(
    Debug,
    Clone,
    Copy,
    Default,
    PartialEq,
    Eq,
    langameos_codec::SchemaWrite,
    langameos_codec::SchemaRead,
)]
#[wincode(crate = "langameos_codec::__wincode")]
pub struct Cps3ScoreScreenState {
    horizontal_scroll: u16,
    vertical_scroll: u16,
    palette_base: u8,
    unknown_register_write_count: u32,
    last_unknown_register_write: Option<Cps3UnknownScoreScreenRegisterWrite>,
}

/// Immutable compact score-screen RAM and register state for one renderer pass.
///
/// The RAM slice represents only the physically selected byte lanes. It does
/// not expose the masked-out CPU bus lanes or permit mutation.
#[derive(Debug, Clone, Copy)]
pub struct Cps3ScoreScreenRenderView<'a> {
    ram: &'a [u8],
    state: Cps3ScoreScreenState,
}

impl<'a> Cps3ScoreScreenRenderView<'a> {
    pub fn ram(self) -> &'a [u8] {
        self.ram
    }

    pub const fn state(self) -> Cps3ScoreScreenState {
        self.state
    }
}

impl Cps3ScoreScreenState {
    pub const fn horizontal_scroll(self) -> u16 {
        self.horizontal_scroll
    }

    pub const fn vertical_scroll(self) -> u16 {
        self.vertical_scroll
    }

    pub const fn palette_base(self) -> u8 {
        self.palette_base
    }

    pub const fn unknown_register_write_count(self) -> u32 {
        self.unknown_register_write_count
    }

    pub const fn last_unknown_register_write(self) -> Option<Cps3UnknownScoreScreenRegisterWrite> {
        self.last_unknown_register_write
    }
}

#[derive(Clone, langameos_codec::SchemaWrite, langameos_codec::SchemaRead)]
#[wincode(crate = "langameos_codec::__wincode")]
pub(crate) struct Cps3ScoreScreen {
    ram: Box<[u8]>,
    state: Cps3ScoreScreenState,
}

impl Default for Cps3ScoreScreen {
    fn default() -> Self {
        Self {
            ram: vec![0; CPS3_SCORE_SCREEN_RAM_BYTE_LEN].into_boxed_slice(),
            state: Cps3ScoreScreenState::default(),
        }
    }
}

impl Cps3ScoreScreen {
    pub(crate) fn validate_state(&self) -> Result<(), crate::Cps3StateError> {
        crate::state::require(
            self.ram.len() == CPS3_SCORE_SCREEN_RAM_BYTE_LEN,
            "score-screen RAM size",
        )
    }

    pub(crate) const fn state(&self) -> Cps3ScoreScreenState {
        self.state
    }

    pub(crate) fn render_view(&self) -> Cps3ScoreScreenRenderView<'_> {
        Cps3ScoreScreenRenderView {
            ram: &self.ram,
            state: self.state,
        }
    }

    pub(crate) fn ram_byte(&self, offset: usize) -> Option<u8> {
        self.ram.get(offset).copied()
    }

    pub(crate) fn read_u8(&self, address: u32) -> Option<u8> {
        if let Some(offset) = selected_byte_offset(
            address,
            CPS3_SCORE_SCREEN_RAM_BASE_ADDRESS,
            CPS3_SCORE_SCREEN_RAM_END_EXCLUSIVE_ADDRESS,
        ) {
            return self.ram.get(offset).copied();
        }
        if masked_out_byte_lane(
            address,
            CPS3_SCORE_SCREEN_RAM_BASE_ADDRESS,
            CPS3_SCORE_SCREEN_RAM_END_EXCLUSIVE_ADDRESS,
        ) || masked_out_byte_lane(
            address,
            CPS3_SCORE_SCREEN_REGISTER_BASE_ADDRESS,
            CPS3_SCORE_SCREEN_REGISTER_END_EXCLUSIVE_ADDRESS,
        ) {
            return Some(0);
        }
        if (CPS3_SCORE_SCREEN_REGISTER_BASE_ADDRESS
            ..CPS3_SCORE_SCREEN_REGISTER_END_EXCLUSIVE_ADDRESS)
            .contains(&address)
        {
            return Some(0);
        }
        None
    }

    pub(crate) fn read_u16(&self, address: u32, endianness: Sh2Endianness) -> Option<u16> {
        if mapped_span(
            address,
            2,
            1,
            CPS3_SCORE_SCREEN_REGISTER_BASE_ADDRESS,
            CPS3_SCORE_SCREEN_REGISTER_END_EXCLUSIVE_ADDRESS,
        ) {
            return Some(0);
        }
        let bytes = self.read_ram_transaction::<2>(address, 1)?;
        Some(match endianness {
            Sh2Endianness::Big => u16::from_be_bytes(bytes),
            Sh2Endianness::Little => u16::from_le_bytes(bytes),
        })
    }

    pub(crate) fn read_u32(&self, address: u32, endianness: Sh2Endianness) -> Option<u32> {
        if mapped_span(
            address,
            4,
            3,
            CPS3_SCORE_SCREEN_REGISTER_BASE_ADDRESS,
            CPS3_SCORE_SCREEN_REGISTER_END_EXCLUSIVE_ADDRESS,
        ) {
            return Some(0);
        }
        let bytes = self.read_ram_transaction::<4>(address, 3)?;
        Some(match endianness {
            Sh2Endianness::Big => u32::from_be_bytes(bytes),
            Sh2Endianness::Little => u32::from_le_bytes(bytes),
        })
    }

    pub(crate) fn write_u8(&mut self, address: u32, value: u8) -> bool {
        if let Some(offset) = selected_byte_offset(
            address,
            CPS3_SCORE_SCREEN_RAM_BASE_ADDRESS,
            CPS3_SCORE_SCREEN_RAM_END_EXCLUSIVE_ADDRESS,
        ) {
            self.ram[offset] = value;
            return true;
        }
        if let Some(offset) = selected_byte_offset(
            address,
            CPS3_SCORE_SCREEN_REGISTER_BASE_ADDRESS,
            CPS3_SCORE_SCREEN_REGISTER_END_EXCLUSIVE_ADDRESS,
        ) {
            self.write_register(offset, value);
            return true;
        }
        if masked_out_byte_lane(
            address,
            CPS3_SCORE_SCREEN_RAM_BASE_ADDRESS,
            CPS3_SCORE_SCREEN_RAM_END_EXCLUSIVE_ADDRESS,
        ) || masked_out_byte_lane(
            address,
            CPS3_SCORE_SCREEN_REGISTER_BASE_ADDRESS,
            CPS3_SCORE_SCREEN_REGISTER_END_EXCLUSIVE_ADDRESS,
        ) {
            return true;
        }
        false
    }

    pub(crate) fn write_u16(&mut self, address: u32, bytes: [u8; 2]) -> bool {
        self.write_transaction(address, &bytes, 1)
    }

    pub(crate) fn write_u32(&mut self, address: u32, bytes: [u8; 4]) -> bool {
        self.write_transaction(address, &bytes, 3)
    }

    fn read_ram_transaction<const N: usize>(
        &self,
        address: u32,
        alignment_mask: u32,
    ) -> Option<[u8; N]> {
        if !mapped_span(
            address,
            N,
            alignment_mask,
            CPS3_SCORE_SCREEN_RAM_BASE_ADDRESS,
            CPS3_SCORE_SCREEN_RAM_END_EXCLUSIVE_ADDRESS,
        ) {
            return None;
        }
        let mut bytes = [0; N];
        for (lane, byte) in bytes.iter_mut().enumerate() {
            let lane_address = address + lane as u32;
            if let Some(offset) = selected_byte_offset(
                lane_address,
                CPS3_SCORE_SCREEN_RAM_BASE_ADDRESS,
                CPS3_SCORE_SCREEN_RAM_END_EXCLUSIVE_ADDRESS,
            ) {
                *byte = self.ram[offset];
            }
        }
        Some(bytes)
    }

    fn write_transaction(&mut self, address: u32, bytes: &[u8], alignment_mask: u32) -> bool {
        let ram = mapped_span(
            address,
            bytes.len(),
            alignment_mask,
            CPS3_SCORE_SCREEN_RAM_BASE_ADDRESS,
            CPS3_SCORE_SCREEN_RAM_END_EXCLUSIVE_ADDRESS,
        );
        let registers = mapped_span(
            address,
            bytes.len(),
            alignment_mask,
            CPS3_SCORE_SCREEN_REGISTER_BASE_ADDRESS,
            CPS3_SCORE_SCREEN_REGISTER_END_EXCLUSIVE_ADDRESS,
        );
        if !ram && !registers {
            return false;
        }
        for (lane, value) in bytes.iter().copied().enumerate() {
            let lane_address = address + lane as u32;
            if ram {
                if let Some(offset) = selected_byte_offset(
                    lane_address,
                    CPS3_SCORE_SCREEN_RAM_BASE_ADDRESS,
                    CPS3_SCORE_SCREEN_RAM_END_EXCLUSIVE_ADDRESS,
                ) {
                    self.ram[offset] = value;
                }
            } else if let Some(offset) = selected_byte_offset(
                lane_address,
                CPS3_SCORE_SCREEN_REGISTER_BASE_ADDRESS,
                CPS3_SCORE_SCREEN_REGISTER_END_EXCLUSIVE_ADDRESS,
            ) {
                self.write_register(offset, value);
            }
        }
        true
    }

    fn write_register(&mut self, offset: usize, value: u8) {
        debug_assert!(offset < CPS3_SCORE_SCREEN_REGISTER_COUNT);
        match offset {
            0x07 => {
                self.state.horizontal_scroll =
                    (self.state.horizontal_scroll & 0xff00) | u16::from(value);
            }
            0x08 => {
                self.state.horizontal_scroll =
                    (self.state.horizontal_scroll & 0x00ff) | (u16::from(value) << 8);
            }
            0x10 => {
                self.state.vertical_scroll =
                    (self.state.vertical_scroll & 0xff00) | u16::from(value);
            }
            0x11 => {
                self.state.vertical_scroll =
                    (self.state.vertical_scroll & 0x00ff) | (u16::from(value) << 8);
            }
            0x12 => self.state.palette_base = value,
            0x14 => {}
            _ => {
                self.state.unknown_register_write_count =
                    self.state.unknown_register_write_count.saturating_add(1);
                self.state.last_unknown_register_write =
                    Some(Cps3UnknownScoreScreenRegisterWrite {
                        offset: offset as u8,
                        value,
                    });
            }
        }
    }
}

fn selected_byte_offset(address: u32, base: u32, end: u32) -> Option<usize> {
    if !(base..end).contains(&address) || (address - base) & 1 == 0 {
        return None;
    }
    usize::try_from((address - base) >> 1).ok()
}

fn masked_out_byte_lane(address: u32, base: u32, end: u32) -> bool {
    (base..end).contains(&address) && (address - base) & 1 == 0
}

fn mapped_span(address: u32, byte_len: usize, alignment_mask: u32, base: u32, end: u32) -> bool {
    if address & alignment_mask != 0 {
        return false;
    }
    let Ok(byte_len) = u32::try_from(byte_len) else {
        return false;
    };
    address
        .checked_add(byte_len)
        .is_some_and(|transaction_end| base <= address && transaction_end <= end)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ram_compresses_selected_physical_byte_lanes_for_all_cpu_widths() {
        let mut score = Cps3ScoreScreen::default();
        assert!(score.write_u32(
            CPS3_SCORE_SCREEN_RAM_BASE_ADDRESS,
            0x1122_3344_u32.to_be_bytes()
        ));
        assert_eq!(score.ram_byte(0), Some(0x22));
        assert_eq!(score.ram_byte(1), Some(0x44));
        assert_eq!(
            score.read_u32(CPS3_SCORE_SCREEN_RAM_BASE_ADDRESS, Sh2Endianness::Big),
            Some(0x0022_0044)
        );
        assert!(score.write_u16(
            CPS3_SCORE_SCREEN_RAM_BASE_ADDRESS + 4,
            0x5566_u16.to_be_bytes()
        ));
        assert_eq!(
            score.read_u8(CPS3_SCORE_SCREEN_RAM_BASE_ADDRESS + 5),
            Some(0x66)
        );
        assert_eq!(
            score.read_u8(CPS3_SCORE_SCREEN_RAM_BASE_ADDRESS + 4),
            Some(0)
        );
        assert!(score.write_u8(CPS3_SCORE_SCREEN_RAM_BASE_ADDRESS + 4, 0xff));
        assert_eq!(score.ram_byte(2), Some(0x66));
    }

    #[test]
    fn write_only_register_lanes_retain_scroll_state_and_bound_unknown_diagnostics() {
        let mut score = Cps3ScoreScreen::default();
        let register_address =
            |offset: u32| CPS3_SCORE_SCREEN_REGISTER_BASE_ADDRESS + offset * 2 + 1;

        assert!(score.write_u8(register_address(7), 0x34));
        assert!(score.write_u8(register_address(8), 0x12));
        assert!(score.write_u8(register_address(0x10), 0x78));
        assert!(score.write_u8(register_address(0x11), 0x56));
        assert!(score.write_u8(register_address(0x12), 0x9a));
        assert_eq!(score.state().horizontal_scroll(), 0x1234);
        assert_eq!(score.state().vertical_scroll(), 0x5678);
        assert_eq!(score.state().palette_base(), 0x9a);

        assert!(score.write_u8(register_address(0), 0x75));
        assert_eq!(score.state().unknown_register_write_count(), 1);
        assert_eq!(
            score
                .state()
                .last_unknown_register_write()
                .map(|write| (write.offset(), write.value())),
            Some((0, 0x75))
        );
        assert!(score.write_u8(CPS3_SCORE_SCREEN_REGISTER_BASE_ADDRESS, 0));
        assert_eq!(score.state().unknown_register_write_count(), 1);
        let state_before_reads = score.state();
        assert_eq!(
            score.read_u8(CPS3_SCORE_SCREEN_REGISTER_BASE_ADDRESS),
            Some(0)
        );
        assert_eq!(score.read_u8(register_address(7)), Some(0));
        assert_eq!(
            score.read_u16(CPS3_SCORE_SCREEN_REGISTER_BASE_ADDRESS, Sh2Endianness::Big),
            Some(0)
        );
        assert_eq!(
            score.read_u32(CPS3_SCORE_SCREEN_REGISTER_BASE_ADDRESS, Sh2Endianness::Big),
            Some(0)
        );
        assert_eq!(score.state(), state_before_reads);
        assert!(!score.write_u8(CPS3_SCORE_SCREEN_REGISTER_END_EXCLUSIVE_ADDRESS, 0));
        assert_eq!(
            score.read_u8(CPS3_SCORE_SCREEN_REGISTER_END_EXCLUSIVE_ADDRESS),
            None
        );
        assert_eq!(
            score.read_u16(
                CPS3_SCORE_SCREEN_REGISTER_END_EXCLUSIVE_ADDRESS - 1,
                Sh2Endianness::Big
            ),
            None
        );
    }
}
