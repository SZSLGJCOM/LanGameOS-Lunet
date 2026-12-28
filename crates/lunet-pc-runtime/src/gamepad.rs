//! Gamepad input: Android `InputEvent` -> XInput/SDL, delivered to the Wine side.
//!
//! Android `KeyEvent`/`MotionEvent` (physical pads or the on-screen touch layout) are mapped to a
//! stable XInput-style button/axis model, normalised (deadzones, trigger range), encoded into a
//! fixed 16-byte record, and pushed through [`crate::ringbuf`] to the guest, where a small shim
//! feeds SDL / XInput. Device add/remove assigns player slots 0..=3.

use crate::ringbuf::{Consumer, Producer};

// ----------------------------------------------------------------------------------------------
// Button mapping
// ----------------------------------------------------------------------------------------------

/// Android `KEYCODE_BUTTON_*` values we care about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u16)]
pub enum AndroidKey {
    A = 96,
    B = 97,
    X = 99,
    Y = 100,
    L1 = 102,
    R1 = 103,
    ThumbL = 106,
    ThumbR = 107,
    Start = 108,
    Select = 109,
    DpadUp = 19,
    DpadDown = 20,
    DpadLeft = 21,
    DpadRight = 22,
}

/// XInput button bitmask (matches the Windows `XINPUT_GAMEPAD_*` constants).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u16)]
pub enum XInputButton {
    DpadUp = 0x0001,
    DpadDown = 0x0002,
    DpadLeft = 0x0004,
    DpadRight = 0x0008,
    Start = 0x0010,
    Back = 0x0020,
    LeftThumb = 0x0040,
    RightThumb = 0x0080,
    LeftShoulder = 0x0100,
    RightShoulder = 0x0200,
    A = 0x1000,
    B = 0x2000,
    X = 0x4000,
    Y = 0x8000,
}

/// Translate one Android key to its XInput button, if it maps to one.
pub fn map_key(key: AndroidKey) -> XInputButton {
    use AndroidKey as K;
    use XInputButton as X;
    match key {
        K::A => X::A,
        K::B => X::B,
        K::X => X::X,
        K::Y => X::Y,
        K::L1 => X::LeftShoulder,
        K::R1 => X::RightShoulder,
        K::ThumbL => X::LeftThumb,
        K::ThumbR => X::RightThumb,
        K::Start => X::Start,
        K::Select => X::Back,
        K::DpadUp => X::DpadUp,
        K::DpadDown => X::DpadDown,
        K::DpadLeft => X::DpadLeft,
        K::DpadRight => X::DpadRight,
    }
}

/// Accumulates the XInput button bitmask from press/release events.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ButtonState {
    mask: u16,
}

impl ButtonState {
    pub fn apply(&mut self, button: XInputButton, pressed: bool) {
        if pressed {
            self.mask |= button as u16;
        } else {
            self.mask &= !(button as u16);
        }
    }

    pub fn mask(&self) -> u16 {
        self.mask
    }

    pub fn is_down(&self, button: XInputButton) -> bool {
        self.mask & button as u16 != 0
    }
}

// ----------------------------------------------------------------------------------------------
// Stick / trigger normalisation
// ----------------------------------------------------------------------------------------------

/// A thumbstick position in XInput's signed 16-bit range (-32768..=32767).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stick {
    pub x: i16,
    pub y: i16,
}

/// Radial deadzone: inside `inner` the stick reads zero; the remaining travel up to `outer`
/// (fraction of full scale, 0.0..=1.0) is rescaled to the full output range. This is the scheme
/// XInput documents, so games feel the same as on a real pad.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RadialDeadzone {
    pub inner: f32,
    pub outer: f32,
}

impl RadialDeadzone {
    pub fn new(inner: f32, outer: f32) -> Self {
        let inner = inner.clamp(0.0, 0.95);
        Self {
            inner,
            outer: outer.clamp(inner + 0.01, 1.0),
        }
    }

    /// Map raw axes in -1.0..=1.0 to a deadzoned [`Stick`].
    pub fn apply(&self, raw_x: f32, raw_y: f32) -> Stick {
        let x = raw_x.clamp(-1.0, 1.0);
        let y = raw_y.clamp(-1.0, 1.0);
        let mag = (x * x + y * y).sqrt();
        if mag <= self.inner {
            return Stick { x: 0, y: 0 };
        }
        let scaled = ((mag - self.inner) / (self.outer - self.inner)).clamp(0.0, 1.0);
        // preserve direction, apply the rescaled magnitude
        let nx = if mag > 0.0 { x / mag } else { 0.0 };
        let ny = if mag > 0.0 { y / mag } else { 0.0 };
        Stick {
            x: to_axis(nx * scaled),
            y: to_axis(ny * scaled),
        }
    }
}

fn to_axis(v: f32) -> i16 {
    let v = v.clamp(-1.0, 1.0);
    if v >= 0.0 {
        (v * 32767.0).round() as i16
    } else {
        (v * 32768.0).round() as i16
    }
}

