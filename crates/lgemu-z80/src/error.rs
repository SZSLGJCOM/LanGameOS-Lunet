use std::{error::Error, fmt};

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum Z80Prefix {
    None,
    Cb,
    Ed,
    Dd,
    Fd,
    DdCb,
    FdCb,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Z80BusOperation {
    FetchOpcode { address: u16 },
    ReadMemory { address: u16 },
    WriteMemory { address: u16, value: u8 },
    InputPort { port: u16 },
    OutputPort { port: u16, value: u8 },
    InterruptAcknowledge,
}

#[derive(Debug)]
pub enum Z80Error<E> {
    Bus {
        operation: Z80BusOperation,
        source: E,
    },
    UnsupportedOpcode {
        pc: u16,
        prefix: Z80Prefix,
        opcode: u8,
    },
    UnsupportedInterruptModeZeroOpcode {
        pc: u16,
        opcode: u8,
    },
}

impl<E> Z80Error<E> {
    pub(crate) const fn unsupported(pc: u16, prefix: Z80Prefix, opcode: u8) -> Self {
        Self::UnsupportedOpcode { pc, prefix, opcode }
    }
}

impl<E: fmt::Display> fmt::Display for Z80Error<E> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Bus { operation, source } => {
                write!(formatter, "Z80 bus {operation:?} failed: {source}")
            }
            Self::UnsupportedOpcode { pc, prefix, opcode } => write!(
                formatter,
                "unsupported Z80 opcode {opcode:02X} with {prefix:?} prefix at {pc:04X}"
            ),
            Self::UnsupportedInterruptModeZeroOpcode { pc, opcode } => write!(
                formatter,
                "unsupported interrupt-mode-0 opcode {opcode:02X} at {pc:04X}"
            ),
        }
    }
}

impl<E: Error + 'static> Error for Z80Error<E> {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Bus { source, .. } => Some(source),
            _ => None,
        }
    }
}
