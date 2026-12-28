//! CPS-2's board-wired 93C46 serial EEPROM.
//!
//! The CPS-2 board exposes the EEPROM only through three output lines and
//! `IN2` bit 0. This module models that bounded device boundary; it does not
//! create host persistence or a general-purpose NVRAM service.

use std::fmt;

pub(crate) const CPS2_EEPROM_WORD_COUNT: usize = 64;
/// Byte length of the persisted 93C46 cell image (64 big-endian words).
pub const CPS2_EEPROM_NVRAM_BYTES: usize = CPS2_EEPROM_WORD_COUNT * 2;
const CPS2_EEPROM_ADDRESS_BITS: u8 = 6;
const CPS2_EEPROM_DATA_BITS: u8 = 16;

// The probe's main CPU timebase is 16 MHz. These durations are deliberately
// local to the serial device so board scheduling remains the caller's job.
const WRITE_BUSY_MAIN_CPU_CYCLES: u32 = 28_000;
const ERASE_BUSY_MAIN_CPU_CYCLES: u32 = 16_000;
const WRITE_ALL_BUSY_MAIN_CPU_CYCLES: u32 = 128_000;
const ERASE_ALL_BUSY_MAIN_CPU_CYCLES: u32 = 128_000;

#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
enum SerialState {
    Deselected,
    AwaitStart,
    AwaitCommand,
    Reading,
    AwaitWriteData,
    AwaitCompletion,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
enum PendingWrite {
    One(u8),
    All,
}

/// Internal 64-word, 16-bit 93C46 model used by the CPS-2 research bus.
///
/// Its contents and line state are cloneable so the existing opaque probe
/// checkpoints preserve serial-device behavior without exposing persistence.
#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub(crate) struct Cps2Eeprom93c46 {
    #[serde(with = "langameos_codec::serde_array")]
    words: [u16; CPS2_EEPROM_WORD_COUNT],
    chip_select: bool,
    clock: bool,
    data_in: bool,
    state: SerialState,
    command_shift: u8,
    command_bits: u8,
    address: u8,
    read_shift: u16,
    read_bits: u8,
    write_shift: u16,
    write_bits: u8,
    pending_write: Option<PendingWrite>,
    write_enabled: bool,
    busy_main_cpu_cycles: u32,
}

impl fmt::Debug for Cps2Eeprom93c46 {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Cps2Eeprom93c46")
            .field("word_count", &CPS2_EEPROM_WORD_COUNT)
            .field("contents", &"<redacted>")
            .field("chip_select", &self.chip_select)
            .field("clock", &self.clock)
            .field("state", &self.state)
            .field("write_enabled", &self.write_enabled)
            .field("busy_main_cpu_cycles", &self.busy_main_cpu_cycles)
            .finish()
    }
}

impl Default for Cps2Eeprom93c46 {
    fn default() -> Self {
        Self {
            words: [u16::MAX; CPS2_EEPROM_WORD_COUNT],
            chip_select: false,
            clock: false,
            data_in: false,
            state: SerialState::Deselected,
            command_shift: 0,
            command_bits: 0,
            address: 0,
            read_shift: 0,
            read_bits: 0,
            write_shift: 0,
            write_bits: 0,
            pending_write: None,
            write_enabled: false,
            busy_main_cpu_cycles: 0,
        }
    }
}

impl Cps2Eeprom93c46 {
    /// Power-off image of the 64 cells, most significant byte first per word
    /// (the serial device's bit order, and MAME's 93C46 16-bit nvram layout).
    pub(crate) fn nvram_bytes(&self) -> [u8; CPS2_EEPROM_NVRAM_BYTES] {
        let mut bytes = [0_u8; CPS2_EEPROM_NVRAM_BYTES];
        for (chunk, word) in bytes.as_chunks_mut::<2>().0.iter_mut().zip(self.words) {
            chunk.copy_from_slice(&word.to_be_bytes());
        }
        bytes
    }

    /// Restores a power-off image. Serial line and transaction state return to
    /// the power-on default because a cold boot never inherits a transfer.
    pub(crate) fn load_nvram(&mut self, bytes: &[u8; CPS2_EEPROM_NVRAM_BYTES]) {
        let mut words = [0_u16; CPS2_EEPROM_WORD_COUNT];
        for (word, chunk) in words.iter_mut().zip(bytes.as_chunks::<2>().0) {
            *word = u16::from_be_bytes(*chunk);
        }
        *self = Self {
            words,
            ..Self::default()
        };
    }

