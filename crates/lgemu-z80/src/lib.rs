//! Independent Z80 CPU core for LanGame emulator boards.
//!
//! The implementation follows Zilog's Z80 CPU User Manual, UM0080. It does
//! not own memory or devices: callers provide those through [`Z80Bus`]. Each
//! call to [`Z80Cpu::step`] is bounded to one instruction, interrupt entry, or
//! HALT refresh cycle and reports the consumed T-states.

mod alu;
mod base;
mod bus;
mod cb;
mod cpu;
mod ed;
mod error;
mod index;
mod state;

pub use bus::Z80Bus;
pub use cpu::{Z80Cpu, Z80Step, Z80StepKind};
pub use error::{Z80BusOperation, Z80Error, Z80Prefix};
pub use state::{InterruptMode, RegisterSet, Z80State};
