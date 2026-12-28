use std::fmt;

/// Width of an aligned SH-2 access that could not be performed by this bounded core.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sh2AccessWidth {
    Instruction,
    Word,
    Long,
}

impl fmt::Display for Sh2AccessWidth {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let label = match self {
            Self::Instruction => "instruction",
            Self::Word => "word",
            Self::Long => "long",
        };
        formatter.write_str(label)
    }
}

/// Rejection raised when a host attempts to set an odd SH-2 instruction address.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sh2ProgramCounterError {
    Unaligned { pc: u32 },
}

impl fmt::Display for Sh2ProgramCounterError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unaligned { pc } => {
                write!(
                    formatter,
                    "SH-2 program counter {pc:#010x} is not word aligned"
                )
            }
        }
    }
}

impl std::error::Error for Sh2ProgramCounterError {}

/// Rejection raised for an out-of-range general-register index.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Sh2RegisterError {
    pub index: usize,
}

impl fmt::Display for Sh2RegisterError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "SH-2 general-register index {} is outside R0..R15",
            self.index
        )
    }
}

impl std::error::Error for Sh2RegisterError {}

/// Rejection raised when a caller requests a non-maskable or nonexistent priority through the
/// bounded maskable-interrupt API.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sh2InterruptRequestError {
    InvalidPriority { priority: u8 },
}

impl fmt::Display for Sh2InterruptRequestError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidPriority { priority } => write!(
                formatter,
                "SH-2 maskable interrupt priority {priority} is outside 1..=15"
            ),
        }
    }
}

impl std::error::Error for Sh2InterruptRequestError {}

/// Execution failure from [`crate::Sh2Cpu`].
#[derive(Debug)]
pub enum Sh2Error<E> {
    Bus(E),
    AddressMisaligned {
        pc: u32,
        address: u32,
        width: Sh2AccessWidth,
    },
    UnsupportedOpcode {
        pc: u32,
        opcode: u16,
    },
    IllegalDelaySlotInstruction {
        pc: u32,
        opcode: u16,
    },
    /// SLEEP in a delay slot needs its own pipeline model and is outside this bounded core.
    UnsupportedSleepDelaySlot {
        pc: u32,
    },
    Sleeping,
    /// An exception-frame write may have completed only partially; reset is required before
    /// execution resumes. This is shared by maskable interrupts and synchronous `TRAPA`.
    ExceptionEntryFaulted,
}

impl<E: fmt::Display> fmt::Display for Sh2Error<E> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Bus(error) => write!(formatter, "SH-2 bus access failed: {error}"),
            Self::AddressMisaligned { pc, address, width } => write!(
                formatter,
                "SH-2 {width} access at {address:#010x} from PC {pc:#010x} is misaligned"
            ),
            Self::UnsupportedOpcode { pc, opcode } => write!(
                formatter,
                "SH-2 opcode {opcode:#06x} at PC {pc:#010x} is not implemented"
            ),
            Self::IllegalDelaySlotInstruction { pc, opcode } => write!(
                formatter,
                "SH-2 control-transfer opcode {opcode:#06x} is illegal in delay slot at PC {pc:#010x}"
            ),
            Self::UnsupportedSleepDelaySlot { pc } => write!(
                formatter,
                "SH-2 SLEEP at PC {pc:#010x} in a branch delay slot is outside this bounded CPU foundation"
            ),
            Self::Sleeping => formatter.write_str(
                "SH-2 is in SLEEP power-down mode and is waiting for a maskable interrupt entry",
            ),
            Self::ExceptionEntryFaulted => formatter.write_str(
                "SH-2 cannot continue after an exception stack transaction failed; reset is required",
            ),
        }
    }
}

impl<E: std::error::Error + 'static> std::error::Error for Sh2Error<E> {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Bus(error) => Some(error),
            Self::AddressMisaligned { .. }
            | Self::UnsupportedOpcode { .. }
            | Self::IllegalDelaySlotInstruction { .. }
            | Self::UnsupportedSleepDelaySlot { .. }
            | Self::Sleeping
            | Self::ExceptionEntryFaulted => None,
        }
    }
}
