mod bus_adapter;
mod cpu;
mod decode;
mod effective_address;
mod exception;
mod fault;
mod flags;
mod instructions;
mod interrupt_timing;
mod opcode_table;

pub use cpu::{Cpu68000Lite, M68kInstructionTrace, M68kPcRelativeLongMoveaTrace};
pub use fault::{
    M68kBusAccess, M68kBusAccessDirection, M68kBusAccessKind, M68kBusFault, M68kBusFaultKind,
    M68kDoubleFault, M68kDoubleFaultStage, M68kFunctionCode, M68kStepError, M68kTerminalFault,
    M68kTerminalFaultKind, M68kTransferSize,
};
pub use interrupt_timing::{
    LEGACY_AUTOVECTOR_ENTRY_CYCLES, M68K_ECLOCK_AB_SWITCH, M68kIrqEntryTiming,
    autovector_entry_cycles,
};

/// Host services consumed by the shared 68000 core.
pub trait M68kBus {
    // Normal reads use the data view. Bytes consumed from the instruction
    // stream must use the dedicated methods below, even when they are an
    // immediate value, displacement, or effective-address extension.
    fn read8(&self, address: u32) -> Result<u8, String>;
    fn read16(&self, address: u32) -> Result<u16, String>;
    fn read32(&self, address: u32) -> Result<u32, String>;
    /// Provides the legacy textual surface for a core-detected word/long
    /// alignment error. Structured callers receive the same detail through
    /// `M68kBusFault`, while `Cpu68000Lite::step` preserves backend-facing
    /// error text where a board has an established contract.
    fn address_error_detail(&self, access: M68kBusAccess) -> String {
        M68kBusFault::default_address_error_detail(access)
    }
    /// Updates the execution privilege context used by an in-flight core bus
    /// adapter. Board implementations normally have no work to do; the
    /// adapter uses this hook so faults raised while a normal exception is
    /// being stacked retain supervisor function codes.
    fn set_m68k_supervisor_context(&mut self, _supervisor: bool) {}
    /// Reads one instruction word. Boards with an opcode-only transform can
    /// override this without changing data reads from the same address.
    fn read_instruction16(&self, address: u32) -> Result<u16, String> {
        self.read16(address)
    }
    /// Reads one longword from the instruction stream. The default composes
    /// two instruction-word reads so opcode-only transforms also cover
    /// immediate values, displacements, and effective-address extensions.
    fn read_instruction32(&self, address: u32) -> Result<u32, String> {
        let high = self.read_instruction16(address)?;
        let low = self.read_instruction16(address.wrapping_add(2))?;
        Ok((u32::from(high) << 16) | u32::from(low))
    }
    /// Reads supervisor program space used by a board-specific reset path.
    /// Normal exception, trap, and interrupt vectors use
    /// [`Self::read_exception_vector32`] instead. The default keeps a single
    /// opcode view.
    fn read_supervisor_program16(&self, address: u32) -> Result<u16, String> {
        self.read_instruction16(address)
    }
    /// Reads a supervisor-program longword, composing two supervisor-program
    /// words so an opcode transform applies consistently to both halves.
    fn read_supervisor_program32(&self, address: u32) -> Result<u32, String> {
        let high = self.read_supervisor_program16(address)?;
        let low = self.read_supervisor_program16(address.wrapping_add(2))?;
        Ok((u32::from(high) << 16) | u32::from(low))
    }
    /// Reads the target address for a normal exception, trap, or interrupt
    /// vector. This is data-bus traffic, distinct from instruction fetches on
    /// boards with an opcode-only transform.
    fn read_exception_vector32(&self, address: u32) -> Result<u32, String> {
        self.read32(address)
    }
    /// Reads one reset vector while the processor is in supervisor program
    /// space. Boards with a protected program view can override this
    /// independently; by default it follows the supervisor-program view.
    fn read_reset_supervisor32(&self, address: u32) -> Result<u32, String> {
        self.read_supervisor_program32(address)
    }
    fn write8(&mut self, address: u32, value: u8) -> Result<(), String>;
    fn write16(&mut self, address: u32, value: u16) -> Result<(), String>;
    fn write32(&mut self, address: u32, value: u32) -> Result<(), String>;
    fn halt_requested(&self) -> bool;
    fn set_halt_requested(&mut self, halted: bool);
    fn raise_irq_pending(&mut self, level: u8);
}
