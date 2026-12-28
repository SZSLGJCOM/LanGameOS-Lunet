use std::fmt;

use lgemu_sh2::Sh2Bus;

use crate::{Cps3BusError, Cps3MemoryMapError};

const ADDRESS_SPACE_BYTES: u64 = u32::MAX as u64 + 1;

/// The two mappings currently owned by the research main-CPU bus.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cps3MemoryRegion {
    Program,
    Ram,
}

impl std::fmt::Display for Cps3MemoryRegion {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::Program => "program",
            Self::Ram => "RAM",
        })
    }
}

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, langameos_codec::SchemaWrite, langameos_codec::SchemaRead,
)]
#[wincode(crate = "langameos_codec::__wincode")]
pub(crate) struct AddressRange {
    start: u64,
    end_exclusive: u64,
}

impl AddressRange {
    /// First mapped address; ranges are built from `u32` bases.
    pub(crate) fn start_address(self) -> u32 {
        self.start as u32
    }

    /// Exclusive end when it is representable as a `u32` address.
    pub(crate) fn end_exclusive_address(self) -> Option<u32> {
        u32::try_from(self.end_exclusive).ok()
    }

    pub(crate) const fn from_bounds(start: u64, end_exclusive: u64) -> Self {
        Self {
            start,
            end_exclusive,
        }
    }

    pub(crate) fn contains_byte(self, address: u32) -> bool {
        let address = u64::from(address);
        self.start <= address && address < self.end_exclusive
    }

    pub(crate) fn contains_span(self, address: u32, byte_len: u32) -> bool {
        let start = u64::from(address);
        let end_exclusive = start + u64::from(byte_len);
        self.start <= start && end_exclusive <= self.end_exclusive
    }

    pub(crate) fn overlaps(self, other: Self) -> bool {
        self.start < other.end_exclusive && other.start < self.end_exclusive
    }

    pub(crate) fn offset_of(self, address: u32) -> Option<usize> {
        if !self.contains_byte(address) {
            return None;
        }
        usize::try_from(u64::from(address) - self.start).ok()
    }
}

pub(crate) fn mapped_range(
    region: Cps3MemoryRegion,
    base_address: u32,
    byte_len: usize,
) -> Result<AddressRange, Cps3MemoryMapError> {
    if byte_len == 0 {
        return Err(Cps3MemoryMapError::EmptyRegion { region });
    }

    let byte_len_u64 =
        u64::try_from(byte_len).map_err(|_| Cps3MemoryMapError::RegionOutsideAddressSpace {
            region,
            base_address,
            byte_len,
        })?;
    let start = u64::from(base_address);
    let end_exclusive = start + byte_len_u64;
    if end_exclusive > ADDRESS_SPACE_BYTES {
        return Err(Cps3MemoryMapError::RegionOutsideAddressSpace {
            region,
            base_address,
            byte_len,
        });
    }

    Ok(AddressRange {
        start,
        end_exclusive,
    })
}

/// Opaque program bytes mapped at an address supplied by the board owner.
///
/// The constructor accepts bytes already selected by the caller. It intentionally has no ambient
/// host-resource or media-discovery input.
#[derive(Clone, PartialEq, Eq)]
pub struct Cps3ProgramImage {
    base_address: u32,
    bytes: Box<[u8]>,
    range: AddressRange,
}

impl fmt::Debug for Cps3ProgramImage {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Cps3ProgramImage")
            .field("base_address", &self.base_address)
            .field("byte_len", &self.bytes.len())
            .field("contents", &"<redacted>")
            .finish()
    }
}

impl Cps3ProgramImage {
    pub fn from_board_bytes(
        base_address: u32,
        bytes: impl Into<Box<[u8]>>,
    ) -> Result<Self, Cps3MemoryMapError> {
        let bytes = bytes.into();
        let range = mapped_range(Cps3MemoryRegion::Program, base_address, bytes.len())?;
        Ok(Self {
            base_address,
            bytes,
            range,
        })
    }

    pub const fn base_address(&self) -> u32 {
        self.base_address
    }

    pub fn byte_len(&self) -> usize {
        self.bytes.len()
    }

    pub(crate) const fn range(&self) -> AddressRange {
        self.range
    }

    pub(crate) fn byte_at(&self, address: u32) -> Option<u8> {
        let index = offset_in_range(self.range, address)?;
        self.bytes.get(index).copied()
    }
}

/// Zero-initialized writable RAM mapped at an address supplied by the board owner.
#[derive(Clone, PartialEq, Eq, langameos_codec::SchemaWrite, langameos_codec::SchemaRead)]
#[wincode(crate = "langameos_codec::__wincode")]
pub struct Cps3WritableRam {
    base_address: u32,
    bytes: Box<[u8]>,
    range: AddressRange,
}

impl fmt::Debug for Cps3WritableRam {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Cps3WritableRam")
            .field("base_address", &self.base_address)
            .field("byte_len", &self.bytes.len())
            .field("contents", &"<redacted>")
            .finish()
    }
}

