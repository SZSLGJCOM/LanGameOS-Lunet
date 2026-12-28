//! System 16A 8255 PPI (MAME `i8255_device`, wired in `segas16a.cpp`):
//! port A drives the sound latch (`out_pa_callback` → `soundlatch`), port B
//! `misc_control_w`, port C `tilemap_sound_w` (D7 `/OBF` → Z80 NMI, D2/D1
//! column/row scroll disables). Unconnected inputs read 0 (`tri_p*_callback`
//! constant 0, `in_p*_cb` default 0).
//!
//! Group A implements modes 0, 1 and 2 with the port A `/OBF`/`ACK`
//! handshake the games use for sound commands (Shinobi programs mode 2).
//! Group B mode 1 (strobed port B) is decoded as mode 0: no System 16A
//! program selects it, and its port B handshake pins are not wired.

use std::cell::Cell;

const PORT_A: usize = 0;
const PORT_B: usize = 1;
const PORT_C: usize = 2;
/// Register 3, the mode / bit set-reset control word (the `_` arms below).
#[cfg(test)]
const CONTROL: usize = 3;
/// MAME `i8255_device::device_reset` programs mode 0x9b (all ports input).
const RESET_MODE: u8 = 0x9b;
const CONTROL_PORT_C_LOWER_INPUT: u8 = 0x01;
const CONTROL_PORT_B_INPUT: u8 = 0x02;
const CONTROL_PORT_C_UPPER_INPUT: u8 = 0x08;
const CONTROL_PORT_A_INPUT: u8 = 0x10;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum GroupAMode {
    Mode0,
    Mode1,
    Mode2,
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct Ppi8255 {
    control: u8,
    output: [u8; 3],
    /// Port A input latch (modes 1/2); `/STB` is not wired, so it stays 0.
    input_a: Cell<u8>,
    obf_a: bool,
    ibf_a: Cell<bool>,
    intr_a: Cell<bool>,
    /// Mode 1 port A interrupt enable (`m_inte[PORT_A]`).
    inte_a: bool,
    /// Mode 2 output/input interrupt enables (`m_inte1`, `m_inte2`).
    inte1: bool,
    inte2: bool,
}

impl Default for Ppi8255 {
    /// Power-on state before [`Ppi8255::reset`] has run.
    fn default() -> Self {
        Self {
            control: 0,
            output: [0; 3],
            input_a: Cell::new(0),
            obf_a: false,
            ibf_a: Cell::new(false),
            intr_a: Cell::new(false),
            inte_a: false,
            inte1: false,
            inte2: false,
        }
    }
}

impl Ppi8255 {
    /// MAME `device_reset`: `set_mode(0x9b)`. Returns the port A output
    /// (`out_pa_cb`) the mode set drives onto the sound latch.
    pub(crate) fn reset(&mut self) -> u8 {
        self.set_mode(RESET_MODE)
    }

    fn group_a_mode(&self) -> GroupAMode {
        match (self.control >> 5) & 3 {
            0 => GroupAMode::Mode0,
            1 => GroupAMode::Mode1,
            _ => GroupAMode::Mode2,
        }
    }

    const fn port_a_output(&self) -> bool {
        self.control & CONTROL_PORT_A_INPUT == 0
    }

    /// MAME `i8255_device::write`. Returns the byte driven on port A when the
    /// write reaches `out_pa_cb` (the System 16A sound latch).
    pub(crate) fn write(&mut self, offset: usize, data: u8) -> Option<u8> {
        match offset & 3 {
            PORT_A => self.write_port_a(data),
            PORT_B => {
                if self.control & CONTROL_PORT_B_INPUT == 0 {
                    self.output[PORT_B] = data;
                }
                None
            }
            PORT_C => {
                self.output[PORT_C] = data;
                None
            }
            _ if data & 0x80 != 0 => Some(self.set_mode(data)),
            _ => {
                self.set_pc_bit((data >> 1) & 7, data & 1 != 0);
                None
            }
        }
    }

    /// `write_mode0` / `write_mode1` / `write_mode2` for port A.
    fn write_port_a(&mut self, data: u8) -> Option<u8> {
        let mode = self.group_a_mode();
        if mode != GroupAMode::Mode2 && !self.port_a_output() {
            return None;
        }
        self.output[PORT_A] = data;
        if mode != GroupAMode::Mode0 {
            // Output buffer full: /OBF (PC7) falls; INTR clears.
            self.set_obf_a(false);
            self.intr_a.set(false);
        }
        Some(data)
    }

    /// MAME `set_mode`: clears the output latches and handshake flags, then
    /// drives port A (its latch, or the floating 0 inputs) to `out_pa_cb`.
    fn set_mode(&mut self, data: u8) -> u8 {
        self.control = data;
        self.output = [0; 3];
        self.input_a.set(0);
        self.obf_a = true;
        self.inte_a = false;
        self.inte1 = false;
        self.inte2 = false;
        // MAME marks IBF after an output-mode port A write-through.
        self.ibf_a.set(self.port_a_output());
        0
    }

    /// MAME `set_pc_bit`: the latch bit, plus the group A handshake flag the
    /// bit addresses in modes 1 and 2.
    fn set_pc_bit(&mut self, bit: u8, state: bool) {
        self.output[PORT_C] = (self.output[PORT_C] & !(1 << bit)) | (u8::from(state) << bit);
        match (self.group_a_mode(), self.port_a_output(), bit) {
            (GroupAMode::Mode1 | GroupAMode::Mode2, _, 3) => self.intr_a.set(state),
            (GroupAMode::Mode1, true, 6) => self.set_inte_a(state),
            (GroupAMode::Mode1, true, 7) | (GroupAMode::Mode2, _, 7) => self.set_obf_a(state),
            (GroupAMode::Mode1, false, 4) => self.set_inte_a(state),
            (GroupAMode::Mode1, false, 5) | (GroupAMode::Mode2, _, 5) => self.set_ibf_a(state),
            (GroupAMode::Mode2, _, 4) => {
                self.inte2 = state;
                self.check_interrupt();
            }
            (GroupAMode::Mode2, _, 6) => {
                self.inte1 = state;
                self.check_interrupt();
            }
            _ => {}
        }
    }

    fn set_obf_a(&mut self, state: bool) {
        self.obf_a = state;
        self.check_interrupt();
    }

    fn set_ibf_a(&self, state: bool) {
        self.ibf_a.set(state);
        self.check_interrupt();
    }

    fn set_inte_a(&mut self, state: bool) {
        self.inte_a = state;
        self.check_interrupt();
    }

    /// MAME `check_interrupt(PORT_A)`.
    fn check_interrupt(&self) {
        let intr = match (self.group_a_mode(), self.port_a_output()) {
            (GroupAMode::Mode0, _) => return,
            (GroupAMode::Mode1, false) => self.inte_a && self.ibf_a.get(),
            (GroupAMode::Mode1, true) => self.inte_a && self.obf_a,
            (GroupAMode::Mode2, _) => {
                (self.inte1 && self.obf_a) || (self.inte2 && self.ibf_a.get())
            }
        };
        self.intr_a.set(intr);
    }

    /// MAME `pc6_w(CLEAR_LINE)`, asserted by the Z80 reading the latch
    /// (`segas16a_state::sound_data_r`): the port A acknowledge sets `/OBF`.
    pub(crate) fn acknowledge_port_a(&mut self) {
        let handshake = match self.group_a_mode() {
            GroupAMode::Mode2 => true,
            GroupAMode::Mode1 => self.port_a_output(),
            GroupAMode::Mode0 => false,
        };
        if handshake && !self.obf_a {
            self.set_obf_a(true);
        }
    }

    /// MAME `i8255_device::read`. Mode 1/2 port A input reads clear IBF and
    /// INTR (`read_mode1` / `read_mode2`).
    pub(crate) fn read(&self, offset: usize) -> u8 {
        match offset & 3 {
            PORT_A => match (self.group_a_mode(), self.port_a_output()) {
                (GroupAMode::Mode0 | GroupAMode::Mode1, true) => self.output[PORT_A],
                (GroupAMode::Mode0, false) => 0,
                (GroupAMode::Mode1, false) | (GroupAMode::Mode2, _) => {
                    let data = self.input_a.get();
                    self.set_ibf_a(false);
                    self.intr_a.set(false);
                    if self.group_a_mode() == GroupAMode::Mode2 {
                        self.input_a.set(0);
                    }
                    data
                }
            },
            PORT_B if self.control & CONTROL_PORT_B_INPUT == 0 => self.output[PORT_B],
            PORT_B => 0,
            PORT_C => self.read_port_c(),
            _ => self.control,
        }
    }

    /// MAME `read_pc`: handshake status bits over the output latch.
    fn read_port_c(&self) -> u8 {
        let mut data = 0;
        let mut lower_mask = 0x0f;
        match self.group_a_mode() {
            GroupAMode::Mode0 => {
                if self.control & CONTROL_PORT_C_UPPER_INPUT == 0 {
                    data |= self.output[PORT_C] & 0xf0;
                }
            }
            GroupAMode::Mode1 => {
                data |= u8::from(self.intr_a.get()) << 3;
                let mask = if self.port_a_output() {
                    data |= (u8::from(self.obf_a) << 7) | (u8::from(self.inte_a) << 6);
                    0x30
                } else {
                    data |= (u8::from(self.ibf_a.get()) << 5) | (u8::from(self.inte_a) << 4);
                    0xc0
                };
                if self.control & CONTROL_PORT_C_UPPER_INPUT == 0 {
                    data |= self.output[PORT_C] & mask;
                }
            }
            GroupAMode::Mode2 => {
                lower_mask = 0x07;
                data |= (u8::from(self.intr_a.get()) << 3)
                    | (u8::from(self.inte2) << 4)
                    | (u8::from(self.ibf_a.get()) << 5)
                    | (u8::from(self.inte1) << 6)
                    | (u8::from(self.obf_a) << 7);
            }
        }
        if self.control & CONTROL_PORT_C_LOWER_INPUT == 0 {
            data |= self.output[PORT_C] & lower_mask;
        }
        data
    }

    /// Port B output (`misc_control_w`): D7 screen flip, D4 display enable.
    pub(crate) fn port_b(&self) -> u8 {
        if self.control & CONTROL_PORT_B_INPUT == 0 {
            self.output[PORT_B]
        } else {
            0
        }
    }

    /// MAME `output_pc`: the byte `tilemap_sound_w` receives. D7 low asserts
    /// the Z80 NMI; D2/D1 low enable column/row scroll.
    pub(crate) fn port_c(&self) -> u8 {
        let mut data = 0;
        let mut mask = 0;
        let mut lower_mask = 0x0f;
        match self.group_a_mode() {
            GroupAMode::Mode0 => {
                if self.control & CONTROL_PORT_C_UPPER_INPUT == 0 {
                    mask |= 0xf0;
                }
            }
            GroupAMode::Mode1 => {
                data |= u8::from(self.intr_a.get()) << 3;
                if self.port_a_output() {
                    data |= u8::from(self.obf_a) << 7;
                    mask |= 0x30;
                } else {
                    data |= u8::from(self.ibf_a.get()) << 5;
                    mask |= 0xc0;
                }
            }
            GroupAMode::Mode2 => {
                lower_mask = 0x07;
                data |= (u8::from(self.intr_a.get()) << 3)
                    | (u8::from(self.ibf_a.get()) << 5)
                    | (u8::from(self.obf_a) << 7);
            }
        }
        if self.control & CONTROL_PORT_C_LOWER_INPUT == 0 {
            mask |= lower_mask;
        }
        data | (self.output[PORT_C] & mask)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reset_ppi() -> Ppi8255 {
        let mut ppi = Ppi8255::default();
        assert_eq!(ppi.reset(), 0);
        ppi
    }

    #[test]
    fn reset_mode_floats_every_port_and_asserts_the_nmi_line() {
        let ppi = reset_ppi();
        assert_eq!(ppi.read(CONTROL), RESET_MODE);
        // All ports input: floating inputs read 0, so PC7 (/OBF → NMI) is low.
        assert_eq!(
            (ppi.read(PORT_A), ppi.read(PORT_B), ppi.read(PORT_C)),
            (0, 0, 0)
        );
        assert_eq!(ppi.port_c() & 0x80, 0);
    }

    #[test]
    fn mode0_latches_outputs_and_bit_set_reset_drives_port_c() {
        let mut ppi = reset_ppi();
        assert_eq!(ppi.write(CONTROL, 0x80), Some(0));
        assert_eq!(ppi.write(PORT_A, 0x12), Some(0x12));
        ppi.write(PORT_B, 0x90);
        ppi.write(PORT_C, 0x07);
        assert_eq!(
            (ppi.read(PORT_A), ppi.port_b(), ppi.port_c()),
            (0x12, 0x90, 0x07)
        );
        // Reset PC1 (row scroll enable), then set PC6.
        ppi.write(CONTROL, 0x02);
        ppi.write(CONTROL, 0x0d);
        assert_eq!((ppi.port_c(), ppi.read(PORT_C)), (0x45, 0x45));
        // Mode 0 has no handshake: the acknowledge changes nothing.
        ppi.acknowledge_port_a();
        assert_eq!(ppi.port_c(), 0x45);
    }

    #[test]
    fn mode2_port_a_write_drops_obf_until_the_z80_acknowledges() {
        let mut ppi = reset_ppi();
        // Shinobi's mode word: group A mode 2, port B and port C lower output.
        assert_eq!(ppi.write(CONTROL, 0xc0), Some(0));
        // OBF high (buffer empty, NMI released); IBF set by the write-through.
        assert_eq!(ppi.port_c(), 0xa0);
        // A mode 2 port A read returns the input latch and clears IBF.
        assert_eq!((ppi.read(PORT_A), ppi.port_b()), (0, 0));
        assert_eq!(ppi.port_c(), 0x80);
        ppi.write(PORT_C, 0x06); // lower bits only: scroll disables
        assert_eq!(ppi.port_c(), 0x86);
        assert_eq!(ppi.write(PORT_A, 0x81), Some(0x81));
        assert_eq!(ppi.port_c() & 0x80, 0, "/OBF low asserts the Z80 NMI");
        assert_eq!(
            ppi.read(PORT_C) & 0x80,
            0,
            "the main CPU sees the buffer full"
        );
        ppi.acknowledge_port_a();
        assert_eq!(ppi.port_c() & 0x80, 0x80);
        assert_eq!(ppi.read(PORT_C), 0x86);
        // INTE1 (PC6 set, read back as bit 6) raises INTR (PC3) while OBF
        // is high.
        ppi.write(CONTROL, 0x0d);
        assert_eq!(ppi.read(PORT_C), 0xce);
        ppi.write(PORT_A, 0x02);
        assert_eq!(ppi.read(PORT_C), 0x46);
    }

    #[test]
    fn mode1_output_handshake_and_port_b_input() {
        let mut ppi = reset_ppi();
        // Group A mode 1, port A output, port B input.
        ppi.write(CONTROL, 0xa2);
        assert_eq!(ppi.port_c() & 0x80, 0x80);
        assert_eq!(ppi.write(PORT_A, 0x33), Some(0x33));
        assert_eq!(ppi.port_c() & 0x80, 0);
        assert_eq!(ppi.read(PORT_A), 0x33);
        ppi.acknowledge_port_a();
        assert_eq!(ppi.port_c() & 0x80, 0x80);
        ppi.write(PORT_B, 0x55);
        assert_eq!((ppi.read(PORT_B), ppi.port_b()), (0, 0));
        // Port A input in mode 0 ignores writes.
        ppi.write(CONTROL, 0x90);
        assert_eq!(ppi.write(PORT_A, 0x44), None);
        assert_eq!(ppi.read(PORT_A), 0);
    }
}
