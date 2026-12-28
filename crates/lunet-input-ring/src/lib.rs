//! Gamepad frames from the Lunet app to the Linux guest (`INPUT_FRAME_VERSION` 2).
//!
//! The app is the only producer and `lunet-evdevd` in the guest the only consumer of the
//! cross-process [`lunet_ipc_ring`]. The first 8 bytes of the stream are the handshake
//! (`LNIF` + version), checked once at attach; every later record is a fixed 32-byte frame
//! written whole or not at all. Older versions are rejected, never translated.
//!
//! Frame (little-endian):
//!
//! | offset | type | field |
//! |---|---|---|
//! | 0 | u8 | reserved, 0 |
//! | 1 | u8 | kind ([`Kind`]) |
//! | 2 | u8 | slot 0..8 |
//! | 3 | u8 | flags, bit0 = SYN after this frame |
//! | 4 | u32 | seq, counted per slot; a gap means frames of that slot were dropped |
//! | 8 | u64 | `CLOCK_MONOTONIC` ns, sampled by the app |
//! | 16 | u16 | Linux code (`BTN_*` / `ABS_*`) |
//! | 18 | u16 | reserved, 0 |
//! | 20 | i32 | value |
//! | 24 | u64 | ATTACH only: `vendor<<48 | product<<32 | caps` |

// The fake evdev tree is bound into the Linux guest by PRoot and is built from Unix
// symlinks; only Unix hosts (Android, Linux) have a guest to publish it to, so the module
// does not exist elsewhere and a non-Unix caller fails at compile time instead of at runtime.
#[cfg(unix)]
pub mod evdev_fs;
pub mod evdev_model;
pub mod pad_diag;

pub use evdev_model::INPUT_FRAME_VERSION;
use evdev_model::{AXES, KEYS, MAX_SLOTS, PadState, axis_index, key_index};
use lunet_ipc_ring::{Consumer, Producer};

pub const HANDSHAKE_MAGIC: [u8; 4] = *b"LNIF";
pub const HANDSHAKE_LEN: usize = 8;
pub const FRAME_LEN: usize = 32;
pub const FLAG_SYN: u8 = 1;

/// caps bits carried by ATTACH.
pub const CAP_DUAL_STICK: u32 = 1;
pub const CAP_ANALOG_TRIGGERS: u32 = 2;
pub const CAP_HAT: u32 = 4;
/// The single device model has no force feedback.
pub const PAD_CAPS: u32 = CAP_DUAL_STICK | CAP_ANALOG_TRIGGERS | CAP_HAT;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum Kind {
    Attach = 1,
    Detach = 2,
    Button = 3,
    Axis = 4,
    Hat = 5,
    /// Start of a full-state block; the slot's keys and axes follow, the last one with SYN.
    State = 6,
}

