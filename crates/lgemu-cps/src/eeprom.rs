//! 93C46 serial EEPROM (1 Kbit) as wired on CPS-1 boards.
//!
//! Both the CPS-QSound D-board (8-bit organisation) and the Pang! 3 B-board
//! (16-bit organisation, gated by the Mach215) drive DI from bit 0, CLK from
//! bit 6 and CS from bit 7 of the low byte of their EEPROM output port, and
//! return DO on bit 0 of the matching input port. The device starts erased, as
//! an uninitialised physical EEPROM does.

/// Cell width selected by the ORG pin.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Eeprom93C46Organization {
    /// 128 cells of 8 bits, 7 address bits.
    EightBit,
    /// 64 cells of 16 bits, 6 address bits.
    SixteenBit,
}

impl Eeprom93C46Organization {
    const fn address_bits(self) -> u8 {
        match self {
            Self::EightBit => 7,
            Self::SixteenBit => 6,
        }
    }

    const fn data_bits(self) -> u8 {
        match self {
            Self::EightBit => 8,
            Self::SixteenBit => 16,
        }
    }

    const fn cells(self) -> usize {
        1 << self.address_bits()
    }

    const fn erased(self) -> u16 {
        match self {
            Self::EightBit => 0x00ff,
            Self::SixteenBit => 0xffff,
        }
    }
}

const MAX_CELLS: usize = 128;

#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
enum Phase {
    AwaitStart,
    Opcode {
        value: u8,
        bits: u8,
    },
    Address {
        opcode: u8,
        value: u8,
        bits: u8,
    },
    WriteData {
        address: u8,
        value: u16,
        bits: u8,
    },
    WriteAllData {
        value: u16,
        bits: u8,
    },
    ReadData {
        address: u8,
        value: u16,
        bits_remaining: u8,
    },
}

/// Serializable cells and serial-interface state of one [`Eeprom93C46`]. The
/// organization is construction-time wiring and is never taken from a state.
#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
pub(crate) struct Eeprom93C46State {
    cells: Vec<u16>,
    chip_select: bool,
    clock: bool,
    data_out: bool,
    write_enabled: bool,
    phase: Phase,
}

#[derive(Clone, Debug)]
pub(crate) struct Eeprom93C46 {
    organization: Eeprom93C46Organization,
    cells: Box<[u16; MAX_CELLS]>,
    chip_select: bool,
    clock: bool,
    data_out: bool,
    write_enabled: bool,
    phase: Phase,
}

impl Eeprom93C46 {
    pub(crate) fn new(organization: Eeprom93C46Organization) -> Self {
        Self {
            organization,
            cells: Box::new([organization.erased(); MAX_CELLS]),
            chip_select: false,
            clock: false,
            data_out: true,
            write_enabled: false,
            phase: Phase::AwaitStart,
        }
    }

    pub(crate) fn export_state(&self) -> Eeprom93C46State {
        Eeprom93C46State {
            cells: self.cells[..self.organization.cells()].to_vec(),
            chip_select: self.chip_select,
            clock: self.clock,
            data_out: self.data_out,
            write_enabled: self.write_enabled,
            phase: self.phase,
        }
    }

    /// Validates `state` against this device's organization, then applies it.
    pub(crate) fn import_state(&mut self, state: &Eeprom93C46State) -> Result<(), String> {
        let organization = self.organization;
        let cells = organization.cells();
        let address_ok = |address: u8| usize::from(address) < cells;
        let phase_ok = match state.phase {
            Phase::AwaitStart => true,
            Phase::Opcode { bits, .. } => bits < 2,
            Phase::Address { opcode, bits, .. } => opcode < 4 && bits < organization.address_bits(),
            Phase::WriteData { address, bits, .. } => {
                address_ok(address) && bits < organization.data_bits()
            }
            Phase::WriteAllData { bits, .. } => bits < organization.data_bits(),
            Phase::ReadData {
                address,
                bits_remaining,
                ..
            } => address_ok(address) && bits_remaining <= organization.data_bits(),
        };
        if state.cells.len() != cells
            || state
                .cells
                .iter()
                .any(|cell| cell & !organization.erased() != 0)
            || !phase_ok
        {
            return Err("CPS-1 93C46 EEPROM state does not match its organization".to_owned());
        }
        self.cells[..cells].copy_from_slice(&state.cells);
        self.chip_select = state.chip_select;
        self.clock = state.clock;
        self.data_out = state.data_out;
        self.write_enabled = state.write_enabled;
        self.phase = state.phase;
        Ok(())
    }