    /// Applies the active-high DI, CLK and CS output lines. A clock edge that
    /// coincides with CS assertion is ignored, matching the serial device's
    /// edge qualification rather than inventing a command bit.
    pub(crate) fn write_signals(&mut self, data_in: bool, clock: bool, chip_select: bool) {
        self.data_in = data_in;
        let chip_select_rising = !self.chip_select && chip_select;
        let chip_select_falling = self.chip_select && !chip_select;
        let clock_rising = !self.clock && clock;
        self.chip_select = chip_select;
        self.clock = clock;

        if chip_select_falling {
            self.reset_serial_transaction();
            return;
        }
        if chip_select_rising {
            self.begin_serial_transaction();
            return;
        }
        if self.chip_select && clock_rising {
            self.handle_clock_rising();
        }
    }

    /// Advances the bounded write/erase busy period using the main-CPU
    /// timebase. This does not advance any CPU, video or audio state.
    pub(crate) fn advance_main_cpu_cycles(&mut self, cycles: u32) {
        self.busy_main_cpu_cycles = self.busy_main_cpu_cycles.saturating_sub(cycles);
    }

    /// Returns the active-high DO/ready line.
    pub(crate) const fn do_read(&self) -> bool {
        match self.state {
            SerialState::AwaitStart => self.busy_main_cpu_cycles == 0,
            SerialState::Reading if self.read_bits == 0 => false,
            SerialState::Reading => self.read_shift & 0x8000 != 0,
            _ => true,
        }
    }

    fn begin_serial_transaction(&mut self) {
        self.state = SerialState::AwaitStart;
        self.command_shift = 0;
        self.command_bits = 0;
        self.read_bits = 0;
        self.write_shift = 0;
        self.write_bits = 0;
        self.pending_write = None;
    }

    fn reset_serial_transaction(&mut self) {
        self.state = SerialState::Deselected;
        self.command_shift = 0;
        self.command_bits = 0;
        self.read_bits = 0;
        self.write_shift = 0;
        self.write_bits = 0;
        self.pending_write = None;
    }

    fn handle_clock_rising(&mut self) {
        match self.state {
            SerialState::Deselected | SerialState::AwaitCompletion => {}
            SerialState::AwaitStart => {
                if self.data_in && self.busy_main_cpu_cycles == 0 {
                    self.command_shift = 0;
                    self.command_bits = 0;
                    self.state = SerialState::AwaitCommand;
                }
            }
            SerialState::AwaitCommand => self.shift_command_bit(),
            SerialState::Reading => self.shift_read_bit(),
            SerialState::AwaitWriteData => self.shift_write_bit(),
        }
    }

    fn shift_command_bit(&mut self) {
        self.command_shift = (self.command_shift << 1) | u8::from(self.data_in);
        self.command_bits += 1;
        if self.command_bits == 2 + CPS2_EEPROM_ADDRESS_BITS {
            self.execute_command();
        }
    }

    fn execute_command(&mut self) {
        let opcode = self.command_shift >> CPS2_EEPROM_ADDRESS_BITS;
        let address_mask = (1_u8 << CPS2_EEPROM_ADDRESS_BITS) - 1;
        let command_address = self.command_shift & address_mask;
        self.command_bits = 0;

        match opcode {
            0b00 => match command_address >> (CPS2_EEPROM_ADDRESS_BITS - 2) {
                0b00 => {
                    self.write_enabled = false;
                    self.state = SerialState::Deselected;
                }
                0b01 => self.begin_write(PendingWrite::All),
                0b10 => self.erase_all(),
                0b11 => {
                    self.write_enabled = true;
                    self.state = SerialState::Deselected;
                }
                _ => unreachable!("two-bit EEPROM special command is fully covered"),
            },
            0b01 => self.begin_write(PendingWrite::One(command_address)),
            0b10 => {
                self.address = command_address;
                self.read_shift = 0;
                self.read_bits = 0;
                self.state = SerialState::Reading;
            }
            0b11 => self.erase(command_address),
            _ => unreachable!("two-bit EEPROM opcode is fully covered"),
        }
    }

