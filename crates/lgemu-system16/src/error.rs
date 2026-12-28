//! Fail-closed errors for System 16 media assembly and execution.

use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum System16Error {
    MissingRomMember {
        name: &'static str,
    },
    RomSizeMismatch {
        name: &'static str,
        expected: usize,
        actual: usize,
    },
    Zip(String),
    UnsupportedLayout {
        layout_id: String,
    },
    MainCpuReset {
        reason: String,
    },
    MainCpuResetRequired,
    MainCpuStep {
        reason: String,
    },
    SoundCpuStep {
        reason: String,
    },
    /// Media for a board whose runtime is not implemented yet (System 18).
    RuntimeNotImplemented {
        layout_id: String,
        board: &'static str,
    },
}

impl fmt::Display for System16Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingRomMember { name } => {
                write!(f, "System 16 archive is missing required member '{name}'")
            }
            Self::RomSizeMismatch {
                name,
                expected,
                actual,
            } => write!(
                f,
                "System 16 member '{name}' is {actual} bytes; expected {expected}"
            ),
            Self::Zip(reason) => write!(f, "System 16 zip parse failed: {reason}"),
            Self::UnsupportedLayout { layout_id } => {
                write!(f, "System 16 product layout '{layout_id}' is not wired yet")
            }
            Self::MainCpuReset { reason } => {
                write!(f, "System 16 main CPU reset failed: {reason}")
            }
            Self::MainCpuResetRequired => {
                write!(
                    f,
                    "System 16 main CPU reset must be applied before stepping"
                )
            }
            Self::MainCpuStep { reason } => {
                write!(f, "System 16 main CPU step failed: {reason}")
            }
            Self::RuntimeNotImplemented { layout_id, board } => {
                write!(
                    f,
                    "{board} runtime for '{layout_id}' is not implemented yet"
                )
            }
            Self::SoundCpuStep { reason } => {
                write!(f, "System 16 sound CPU step failed: {reason}")
            }
        }
    }
}

impl std::error::Error for System16Error {}
