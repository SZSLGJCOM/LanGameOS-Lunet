//! Raw caller-supplied MVS input-line state.
//!
//! This module intentionally models only the bounded 16-bit values observed
//! by generic main-CPU input apertures. It does not assign button meanings,
//! multiplex controller variants, handle coins, route cabinet outputs, or
//! bind a host input device.

use std::sync::atomic::{AtomicU16, Ordering};

/// Generic MVS input words exposed to the main CPU.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NeoGeoMvsInputPort {
    PlayerOne,
    PlayerTwo,
    Test,
    AudioCoin,
    System,
}

/// A complete raw MVS input snapshot.
///
/// The values remain unlabelled electrical words. Their initial all-set state
/// is a safe caller-visible idle value, not a controller or cabinet policy.
/// On the MVS Audio/Coin aperture, only `audio_coin`'s low eight bits are
/// caller-supplied: the board supplies the high eight bits from the Z80 sound
/// response latch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NeoGeoMvsInputSnapshot {
    pub player_one: u16,
    pub player_two: u16,
    pub test: u16,
    pub audio_coin: u16,
    pub system: u16,
}

impl Default for NeoGeoMvsInputSnapshot {
    fn default() -> Self {
        Self {
            player_one: u16::MAX,
            player_two: u16::MAX,
            test: u16::MAX,
            audio_coin: u16::MAX,
            system: u16::MAX,
        }
    }
}

pub(crate) struct NeoGeoMvsInputPorts {
    player_one: AtomicU16,
    player_two: AtomicU16,
    test: AtomicU16,
    audio_coin: AtomicU16,
    system: AtomicU16,
}

impl Default for NeoGeoMvsInputPorts {
    fn default() -> Self {
        let snapshot = NeoGeoMvsInputSnapshot::default();
        Self {
            player_one: AtomicU16::new(snapshot.player_one),
            player_two: AtomicU16::new(snapshot.player_two),
            test: AtomicU16::new(snapshot.test),
            audio_coin: AtomicU16::new(snapshot.audio_coin),
            system: AtomicU16::new(snapshot.system),
        }
    }
}

impl NeoGeoMvsInputPorts {
    pub(crate) fn snapshot(&self) -> NeoGeoMvsInputSnapshot {
        NeoGeoMvsInputSnapshot {
            player_one: self.player_one.load(Ordering::Acquire),
            player_two: self.player_two.load(Ordering::Acquire),
            test: self.test.load(Ordering::Acquire),
            audio_coin: self.audio_coin.load(Ordering::Acquire),
            system: self.system.load(Ordering::Acquire),
        }
    }

    pub(crate) fn write_snapshot(&self, snapshot: NeoGeoMvsInputSnapshot) {
        self.player_one
            .store(snapshot.player_one, Ordering::Release);
        self.player_two
            .store(snapshot.player_two, Ordering::Release);
        self.test.store(snapshot.test, Ordering::Release);
        self.audio_coin
            .store(snapshot.audio_coin, Ordering::Release);
        self.system.store(snapshot.system, Ordering::Release);
    }

    pub(crate) fn word(&self, port: NeoGeoMvsInputPort) -> u16 {
        match port {
            NeoGeoMvsInputPort::PlayerOne => self.player_one.load(Ordering::Acquire),
            NeoGeoMvsInputPort::PlayerTwo => self.player_two.load(Ordering::Acquire),
            NeoGeoMvsInputPort::Test => self.test.load(Ordering::Acquire),
            NeoGeoMvsInputPort::AudioCoin => self.audio_coin.load(Ordering::Acquire),
            NeoGeoMvsInputPort::System => self.system.load(Ordering::Acquire),
        }
    }

    pub(crate) fn write_word(&self, port: NeoGeoMvsInputPort, value: u16) {
        match port {
            NeoGeoMvsInputPort::PlayerOne => self.player_one.store(value, Ordering::Release),
            NeoGeoMvsInputPort::PlayerTwo => self.player_two.store(value, Ordering::Release),
            NeoGeoMvsInputPort::Test => self.test.store(value, Ordering::Release),
            NeoGeoMvsInputPort::AudioCoin => self.audio_coin.store(value, Ordering::Release),
            NeoGeoMvsInputPort::System => self.system.store(value, Ordering::Release),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{NeoGeoMvsInputPort, NeoGeoMvsInputPorts, NeoGeoMvsInputSnapshot};

    #[test]
    fn snapshots_are_lock_free_and_preserve_each_raw_word() {
        let ports = NeoGeoMvsInputPorts::default();
        assert_eq!(ports.snapshot(), NeoGeoMvsInputSnapshot::default());

        ports.write_snapshot(NeoGeoMvsInputSnapshot {
            player_one: 0x1234,
            player_two: 0x2345,
            test: 0x3456,
            audio_coin: 0x4567,
            system: 0x5678,
        });
        ports.write_word(NeoGeoMvsInputPort::PlayerTwo, 0xa5a5);

        assert_eq!(ports.word(NeoGeoMvsInputPort::PlayerOne), 0x1234);
        assert_eq!(ports.word(NeoGeoMvsInputPort::PlayerTwo), 0xa5a5);
        assert_eq!(ports.word(NeoGeoMvsInputPort::Test), 0x3456);
        assert_eq!(ports.word(NeoGeoMvsInputPort::AudioCoin), 0x4567);
        assert_eq!(ports.word(NeoGeoMvsInputPort::System), 0x5678);
    }
}