    fn begin_write(&mut self, pending_write: PendingWrite) {
        if !self.write_enabled {
            self.state = SerialState::Deselected;
            return;
        }
        self.write_shift = 0;
        self.write_bits = 0;
        self.pending_write = Some(pending_write);
        self.state = SerialState::AwaitWriteData;
    }

    fn shift_read_bit(&mut self) {
        if self.read_bits == 0 {
            self.read_shift = self.words[self.address as usize];
        } else {
            self.read_shift = (self.read_shift << 1) | 1;
        }
        self.read_bits = self.read_bits.saturating_add(1);
    }

    fn shift_write_bit(&mut self) {
        self.write_shift = (self.write_shift << 1) | u16::from(self.data_in);
        self.write_bits += 1;
        if self.write_bits != CPS2_EEPROM_DATA_BITS {
            return;
        }

        match self.pending_write.take() {
            Some(PendingWrite::One(address)) => {
                self.words[address as usize] = self.write_shift;
                self.begin_busy(WRITE_BUSY_MAIN_CPU_CYCLES);
            }
            Some(PendingWrite::All) => {
                for word in &mut self.words {
                    *word &= self.write_shift;
                }
                self.begin_busy(WRITE_ALL_BUSY_MAIN_CPU_CYCLES);
            }
            None => {
                self.state = SerialState::Deselected;
            }
        }
    }

    fn erase(&mut self, address: u8) {
        if !self.write_enabled {
            self.state = SerialState::Deselected;
            return;
        }
        self.words[address as usize] = u16::MAX;
        self.begin_busy(ERASE_BUSY_MAIN_CPU_CYCLES);
    }

    fn erase_all(&mut self) {
        if !self.write_enabled {
            self.state = SerialState::Deselected;
            return;
        }
        self.words.fill(u16::MAX);
        self.begin_busy(ERASE_ALL_BUSY_MAIN_CPU_CYCLES);
    }

    fn begin_busy(&mut self, cycles: u32) {
        self.busy_main_cpu_cycles = cycles;
        self.state = SerialState::AwaitCompletion;
    }
}

/// CPS-2's two byte lanes at `0x804040..=0x804041`.
///
/// The upper byte drives the EEPROM lines. The lower byte controls the audio
/// CPU's active-low reset input; it is intentionally separate from EEPROM
/// line state so low-lane stores cannot fabricate serial transitions.
#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
pub(crate) struct Cps2EepromPort {
    eeprom: Cps2Eeprom93c46,
    audio_cpu_reset_asserted: bool,
}

impl Cps2EepromPort {
    pub(crate) fn nvram_bytes(&self) -> [u8; CPS2_EEPROM_NVRAM_BYTES] {
        self.eeprom.nvram_bytes()
    }

    pub(crate) fn load_nvram(&mut self, bytes: &[u8; CPS2_EEPROM_NVRAM_BYTES]) {
        self.eeprom.load_nvram(bytes);
    }

    pub(crate) fn valid_state(&self) -> bool {
        let e = &self.eeprom;
        e.command_bits <= 8
            && e.address < 64
            && e.read_bits <= 16
            && e.write_bits <= 16
            && e.busy_main_cpu_cycles <= WRITE_ALL_BUSY_MAIN_CPU_CYCLES
            && !matches!(e.pending_write, Some(PendingWrite::One(address)) if address >= 64)
    }

    pub(crate) fn write_upper_byte(&mut self, value: u8) {
        self.eeprom
            .write_signals(value & 0x10 != 0, value & 0x20 != 0, value & 0x40 != 0);
    }

    pub(crate) fn write_lower_byte(&mut self, value: u8) {
        self.audio_cpu_reset_asserted = value & 0x08 == 0;
    }

    pub(crate) const fn do_read(&self) -> bool {
        self.eeprom.do_read()
    }

    pub(crate) const fn audio_cpu_reset_asserted(&self) -> bool {
        self.audio_cpu_reset_asserted
    }