impl Kind {
    fn from_u8(v: u8) -> Option<Self> {
        Some(match v {
            1 => Self::Attach,
            2 => Self::Detach,
            3 => Self::Button,
            4 => Self::Axis,
            5 => Self::Hat,
            6 => Self::State,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Frame {
    pub kind: Kind,
    pub slot: u8,
    pub syn: bool,
    pub seq: u32,
    pub time_ns: u64,
    pub code: u16,
    pub value: i32,
    pub arg: u64,
}

impl Frame {
    pub fn encode(&self) -> [u8; FRAME_LEN] {
        let mut b = [0u8; FRAME_LEN];
        b[1] = self.kind as u8;
        b[2] = self.slot;
        b[3] = if self.syn { FLAG_SYN } else { 0 };
        b[4..8].copy_from_slice(&self.seq.to_le_bytes());
        b[8..16].copy_from_slice(&self.time_ns.to_le_bytes());
        b[16..18].copy_from_slice(&self.code.to_le_bytes());
        b[20..24].copy_from_slice(&self.value.to_le_bytes());
        b[24..32].copy_from_slice(&self.arg.to_le_bytes());
        b
    }

    /// Rejects reserved bytes, unknown kinds and flags, and slots out of range.
    pub fn decode(b: &[u8; FRAME_LEN]) -> Option<Self> {
        if b[0] != 0 || b[18] != 0 || b[19] != 0 || b[3] & !FLAG_SYN != 0 {
            return None;
        }
        if usize::from(b[2]) >= MAX_SLOTS {
            return None;
        }
        let mut t = [0u8; 8];
        t.copy_from_slice(&b[8..16]);
        let mut a = [0u8; 8];
        a.copy_from_slice(&b[24..32]);
        Some(Self {
            kind: Kind::from_u8(b[1])?,
            slot: b[2],
            syn: b[3] & FLAG_SYN != 0,
            seq: u32::from_le_bytes([b[4], b[5], b[6], b[7]]),
            time_ns: u64::from_le_bytes(t),
            code: u16::from_le_bytes([b[16], b[17]]),
            value: i32::from_le_bytes([b[20], b[21], b[22], b[23]]),
            arg: u64::from_le_bytes(a),
        })
    }
}

pub fn attach_arg(vendor: u16, product: u16, caps: u32) -> u64 {
    u64::from(vendor) << 48 | u64::from(product) << 32 | u64::from(caps)
}

pub fn split_attach_arg(arg: u64) -> (u16, u16, u32) {
    ((arg >> 48) as u16, (arg >> 32) as u16, arg as u32)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputError {
    /// The ring does not start with the handshake.
    MissingHandshake,
    /// Handshake from another frame version; there is no translation.
    VersionMismatch(u32),
    /// A frame failed [`Frame::decode`]; the stream is rejected.
    Malformed([u8; FRAME_LEN]),
}

/// Guest side (`lunet-evdevd`).
pub struct InputReader(Consumer);

impl InputReader {
    /// Consume and check the handshake. The app writes it before the guest starts.
    pub fn attach(consumer: Consumer) -> Result<Self, InputError> {
        let mut head = [0u8; HANDSHAKE_LEN];
        if !consumer.read_exact(&mut head) || head[0..4] != HANDSHAKE_MAGIC {
            return Err(InputError::MissingHandshake);
        }
        let version = u32::from_le_bytes([head[4], head[5], head[6], head[7]]);
        if version != INPUT_FRAME_VERSION {
            return Err(InputError::VersionMismatch(version));
        }
        Ok(Self(consumer))
    }

    pub fn recv(&self) -> Result<Option<Frame>, InputError> {
        let mut raw = [0u8; FRAME_LEN];
        if !self.0.read_exact(&mut raw) {
            return Ok(None);
        }
        Frame::decode(&raw)
            .map(Some)
            .ok_or(InputError::Malformed(raw))
    }

    /// Block until at least one byte is queued in the ring or `timeout` elapses.
    /// Uses cross-process futex wakeup on Linux/Android so input wakes in sub-millisecond time
    /// without spinning when idle.
    pub fn wait(&self, timeout: std::time::Duration) -> bool {
        self.0.wait_for_data(timeout)
    }
}

/// App side: per-slot seq and state, whole-block resync after a full ring.
pub struct GamepadFeed {
    producer: Producer,
    slots: [Option<SlotFeed>; MAX_SLOTS],
}

#[derive(Debug, Clone, Copy)]
struct SlotFeed {
    seq: u32,
    state: PadState,
    /// A frame of this slot was dropped; the next opportunity sends a STATE block.
    resync: bool,
}

impl GamepadFeed {
    /// Writes the handshake; the ring must be fresh and empty.
    pub fn new(producer: Producer) -> Option<Self> {
        let mut head = [0u8; HANDSHAKE_LEN];
        head[0..4].copy_from_slice(&HANDSHAKE_MAGIC);
        head[4..8].copy_from_slice(&INPUT_FRAME_VERSION.to_le_bytes());
        producer.write_all(&head).then_some(Self {
            producer,
            slots: [None; MAX_SLOTS],
        })
    }

    pub fn attached(&self, slot: u8) -> bool {
        self.slots
            .get(usize::from(slot))
            .is_some_and(Option::is_some)
    }

    /// ATTACH followed by a STATE block, so the guest starts from a known state.
    pub fn attach(&mut self, slot: u8, vendor: u16, product: u16, time_ns: u64) -> bool {
        let Some(entry) = self.slots.get_mut(usize::from(slot)) else {
            return false;
        };
        let state = PadState {
            slot,
            vendor,
            product,
            caps: PAD_CAPS,
            keys: 0,
            abs: [0; 8],
        };
        *entry = Some(SlotFeed {
            seq: 0,
            state,
            resync: true,
        });
        let frame = Frame {
            kind: Kind::Attach,
            slot,
            syn: false,
            seq: 0,
            time_ns,
            code: 0,
            value: 0,
            arg: attach_arg(vendor, product, PAD_CAPS),
        };
        let sent = self.producer.write_all(&frame.encode());
        if let Some(s) = self.slots[usize::from(slot)].as_mut() {
            s.seq = 1;
        }
        sent && self.flush(time_ns)
    }

    pub fn detach(&mut self, slot: u8, time_ns: u64) -> bool {
        let Some(feed) = self.slots.get_mut(usize::from(slot)).and_then(Option::take) else {
            return false;
        };
        self.producer.write_all(
            &Frame {
                kind: Kind::Detach,
                slot,
                syn: false,
                seq: feed.seq,
                time_ns,
                code: 0,
                value: 0,
                arg: 0,
            }
            .encode(),
        )
    }

    pub fn button(&mut self, slot: u8, code: u16, pressed: bool, time_ns: u64) -> bool {
        let Some(index) = key_index(code) else {
            return false;
        };
        self.update(slot, time_ns, |s| {
            let bit = 1u32 << index;
            let keys = if pressed { s.keys | bit } else { s.keys & !bit };
            (keys != s.keys).then(|| {
                s.keys = keys;
                (Kind::Button, code, i32::from(pressed))
            })
        })
    }

    /// Sticks, triggers and the hat; the value is clamped to the axis range.
    pub fn axis(&mut self, slot: u8, code: u16, value: i32, time_ns: u64) -> bool {
        let Some(index) = axis_index(code) else {
            return false;
        };
        let info = AXES[index];
        let value = value.clamp(info.min, info.max);
        let kind = if info.min == -1 && info.max == 1 {
            Kind::Hat
        } else {
            Kind::Axis
        };
        self.update(slot, time_ns, |s| {
            (s.abs[index] != value).then(|| {
                s.abs[index] = value;
                (kind, code, value)
            })
        })
    }

    /// Update two axes (e.g. a stick's X+Y or D-pad's HAT0X+HAT0Y) atomically with one `SYN`.
    /// Avoids torn X/Y samples and halves cross-process wakeups and guest `evdev` reads.
    pub fn axis_pair(
        &mut self,
        slot: u8,
        code_a: u16,
        value_a: i32,
        code_b: u16,
        value_b: i32,
        time_ns: u64,
    ) -> bool {
        let (Some(idx_a), Some(idx_b)) = (axis_index(code_a), axis_index(code_b)) else {
            return false;
        };
        let Some(feed) = self
            .slots
            .get_mut(usize::from(slot))
            .and_then(Option::as_mut)
        else {
            return false;
        };
        let axis_kind = |min: i32, max: i32| {
            if min == -1 && max == 1 {
                Kind::Hat
            } else {
                Kind::Axis
            }
        };
        let info_a = AXES[idx_a];
        let info_b = AXES[idx_b];
        let val_a = value_a.clamp(info_a.min, info_a.max);
        let val_b = value_b.clamp(info_b.min, info_b.max);
        let changed_a = feed.state.abs[idx_a] != val_a;
        let changed_b = feed.state.abs[idx_b] != val_b;
        feed.state.abs[idx_a] = val_a;
        feed.state.abs[idx_b] = val_b;
        if !changed_a && !changed_b {
            return true;
        }
        if feed.resync {
            return self.send_state(slot, time_ns);
        }
        let mut bytes = [0u8; FRAME_LEN * 2];
        let mut count = 0usize;
        if changed_a {
            let f = Frame {
                kind: axis_kind(info_a.min, info_a.max),
                slot,
                syn: !changed_b,
                seq: feed.seq,
                time_ns,
                code: code_a,
                value: val_a,
                arg: 0,
            };
            feed.seq = feed.seq.wrapping_add(1);
            bytes[..FRAME_LEN].copy_from_slice(&f.encode());
            count += 1;
        }
        if changed_b {
            let f = Frame {
                kind: axis_kind(info_b.min, info_b.max),
                slot,
                syn: true,
                seq: feed.seq,
                time_ns,
                code: code_b,
                value: val_b,
                arg: 0,
            };
            feed.seq = feed.seq.wrapping_add(1);
            let off = count * FRAME_LEN;
            bytes[off..off + FRAME_LEN].copy_from_slice(&f.encode());
            count += 1;
        }
        let sent = self.producer.write_all(&bytes[..count * FRAME_LEN]);
        if !sent {
            feed.resync = true;
        }
        sent
    }

    /// Send pending STATE blocks for slots that lost frames. Call regularly.
    pub fn flush(&mut self, time_ns: u64) -> bool {
        let mut ok = true;
        for slot in 0..MAX_SLOTS {
            let Some(feed) = self.slots[slot] else {
                continue;
            };
            if feed.resync {
                ok &= self.send_state(slot as u8, time_ns);
            }
        }
        ok
    }

    fn update(
        &mut self,
        slot: u8,
        time_ns: u64,
        change: impl FnOnce(&mut PadState) -> Option<(Kind, u16, i32)>,
    ) -> bool {
        let Some(feed) = self
            .slots
            .get_mut(usize::from(slot))
            .and_then(Option::as_mut)
        else {
            return false;
        };
        let Some((kind, code, value)) = change(&mut feed.state) else {
            return true;
        };
        if feed.resync {
            // The STATE block carries the new value as well.
            return self.send_state(slot, time_ns);
        }
        let frame = Frame {
            kind,
            slot,
            syn: true,
            seq: feed.seq,
            time_ns,
            code,
            value,
            arg: 0,
        };
        feed.seq = feed.seq.wrapping_add(1);
        let sent = self.producer.write_all(&frame.encode());
        if !sent {
            feed.resync = true;
        }
        sent
    }

    /// STATE + every key and axis, all or nothing. A STATE that does not fit still consumes a
    /// seq number, so the reader also sees the gap.
    fn send_state(&mut self, slot: u8, time_ns: u64) -> bool {
        let Some(feed) = self.slots[usize::from(slot)].as_mut() else {
            return false;
        };
        let count = 1 + KEYS.len() + AXES.len();
        if self.producer.free() < count * FRAME_LEN {
            feed.seq = feed.seq.wrapping_add(1);
            return false;
        }
        let mut frames = Vec::with_capacity(count);
        let mut push = |kind: Kind, code: u16, value: i32, feed: &mut SlotFeed| {
            frames.push(Frame {
                kind,
                slot,
                syn: false,
                seq: feed.seq,
                time_ns,
                code,
                value,
                arg: 0,
            });
            feed.seq = feed.seq.wrapping_add(1);
        };
        push(Kind::State, 0, 0, feed);
        for (i, &code) in KEYS.iter().enumerate() {
            let held = feed.state.keys & (1 << i) != 0;
            push(Kind::Button, code, i32::from(held), feed);
        }
        for (i, axis) in AXES.iter().enumerate() {
            let kind = if axis.min == -1 && axis.max == 1 {
                Kind::Hat
            } else {
                Kind::Axis
            };
            push(kind, axis.code, feed.state.abs[i], feed);
        }
        if let Some(last) = frames.last_mut() {
            last.syn = true;
        }
        let mut bytes = Vec::with_capacity(count * FRAME_LEN);
        for f in &frames {
            bytes.extend_from_slice(&f.encode());
        }
        // Single producer: `free` only grows until this write, so the block fits whole.
        let sent = self.producer.write_all(&bytes);
        feed.resync = !sent;
        sent
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use evdev_model::{ABS_HAT0X, ABS_X, BTN_A};
    use lunet_ipc_ring::RingRegion;

    fn pair(capacity: usize) -> (GamepadFeed, Consumer) {
        let (p, c) = RingRegion::anonymous(capacity).expect("ring").split();
        (GamepadFeed::new(p).expect("handshake"), c)
    }

    fn drain(reader: &InputReader) -> Vec<Frame> {
        let mut out = Vec::new();
        while let Some(f) = reader.recv().expect("frame") {
            out.push(f);
        }
        out
    }

    #[test]
    fn frame_round_trips_and_rejects_reserved_bytes() {
        let f = Frame {
            kind: Kind::Axis,
            slot: 3,
            syn: true,
            seq: 7,
            time_ns: 42,
            code: ABS_X,
            value: -5,
            arg: 0,
        };
        let raw = f.encode();
        assert_eq!(Frame::decode(&raw), Some(f));
        let mut bad = raw;
        bad[0] = 1;
        assert_eq!(Frame::decode(&bad), None);
        let mut bad = raw;
        bad[2] = 8;
        assert_eq!(Frame::decode(&bad), None);
        let mut bad = raw;
        bad[1] = 9;
        assert_eq!(Frame::decode(&bad), None);
    }

    #[test]
    fn handshake_is_checked_once_and_wrong_versions_are_refused() {
        let (feed, c) = pair(4096);
        drop(feed);
        assert!(InputReader::attach(c).is_ok());
        let (p, c) = RingRegion::anonymous(64).expect("ring").split();
        let mut head = [0u8; HANDSHAKE_LEN];
        head[0..4].copy_from_slice(&HANDSHAKE_MAGIC);
        head[4..8].copy_from_slice(&1u32.to_le_bytes());
        assert!(p.write_all(&head));
        assert_eq!(
            InputReader::attach(c).err(),
            Some(InputError::VersionMismatch(1))
        );
    }

    #[test]
    fn attach_sends_a_state_block_then_changes_only() {
        let (mut feed, c) = pair(4096);
        assert!(feed.attach(0, 0x045e, 0x028e, 1));
        assert!(feed.button(0, BTN_A, true, 2));
        assert!(feed.button(0, BTN_A, true, 3)); // unchanged: nothing sent
        assert!(feed.axis(0, ABS_HAT0X, 5, 4)); // clamped to 1
        let reader = InputReader::attach(c).expect("attach");
        let frames = drain(&reader);
        assert_eq!(frames[0].kind, Kind::Attach);
        assert_eq!(split_attach_arg(frames[0].arg), (0x045e, 0x028e, PAD_CAPS));
        assert_eq!(frames[1].kind, Kind::State);
        let block = 1 + KEYS.len() + AXES.len();
        assert!(frames[block].syn);
        let tail = &frames[block + 1..];
        assert_eq!(tail.len(), 2);
        assert_eq!(
            (tail[0].kind, tail[0].code, tail[0].value),
            (Kind::Button, BTN_A, 1)
        );
        assert_eq!((tail[1].kind, tail[1].value), (Kind::Hat, 1));
        let seqs: Vec<u32> = frames.iter().map(|f| f.seq).collect();
        assert!(seqs.windows(2).all(|w| w[1] == w[0] + 1), "{seqs:?}");
    }

    #[test]
    fn a_dropped_frame_leaves_a_seq_gap_and_a_resync() {
        let (mut feed, c) = pair(1024); // 1024 - 8 bytes: one STATE block (20 frames) + 11
        assert!(feed.attach(1, 1, 2, 0));
        let reader = InputReader::attach(c).expect("attach");
        let mut pressed = false;
        let mut sent_all = true;
        for t in 0..64 {
            pressed = !pressed;
            sent_all &= feed.button(1, BTN_A, pressed, t);
        }
        assert!(!sent_all);
        let before = drain(&reader);
        assert!(feed.flush(100));
        let after = drain(&reader);
        assert_eq!(after[0].kind, Kind::State);
        assert!(
            after[0].seq > before.last().expect("frames").seq + 1,
            "gap expected"
        );
    }

    #[test]
    fn axis_pair_batches_two_axes_with_single_syn() {
        use evdev_model::ABS_Y;
        let (mut feed, c) = pair(4096);
        assert!(feed.attach(0, 0x045e, 0x028e, 1));
        let reader = InputReader::attach(c).expect("attach");
        let _ = drain(&reader);

        assert!(feed.axis_pair(0, ABS_X, 12000, ABS_Y, -24000, 10));
        let frames = drain(&reader);
        assert_eq!(frames.len(), 2);
        assert_eq!((frames[0].code, frames[0].value, frames[0].syn), (ABS_X, 12000, false));
        assert_eq!((frames[1].code, frames[1].value, frames[1].syn), (ABS_Y, -24000, true));

        // Only one axis changed: emits 1 frame with syn=true.
        assert!(feed.axis_pair(0, ABS_X, 12000, ABS_Y, -1000, 11));
        let frames = drain(&reader);
        assert_eq!(frames.len(), 1);
        assert_eq!((frames[0].code, frames[0].value, frames[0].syn), (ABS_Y, -1000, true));

        // Neither changed: emits nothing.
        assert!(feed.axis_pair(0, ABS_X, 12000, ABS_Y, -1000, 12));
        assert!(drain(&reader).is_empty());
    }
}