    /// DO, presented on bit 0 of the board's EEPROM input port.
    pub(crate) fn output_bit(&self) -> u8 {
        u8::from(self.data_out)
    }

    /// Applies one write of the board's EEPROM output byte (DI bit 0, CLK bit 6, CS bit 7).
    pub(crate) fn write_control_byte(&mut self, value: u8) {
        let next_chip_select = value & 0x80 != 0;
        let next_clock = value & 0x40 != 0;
        let data_in = value & 0x01 != 0;

        if !next_chip_select {
            self.chip_select = false;
            self.clock = next_clock;
            self.reset_command();
            return;
        }

        if !self.chip_select {
            self.reset_command();
        }
        if !self.clock && next_clock {
            self.clock_rising(data_in);
        }
        self.chip_select = true;
        self.clock = next_clock;
    }

    fn reset_command(&mut self) {
        self.phase = Phase::AwaitStart;
        self.data_out = true;
    }

    fn data_mask(&self) -> u16 {
        self.organization.erased()
    }

    fn clock_rising(&mut self, data_in: bool) {
        let data_bits = self.organization.data_bits();
        self.phase = match self.phase {
            Phase::AwaitStart => {
                if data_in {
                    Phase::Opcode { value: 0, bits: 0 }
                } else {
                    Phase::AwaitStart
                }
            }
            Phase::Opcode { value, bits } => {
                let value = (value << 1) | u8::from(data_in);
                if bits + 1 == 2 {
                    Phase::Address {
                        opcode: value,
                        value: 0,
                        bits: 0,
                    }
                } else {
                    Phase::Opcode {
                        value,
                        bits: bits + 1,
                    }
                }
            }
            Phase::Address {
                opcode,
                value,
                bits,
            } => {
                let value = (value << 1) | u8::from(data_in);
                if bits + 1 == self.organization.address_bits() {
                    self.complete_address(opcode, value)
                } else {
                    Phase::Address {
                        opcode,
                        value,
                        bits: bits + 1,
                    }
                }
            }
            Phase::WriteData {
                address,
                value,
                bits,
            } => {
                let value = (value << 1) | u16::from(data_in);
                if bits + 1 == data_bits {
                    if self.write_enabled {
                        self.cells[usize::from(address)] = value & self.data_mask();
                    }
                    Phase::AwaitStart
                } else {
                    Phase::WriteData {
                        address,
                        value,
                        bits: bits + 1,
                    }
                }
            }
            Phase::WriteAllData { value, bits } => {
                let value = (value << 1) | u16::from(data_in);
                if bits + 1 == data_bits {
                    if self.write_enabled {
                        let cells = self.organization.cells();
                        let value = value & self.data_mask();
                        self.cells[..cells].fill(value);
                    }
                    Phase::AwaitStart
                } else {
                    Phase::WriteAllData {
                        value,
                        bits: bits + 1,
                    }
                }
            }
            Phase::ReadData {
                address,
                value,
                bits_remaining,
            } => self.advance_read(address, value, bits_remaining),
        };
    }

    fn complete_address(&mut self, opcode: u8, address: u8) -> Phase {
        let address_bits = self.organization.address_bits();
        match opcode {
            0b10 => self.begin_read(address),
            0b01 => Phase::WriteData {
                address,
                value: 0,
                bits: 0,
            },
            0b11 => {
                if self.write_enabled {
                    self.cells[usize::from(address)] = self.organization.erased();
                }
                Phase::AwaitStart
            }
            0b00 => match address >> (address_bits - 2) {
                0b00 => {
                    self.write_enabled = false;
                    Phase::AwaitStart
                }
                0b01 => Phase::WriteAllData { value: 0, bits: 0 },
                0b10 => {
                    if self.write_enabled {
                        let cells = self.organization.cells();
                        self.cells[..cells].fill(self.organization.erased());
                    }
                    Phase::AwaitStart
                }
                _ => {
                    self.write_enabled = true;
                    Phase::AwaitStart
                }
            },
            _ => unreachable!("93C46 opcode is two bits"),
        }
    }