/// Trigger normalisation to XInput's 0..=255 range with a flat threshold.
pub fn map_trigger(raw: f32, threshold: f32) -> u8 {
    let raw = raw.clamp(0.0, 1.0);
    let threshold = threshold.clamp(0.0, 0.99);
    if raw <= threshold {
        return 0;
    }
    let scaled = (raw - threshold) / (1.0 - threshold);
    (scaled.clamp(0.0, 1.0) * 255.0).round() as u8
}

// ----------------------------------------------------------------------------------------------
// Hot-plug: player-slot assignment
// ----------------------------------------------------------------------------------------------

/// Tracks up to four connected pads and keeps their XInput player index stable; a freed slot is
/// reused by the next device that connects.
#[derive(Debug, Default)]
pub struct PadRegistry {
    /// slots[i] = Some(android_device_id) when player i is occupied.
    slots: [Option<i32>; 4],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlugError {
    NoFreeSlot,
    UnknownDevice,
}

impl PadRegistry {
    /// Connect a device; returns the assigned player index (0..=3).
    pub fn connect(&mut self, device_id: i32) -> Result<usize, PlugError> {
        if let Some(existing) = self.slots.iter().position(|s| *s == Some(device_id)) {
            return Ok(existing);
        }
        match self.slots.iter().position(|s| s.is_none()) {
            Some(idx) => {
                self.slots[idx] = Some(device_id);
                Ok(idx)
            }
            None => Err(PlugError::NoFreeSlot),
        }
    }

    /// Disconnect a device, freeing its slot.
    pub fn disconnect(&mut self, device_id: i32) -> Result<usize, PlugError> {
        match self.slots.iter().position(|s| *s == Some(device_id)) {
            Some(idx) => {
                self.slots[idx] = None;
                Ok(idx)
            }
            None => Err(PlugError::UnknownDevice),
        }
    }

    pub fn player_of(&self, device_id: i32) -> Option<usize> {
        self.slots.iter().position(|s| *s == Some(device_id))
    }

    pub fn connected_count(&self) -> usize {
        self.slots.iter().filter(|s| s.is_some()).count()
    }
}

// ----------------------------------------------------------------------------------------------
// Virtual on-screen controls
// ----------------------------------------------------------------------------------------------

/// A touch target for a virtual button, in surface pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TouchButton {
    pub button: XInputButton,
    pub x: i32,
    pub y: i32,
    pub w: u32,
    pub h: u32,
}

impl TouchButton {
    pub fn contains(&self, px: i32, py: i32) -> bool {
        px >= self.x
            && py >= self.y
            && (px - self.x) < self.w as i32
            && (py - self.y) < self.h as i32
    }
}

/// The on-screen layout; hit-tests touch points against virtual buttons.
#[derive(Debug, Default, Clone)]
pub struct VirtualLayout {
    buttons: Vec<TouchButton>,
}

impl VirtualLayout {
    pub fn new(buttons: Vec<TouchButton>) -> Self {
        Self { buttons }
    }

    /// First button whose rect contains the point. Later buttons sit visually "under" earlier
    /// ones, so earlier entries win overlaps.
    pub fn hit(&self, px: i32, py: i32) -> Option<XInputButton> {
        self.buttons
            .iter()
            .find(|b| b.contains(px, py))
            .map(|b| b.button)
    }
}

// ----------------------------------------------------------------------------------------------
// Wire format + ring transport
// ----------------------------------------------------------------------------------------------

/// One input event in the cross-process ring. Fixed 16 bytes, little-endian.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InputRecord {
    pub player: u8,
    pub kind: EventKind,
    pub code: u16,
    pub value: i32,
    pub timestamp_ns: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum EventKind {
    Buttons = 1,
    LeftStick = 2,
    RightStick = 3,
    LeftTrigger = 4,
    RightTrigger = 5,
}

impl EventKind {
    fn from_u8(v: u8) -> Option<Self> {
        Some(match v {
            1 => Self::Buttons,
            2 => Self::LeftStick,
            3 => Self::RightStick,
            4 => Self::LeftTrigger,
            5 => Self::RightTrigger,
            _ => return None,
        })
    }
}

/// Size of one encoded [`InputRecord`].
pub const RECORD_LEN: usize = 16;

impl InputRecord {
    pub fn encode(&self) -> [u8; RECORD_LEN] {
        let mut b = [0u8; RECORD_LEN];
        b[0] = self.player;
        b[1] = self.kind as u8;
        b[2..4].copy_from_slice(&self.code.to_le_bytes());
        b[4..8].copy_from_slice(&self.value.to_le_bytes());
        b[8..16].copy_from_slice(&self.timestamp_ns.to_le_bytes());
        b
    }

