//! Sega 315-5296 I/O chip (MAME `sega_315_5296_device`, sega/315_5296.cpp),
//! the System 18 main I/O at `0xa40000` (`segas18.cpp` `io_chip_r`/`io_chip_w`).
//!
//! Not yet mapped on a bus: the System 18 runtime still refuses with
//! RuntimeNotImplemented.

/// One output-pin change the board must route (MAME `m_out_port_cb` / `m_out_cnt_cb`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sega315_5296Output {
    /// Port A..H (`port` 0..7) drives `data`.
    Port { port: usize, data: u8 },
    /// CNT0..CNT2 (`pin` 0..2) drives `level`.
    Cnt { pin: usize, level: bool },
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Sega315_5296 {
    output_latch: [u8; 8],
    cnt: u8,
    dir: u8,
    dir_override: u8,
}

impl Default for Sega315_5296 {
    fn default() -> Self {
        Self::with_ddr_override(0xff)
    }
}

impl Sega315_5296 {
    /// MAME set_ddr_override: cleared bits make port reads use the input even when output.
    pub fn with_ddr_override(dir_override: u8) -> Self {
        Self {
            output_latch: [0; 8],
            cnt: 0,
            dir: 0,
            dir_override,
        }
    }

    /// MAME `device_reset`: every port becomes an input, the output latches and CNT clear, and
    /// all eight port outputs then CNT0..2 are driven low.
    pub fn reset(&mut self, mut output: impl FnMut(Sega315_5296Output)) {
        self.dir = 0;
        self.output_latch = [0; 8];
        self.cnt = 0;
        for port in 0..8 {
            output(Sega315_5296Output::Port { port, data: 0 });
        }
        for pin in 0..3 {
            output(Sega315_5296Output::Cnt { pin, level: false });
        }
    }

    /// Last value written to `port` (MAME `debug_peek_output`).
    pub fn output_latch(&self, port: usize) -> u8 {
        self.output_latch[port & 7]
    }

    /// MAME `read`: offsets mirror every 0x40; ports configured (and not overridden) as outputs
    /// return their latch, others the board's `input` for that port.
    pub fn read(&self, offset: u32, mut input: impl FnMut(usize) -> u8) -> u8 {
        let offset = (offset & 0x3f) as usize;
        match offset {
            0..=7 if (self.dir & self.dir_override) >> offset & 1 != 0 => self.output_latch[offset],
            0..=7 => input(offset),
            8..=11 => b"SEGA"[offset - 8],
            0x0c | 0x0e => self.cnt,
            0x0d | 0x0f => self.dir,
            _ => 0xff,
        }
    }

    /// MAME `write`: port writes always latch and reach the pins only for output ports
    /// (`m_dir`, not the override); 0x0e drives CNT0..2 from D0..2 and stores the whole byte
    /// (CNT2 clock mode and dividers are not emulated, as in MAME); 0x0f refreshes every port
    /// whose direction changed (outputs publish their latch, inputs drive 0).
    pub fn write(&mut self, offset: u32, data: u8, mut output: impl FnMut(Sega315_5296Output)) {
        let offset = (offset & 0x3f) as usize;
        match offset {
            0..=7 => {
                if self.dir >> offset & 1 != 0 {
                    output(Sega315_5296Output::Port { port: offset, data });
                }
                self.output_latch[offset] = data;
            }
            0x0e => {
                for pin in 0..3 {
                    output(Sega315_5296Output::Cnt {
                        pin,
                        level: data >> pin & 1 != 0,
                    });
                }
                self.cnt = data;
            }
            0x0f => {
                for port in 0..8 {
                    if (self.dir ^ data) >> port & 1 != 0 {
                        let data = if data >> port & 1 != 0 {
                            self.output_latch[port]
                        } else {
                            0
                        };
                        output(Sega315_5296Output::Port { port, data });
                    }
                }
                self.dir = data;
            }
            _ => {}
        }
    }
}

#[cfg(test)]
#[path = "io315_5296_tests.rs"]
mod tests;