    /// The last address bit is followed by a dummy 0 on DO; data bits appear on
    /// the following rising clock edges, most significant bit first.
    fn begin_read(&mut self, address: u8) -> Phase {
        self.data_out = false;
        Phase::ReadData {
            address,
            value: self.cells[usize::from(address)],
            bits_remaining: self.organization.data_bits(),
        }
    }

    fn advance_read(&mut self, address: u8, value: u16, bits_remaining: u8) -> Phase {
        if bits_remaining > 0 {
            let msb = 1 << (self.organization.data_bits() - 1);
            self.data_out = value & msb != 0;
            return Phase::ReadData {
                address,
                value: (value << 1) & self.data_mask(),
                bits_remaining: bits_remaining - 1,
            };
        }

        // Sequential reads continue with the next cell (without another dummy
        // bit) while CS stays asserted.
        let address = (usize::from(address) + 1) & (self.organization.cells() - 1);
        let address = address as u8;
        self.advance_read(
            address,
            self.cells[usize::from(address)],
            self.organization.data_bits(),
        )
    }

    /// Persistent cell image for host NVRAM files: 128 bytes for both
    /// organisations (8-bit cells as raw bytes, 16-bit cells as big-endian words).
    /// Mid-command serial state is omitted; import restores an idle interface,
    /// as if the programmed chip were fitted at cold boot.
    pub(crate) fn export_cell_image(&self) -> Vec<u8> {
        let cells = self.organization.cells();
        match self.organization {
            Eeprom93C46Organization::EightBit => {
                self.cells[..cells].iter().map(|cell| *cell as u8).collect()
            }
            Eeprom93C46Organization::SixteenBit => {
                let mut image = Vec::with_capacity(cells * 2);
                for &cell in &self.cells[..cells] {
                    image.extend_from_slice(&cell.to_be_bytes());
                }
                image
            }
        }
    }

