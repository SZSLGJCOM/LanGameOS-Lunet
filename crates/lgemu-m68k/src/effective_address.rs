//! MC68000 operand sizes, effective-address modes, and operand access.
//!
//! Resolution order, register commit points, and internal (idle) cycle
//! counts follow ares' `effective-address.cpp`
//! (<https://github.com/ares-emulator/ares>, ISC license, Copyright ares
//! team, Near et al). Every extension word is read through the instruction
//! view and every operand through the data view.

use crate::{Cpu68000Lite, M68kBus};

/// Operand width of one instruction.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Size {
    Byte,
    Word,
    Long,
}

impl Size {
    #[inline]
    pub(crate) const fn bytes(self) -> u32 {
        match self {
            Self::Byte => 1,
            Self::Word => 2,
            Self::Long => 4,
        }
    }

    pub(crate) const fn bits(self) -> u32 {
        self.bytes() * 8
    }

    #[inline]
    pub(crate) const fn mask(self) -> u32 {
        match self {
            Self::Byte => 0xff,
            Self::Word => 0xffff,
            Self::Long => 0xffff_ffff,
        }
    }

    #[inline]
    pub(crate) const fn msb(self) -> u32 {
        match self {
            Self::Byte => 0x80,
            Self::Word => 0x8000,
            Self::Long => 0x8000_0000,
        }
    }

    #[inline]
    pub(crate) const fn clip(self, value: u32) -> u32 {
        value & self.mask()
    }

    #[inline]
    pub(crate) const fn sign_extend(self, value: u32) -> u32 {
        match self {
            Self::Byte => value as u8 as i8 as i32 as u32,
            Self::Word => value as u16 as i16 as i32 as u32,
            Self::Long => value,
        }
    }

    pub(crate) const fn is_negative(self, value: u32) -> bool {
        value & self.msb() != 0
    }
}

/// One of the twelve MC68000 addressing modes, with its register number.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Ea {
    DataRegister(u8),
    AddressRegister(u8),
    Indirect(u8),
    PostIncrement(u8),
    PreDecrement(u8),
    Displacement(u8),
    Index(u8),
    AbsoluteShort,
    AbsoluteLong,
    PcDisplacement,
    PcIndex,
    Immediate,
}

impl Ea {
    /// Decodes the six-bit mode/register field. Mode 7 registers 5..=7 do
    /// not name an addressing mode on the MC68000.
    pub(crate) const fn decode(mode: u16, register: u16) -> Option<Self> {
        let reg = (register & 7) as u8;
        Some(match mode & 7 {
            0 => Self::DataRegister(reg),
            1 => Self::AddressRegister(reg),
            2 => Self::Indirect(reg),
            3 => Self::PostIncrement(reg),
            4 => Self::PreDecrement(reg),
            5 => Self::Displacement(reg),
            6 => Self::Index(reg),
            _ => match reg {
                0 => Self::AbsoluteShort,
                1 => Self::AbsoluteLong,
                2 => Self::PcDisplacement,
                3 => Self::PcIndex,
                4 => Self::Immediate,
                _ => return None,
            },
        })
    }

    /// Data or address register direct, or an immediate operand: the forms
    /// that need no operand bus cycle.
    #[inline]
    pub(crate) const fn is_register_or_immediate(self) -> bool {
        matches!(
            self,
            Self::DataRegister(_) | Self::AddressRegister(_) | Self::Immediate
        )
    }

    pub(crate) const fn is_index(self) -> bool {
        matches!(self, Self::Index(_) | Self::PcIndex)
    }

    /// Register number of a decoded Dn operand.
    pub(crate) fn data_register(self) -> usize {
        match self {
            Self::DataRegister(reg) => usize::from(reg),
            other => unreachable!("{other:?} is not a data register"),
        }
    }

    /// Register number of a decoded An operand.
    pub(crate) fn address_register(self) -> usize {
        match self {
            Self::AddressRegister(reg) => usize::from(reg),
            other => unreachable!("{other:?} is not an address register"),
        }
    }
}

/// A resolved operand: a register, a bus address, or an immediate value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Location {
    DataRegister(usize),
    AddressRegister(usize),
    Memory(u32),
    Immediate(u32),
}

/// (An)+ and -(An) move A7 by a word for byte operands so the stack stays
/// word aligned.
const fn address_step(size: Size, register: usize) -> u32 {
    if register == 7 && matches!(size, Size::Byte) {
        2
    } else {
        size.bytes()
    }
}

impl Cpu68000Lite {
    /// Adds internal processor cycles to the current step.
    #[inline]
    pub(crate) fn idle(&mut self, cycles: u32) {
        self.step_cycles = self.step_cycles.saturating_add(cycles);
    }

