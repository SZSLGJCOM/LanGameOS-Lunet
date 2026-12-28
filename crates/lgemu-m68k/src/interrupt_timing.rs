//! Autovectored interrupt entry timing.
//!
//! A 68000 autovector acknowledge asserts VPA, so the vector fetch waits for
//! the 6800-style E clock (CPU clock / 10). MAME (master 3212c544,
//! `src/devices/cpu/m68000/m68000.cpp` `m68000_device::vpa_sync`) models this:
//! `state_interrupt_df` spends 10 cycles (stack write included) before the
//! acknowledge read, so the read starts at phase p = accept % 10; `vpa_sync`
//! then waits to the next E edge when `p < 7` (10 - p cycles) and to the one
//! after otherwise (20 - p). With the 4-cycle read, the 1-cycle `vpa_after`
//! delay and the 30 cycles of vector fetch and prefetch, the entry costs
//! 55 - p (p < 7) or 65 - p (p >= 7) and always ends on phase 5 mod 10.
//!
//! Measured against MAME 0.289 traces: shdancer (p 1, 3, 5, 7, 9), snowbro2,
//! kbash2 and truxton2, whose single p = 6 acceptance took 49 cycles.
//!
//! Known limitation: `vpa_sync` returns early when `m_last_vpa_time` is already
//! at or past the request time (an earlier VPA access in the same E period).
//! This helper is stateless and does not model that case; it only matters for
//! VPA accesses closer together than one E period, which vblank IRQs are not.

/// Flat entry cost charged by boards before the E-clock model existed.
pub const LEGACY_AUTOVECTOR_ENTRY_CYCLES: u64 = 44;

/// `LGEMU_AB_OFF` item that restores [`LEGACY_AUTOVECTOR_ENTRY_CYCLES`].
pub const M68K_ECLOCK_AB_SWITCH: &str = "m68k-eclock";

/// Cycles from accepting an autovectored IRQ at absolute CPU cycle `accept`
/// to the first cycle of the handler, including the E-clock wait.
pub const fn autovector_entry_cycles(accept: u64) -> u64 {
    let phase = accept % 10;
    if phase < 7 { 55 - phase } else { 65 - phase }
}

/// Per-machine choice between the E-clock model and the legacy flat cost.
/// Boards read it once at construction and keep it out of save states.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct M68kIrqEntryTiming {
    e_clock: bool,
}

impl M68kIrqEntryTiming {
    pub const fn new(e_clock: bool) -> Self {
        Self { e_clock }
    }

    /// Reads `LGEMU_AB_OFF` (comma-separated); `m68k-eclock` turns the
    /// E-clock model off.
    pub fn from_env() -> Self {
        Self::from_ab_off(std::env::var("LGEMU_AB_OFF").ok().as_deref())
    }

    pub fn from_ab_off(value: Option<&str>) -> Self {
        let off = value.is_some_and(|list| {
            list.split(',')
                .any(|item| item.trim() == M68K_ECLOCK_AB_SWITCH)
        });
        Self::new(!off)
    }

    pub const fn e_clock(self) -> bool {
        self.e_clock
    }

    pub const fn entry_cycles(self, accept: u64) -> u64 {
        if self.e_clock {
            autovector_entry_cycles(accept)
        } else {
            LEGACY_AUTOVECTOR_ENTRY_CYCLES
        }
    }
}

impl Default for M68kIrqEntryTiming {
    fn default() -> Self {
        Self::from_env()
    }
}
