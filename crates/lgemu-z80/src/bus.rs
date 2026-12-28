/// Board services consumed by the Z80 core.
///
/// Port addresses are 16-bit because Z80 I/O cycles expose both address
/// bytes. Boards that decode only the low byte may mask it in their adapter.
pub trait Z80Bus {
    type Error;

    /// Reads an instruction byte during an M1 opcode-fetch cycle.
    ///
    /// Most boards expose one memory view for both instruction and data
    /// reads, so the default preserves their existing behavior. Boards with
    /// encrypted instruction ROM may override this without changing ordinary
    /// operand or data reads.
    fn fetch_opcode(&mut self, address: u16) -> Result<u8, Self::Error> {
        self.read_memory(address)
    }

    fn read_memory(&mut self, address: u16) -> Result<u8, Self::Error>;
    fn write_memory(&mut self, address: u16, value: u8) -> Result<(), Self::Error>;
    fn input_port(&mut self, port: u16) -> Result<u8, Self::Error>;
    fn output_port(&mut self, port: u16, value: u8) -> Result<(), Self::Error>;

    /// Performs the maskable-interrupt acknowledge cycle and returns the byte
    /// placed on the data bus by the interrupting device.
    fn acknowledge_interrupt(&mut self) -> Result<u8, Self::Error>;
}
