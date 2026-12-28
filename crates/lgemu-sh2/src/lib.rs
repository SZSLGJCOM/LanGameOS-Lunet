#![forbid(unsafe_code)]

//! Self-authored, bounded SH-2 CPU foundation.
//!
//! The implementation uses a fixed 16-bit instruction decoder and models delayed control-flow
//! explicitly. It also models synchronous `TRAPA #imm` frames separately from maskable
//! interrupts. Its bounded SLEEP support stops retirement until a board successfully delivers a
//! maskable interrupt; it deliberately owns no board memory map, peripheral, ROM, or security
//! behavior. See `REFERENCE.md` for the sole ISA source.

mod block_cache;
mod bus;
mod cpu;
mod error;

pub use block_cache::{Sh2BlockCache, Sh2BlockCacheStats};
pub use bus::Sh2Bus;
pub use cpu::{
    Sh2Cpu, Sh2DataAlignmentPolicy, Sh2Endianness, Sh2InterruptDelivery, Sh2MaskableInterrupt,
    Sh2Step,
};
pub use error::{
    Sh2AccessWidth, Sh2Error, Sh2InterruptRequestError, Sh2ProgramCounterError, Sh2RegisterError,
};

#[cfg(test)]
mod tests;
