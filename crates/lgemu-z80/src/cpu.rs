use serde::{Deserialize, Serialize};

use crate::{
    bus::Z80Bus,
    error::{Z80BusOperation, Z80Error, Z80Prefix},
    state::{InterruptMode, Z80State},
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Z80StepKind {
    Instruction { prefix: Z80Prefix, opcode: u8 },
    HaltCycle,
    NonMaskableInterrupt,
    MaskableInterrupt { mode: InterruptMode },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Z80Step {
    pub t_states: u16,
    pub pc_before: u16,
    pub pc_after: u16,
    pub kind: Z80StepKind,
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct Z80Cpu {
    state: Z80State,
}

impl Z80Cpu {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn from_state(state: Z80State) -> Self {
        Self { state }
    }

    pub const fn state(&self) -> &Z80State {
        &self.state
    }

    pub fn state_mut(&mut self) -> &mut Z80State {
        &mut self.state
    }

    pub fn into_state(self) -> Z80State {
        self.state
    }

    pub fn reset(&mut self) {
        self.state = Z80State::default();
    }

    pub fn request_maskable_interrupt(&mut self) {
        self.state.maskable_interrupt_pending = true;
    }

    pub fn request_non_maskable_interrupt(&mut self) {
        self.state.non_maskable_interrupt_pending = true;
    }

    /// Executes exactly one instruction, interrupt entry, or HALT refresh
    /// cycle. Repeating block instructions rewind PC and complete one transfer
    /// per call, so this method never contains an unbounded instruction loop.
    pub fn step<B: Z80Bus>(&mut self, bus: &mut B) -> Result<Z80Step, Z80Error<B::Error>> {
        let state_before = self.state.clone();
        match self.step_inner(bus) {
            Ok(step) => Ok(step),
            Err(error) => {
                // The CPU state is atomic at the public step boundary. A bus
                // implementation may still have performed device side effects
                // before returning an error and owns their recovery policy.
                self.state = state_before;
                Err(error)
            }
        }
    }

    fn step_inner<B: Z80Bus>(&mut self, bus: &mut B) -> Result<Z80Step, Z80Error<B::Error>> {
        let pc_before = self.state.pc;
        if let Some(step) = self.service_interrupts(bus, pc_before)? {
            return Ok(step);
        }

        if self.state.halted {
            self.increment_r();
            return Ok(Z80Step {
                t_states: 4,
                pc_before,
                pc_after: self.state.pc,
                kind: Z80StepKind::HaltCycle,
            });
        }

        let instruction_pc = self.state.pc;
        let first = self.fetch_opcode(bus)?;
        let (prefix, opcode, t_states) = match first {
            0xCB => {
                let opcode = self.fetch_opcode(bus)?;
                let t_states = self.execute_cb(bus, instruction_pc, opcode)?;
                (Z80Prefix::Cb, opcode, t_states)
            }
            0xED => {
                let opcode = self.fetch_opcode(bus)?;
                let t_states = self.execute_ed(bus, instruction_pc, opcode)?;
                (Z80Prefix::Ed, opcode, t_states)
            }
            0xDD => self.execute_index_prefix(bus, instruction_pc, true)?,
            0xFD => self.execute_index_prefix(bus, instruction_pc, false)?,
            opcode => {
                let t_states = self.execute_base(bus, instruction_pc, opcode)?;
                (Z80Prefix::None, opcode, t_states)
            }
        };

        self.finish_instruction();
        Ok(Z80Step {
            t_states,
            pc_before,
            pc_after: self.state.pc,
            kind: Z80StepKind::Instruction { prefix, opcode },
        })
    }

    fn service_interrupts<B: Z80Bus>(
        &mut self,
        bus: &mut B,
        pc_before: u16,
    ) -> Result<Option<Z80Step>, Z80Error<B::Error>> {
        if self.state.non_maskable_interrupt_pending {
            self.state.non_maskable_interrupt_pending = false;
            self.state.halted = false;
            self.state.iff2 = self.state.iff1;
            self.state.iff1 = false;
            self.increment_r();
            self.push_u16(bus, self.state.pc)?;
            self.state.pc = 0x0066;
            return Ok(Some(Z80Step {
                t_states: 11,
                pc_before,
                pc_after: self.state.pc,
                kind: Z80StepKind::NonMaskableInterrupt,
            }));
        }

        if !self.state.maskable_interrupt_pending || !self.state.iff1 || self.state.ei_delay != 0 {
            return Ok(None);
        }

        let vector = bus
            .acknowledge_interrupt()
            .map_err(|source| Z80Error::Bus {
                operation: Z80BusOperation::InterruptAcknowledge,
                source,
            })?;
        let mode = self.state.interrupt_mode;
        self.state.maskable_interrupt_pending = false;
        self.state.halted = false;
        self.state.iff1 = false;
        self.state.iff2 = false;
        self.increment_r();

        let (target, t_states) = match mode {
            InterruptMode::Mode0 if vector & 0xC7 == 0xC7 => (u16::from(vector & 0x38), 13),
            InterruptMode::Mode0 => {
                return Err(Z80Error::UnsupportedInterruptModeZeroOpcode {
                    pc: pc_before,
                    opcode: vector,
                });
            }
            InterruptMode::Mode1 => (0x0038, 13),
            InterruptMode::Mode2 => {
                let address = u16::from_be_bytes([self.state.i, vector]);
                (self.read_u16(bus, address)?, 19)
            }
        };
        self.push_u16(bus, self.state.pc)?;
        self.state.pc = target;
        Ok(Some(Z80Step {
            t_states,
            pc_before,
            pc_after: target,
            kind: Z80StepKind::MaskableInterrupt { mode },
        }))
    }

    pub(crate) fn finish_instruction(&mut self) {
        if self.state.ei_delay != 0 {
            self.state.ei_delay -= 1;
        }
    }

    pub(crate) fn increment_r(&mut self) {
        self.state.r = (self.state.r & 0x80) | (self.state.r.wrapping_add(1) & 0x7F);
    }

    pub(crate) fn fetch_opcode<B: Z80Bus>(
        &mut self,
        bus: &mut B,
    ) -> Result<u8, Z80Error<B::Error>> {
        let address = self.state.pc;
        let value = bus.fetch_opcode(address).map_err(|source| Z80Error::Bus {
            operation: Z80BusOperation::FetchOpcode { address },
            source,
        })?;
        self.state.pc = self.state.pc.wrapping_add(1);
        self.increment_r();
        Ok(value)
    }

    pub(crate) fn fetch_byte<B: Z80Bus>(&mut self, bus: &mut B) -> Result<u8, Z80Error<B::Error>> {
        let address = self.state.pc;
        let value = self.read_memory(bus, address)?;
        self.state.pc = self.state.pc.wrapping_add(1);
        Ok(value)
    }

    pub(crate) fn fetch_u16<B: Z80Bus>(&mut self, bus: &mut B) -> Result<u16, Z80Error<B::Error>> {
        let low = self.fetch_byte(bus)?;
        let high = self.fetch_byte(bus)?;
        Ok(u16::from_le_bytes([low, high]))
    }

    pub(crate) fn read_memory<B: Z80Bus>(
        &mut self,
        bus: &mut B,
        address: u16,
    ) -> Result<u8, Z80Error<B::Error>> {
        bus.read_memory(address).map_err(|source| Z80Error::Bus {
            operation: Z80BusOperation::ReadMemory { address },
            source,
        })
    }

    pub(crate) fn write_memory<B: Z80Bus>(
        &mut self,
        bus: &mut B,
        address: u16,
        value: u8,
    ) -> Result<(), Z80Error<B::Error>> {
        bus.write_memory(address, value)
            .map_err(|source| Z80Error::Bus {
                operation: Z80BusOperation::WriteMemory { address, value },
                source,
            })
    }

    pub(crate) fn read_u16<B: Z80Bus>(
        &mut self,
        bus: &mut B,
        address: u16,
    ) -> Result<u16, Z80Error<B::Error>> {
        let low = self.read_memory(bus, address)?;
        let high = self.read_memory(bus, address.wrapping_add(1))?;
        Ok(u16::from_le_bytes([low, high]))
    }

    pub(crate) fn write_u16<B: Z80Bus>(
        &mut self,
        bus: &mut B,
        address: u16,
        value: u16,
    ) -> Result<(), Z80Error<B::Error>> {
        let [low, high] = value.to_le_bytes();
        self.write_memory(bus, address, low)?;
        self.write_memory(bus, address.wrapping_add(1), high)
    }

    pub(crate) fn push_u16<B: Z80Bus>(
        &mut self,
        bus: &mut B,
        value: u16,
    ) -> Result<(), Z80Error<B::Error>> {
        let [high, low] = value.to_be_bytes();
        self.state.sp = self.state.sp.wrapping_sub(1);
        self.write_memory(bus, self.state.sp, high)?;
        self.state.sp = self.state.sp.wrapping_sub(1);
        self.write_memory(bus, self.state.sp, low)
    }

    pub(crate) fn pop_u16<B: Z80Bus>(&mut self, bus: &mut B) -> Result<u16, Z80Error<B::Error>> {
        let low = self.read_memory(bus, self.state.sp)?;
        self.state.sp = self.state.sp.wrapping_add(1);
        let high = self.read_memory(bus, self.state.sp)?;
        self.state.sp = self.state.sp.wrapping_add(1);
        Ok(u16::from_le_bytes([low, high]))
    }

    pub(crate) fn relative_target(&self, displacement: u8) -> u16 {
        self.state
            .pc
            .wrapping_add_signed(i16::from(displacement as i8))
    }

    pub(crate) fn unsupported<E>(&self, pc: u16, prefix: Z80Prefix, opcode: u8) -> Z80Error<E> {
        Z80Error::unsupported(pc, prefix, opcode)
    }
}