    pub(crate) fn advance_main_cpu_cycles(&mut self, cycles: u32) {
        self.eeprom.advance_main_cpu_cycles(cycles);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn drive(eeprom: &mut Cps2Eeprom93c46, data_in: bool, clock: bool, chip_select: bool) {
        eeprom.write_signals(data_in, clock, chip_select);
    }

    fn begin(eeprom: &mut Cps2Eeprom93c46) {
        drive(eeprom, false, false, false);
        drive(eeprom, false, false, true);
    }

    fn clock(eeprom: &mut Cps2Eeprom93c46, bit: bool) -> bool {
        drive(eeprom, bit, false, true);
        drive(eeprom, bit, true, true);
        let output = eeprom.do_read();
        drive(eeprom, bit, false, true);
        output
    }

    fn finish(eeprom: &mut Cps2Eeprom93c46) {
        drive(eeprom, false, false, false);
    }

    fn send_command(eeprom: &mut Cps2Eeprom93c46, opcode: u8, address: u8) {
        let command = (opcode << CPS2_EEPROM_ADDRESS_BITS) | address;
        let _ = clock(eeprom, true);
        for bit in (0..(2 + CPS2_EEPROM_ADDRESS_BITS)).rev() {
            let _ = clock(eeprom, command & (1 << bit) != 0);
        }
    }

    fn write_enable(eeprom: &mut Cps2Eeprom93c46) {
        begin(eeprom);
        send_command(eeprom, 0, 0b11_0000);
        finish(eeprom);
    }

    fn write_word(eeprom: &mut Cps2Eeprom93c46, address: u8, value: u16) {
        begin(eeprom);
        send_command(eeprom, 0b01, address);
        for bit in (0..CPS2_EEPROM_DATA_BITS).rev() {
            let _ = clock(eeprom, value & (1 << bit) != 0);
        }
        finish(eeprom);
    }

    fn read_word(eeprom: &mut Cps2Eeprom93c46, address: u8) -> u16 {
        begin(eeprom);
        send_command(eeprom, 0b10, address);
        assert!(!eeprom.do_read(), "93C46 read begins with its dummy zero");
        let mut value = 0_u16;
        for _ in 0..CPS2_EEPROM_DATA_BITS {
            value = (value << 1) | u16::from(clock(eeprom, false));
        }
        finish(eeprom);
        value
    }

    #[test]
    fn written_cells_survive_a_power_cycle_through_the_nvram_image() {
        let mut eeprom = Cps2Eeprom93c46::default();
        write_enable(&mut eeprom);
        for (address, value) in [(0x00, 0x1234), (0x2a, 0xbeef), (0x3f, 0x0001)] {
            write_word(&mut eeprom, address, value);
            eeprom.advance_main_cpu_cycles(WRITE_ALL_BUSY_MAIN_CPU_CYCLES);
        }
        let image = eeprom.nvram_bytes();
        assert_eq!(&image[..2], &[0x12, 0x34]);
        assert_eq!(&image[0x54..0x56], &[0xbe, 0xef]);

        let mut rebooted = Cps2Eeprom93c46::default();
        assert_eq!(read_word(&mut rebooted, 0x2a), 0xffff);
        rebooted.load_nvram(&image);
        assert_eq!(read_word(&mut rebooted, 0x00), 0x1234);
        assert_eq!(read_word(&mut rebooted, 0x2a), 0xbeef);
        assert_eq!(read_word(&mut rebooted, 0x3f), 0x0001);
        assert_eq!(read_word(&mut rebooted, 0x01), 0xffff);
        assert_eq!(rebooted.nvram_bytes(), image);
        // Restored image never inherits write enable or a pending transfer.
        assert!(!rebooted.write_enabled);
        assert!(rebooted.pending_write.is_none());
    }

    #[test]
    fn serial_read_requires_a_start_bit_and_outputs_the_most_significant_bit_first() {
        let mut eeprom = Cps2Eeprom93c46::default();
        eeprom.words[0x12] = 0xa55a;

        begin(&mut eeprom);
        let _ = clock(&mut eeprom, false);
        assert_eq!(eeprom.state, SerialState::AwaitStart);
        finish(&mut eeprom);

        assert_eq!(read_word(&mut eeprom, 0x12), 0xa55a);
        assert!(eeprom.do_read());
    }

    #[test]
    fn write_enable_gates_word_write_and_busy_time() {
        let mut eeprom = Cps2Eeprom93c46::default();

        write_word(&mut eeprom, 3, 0x1234);
        assert_eq!(eeprom.words[3], u16::MAX);
        assert_eq!(eeprom.busy_main_cpu_cycles, 0);

        write_enable(&mut eeprom);
        assert!(eeprom.write_enabled);
        write_word(&mut eeprom, 3, 0x1234);
        assert_eq!(eeprom.words[3], 0x1234);
        assert_eq!(eeprom.busy_main_cpu_cycles, WRITE_BUSY_MAIN_CPU_CYCLES);

        begin(&mut eeprom);
        assert!(
            !eeprom.do_read(),
            "busy device reports not-ready at command start"
        );
        let _ = clock(&mut eeprom, true);
        assert_eq!(eeprom.state, SerialState::AwaitStart);
        finish(&mut eeprom);

        eeprom.advance_main_cpu_cycles(WRITE_BUSY_MAIN_CPU_CYCLES - 1);
        begin(&mut eeprom);
        assert!(!eeprom.do_read());
        finish(&mut eeprom);
        eeprom.advance_main_cpu_cycles(1);
        assert_eq!(read_word(&mut eeprom, 3), 0x1234);
    }

    #[test]
    fn erase_and_all_cell_commands_follow_write_enable_and_programming_rules() {
        let mut eeprom = Cps2Eeprom93c46::default();
        eeprom.words[1] = 0x0000;
        eeprom.words[2] = 0x00ff;

        begin(&mut eeprom);
        send_command(&mut eeprom, 0b11, 1);
        finish(&mut eeprom);
        assert_eq!(eeprom.words[1], 0x0000, "erase remains gated while locked");

        write_enable(&mut eeprom);
        begin(&mut eeprom);
        send_command(&mut eeprom, 0b11, 1);
        finish(&mut eeprom);
        assert_eq!(eeprom.words[1], u16::MAX);
        assert_eq!(eeprom.busy_main_cpu_cycles, ERASE_BUSY_MAIN_CPU_CYCLES);
        eeprom.advance_main_cpu_cycles(ERASE_BUSY_MAIN_CPU_CYCLES);

        begin(&mut eeprom);
        send_command(&mut eeprom, 0, 0b01_0000);
        for bit in (0..CPS2_EEPROM_DATA_BITS).rev() {
            let _ = clock(&mut eeprom, 0x0f0f & (1 << bit) != 0);
        }
        finish(&mut eeprom);
        assert_eq!(eeprom.words[1], 0x0f0f);
        assert_eq!(
            eeprom.words[2], 0x000f,
            "write-all only clears programmed bits"
        );
        assert_eq!(eeprom.busy_main_cpu_cycles, WRITE_ALL_BUSY_MAIN_CPU_CYCLES);
        eeprom.advance_main_cpu_cycles(WRITE_ALL_BUSY_MAIN_CPU_CYCLES);

        begin(&mut eeprom);
        send_command(&mut eeprom, 0, 0);
        finish(&mut eeprom);
        write_word(&mut eeprom, 1, 0xffff);
        assert_eq!(eeprom.words[1], 0x0f0f, "write-disable blocks later writes");
    }

    #[test]
    fn port_keeps_eeprom_lines_and_audio_reset_on_their_own_lanes() {
        let mut port = Cps2EepromPort::default();

        port.write_upper_byte(0x70);
        assert!(port.eeprom.data_in);
        assert!(port.eeprom.clock);
        assert!(port.eeprom.chip_select);
        assert!(!port.audio_cpu_reset_asserted());

        port.write_lower_byte(0x00);
        assert!(port.audio_cpu_reset_asserted());
        assert!(port.eeprom.data_in);
        assert!(port.eeprom.clock);
        assert!(port.eeprom.chip_select);

        port.write_lower_byte(0x08);
        assert!(!port.audio_cpu_reset_asserted());
    }

    #[test]
    fn simultaneous_chip_select_and_clock_assertion_does_not_consume_a_start_bit() {
        let mut eeprom = Cps2Eeprom93c46::default();

        drive(&mut eeprom, true, true, true);
        assert_eq!(eeprom.state, SerialState::AwaitStart);
        drive(&mut eeprom, true, false, true);
        let _ = clock(&mut eeprom, true);
        assert_eq!(eeprom.state, SerialState::AwaitCommand);
    }
}