impl Cps3WritableRam {
    pub(crate) fn validate_mapping(&self, expected: &Self) -> Result<(), crate::Cps3StateError> {
        crate::state::require(
            self.base_address == expected.base_address
                && self.range == expected.range
                && self.bytes.len() == expected.bytes.len(),
            "writable RAM mapping or size",
        )
    }

    pub fn new(base_address: u32, byte_len: usize) -> Result<Self, Cps3MemoryMapError> {
        let range = mapped_range(Cps3MemoryRegion::Ram, base_address, byte_len)?;
        let mut bytes = Vec::new();
        bytes
            .try_reserve_exact(byte_len)
            .map_err(|_| Cps3MemoryMapError::RamAllocationFailed { byte_len })?;
        bytes.resize(byte_len, 0);

        Ok(Self {
            base_address,
            bytes: bytes.into_boxed_slice(),
            range,
        })
    }

    pub const fn base_address(&self) -> u32 {
        self.base_address
    }

    pub fn byte_len(&self) -> usize {
        self.bytes.len()
    }

    pub(crate) const fn range(&self) -> AddressRange {
        self.range
    }

    pub(crate) fn byte_at(&self, address: u32) -> Option<u8> {
        let index = offset_in_range(self.range, address)?;
        self.bytes.get(index).copied()
    }

    /// Byte offset of a span wholly inside this RAM.
    #[inline]
    pub(crate) fn span_offset(&self, address: u32, byte_len: u32) -> Option<usize> {
        if self.range.contains_span(address, byte_len) {
            self.range.offset_of(address)
        } else {
            None
        }
    }

    #[inline]
    pub(crate) fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    #[inline]
    pub(crate) fn bytes_mut(&mut self) -> &mut [u8] {
        &mut self.bytes
    }

    pub(crate) fn write_byte(&mut self, address: u32, value: u8) -> bool {
        let Some(index) = offset_in_range(self.range, address) else {
            return false;
        };
        let Some(byte) = self.bytes.get_mut(index) else {
            return false;
        };
        *byte = value;
        true
    }

    /// Returns whether an aligned SH-2 stack pointer can push one longword into this RAM.
    ///
    /// SH-2 stack stores pre-decrement the pointer, so the conventional top-of-RAM value is the
    /// exclusive end of a writable mapping rather than a byte address within it.
    pub(crate) fn accepts_initial_stack_pointer(&self, stack_pointer: u32) -> bool {
        if stack_pointer & 3 != 0 {
            return false;
        }
        let Some(first_push_address) = stack_pointer.checked_sub(4) else {
            return false;
        };
        self.range.contains_span(first_push_address, 4)
    }
}

fn offset_in_range(range: AddressRange, address: u32) -> Option<usize> {
    range.offset_of(address)
}

#[derive(Clone)]
pub(crate) struct Cps3MappedBus {
    program: Cps3ProgramImage,
    ram: Cps3WritableRam,
}

impl Cps3MappedBus {
    pub(crate) fn new(
        program: Cps3ProgramImage,
        ram: Cps3WritableRam,
    ) -> Result<Self, Cps3MemoryMapError> {
        if program.range.overlaps(ram.range) {
            return Err(Cps3MemoryMapError::OverlappingProgramAndRam);
        }
        Ok(Self { program, ram })
    }

    pub(crate) fn program_contains_instruction(&self, address: u32) -> bool {
        self.program.range.contains_span(address, 2)
    }

    pub(crate) fn ram_byte(&self, address: u32) -> Result<u8, Cps3BusError> {
        self.ram
            .byte_at(address)
            .ok_or(Cps3BusError::UnmappedAddress { address })
    }
}

impl Sh2Bus for Cps3MappedBus {
    type Error = Cps3BusError;

    fn read_u8(&mut self, address: u32) -> Result<u8, Self::Error> {
        if let Some(value) = self.program.byte_at(address) {
            return Ok(value);
        }
        self.ram
            .byte_at(address)
            .ok_or(Cps3BusError::UnmappedAddress { address })
    }

    fn locked_test_and_set_u8(&mut self, address: u32) -> Result<u8, Self::Error> {
        if self.program.range.contains_byte(address) {
            return Err(Cps3BusError::ProgramWrite { address });
        }
        let previous = self
            .ram
            .byte_at(address)
            .ok_or(Cps3BusError::UnmappedAddress { address })?;
        debug_assert!(self.ram.write_byte(address, previous | 0x80));
        Ok(previous)
    }

    fn write_u8(&mut self, address: u32, value: u8) -> Result<(), Self::Error> {
        if self.program.range.contains_byte(address) {
            return Err(Cps3BusError::ProgramWrite { address });
        }
        if self.ram.write_byte(address, value) {
            return Ok(());
        }
        Err(Cps3BusError::UnmappedAddress { address })
    }
}
