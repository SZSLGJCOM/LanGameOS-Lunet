//! Intel 8243 I/O expander: four 4-bit ports (P4-P7) driven by an MCS-48
//! over P20-P23 and `PROG` (`MOVD`, `ANLD`, `ORLD`).
//!
//! On the `PROG` falling edge the chip latches the instruction code (bits
//! 3-2) and port (bits 1-0) from P20-P23; a read places the port on P20-P23.
//! On the rising edge a write, OR or AND takes the data nibble from P20-P23
//! and a read releases P20-P23. Chip select is tied active.

const OP_READ: u8 = 0;
const OP_WRITE: u8 = 1;
const OP_OR: u8 = 2;

/// A port P4-P7 (`port` 0-3) whose output latch the last strobe changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct I8243Output {
    pub port: u8,
    pub value: u8,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct I8243 {
    ports: [u8; 4],
    /// Nibble the MCU last drove on P20-P23.
    p2_in: u8,
    /// Nibble the expander drives on P20-P23 (0x0f while released).
    p2_out: u8,
    instruction: u8,
    prog: bool,
}

impl Default for I8243 {
    fn default() -> Self {
        Self {
            ports: [0; 4],
            p2_in: 0,
            p2_out: 0x0f,
            instruction: 0,
            prog: true,
        }
    }
}

impl I8243 {
    pub fn port(&self, port: u8) -> u8 {
        self.ports[usize::from(port & 0x03)]
    }

    /// P20-P23 as driven by the expander.
    pub fn p2_r(&self) -> u8 {
        self.p2_out
    }

    /// P20-P23 as driven by the MCU.
    pub fn p2_w(&mut self, data: u8) {
        self.p2_in = data & 0x0f;
    }

    /// `PROG` level from the MCU. Returns the port whose latch a write, OR
    /// or AND updated on this edge.
    pub fn prog_w(&mut self, high: bool) -> Option<I8243Output> {
        let falling = self.prog && !high;
        let rising = !self.prog && high;
        self.prog = high;
        let port = usize::from(self.instruction & 0x03);
        if falling {
            self.instruction = self.p2_in;
            self.p2_out = if self.instruction >> 2 == OP_READ {
                self.ports[usize::from(self.instruction & 0x03)] & 0x0f
            } else {
                0x0f
            };
            return None;
        }
        if !rising {
            return None;
        }
        match self.instruction >> 2 {
            OP_READ => {
                self.p2_out = 0x0f;
                return None;
            }
            OP_WRITE => self.ports[port] = self.p2_in,
            OP_OR => self.ports[port] |= self.p2_in,
            _ => self.ports[port] &= self.p2_in,
        }
        Some(I8243Output {
            port: port as u8,
            value: self.ports[port],
        })
    }

    /// Validates stored four-bit port/instruction latches, including a strobe
    /// paused between its falling and rising edges.
    pub fn validate_state(&self) -> Result<(), String> {
        if self.ports.iter().any(|v| *v > 0xf)
            || self.p2_in > 0xf
            || self.p2_out > 0xf
            || self.instruction > 0xf
        {
            return Err("8243 state contains a non-nibble latch".into());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strobe(expander: &mut I8243, instruction: u8, data: u8) -> Option<I8243Output> {
        expander.p2_w(instruction);
        assert_eq!(expander.prog_w(false), None);
        expander.p2_w(data);
        expander.prog_w(true)
    }

    #[test]
    fn write_or_and_update_the_addressed_port() {
        let mut expander = I8243::default();
        assert_eq!(
            strobe(&mut expander, (OP_WRITE << 2) | 2, 0x5),
            Some(I8243Output {
                port: 2,
                value: 0x5
            })
        );
        assert_eq!(
            strobe(&mut expander, (OP_OR << 2) | 2, 0xa),
            Some(I8243Output {
                port: 2,
                value: 0xf
            })
        );
        assert_eq!(
            strobe(&mut expander, (3 << 2) | 2, 0x6),
            Some(I8243Output {
                port: 2,
                value: 0x6
            })
        );
        assert_eq!(expander.port(0), 0);
    }

    #[test]
    fn read_drives_p2_until_prog_rises() {
        let mut expander = I8243::default();
        strobe(&mut expander, (OP_WRITE << 2) | 1, 0x9);
        expander.p2_w((OP_READ << 2) | 1);
        expander.prog_w(false);
        assert_eq!(expander.p2_r(), 0x9);
        assert_eq!(expander.prog_w(true), None);
        assert_eq!(expander.p2_r(), 0x0f);
    }

    #[test]
    fn repeated_levels_are_not_edges() {
        let mut expander = I8243::default();
        expander.p2_w((OP_WRITE << 2) | 3);
        assert_eq!(expander.prog_w(true), None);
        assert_eq!(expander.port(3), 0);
    }
}