    /// Replaces only persistent cells and returns the serial interface to idle.
    pub(crate) fn import_cell_image(&mut self, bytes: &[u8]) -> Result<(), String> {
        let cells = self.organization.cells();
        let expected = match self.organization {
            Eeprom93C46Organization::EightBit => cells,
            Eeprom93C46Organization::SixteenBit => cells * 2,
        };
        if bytes.len() != expected {
            return Err(format!(
                "93C46 EEPROM image must be exactly {expected} bytes; received {}",
                bytes.len()
            ));
        }
        match self.organization {
            Eeprom93C46Organization::EightBit => {
                for (dst, &src) in self.cells[..cells].iter_mut().zip(bytes.iter()) {
                    *dst = u16::from(src);
                }
            }
            Eeprom93C46Organization::SixteenBit => {
                for (index, dst) in self.cells[..cells].iter_mut().enumerate() {
                    *dst = u16::from_be_bytes([bytes[index * 2], bytes[index * 2 + 1]]);
                }
            }
        }
        self.chip_select = false;
        self.clock = false;
        self.data_out = true;
        self.write_enabled = false;
        self.phase = Phase::AwaitStart;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn clock_bit(eeprom: &mut Eeprom93C46, bit: bool) -> u8 {
        let data = u8::from(bit);
        eeprom.write_control_byte(0x80 | data);
        eeprom.write_control_byte(0xc0 | data);
        eeprom.output_bit()
    }

    fn send(eeprom: &mut Eeprom93C46, value: u32, bits: u8) {
        for bit in (0..bits).rev() {
            clock_bit(eeprom, value >> bit & 1 != 0);
        }
    }

    fn deselect(eeprom: &mut Eeprom93C46) {
        eeprom.write_control_byte(0x00);
    }

    #[test]
    fn sixteen_bit_organisation_writes_and_reads_back_one_word() {
        let mut eeprom = Eeprom93C46::new(Eeprom93C46Organization::SixteenBit);
        // EWEN: start bit, opcode 00, address 11xxxx.
        send(&mut eeprom, 0b1_0011_0000, 9);
        deselect(&mut eeprom);
        // WRITE address 5 with 0xa55a: start bit, opcode 01, 6 address bits, then 16 data bits.
        send(&mut eeprom, 0b1_0100_0101, 9);
        send(&mut eeprom, 0xa55a, 16);
        deselect(&mut eeprom);

        // READ address 5 (start bit, opcode 10): a dummy 0 follows the address, then 16 data bits.
        send(&mut eeprom, 0b1_1000_0101, 9);
        assert_eq!(eeprom.output_bit(), 0);
        let mut value = 0u16;
        for _ in 0..16 {
            value = (value << 1) | u16::from(clock_bit(&mut eeprom, false));
        }
        assert_eq!(value, 0xa55a);
    }

    #[test]
    fn writes_are_ignored_until_enabled() {
        let mut eeprom = Eeprom93C46::new(Eeprom93C46Organization::EightBit);
        send(&mut eeprom, 0b10_1000_0011, 10);
        send(&mut eeprom, 0x12, 8);
        deselect(&mut eeprom);

        send(&mut eeprom, 0b11_0000_0011, 10);
        let mut value = 0u8;
        for _ in 0..8 {
            value = (value << 1) | clock_bit(&mut eeprom, false);
        }
        assert_eq!(value, 0xff);
    }

    fn program_sixteen_bit_word(eeprom: &mut Eeprom93C46, address: u8, value: u16) {
        send(eeprom, 0b1_0011_0000, 9);
        deselect(eeprom);
        send(eeprom, 0b1_0100_0000 | u32::from(address), 9);
        send(eeprom, u32::from(value), 16);
        deselect(eeprom);
    }

    fn read_sixteen_bit_word(eeprom: &mut Eeprom93C46, address: u8) -> u16 {
        send(eeprom, 0b1_1000_0000 | u32::from(address), 9);
        assert_eq!(eeprom.output_bit(), 0);
        let mut value = 0u16;
        for _ in 0..16 {
            value = (value << 1) | u16::from(clock_bit(eeprom, false));
        }
        deselect(eeprom);
        value
    }

    #[test]
    fn cell_image_round_trip_preserves_programmed_words_and_drops_serial_phase() {
        let mut eeprom = Eeprom93C46::new(Eeprom93C46Organization::SixteenBit);
        program_sixteen_bit_word(&mut eeprom, 5, 0xa55a);
        // Leave a READ in progress so any full-state dump would include serial phase.
        send(&mut eeprom, 0b1_1000_0101, 9);

        let image = eeprom.export_cell_image();
        assert_eq!(image.len(), 128);
        assert_eq!(&image[10..12], &[0xa5, 0x5a]);
        assert!(image[..10].iter().all(|byte| *byte == 0xff));
        assert!(image[12..].iter().all(|byte| *byte == 0xff));

        let mut restored = Eeprom93C46::new(Eeprom93C46Organization::SixteenBit);
        program_sixteen_bit_word(&mut restored, 1, 0x1111);
        let before = restored.export_cell_image();
        let error = restored
            .import_cell_image(&[0u8; 127])
            .expect_err("wrong-length image must be rejected");
        assert!(error.contains("exactly 128"));
        assert_eq!(restored.export_cell_image(), before);

        restored.import_cell_image(&image).unwrap();
        assert_eq!(read_sixteen_bit_word(&mut restored, 5), 0xa55a);
        assert_eq!(restored.export_cell_image(), image);
    }

    #[test]
    fn eight_bit_cell_image_round_trip_is_raw_bytes() {
        let mut eeprom = Eeprom93C46::new(Eeprom93C46Organization::EightBit);
        let mut image = vec![0xff; 128];
        image[3] = 0x5a;
        eeprom.import_cell_image(&image).unwrap();
        assert_eq!(eeprom.export_cell_image(), image);
        assert!(eeprom.import_cell_image(&[0x5a, 0x5a]).is_err());
        assert_eq!(eeprom.export_cell_image(), image);
    }
}
