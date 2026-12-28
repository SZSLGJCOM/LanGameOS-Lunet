/// Quasi-bidirectional ports addressed by `IN`, `OUTL`, `ANL` and `ORL`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mcs48Port {
    P1,
    P2,
}

/// Board services consumed by the MCS-48 core.
pub trait Mcs48Bus {
    /// Reads program memory. Addresses are 12 bits (two 2 KiB banks); boards
    /// decide which part is internal ROM.
    fn read_program(&mut self, address: u16) -> u8;

    /// `INS A,BUS` (and the read half of `ANL/ORL BUS,#data`).
    fn read_bus(&mut self) -> u8 {
        0xff
    }

    /// `OUTL BUS,A` and the write half of `ANL/ORL BUS,#data`.
    fn write_bus(&mut self, _value: u8) {}

    /// Pin levels of a port. `IN A,Pp` ANDs them with the port's output
    /// latch, so a pin only reads as input while its latch holds 1.
    fn read_port(&mut self, _port: Mcs48Port) -> u8 {
        0xff
    }

    /// The port's output latch changed (or was rewritten).
    fn write_port(&mut self, _port: Mcs48Port, _value: u8) {}

    /// Level of test input T0 (`line == 0`) or T1 (`line == 1`).
    fn read_test(&mut self, _line: u8) -> bool {
        false
    }

    /// `PROG` strobe level; it pulses low during 8243 expander instructions.
    fn write_prog(&mut self, _high: bool) {}

    /// `MOVX A,@Ri`: external data memory read.
    fn read_external(&mut self, _address: u8) -> u8 {
        0xff
    }

    /// `MOVX @Ri,A`: external data memory write.
    fn write_external(&mut self, _address: u8, _value: u8) {}
}
