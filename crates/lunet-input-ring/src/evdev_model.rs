//! The one virtual gamepad model shared by the app, `lunet-evdevd` and `liblunet-evdev.so`.
//!
//! Every slot presents the same device: the Linux `xpad` layout of an Xbox 360 pad (11 keys,
//! sticks, analog triggers, d-pad hat). Matching `xpad` key for key keeps the button order that
//! SDL and Wine derive from `EVIOCGBIT`, so their generic `045e:028e` mappings apply unchanged.
//! There is no per-game variation.
//!
//! This file is plain `std` without dependencies or `unsafe`, so the shim includes it by path
//! (`#[path]`) instead of depending on this crate.

/// Frame version of the input ring; also carried in every state packet.
pub const INPUT_FRAME_VERSION: u32 = 2;

/// Maximum gamepad slots; slot N is `/dev/input/event<64+N>`.
pub const MAX_SLOTS: usize = 8;
/// Linux input character-device major.
pub const INPUT_MAJOR: u32 = 13;
/// First evdev minor used by Lunet (kept clear of the 0..64 range real devices use).
pub const MINOR_BASE: u32 = 64;
/// `BUS_VIRTUAL`.
pub const BUS_VIRTUAL: u16 = 0x06;
/// Generic XInput identity reported by every slot.
pub const DEFAULT_VENDOR: u16 = 0x045e;
pub const DEFAULT_PRODUCT: u16 = 0x028e;
pub const DEVICE_VERSION: u16 = 0x0001;
/// Value of `EVIOCGVERSION`.
pub const EV_VERSION: i32 = 0x0001_0001;

/// Guest directory holding one listening socket per attached slot.
pub const GUEST_SOCKET_DIR: &str = "/run/lunet/evdev";

pub const EV_SYN: u16 = 0x00;
pub const EV_KEY: u16 = 0x01;
pub const EV_ABS: u16 = 0x03;
pub const SYN_REPORT: u16 = 0;
pub const SYN_DROPPED: u16 = 3;

pub const BTN_A: u16 = 0x130;
pub const BTN_B: u16 = 0x131;
pub const BTN_X: u16 = 0x133;
pub const BTN_Y: u16 = 0x134;
pub const BTN_TL: u16 = 0x136;
pub const BTN_TR: u16 = 0x137;
pub const BTN_SELECT: u16 = 0x13a;
pub const BTN_START: u16 = 0x13b;
pub const BTN_MODE: u16 = 0x13c;
pub const BTN_THUMBL: u16 = 0x13d;
pub const BTN_THUMBR: u16 = 0x13e;

/// Keys in `EVIOCGBIT(EV_KEY)` order; bit i of [`PadState::keys`] is `KEYS[i]`.
pub const KEYS: [u16; 11] = [
    BTN_A, BTN_B, BTN_X, BTN_Y, BTN_TL, BTN_TR, BTN_SELECT, BTN_START, BTN_MODE, BTN_THUMBL,
    BTN_THUMBR,
];

pub const ABS_X: u16 = 0x00;
pub const ABS_Y: u16 = 0x01;
pub const ABS_Z: u16 = 0x02;
pub const ABS_RX: u16 = 0x03;
pub const ABS_RY: u16 = 0x04;
pub const ABS_RZ: u16 = 0x05;
pub const ABS_HAT0X: u16 = 0x10;
pub const ABS_HAT0Y: u16 = 0x11;

/// One absolute axis: code and `struct input_absinfo` limits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AbsAxis {
    pub code: u16,
    pub min: i32,
    pub max: i32,
    pub fuzz: i32,
    pub flat: i32,
}

const fn stick(code: u16) -> AbsAxis {
    AbsAxis {
        code,
        min: -32768,
        max: 32767,
        fuzz: 16,
        flat: 128,
    }
}
const fn trigger(code: u16) -> AbsAxis {
    AbsAxis {
        code,
        min: 0,
        max: 255,
        fuzz: 0,
        flat: 0,
    }
}
const fn hat(code: u16) -> AbsAxis {
    AbsAxis {
        code,
        min: -1,
        max: 1,
        fuzz: 0,
        flat: 0,
    }
}

/// Axes in code order; index i of [`PadState::abs`] is `AXES[i]`.
pub const AXES: [AbsAxis; 8] = [
    stick(ABS_X),
    stick(ABS_Y),
    trigger(ABS_Z),
    stick(ABS_RX),
    stick(ABS_RY),
    trigger(ABS_RZ),
    hat(ABS_HAT0X),
    hat(ABS_HAT0Y),
];

pub fn key_index(code: u16) -> Option<usize> {
    KEYS.iter().position(|&k| k == code)
}

pub fn axis_index(code: u16) -> Option<usize> {
    AXES.iter().position(|a| a.code == code)
}

/// Bitmaps as `EVIOCGBIT` / sysfs `capabilities/*` report them (little-endian bytes).
pub fn ev_bits() -> Vec<u8> {
    bitmap(&[EV_SYN, EV_KEY, EV_ABS], 0x1f)
}
pub fn key_bits() -> Vec<u8> {
    bitmap(&KEYS, 0x2ff)
}
pub fn abs_bits() -> Vec<u8> {
    let codes: Vec<u16> = AXES.iter().map(|a| a.code).collect();
    bitmap(&codes, 0x3f)
}

/// Bytes the kernel uses for a bitmap with codes `0..=max` (rounded to whole `long`s).
pub fn bitmap_len(max: u16) -> usize {
    (usize::from(max) / 64 + 1) * 8
}