    pub fn decode(b: &[u8; RECORD_LEN]) -> Option<Self> {
        Some(Self {
            player: b[0],
            kind: EventKind::from_u8(b[1])?,
            code: u16::from_le_bytes([b[2], b[3]]),
            value: i32::from_le_bytes([b[4], b[5], b[6], b[7]]),
            timestamp_ns: u64::from_le_bytes([
                b[8], b[9], b[10], b[11], b[12], b[13], b[14], b[15],
            ]),
        })
    }
}

/// Push an event to the guest; returns false if the ring is full (caller may coalesce/drop).
pub fn send_event(producer: &Producer, record: &InputRecord) -> bool {
    producer.write_all(&record.encode())
}

/// Pull the next event on the guest side.
pub fn recv_event(consumer: &Consumer) -> Option<InputRecord> {
    consumer
        .read_record::<RECORD_LEN>()
        .and_then(|b| InputRecord::decode(&b))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ringbuf::channel;

    #[test]
    fn keys_map_to_expected_xinput_buttons() {
        assert_eq!(map_key(AndroidKey::A), XInputButton::A);
        assert_eq!(map_key(AndroidKey::Select), XInputButton::Back);
        assert_eq!(map_key(AndroidKey::L1), XInputButton::LeftShoulder);
    }

    #[test]
    fn button_state_sets_and_clears() {
        let mut s = ButtonState::default();
        s.apply(XInputButton::A, true);
        s.apply(XInputButton::DpadLeft, true);
        assert!(s.is_down(XInputButton::A));
        assert!(s.is_down(XInputButton::DpadLeft));
        assert_eq!(
            s.mask(),
            XInputButton::A as u16 | XInputButton::DpadLeft as u16
        );
        s.apply(XInputButton::A, false);
        assert!(!s.is_down(XInputButton::A));
    }

    #[test]
    fn deadzone_zeroes_small_input_and_reaches_full_scale() {
        let dz = RadialDeadzone::new(0.2, 1.0);
        assert_eq!(dz.apply(0.1, 0.0), Stick { x: 0, y: 0 });
        // full right stick -> near +max on x, 0 on y
        let full = dz.apply(1.0, 0.0);
        assert!(full.x > 32000);
        assert_eq!(full.y, 0);
        // just past the inner edge produces a small but non-zero value
        let edge = dz.apply(0.25, 0.0);
        assert!(edge.x > 0 && edge.x < 8000, "got {}", edge.x);
    }

    #[test]
    fn deadzone_preserves_diagonal_direction() {
        let dz = RadialDeadzone::new(0.1, 1.0);
        let s = dz.apply(0.8, 0.8);
        assert!((s.x - s.y).abs() <= 1, "x={} y={}", s.x, s.y);
    }

    #[test]
    fn trigger_threshold_and_scaling() {
        assert_eq!(map_trigger(0.05, 0.1), 0);
        assert_eq!(map_trigger(1.0, 0.1), 255);
        assert_eq!(map_trigger(0.0, 0.0), 0);
    }

    #[test]
    fn hotplug_assigns_and_reuses_slots() {
        let mut reg = PadRegistry::default();
        assert_eq!(reg.connect(10), Ok(0));
        assert_eq!(reg.connect(11), Ok(1));
        assert_eq!(reg.connect(10), Ok(0)); // idempotent
        assert_eq!(reg.disconnect(10), Ok(0));
        assert_eq!(reg.connect(12), Ok(0)); // slot 0 reused
        assert_eq!(reg.connected_count(), 2);
        assert_eq!(reg.disconnect(99), Err(PlugError::UnknownDevice));
    }

    #[test]
    fn hotplug_rejects_a_fifth_pad() {
        let mut reg = PadRegistry::default();
        for id in 0..4 {
            assert!(reg.connect(id).is_ok());
        }
        assert_eq!(reg.connect(4), Err(PlugError::NoFreeSlot));
    }

    #[test]
    fn virtual_layout_hit_tests_in_z_order() {
        let layout = VirtualLayout::new(vec![
            TouchButton {
                button: XInputButton::A,
                x: 100,
                y: 100,
                w: 50,
                h: 50,
            },
            TouchButton {
                button: XInputButton::B,
                x: 120,
                y: 120,
                w: 50,
                h: 50,
            },
        ]);
        assert_eq!(layout.hit(110, 110), Some(XInputButton::A));
        assert_eq!(layout.hit(160, 160), Some(XInputButton::B));
        assert_eq!(layout.hit(10, 10), None);
    }

    #[test]
    fn record_round_trips_through_the_ring() {
        let (p, c) = channel(64).expect("ring");
        let rec = InputRecord {
            player: 2,
            kind: EventKind::LeftStick,
            code: 0,
            value: -12345,
            timestamp_ns: 1_234_567_890,
        };
        assert!(send_event(&p, &rec));
        assert_eq!(recv_event(&c), Some(rec));
        assert_eq!(recv_event(&c), None);
    }

    #[test]
    fn decode_rejects_unknown_event_kind() {
        let mut b = [0u8; RECORD_LEN];
        b[1] = 99;
        assert_eq!(InputRecord::decode(&b), None);
    }
}