    #[inline]
    pub(crate) fn fetch_extension_word<M: M68kBus>(
        &mut self,
        memory: &mut M,
    ) -> Result<u16, String> {
        let word = memory.read_instruction16(self.pc)?;
        self.pc = self.pc.wrapping_add(2);
        self.idle(4);
        Ok(word)
    }

    #[inline]
    pub(crate) fn fetch_extension_long<M: M68kBus>(
        &mut self,
        memory: &mut M,
    ) -> Result<u32, String> {
        let long = memory.read_instruction32(self.pc)?;
        self.pc = self.pc.wrapping_add(4);
        self.idle(8);
        Ok(long)
    }

    /// Reads an immediate operand; a byte immediate occupies the low half of
    /// one extension word.
    #[inline(always)]
    pub(crate) fn fetch_immediate<M: M68kBus>(
        &mut self,
        size: Size,
        memory: &mut M,
    ) -> Result<u32, String> {
        match size {
            Size::Byte => Ok(u32::from(self.fetch_extension_word(memory)?) & 0xff),
            Size::Word => Ok(u32::from(self.fetch_extension_word(memory)?)),
            Size::Long => self.fetch_extension_long(memory),
        }
    }

    #[inline(always)]
    pub(crate) fn read_memory<M: M68kBus>(
        &mut self,
        size: Size,
        address: u32,
        memory: &mut M,
    ) -> Result<u32, String> {
        let value = match size {
            Size::Byte => u32::from(memory.read8(address)?),
            Size::Word => u32::from(memory.read16(address)?),
            Size::Long => memory.read32(address)?,
        };
        self.idle(if matches!(size, Size::Long) { 8 } else { 4 });
        Ok(value)
    }

    #[inline(always)]
    pub(crate) fn write_memory<M: M68kBus>(
        &mut self,
        size: Size,
        address: u32,
        value: u32,
        memory: &mut M,
    ) -> Result<(), String> {
        match size {
            Size::Byte => memory.write8(address, value as u8)?,
            Size::Word => memory.write16(address, value as u16)?,
            Size::Long => memory.write32(address, value)?,
        }
        self.idle(if matches!(size, Size::Long) { 8 } else { 4 });
        Ok(())
    }

    /// Pushes onto the active stack. A7 is committed only after the write.
    pub(crate) fn push<M: M68kBus>(
        &mut self,
        size: Size,
        value: u32,
        memory: &mut M,
    ) -> Result<(), String> {
        let address = self.a[7].wrapping_sub(size.bytes());
        self.write_memory(size, address, value, memory)?;
        self.a[7] = address;
        Ok(())
    }

    /// Pops from the active stack. A7 is committed only after the read.
    pub(crate) fn pop<M: M68kBus>(&mut self, size: Size, memory: &mut M) -> Result<u32, String> {
        let address = self.a[7];
        let value = self.read_memory(size, address, memory)?;
        self.a[7] = address.wrapping_add(size.bytes());
        Ok(value)
    }

    /// Brief extension word: bit 15 selects An/Dn, bit 11 a long index, and
    /// the low byte is a signed displacement. The MC68000 ignores bits 8..10.
    fn brief_index_address<M: M68kBus>(
        &mut self,
        base: u32,
        memory: &mut M,
    ) -> Result<u32, String> {
        self.idle(2);
        let extension = self.fetch_extension_word(memory)?;
        let register = usize::from((extension >> 12) & 7);
        let index = if extension & 0x8000 != 0 {
            self.a[register]
        } else {
            self.d[register]
        };
        let index = if extension & 0x0800 != 0 {
            index
        } else {
            Size::Word.sign_extend(index)
        };
        Ok(base
            .wrapping_add(index)
            .wrapping_add(Size::Byte.sign_extend(u32::from(extension))))
    }