fn bitmap(codes: &[u16], max: u16) -> Vec<u8> {
    let mut out = vec![0u8; bitmap_len(max)];
    for &c in codes {
        out[usize::from(c) / 8] |= 1 << (c % 8);
    }
    out
}

/// sysfs text of a bitmap: 64-bit words in hex, most significant first, leading zero words
/// dropped (the kernel's `input_print_bitmap`).
pub fn sysfs_bitmap(bytes: &[u8]) -> String {
    let words: Vec<u64> = bytes
        .chunks(8)
        .map(|c| {
            let mut w = [0u8; 8];
            w[..c.len()].copy_from_slice(c);
            u64::from_le_bytes(w)
        })
        .collect();
    let Some(top) = words.iter().rposition(|&w| w != 0) else {
        return "0".into();
    };
    words[..=top]
        .iter()
        .rev()
        .map(|w| format!("{w:x}"))
        .collect::<Vec<_>>()
        .join(" ")
}

pub fn device_name(slot: u8) -> String {
    format!("Lunet Virtual Gamepad {}", u32::from(slot) + 1)
}

pub fn event_minor(slot: u8) -> u32 {
    MINOR_BASE + u32::from(slot)
}

/// Guest path of a slot's listening socket.
pub fn socket_path(slot: u8) -> String {
    format!("{GUEST_SOCKET_DIR}/{slot}.sock")
}

/// Canonical decimal (no sign, no leading zero) or `None`.
fn decimal(text: &str) -> Option<u32> {
    let n: u32 = text.parse().ok()?;
    (n.to_string() == text).then_some(n)
}

/// Slot of `/dev/input/event<64..72>`.
pub fn slot_of_node(path: &str) -> Option<u8> {
    let slot = decimal(path.strip_prefix("/dev/input/event")?)?.checked_sub(MINOR_BASE)?;
    (slot < MAX_SLOTS as u32).then_some(slot as u8)
}

/// Slot of a peer socket path ending in `/evdev/<slot>.sock` (PRoot may report the host path).
pub fn slot_of_socket(path: &str) -> Option<u8> {
    let tail = &path[path.rfind("/evdev/")? + "/evdev/".len()..];
    let slot = decimal(tail.strip_suffix(".sock")?)?;
    (slot < MAX_SLOTS as u32).then_some(slot as u8)
}

/// First byte a client writes after `connect`.
pub const MODE_OPEN: u8 = b'O';
pub const MODE_QUERY: u8 = b'Q';

/// Device identity and current state, sent by `lunet-evdevd` first on every connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PadState {
    pub slot: u8,
    pub vendor: u16,
    pub product: u16,
    pub caps: u32,
    /// Bit i set = `KEYS[i]` held.
    pub keys: u32,
    /// Values in `AXES` order.
    pub abs: [i32; 8],
}

pub const STATE_MAGIC: [u8; 4] = *b"LNEV";
pub const STATE_LEN: usize = 64;

impl PadState {
    pub fn encode(&self, frame_version: u32) -> [u8; STATE_LEN] {
        let mut b = [0u8; STATE_LEN];
        b[0..4].copy_from_slice(&STATE_MAGIC);
        b[4..8].copy_from_slice(&frame_version.to_le_bytes());
        b[8] = self.slot;
        b[12..14].copy_from_slice(&self.vendor.to_le_bytes());
        b[14..16].copy_from_slice(&self.product.to_le_bytes());
        b[16..20].copy_from_slice(&self.caps.to_le_bytes());
        b[20..24].copy_from_slice(&self.keys.to_le_bytes());
        for (i, v) in self.abs.iter().enumerate() {
            b[24 + i * 4..28 + i * 4].copy_from_slice(&v.to_le_bytes());
        }
        b
    }

    /// `None` unless the magic and the frame version both match.
    pub fn decode(b: &[u8; STATE_LEN], frame_version: u32) -> Option<Self> {
        let u32_at = |o: usize| u32::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]]);
        if b[0..4] != STATE_MAGIC || u32_at(4) != frame_version || usize::from(b[8]) >= MAX_SLOTS {
            return None;
        }
        let mut abs = [0i32; 8];
        for (i, v) in abs.iter_mut().enumerate() {
            *v = u32_at(24 + i * 4) as i32;
        }
        Some(Self {
            slot: b[8],
            vendor: u16::from_le_bytes([b[12], b[13]]),
            product: u16::from_le_bytes([b[14], b[15]]),
            caps: u32_at(16),
            keys: u32_at(20),
            abs,
        })
    }

    /// `EVIOCGKEY` bitmap.
    pub fn key_state_bits(&self) -> Vec<u8> {
        let held: Vec<u16> = (0..KEYS.len())
            .filter(|i| self.keys & (1 << i) != 0)
            .map(|i| KEYS[i])
            .collect();
        bitmap(&held, 0x2ff)
    }
}

/// 64-bit `struct input_event` (`timeval` + type + code + value), 24 bytes.
pub const EVENT_LEN: usize = 24;

pub fn encode_event(time_ns: u64, kind: u16, code: u16, value: i32) -> [u8; EVENT_LEN] {
    let mut b = [0u8; EVENT_LEN];
    b[0..8].copy_from_slice(&((time_ns / 1_000_000_000) as i64).to_le_bytes());
    b[8..16].copy_from_slice(&(((time_ns % 1_000_000_000) / 1_000) as i64).to_le_bytes());
    b[16..18].copy_from_slice(&kind.to_le_bytes());
    b[18..20].copy_from_slice(&code.to_le_bytes());
    b[20..24].copy_from_slice(&value.to_le_bytes());
    b
}
