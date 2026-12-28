//! The whole architectural state, including in-flight delay slots and interrupt inhibition.

use super::*;

impl Sh2Cpu {
    /// Checks invariants before a board accepts a decoded CPU snapshot. Configuration must be
    /// checked against that board separately; this method never resets or normalizes state.
    pub fn validate_state(&self) -> Result<(), &'static str> {
        // Guest indirect branches can retain an odd target until the next fetch faults. A
        // snapshot preserves that reachable state; only the host set_pc/reset API rejects it.
        if self.maskable_interrupt_inhibit_steps > 2 {
            return Err("invalid SH-2 interrupt inhibition interval");
        }
        if self.sr & !SR_WRITABLE_MASK != 0 {
            return Err("invalid SH-2 status register bits");
        }
        Ok(())
    }

    /// Decoded state may not change the board-selected CPU configuration.
    pub fn has_same_configuration(&self, other: &Self) -> bool {
        self.endianness == other.endianness
            && self.data_alignment_policy == other.data_alignment_policy
    }
}
