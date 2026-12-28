use crate::{
    M68kBus, M68kBusAccess, M68kBusAccessDirection, M68kBusAccessKind, M68kBusFault,
    M68kTransferSize,
};
use std::cell::{Cell, RefCell};

/// Per-step M68kBus adapter that centralizes 68000 alignment checks and
/// captures the first failed transaction without requiring every instruction
/// implementation to duplicate fault plumbing.
pub(crate) struct FaultCapturingBus<'a, M: M68kBus> {
    inner: &'a mut M,
    supervisor: Cell<bool>,
    fault: RefCell<Option<M68kBusFault>>,
}

impl<'a, M: M68kBus> FaultCapturingBus<'a, M> {
    #[inline(always)]
    pub(crate) fn new(inner: &'a mut M, supervisor: bool) -> Self {
        Self {
            inner,
            supervisor: Cell::new(supervisor),
            fault: RefCell::new(None),
        }
    }

    #[inline(always)]
    pub(crate) fn read_initial_instruction16(&self, address: u32) -> Result<u16, String> {
        self.capture(
            M68kBusAccess::new(
                M68kBusAccessKind::InstructionFetch,
                M68kBusAccessDirection::Read,
                M68kTransferSize::Word,
                address,
                self.supervisor.get(),
            ),
            || self.inner.read_instruction16(address),
        )
    }

    #[inline(always)]
    pub(crate) fn take_fault(&self) -> Option<M68kBusFault> {
        self.fault.borrow_mut().take()
    }

    #[inline(always)]
    fn capture<T>(
        &self,
        access: M68kBusAccess,
        operation: impl FnOnce() -> Result<T, String>,
    ) -> Result<T, String> {
        if let Some(fault) = self.fault.borrow().as_ref() {
            return Err(fault.to_string());
        }

        if access.size.requires_word_alignment() && access.address & 1 != 0 {
            let fault = M68kBusFault::address_error_with_detail(
                access,
                self.inner.address_error_detail(access),
            );
            let detail = fault.to_string();
            self.fault.replace(Some(fault));
            return Err(detail);
        }

        operation().inspect_err(|detail| {
            let fault = M68kBusFault::access_failure(access, detail.clone());
            self.fault.replace(Some(fault));
        })
    }

    #[inline(always)]
    fn read<T>(
        &self,
        kind: M68kBusAccessKind,
        size: M68kTransferSize,
        address: u32,
        operation: impl FnOnce() -> Result<T, String>,
    ) -> Result<T, String> {
        self.capture(
            M68kBusAccess::new(
                kind,
                M68kBusAccessDirection::Read,
                size,
                address,
                self.supervisor.get(),
            ),
            operation,
        )
    }

    #[inline(always)]
    fn write(
        &mut self,
        size: M68kTransferSize,
        address: u32,
        operation: impl FnOnce(&mut M) -> Result<(), String>,
    ) -> Result<(), String> {
        let access = M68kBusAccess::new(
            M68kBusAccessKind::Data,
            M68kBusAccessDirection::Write,
            size,
            address,
            self.supervisor.get(),
        );
        if let Some(fault) = self.fault.borrow().as_ref() {
            return Err(fault.to_string());
        }
        if access.size.requires_word_alignment() && access.address & 1 != 0 {
            let fault = M68kBusFault::address_error_with_detail(
                access,
                self.inner.address_error_detail(access),
            );
            let detail = fault.to_string();
            self.fault.replace(Some(fault));
            return Err(detail);
        }
        operation(self.inner).inspect_err(|detail| {
            let fault = M68kBusFault::access_failure(access, detail.clone());
            self.fault.replace(Some(fault));
        })
    }
}

impl<M: M68kBus> M68kBus for FaultCapturingBus<'_, M> {
    #[inline]
    fn read8(&self, address: u32) -> Result<u8, String> {
        self.read(
            M68kBusAccessKind::Data,
            M68kTransferSize::Byte,
            address,
            || self.inner.read8(address),
        )
    }

    #[inline]
    fn read16(&self, address: u32) -> Result<u16, String> {
        self.read(
            M68kBusAccessKind::Data,
            M68kTransferSize::Word,
            address,
            || self.inner.read16(address),
        )
    }

    #[inline]
    fn read32(&self, address: u32) -> Result<u32, String> {
        self.read(
            M68kBusAccessKind::Data,
            M68kTransferSize::Long,
            address,
            || self.inner.read32(address),
        )
    }

    #[inline]
    fn read_instruction16(&self, address: u32) -> Result<u16, String> {
        self.read(
            M68kBusAccessKind::InstructionExtension,
            M68kTransferSize::Word,
            address,
            || self.inner.read_instruction16(address),
        )
    }

    #[inline]
    fn read_instruction32(&self, address: u32) -> Result<u32, String> {
        self.read(
            M68kBusAccessKind::InstructionExtension,
            M68kTransferSize::Long,
            address,
            || self.inner.read_instruction32(address),
        )
    }

    #[inline]
    fn read_supervisor_program16(&self, address: u32) -> Result<u16, String> {
        self.read(
            M68kBusAccessKind::SupervisorProgram,
            M68kTransferSize::Word,
            address,
            || self.inner.read_supervisor_program16(address),
        )
    }

    #[inline]
    fn read_supervisor_program32(&self, address: u32) -> Result<u32, String> {
        self.read(
            M68kBusAccessKind::SupervisorProgram,
            M68kTransferSize::Long,
            address,
            || self.inner.read_supervisor_program32(address),
        )
    }

    #[inline]
    fn read_exception_vector32(&self, address: u32) -> Result<u32, String> {
        self.read(
            M68kBusAccessKind::ExceptionVector,
            M68kTransferSize::Long,
            address,
            || self.inner.read_exception_vector32(address),
        )
    }

    #[inline]
    fn read_reset_supervisor32(&self, address: u32) -> Result<u32, String> {
        self.read(
            M68kBusAccessKind::ResetVector,
            M68kTransferSize::Long,
            address,
            || self.inner.read_reset_supervisor32(address),
        )
    }

    #[inline]
    fn write8(&mut self, address: u32, value: u8) -> Result<(), String> {
        self.write(M68kTransferSize::Byte, address, |inner| {
            inner.write8(address, value)
        })
    }

    #[inline]
    fn write16(&mut self, address: u32, value: u16) -> Result<(), String> {
        self.write(M68kTransferSize::Word, address, |inner| {
            inner.write16(address, value)
        })
    }

    #[inline]
    fn write32(&mut self, address: u32, value: u32) -> Result<(), String> {
        self.write(M68kTransferSize::Long, address, |inner| {
            inner.write32(address, value)
        })
    }

    #[inline]
    fn halt_requested(&self) -> bool {
        self.inner.halt_requested()
    }

    #[inline]
    fn set_halt_requested(&mut self, halted: bool) {
        self.inner.set_halt_requested(halted);
    }

    #[inline]
    fn set_m68k_supervisor_context(&mut self, supervisor: bool) {
        self.supervisor.set(supervisor);
    }

    #[inline]
    fn raise_irq_pending(&mut self, level: u8) {
        self.inner.raise_irq_pending(level);
    }
}