    /// Fetches the extension words of `ea` and computes its location.
    ///
    /// -(An) is committed here, before the operand access; (An)+ is committed
    /// by [`Self::complete`] after the access succeeded.
    #[inline(always)]
    pub(crate) fn locate<M: M68kBus>(
        &mut self,
        ea: Ea,
        size: Size,
        memory: &mut M,
    ) -> Result<Location, String> {
        Ok(match ea {
            Ea::DataRegister(reg) => Location::DataRegister(usize::from(reg)),
            Ea::AddressRegister(reg) => Location::AddressRegister(usize::from(reg)),
            Ea::Indirect(reg) | Ea::PostIncrement(reg) => {
                Location::Memory(self.a[usize::from(reg)])
            }
            Ea::PreDecrement(reg) => {
                let reg = usize::from(reg);
                self.a[reg] = self.a[reg].wrapping_sub(address_step(size, reg));
                Location::Memory(self.a[reg])
            }
            Ea::Displacement(reg) => {
                let displacement =
                    Size::Word.sign_extend(u32::from(self.fetch_extension_word(memory)?));
                Location::Memory(self.a[usize::from(reg)].wrapping_add(displacement))
            }
            Ea::Index(reg) => {
                let base = self.a[usize::from(reg)];
                Location::Memory(self.brief_index_address(base, memory)?)
            }
            Ea::AbsoluteShort => Location::Memory(
                Size::Word.sign_extend(u32::from(self.fetch_extension_word(memory)?)),
            ),
            Ea::AbsoluteLong => Location::Memory(self.fetch_extension_long(memory)?),
            Ea::PcDisplacement => {
                let base = self.pc;
                let displacement =
                    Size::Word.sign_extend(u32::from(self.fetch_extension_word(memory)?));
                Location::Memory(base.wrapping_add(displacement))
            }
            Ea::PcIndex => {
                let base = self.pc;
                Location::Memory(self.brief_index_address(base, memory)?)
            }
            Ea::Immediate => Location::Immediate(self.fetch_immediate(size, memory)?),
        })
    }

    /// Like [`Self::locate`] for an operand that is read first: a
    /// pre-decrement read costs two internal cycles.
    #[inline(always)]
    pub(crate) fn locate_for_read<M: M68kBus>(
        &mut self,
        ea: Ea,
        size: Size,
        memory: &mut M,
    ) -> Result<Location, String> {
        if matches!(ea, Ea::PreDecrement(_)) {
            self.idle(2);
        }
        self.locate(ea, size, memory)
    }

    /// Resolves a control addressing mode (no register or immediate forms).
    pub(crate) fn control_address<M: M68kBus>(
        &mut self,
        ea: Ea,
        memory: &mut M,
    ) -> Result<u32, String> {
        match self.locate(ea, Size::Long, memory)? {
            Location::Memory(address) => Ok(address),
            location => Err(format!(
                "{ea:?} resolved to non-memory operand {location:?}"
            )),
        }
    }

    /// Commits the post-increment of a completed (An)+ access.
    #[inline]
    pub(crate) fn complete(&mut self, ea: Ea, size: Size) {
        if let Ea::PostIncrement(reg) = ea {
            let reg = usize::from(reg);
            self.a[reg] = self.a[reg].wrapping_add(address_step(size, reg));
        }
    }

    #[inline(always)]
    pub(crate) fn read_location<M: M68kBus>(
        &mut self,
        location: Location,
        size: Size,
        memory: &mut M,
    ) -> Result<u32, String> {
        match location {
            Location::DataRegister(reg) => Ok(size.clip(self.d[reg])),
            Location::AddressRegister(reg) => Ok(size.clip(self.a[reg])),
            Location::Memory(address) => self.read_memory(size, address, memory),
            Location::Immediate(value) => Ok(size.clip(value)),
        }
    }

    /// Writes an operand. Data registers keep their untouched upper lanes;
    /// address registers always receive a sign-extended longword.
    #[inline(always)]
    pub(crate) fn write_location<M: M68kBus>(
        &mut self,
        location: Location,
        size: Size,
        value: u32,
        memory: &mut M,
    ) -> Result<(), String> {
        match location {
            Location::DataRegister(reg) => {
                self.d[reg] = (self.d[reg] & !size.mask()) | size.clip(value);
                Ok(())
            }
            Location::AddressRegister(reg) => {
                self.a[reg] = size.sign_extend(value);
                Ok(())
            }
            Location::Memory(address) => self.write_memory(size, address, value, memory),
            Location::Immediate(_) => Ok(()),
        }
    }

    #[inline(always)]
    pub(crate) fn read_ea<M: M68kBus>(
        &mut self,
        ea: Ea,
        size: Size,
        memory: &mut M,
    ) -> Result<u32, String> {
        let location = self.locate_for_read(ea, size, memory)?;
        let value = self.read_location(location, size, memory)?;
        self.complete(ea, size);
        Ok(value)
    }

    pub(crate) fn write_ea<M: M68kBus>(
        &mut self,
        ea: Ea,
        size: Size,
        value: u32,
        memory: &mut M,
    ) -> Result<(), String> {
        let location = self.locate(ea, size, memory)?;
        self.write_location(location, size, value, memory)?;
        self.complete(ea, size);
        Ok(())
    }
}
