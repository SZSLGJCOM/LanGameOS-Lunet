//! Shared Intel MCS-48 (8048 family) microcontroller core and 8243 I/O
//! expander for LanGame emulator boards.
//!
//! The instruction set, one/two machine-cycle timing, register banks, stack
//! layout, timer/event counter and the two interrupt sources follow the Intel
//! MCS-48 Family of Single Chip Microcomputers User's Manual. Corner cases the
//! manual leaves open (the `JNI` polling race, `RETR` restoring A11, timer
//! overflow with the timer interrupt disabled) behave as MAME
//! `src/devices/cpu/mcs48/mcs48.cpp` models them. Only the 8048/8035/8039
//! opcode map is implemented; the UPI-41 slave variants are not.
//!
//! The core owns only its internal data RAM. Program memory, the BUS port,
//! ports 1 and 2, the T0/T1 test inputs, `PROG` and external data memory are
//! provided by the board through [`Mcs48Bus`]. [`Mcs48Cpu::step`] runs one
//! interrupt entry (if one is taken) plus one instruction and returns the
//! machine cycles consumed (one machine cycle is 15 oscillator clocks).

mod bus;
mod cpu;
mod expander;

pub use bus::{Mcs48Bus, Mcs48Port};
pub use cpu::Mcs48Cpu;
pub use expander::{I8243, I8243Output};

/// Oscillator clocks per MCS-48 machine cycle.
pub const MCS48_CLOCKS_PER_CYCLE: u32 = 15;

#[cfg(test)]
mod tests;
