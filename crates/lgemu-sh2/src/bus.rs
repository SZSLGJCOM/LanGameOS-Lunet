/// Byte-addressable external memory and device bus used by [`crate::Sh2Cpu`].
///
/// The CPU issues multi-byte accesses as ordered byte operations and applies its configured
/// endianness itself unless a board explicitly handles an aligned word or longword transaction.
/// This keeps board-specific bus widths, mapping, wait states, and device side effects out of the
/// instruction core while allowing a byte register to define its documented word-access behavior.
pub trait Sh2Bus {
    type Error;

    /// Reads a byte that the CPU will decode as part of an instruction stream.
    ///
    /// Most SH-2 boards expose the same bytes to instruction and data accesses, so the default
    /// keeps existing buses source-compatible. Boards with distinct opcode and data views can
    /// override this method without changing ordinary guest data reads.
    fn fetch_u8(&mut self, address: u32) -> Result<u8, Self::Error> {
        self.read_u8(address)
    }

    /// Optionally fetches one aligned instruction word as a single board transaction.
    ///
    /// Returning `Ok(None)` keeps the default ordered [`Self::fetch_u8`] pair. An implementation
    /// that returns a word must return exactly the value those two byte fetches would compose
    /// in `endianness`, with no additional side effects. The CPU validates alignment first.
    fn fetch_u16(
        &mut self,
        _address: u32,
        _endianness: crate::Sh2Endianness,
    ) -> Result<Option<u16>, Self::Error> {
        Ok(None)
    }

    /// Optionally handles one aligned ordinary data-word read as a board transaction.
    ///
    /// Returning `Ok(None)` keeps the default ordered byte reads. Instruction fetches never use
    /// this hook. The CPU validates word alignment before calling it.
    fn read_u16(
        &mut self,
        _address: u32,
        _endianness: crate::Sh2Endianness,
    ) -> Result<Option<u16>, Self::Error> {
        Ok(None)
    }

    /// Optionally handles one aligned ordinary data-long read as a board transaction.
    ///
    /// Returning `Ok(None)` keeps the default ordered byte reads. Instruction fetches never use
    /// this hook. The CPU validates long alignment before calling it.
    fn read_u32(
        &mut self,
        _address: u32,
        _endianness: crate::Sh2Endianness,
    ) -> Result<Option<u32>, Self::Error> {
        Ok(None)
    }

    fn read_u8(&mut self, address: u32) -> Result<u8, Self::Error>;

    /// Atomically executes the byte transaction used by `TAS.B @Rn`.
    ///
    /// On success this returns the byte observed before the transaction and commits that byte
    /// with bit 7 set. Implementations must retain ownership of the relevant bus or device lock
    /// for the complete read-modify-write operation; composing `read_u8` and `write_u8` would
    /// incorrectly make an interleaving visible to another bus master. An error must leave this
    /// transaction without a guest-visible write, allowing the CPU to leave `T` and instruction
    /// retirement unchanged.
    fn locked_test_and_set_u8(&mut self, address: u32) -> Result<u8, Self::Error>;

    /// Optionally handles one aligned ordinary data-word write as a board transaction.
    ///
    /// Returning `Ok(false)` keeps the default ordered byte writes. Instruction fetches never use
    /// this hook. The CPU validates word alignment before calling it.
    fn write_u16(
        &mut self,
        _address: u32,
        _value: u16,
        _endianness: crate::Sh2Endianness,
    ) -> Result<bool, Self::Error> {
        Ok(false)
    }

    /// Optionally handles one aligned ordinary data-long write as a board transaction.
    ///
    /// Returning `Ok(false)` keeps the default ordered byte writes. Instruction fetches never use
    /// this hook. The CPU validates long alignment before calling it.
    fn write_u32(
        &mut self,
        _address: u32,
        _value: u32,
        _endianness: crate::Sh2Endianness,
    ) -> Result<bool, Self::Error> {
        Ok(false)
    }

    fn write_u8(&mut self, address: u32, value: u8) -> Result<(), Self::Error>;

    /// Current code epoch for [`crate::Sh2BlockCache`]. The bus must advance it whenever any
    /// byte that [`Self::code_cacheable`] admits could change its instruction-fetch value
    /// (CPU or DMA writes, flash command sequences, state restore, cache-control changes).
    /// `None` (the default) disables the block cache for this bus.
    fn code_cache_epoch(&self) -> Option<u64> {
        None
    }

    /// Whether an aligned instruction fetch at `address` may be served from the block cache:
    /// [`Self::fetch_u16`] must answer it with no side effects and its bytes must be covered by
    /// [`Self::code_cache_epoch`]. Defaults to `false`.
    fn code_cacheable(&self, _address: u32) -> bool {
        false
    }
}
