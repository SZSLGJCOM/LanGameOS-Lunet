//! Generic MVS inter-CPU sound latches.
//!
//! The MC68000 publishes one command byte, the Z80 can observe and acknowledge
//! it, and the Z80's NMI enable level is retained for a future scheduler. A
//! separate Z80-to-main result latch feeds only the high byte of the MVS
//! Audio/Coin read word. Neither latch synthesizes an NMI or exposes YM2610
//! behavior.

use std::sync::atomic::{AtomicU8, AtomicU16, Ordering};

pub const MVS_MAIN_CPU_AUDIO_COMMAND_START_ADDRESS: u32 = 0x0032_0000;
pub const MVS_MAIN_CPU_AUDIO_COMMAND_END_ADDRESS: u32 = 0x0033_fffe;

const COMMAND_PENDING_BIT: u16 = 1 << 8;
const AUDIO_NMI_ENABLED_BIT: u16 = 1 << 9;
const SOUND_RESPONSE_PORT_LOW_BYTE: u8 = 0x0c;

/// Observable state of the generic MVS sound-command path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NeoGeoMvsSoundCommandSnapshot {
    pub value: u8,
    pub pending: bool,
    pub audio_nmi_enabled: bool,
}

pub(crate) struct NeoGeoMvsSoundCommandLatch {
    state: AtomicU16,
}

/// Observable state of the generic MVS Z80-to-main sound response path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NeoGeoMvsSoundResponseSnapshot {
    pub value: u8,
}

pub(crate) struct NeoGeoMvsSoundResponseLatch {
    value: AtomicU8,
}

impl Default for NeoGeoMvsSoundResponseLatch {
    fn default() -> Self {
        Self {
            value: AtomicU8::new(0),
        }
    }
}

impl NeoGeoMvsSoundResponseLatch {
    pub(crate) fn write(&self, value: u8) {
        self.value.store(value, Ordering::Release);
    }

    pub(crate) fn read(&self) -> u8 {
        self.value.load(Ordering::Acquire)
    }

    pub(crate) fn snapshot(&self) -> NeoGeoMvsSoundResponseSnapshot {
        NeoGeoMvsSoundResponseSnapshot { value: self.read() }
    }
}

impl Default for NeoGeoMvsSoundCommandLatch {
    fn default() -> Self {
        Self {
            state: AtomicU16::new(0),
        }
    }
}

impl NeoGeoMvsSoundCommandLatch {
    pub(crate) fn raw(&self) -> u16 {
        self.state.load(Ordering::Acquire)
    }
    pub(crate) fn restore_raw(&self, state: u16) {
        self.state.store(state, Ordering::Release);
    }
    pub(crate) fn fork(&self) -> Self {
        Self {
            state: AtomicU16::new(self.state.load(Ordering::Acquire)),
        }
    }
    pub(crate) fn publish(&self, value: u8) {
        let _ = self
            .state
            .try_update(Ordering::AcqRel, Ordering::Acquire, |state| {
                Some((state & !0x00ff) | u16::from(value) | COMMAND_PENDING_BIT)
            });
    }

    pub(crate) fn read(&self) -> u8 {
        self.state.load(Ordering::Acquire) as u8
    }

    pub(crate) fn acknowledge(&self) {
        self.state.fetch_and(!COMMAND_PENDING_BIT, Ordering::AcqRel);
    }

    /// Zeroes the latched byte without touching the pending flag.
    pub(crate) fn clear_value(&self) {
        self.state.fetch_and(!0x00ff, Ordering::AcqRel);
    }

    pub(crate) fn set_audio_nmi_enabled(&self, enabled: bool) {
        if enabled {
            self.state
                .fetch_or(AUDIO_NMI_ENABLED_BIT, Ordering::Release);
        } else {
            self.state
                .fetch_and(!AUDIO_NMI_ENABLED_BIT, Ordering::Release);
        }
    }

    pub(crate) fn snapshot(&self) -> NeoGeoMvsSoundCommandSnapshot {
        let state = self.state.load(Ordering::Acquire);
        NeoGeoMvsSoundCommandSnapshot {
            value: state as u8,
            pending: state & COMMAND_PENDING_BIT != 0,
            audio_nmi_enabled: state & AUDIO_NMI_ENABLED_BIT != 0,
        }
    }
}

pub(crate) fn is_audio_command_word_address(address: u32) -> bool {
    address & 1 == 0
        && (MVS_MAIN_CPU_AUDIO_COMMAND_START_ADDRESS..=MVS_MAIN_CPU_AUDIO_COMMAND_END_ADDRESS)
            .contains(&address)
}

pub(crate) fn is_sound_command_port(port: u16) -> bool {
    port & 0x00ff == 0x00
}

pub(crate) fn is_sound_response_port(port: u16) -> bool {
    port as u8 == SOUND_RESPONSE_PORT_LOW_BYTE
}

pub(crate) fn audio_nmi_enable_from_port(port: u16) -> Option<bool> {
    match port & 0x00ff {
        0x08 => Some(true),
        0x18 => Some(false),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::{
        NeoGeoMvsSoundCommandLatch, NeoGeoMvsSoundResponseLatch, audio_nmi_enable_from_port,
        is_sound_command_port, is_sound_response_port,
    };

    #[test]
    fn latch_publishes_acknowledges_and_retains_nmi_enable_without_delivery() {
        let latch = NeoGeoMvsSoundCommandLatch::default();
        latch.publish(0xa5);
        assert_eq!(latch.read(), 0xa5);
        assert!(latch.snapshot().pending);

        latch.acknowledge();
        assert!(!latch.snapshot().pending);
        assert_eq!(audio_nmi_enable_from_port(0x1208), Some(true));
        assert_eq!(audio_nmi_enable_from_port(0x0018), Some(false));
        assert!(is_sound_command_port(0xab00));
        latch.set_audio_nmi_enabled(true);
        assert!(latch.snapshot().audio_nmi_enabled);
    }

    #[test]
    fn response_latch_retains_one_z80_byte_for_the_main_cpu_high_lane() {
        let latch = NeoGeoMvsSoundResponseLatch::default();

        latch.write(0xa5);

        assert_eq!(latch.snapshot().value, 0xa5);
        assert!(is_sound_response_port(0x120c));
        assert!(!is_sound_response_port(0x120d));
    }
}
