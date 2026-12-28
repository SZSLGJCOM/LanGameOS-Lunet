use serde::{Deserialize, Serialize};
use std::fmt;

/// Width of one 68000 bus transaction recorded by the core.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub enum M68kTransferSize {
    Byte,
    Word,
    Long,
}

impl M68kTransferSize {
    #[inline]
    pub(crate) const fn requires_word_alignment(self) -> bool {
        matches!(self, Self::Word | Self::Long)
    }
}

/// Direction of a recorded 68000 bus transaction.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub enum M68kBusAccessDirection {
    Read,
    Write,
}

/// Logical source of a 68000 bus transaction.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub enum M68kBusAccessKind {
    InstructionFetch,
    InstructionExtension,
    Data,
    ExceptionVector,
    ResetVector,
    SupervisorProgram,
}

impl M68kBusAccessKind {
    pub(crate) const fn is_instruction_stream(self) -> bool {
        matches!(
            self,
            Self::InstructionFetch
                | Self::InstructionExtension
                | Self::ResetVector
                | Self::SupervisorProgram
        )
    }
}

/// MC68000 function-code values used in a Group-0 special status word.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[repr(u8)]
pub enum M68kFunctionCode {
    UserData = 0b001,
    UserProgram = 0b010,
    SupervisorData = 0b101,
    SupervisorProgram = 0b110,
}

impl M68kFunctionCode {
    pub(crate) const fn for_access(supervisor: bool, access_kind: M68kBusAccessKind) -> Self {
        match (supervisor, access_kind.is_instruction_stream()) {
            (false, false) => Self::UserData,
            (false, true) => Self::UserProgram,
            (true, false) => Self::SupervisorData,
            (true, true) => Self::SupervisorProgram,
        }
    }
}

/// Machine-visible context captured for a failed 68000 bus transaction.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct M68kBusAccess {
    pub kind: M68kBusAccessKind,
    pub direction: M68kBusAccessDirection,
    pub size: M68kTransferSize,
    pub address: u32,
    pub function_code: M68kFunctionCode,
}

impl M68kBusAccess {
    #[inline]
    pub(crate) const fn new(
        kind: M68kBusAccessKind,
        direction: M68kBusAccessDirection,
        size: M68kTransferSize,
        address: u32,
        supervisor: bool,
    ) -> Self {
        Self {
            kind,
            direction,
            size,
            address,
            function_code: M68kFunctionCode::for_access(supervisor, kind),
        }
    }

    /// Encodes the documented MC68000 Group-0 special status word fields.
    ///
    /// Bit 5 is R/W (read = 1), bit 4 is I/N (instruction = 0,
    /// non-instruction = 1), and bits 2..0 are the function code.
    ///
    /// This is the original MC68000 Group-0 SSW layout, not the later
    /// MC68010+ access-status encoding.
    pub const fn group_zero_special_status_word(self) -> u16 {
        let read = match self.direction {
            M68kBusAccessDirection::Read => 0x0020,
            M68kBusAccessDirection::Write => 0,
        };
        let non_instruction = if self.kind.is_instruction_stream() {
            0
        } else {
            0x0010
        };
        read | non_instruction | self.function_code as u16
    }
}

/// The core distinguishes architectural address errors from a bus/backend
/// access failure that it cannot safely convert into a guest exception.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub enum M68kBusFaultKind {
    AddressError,
    AccessFailure,
}

/// Structured 68000 bus-fault record retained for the current step.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct M68kBusFault {
    pub kind: M68kBusFaultKind,
    pub access: M68kBusAccess,
    pub detail: String,
}

impl M68kBusFault {
    pub(crate) fn address_error_with_detail(access: M68kBusAccess, detail: String) -> Self {
        Self {
            kind: M68kBusFaultKind::AddressError,
            access,
            detail,
        }
    }

    pub(crate) fn default_address_error_detail(access: M68kBusAccess) -> String {
        if access.kind == M68kBusAccessKind::InstructionFetch {
            format!("unaligned instruction fetch at {:#010x}", access.address)
        } else {
            format!(
                "unaligned 68000 {:?} access at {:#010x}",
                access.size, access.address
            )
        }
    }

    pub(crate) fn access_failure(access: M68kBusAccess, detail: String) -> Self {
        Self {
            kind: M68kBusFaultKind::AccessFailure,
            access,
            detail,
        }
    }
}

impl fmt::Display for M68kBusFault {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "{:?} during {:?} {:?} {:?} at {:#010x}: {}",
            self.kind,
            self.access.kind,
            self.access.direction,
            self.access.size,
            self.access.address,
            self.detail,
        )
    }
}

impl std::error::Error for M68kBusFault {}

/// Group-0 delivery cannot safely recurse when writing its stack frame or
/// fetching vector 3 fails. The core halts the bus and reports this terminal
/// state instead.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub enum M68kDoubleFaultStage {
    GroupZeroStack,
    GroupZeroVector,
}

/// Terminal fault returned when Group-0 exception delivery itself fails.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct M68kDoubleFault {
    pub original_fault: M68kBusFault,
    pub stage: M68kDoubleFaultStage,
    pub detail: String,
}

impl fmt::Display for M68kDoubleFault {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "MC68000 double fault while delivering Group-0 {:?}: {}",
            self.stage, self.detail
        )
    }
}

impl std::error::Error for M68kDoubleFault {}

/// Terminal fetch boundary that must not be interpreted as a new exception.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub enum M68kTerminalFaultKind {
    ResetVector,
    ResetProgramCounter,
    ResetFirstInstructionFetch,
    GroupZeroHandlerFirstFetch,
}

/// Sticky terminal state for reset-vector validation, the first fetch after
/// reset, or the first fetch from a resolved Group-0 exception handler.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct M68kTerminalFault {
    pub kind: M68kTerminalFaultKind,
    pub fault: M68kBusFault,
    pub detail: String,
}

impl fmt::Display for M68kTerminalFault {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "MC68000 terminal {:?} fault: {}",
            self.kind, self.detail
        )
    }
}

impl std::error::Error for M68kTerminalFault {}

/// Structured result of a 68000 step. The compatibility `Cpu68000Lite::step`
/// API retains its string error surface; callers requiring fault context use
/// `Cpu68000Lite::step_with_faults`.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub enum M68kStepError {
    BusFault(M68kBusFault),
    Execution(String),
    DoubleFault(M68kDoubleFault),
    TerminalFault(M68kTerminalFault),
}

impl fmt::Display for M68kStepError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::BusFault(fault) => fault.fmt(formatter),
            Self::Execution(detail) => formatter.write_str(detail),
            Self::DoubleFault(fault) => fault.fmt(formatter),
            Self::TerminalFault(fault) => fault.fmt(formatter),
        }
    }
}

impl std::error::Error for M68kStepError {}
