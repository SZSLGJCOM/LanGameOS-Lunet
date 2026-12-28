//! NEO-B1 watchdog: unless the main CPU writes the odd byte at 0x300001 (or a
//! mirror) within eight vblanks, the board is soft-reset. Some cartridges
//! (kof97 among them) deliberately stall to prove the watchdog is genuine.

/// Vblanks without a kick that trigger a board reset (MAME: vblank count 8).
pub const MVS_WATCHDOG_VBLANKS: u8 = 8;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct NeoGeoMvsWatchdog {
    vblanks: u8,
}

impl NeoGeoMvsWatchdog {
    pub(crate) fn valid_state(&self) -> bool {
        self.vblanks < MVS_WATCHDOG_VBLANKS
    }

    /// Samples one vblank. `kicked` reports whether the CPU kicked the
    /// watchdog since the previous vblank. Returns true when the board must
    /// reset; the counter restarts either way.
    pub(crate) fn on_vblank(&mut self, kicked: bool) -> bool {
        if kicked {
            self.vblanks = 0;
            return false;
        }
        self.vblanks += 1;
        if self.vblanks >= MVS_WATCHDOG_VBLANKS {
            self.vblanks = 0;
            return true;
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn eighth_unkicked_vblank_resets_and_kicks_restart_the_count() {
        let mut watchdog = NeoGeoMvsWatchdog::default();
        for _ in 0..7 {
            assert!(!watchdog.on_vblank(false));
        }
        assert!(!watchdog.on_vblank(true));
        for _ in 0..7 {
            assert!(!watchdog.on_vblank(false));
        }
        assert!(watchdog.on_vblank(false));
        assert!(watchdog.valid_state());
        assert_eq!(watchdog, NeoGeoMvsWatchdog::default());
    }
}
