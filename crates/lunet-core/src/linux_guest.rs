//! Platform-neutral pieces of the Linux guest `PlaySession` backend: Android gamepad mapping
//! onto the guest pad (`GamepadControls` indices consumed by `android_guest_session`) and the
//! session clock that stops while no Surface is attached.

/// Guest pad button indices (`android_guest_session::gamepad::PAD_BUTTONS` order, then the d-pad).
pub(crate) mod pad {
    pub(crate) const A: i32 = 0;
    pub(crate) const B: i32 = 1;
    pub(crate) const X: i32 = 2;
    pub(crate) const Y: i32 = 3;
    pub(crate) const TL: i32 = 4;
    pub(crate) const TR: i32 = 5;
    pub(crate) const SELECT: i32 = 6;
    pub(crate) const START: i32 = 7;
    pub(crate) const THUMBL: i32 = 8;
    pub(crate) const THUMBR: i32 = 9;
    pub(crate) const DPAD_UP: i32 = 10;
    pub(crate) const DPAD_DOWN: i32 = 11;
    pub(crate) const DPAD_LEFT: i32 = 12;
    pub(crate) const DPAD_RIGHT: i32 = 13;
    /// Guest axis indices: left stick, right stick (both Y up), then the two triggers.
    pub(crate) const AXIS_LX: i32 = 0;
    pub(crate) const AXIS_LY: i32 = 1;
    pub(crate) const AXIS_RX: i32 = 2;
    pub(crate) const AXIS_RY: i32 = 3;
    pub(crate) const AXIS_LT: i32 = 4;
    pub(crate) const AXIS_RT: i32 = 5;
}

/// `android.view.KeyEvent` / `MotionEvent` constants used below.
mod android {
    pub(super) const KEYCODE_DPAD_UP: i32 = 19;
    pub(super) const KEYCODE_DPAD_DOWN: i32 = 20;
    pub(super) const KEYCODE_DPAD_LEFT: i32 = 21;
    pub(super) const KEYCODE_DPAD_RIGHT: i32 = 22;
    pub(super) const KEYCODE_BUTTON_A: i32 = 96;
    pub(super) const KEYCODE_BUTTON_B: i32 = 97;
    pub(super) const KEYCODE_BUTTON_X: i32 = 99;
    pub(super) const KEYCODE_BUTTON_Y: i32 = 100;
    pub(super) const KEYCODE_BUTTON_L1: i32 = 102;
    pub(super) const KEYCODE_BUTTON_R1: i32 = 103;
    pub(super) const KEYCODE_BUTTON_L2: i32 = 104;
    pub(super) const KEYCODE_BUTTON_R2: i32 = 105;
    pub(super) const KEYCODE_BUTTON_THUMBL: i32 = 106;
    pub(super) const KEYCODE_BUTTON_THUMBR: i32 = 107;
    pub(super) const KEYCODE_BUTTON_START: i32 = 108;
    pub(super) const KEYCODE_BUTTON_SELECT: i32 = 109;
    pub(super) const AXIS_X: i32 = 0;
    pub(super) const AXIS_Y: i32 = 1;
    pub(super) const AXIS_Z: i32 = 11;
    pub(super) const AXIS_RZ: i32 = 14;
    pub(super) const AXIS_HAT_X: i32 = 15;
    pub(super) const AXIS_HAT_Y: i32 = 16;
    pub(super) const AXIS_LTRIGGER: i32 = 17;
    pub(super) const AXIS_RTRIGGER: i32 = 18;
    pub(super) const AXIS_GAS: i32 = 22;
    pub(super) const AXIS_BRAKE: i32 = 23;
}

const AXIS_MAX: i32 = 32_767;
/// Hat values past this count as a held d-pad direction.
const HAT_THRESHOLD: f32 = 0.5;

/// One guest pad change.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PadEvent {
    Button { index: i32, pressed: bool },
    Axis { index: i32, value: i32 },
}

/// A gamepad key; `None` for keys the guest pad does not have (left to the Activity).
pub(crate) fn key_event(key_code: i32, pressed: bool) -> Option<PadEvent> {
    use android::*;
    let button = |index| Some(PadEvent::Button { index, pressed });
    // Digital-only triggers drive the analog trigger axes fully.
    let trigger = |index| {
        Some(PadEvent::Axis {
            index,
            value: if pressed { AXIS_MAX } else { 0 },
        })
    };
    match key_code {
        KEYCODE_BUTTON_A => button(pad::A),
        KEYCODE_BUTTON_B => button(pad::B),
        KEYCODE_BUTTON_X => button(pad::X),
        KEYCODE_BUTTON_Y => button(pad::Y),
        KEYCODE_BUTTON_L1 => button(pad::TL),
        KEYCODE_BUTTON_R1 => button(pad::TR),
        KEYCODE_BUTTON_SELECT => button(pad::SELECT),
        KEYCODE_BUTTON_START => button(pad::START),
        KEYCODE_BUTTON_THUMBL => button(pad::THUMBL),
        KEYCODE_BUTTON_THUMBR => button(pad::THUMBR),
        KEYCODE_DPAD_UP => button(pad::DPAD_UP),
        KEYCODE_DPAD_DOWN => button(pad::DPAD_DOWN),
        KEYCODE_DPAD_LEFT => button(pad::DPAD_LEFT),
        KEYCODE_DPAD_RIGHT => button(pad::DPAD_RIGHT),
        KEYCODE_BUTTON_L2 => trigger(pad::AXIS_LT),
        KEYCODE_BUTTON_R2 => trigger(pad::AXIS_RT),
        _ => None,
    }
}

/// One `MotionEvent` axis value (`-1.0..=1.0`, triggers `0.0..=1.0`, Android Y down).
/// Sticks become guest axes in ±32767 with Y up; the hat becomes two d-pad buttons.
pub(crate) fn motion_events(axis: i32, value: f32) -> Vec<PadEvent> {
    use android::*;
    let value = if value.is_finite() {
        value.clamp(-1.0, 1.0)
    } else {
        0.0
    };
    let stick = |index, v: f32| {
        vec![PadEvent::Axis {
            index,
            value: (v * AXIS_MAX as f32).round() as i32,
        }]
    };
    let trigger = |index| {
        vec![PadEvent::Axis {
            index,
            value: (value.max(0.0) * AXIS_MAX as f32).round() as i32,
        }]
    };
    let hat = |negative, positive| {
        vec![
            PadEvent::Button {
                index: negative,
                pressed: value < -HAT_THRESHOLD,
            },
            PadEvent::Button {
                index: positive,
                pressed: value > HAT_THRESHOLD,
            },
        ]
    };
    match axis {
        AXIS_X => stick(pad::AXIS_LX, value),
        AXIS_Y => stick(pad::AXIS_LY, -value),
        AXIS_Z => stick(pad::AXIS_RX, value),
        AXIS_RZ => stick(pad::AXIS_RY, -value),
        AXIS_LTRIGGER | AXIS_BRAKE => trigger(pad::AXIS_LT),
        AXIS_RTRIGGER | AXIS_GAS => trigger(pad::AXIS_RT),
        AXIS_HAT_X => hat(pad::DPAD_LEFT, pad::DPAD_RIGHT),
        AXIS_HAT_Y => hat(pad::DPAD_UP, pad::DPAD_DOWN),
        _ => Vec::new(),
    }
}

/// Map an Android stick axis pair (`axis_x`, `axis_y`) directly to guest axis `(index, value)`
/// pairs (`±32767`, Y up) so both axes can be written into the input ring with one `SYN`.
pub(crate) fn stick_axis_pair(
    axis_x: i32,
    value_x: f32,
    axis_y: i32,
    value_y: f32,
) -> Option<((i32, i32), (i32, i32))> {
    use android::*;
    let map_one = |axis: i32, raw: f32| -> Option<(i32, i32)> {
        let v = if raw.is_finite() {
            raw.clamp(-1.0, 1.0)
        } else {
            0.0
        };
        let (idx, signed) = match axis {
            AXIS_X => (pad::AXIS_LX, v),
            AXIS_Y => (pad::AXIS_LY, -v),
            AXIS_Z => (pad::AXIS_RX, v),
            AXIS_RZ => (pad::AXIS_RY, -v),
            _ => return None,
        };
        Some((idx, (signed * AXIS_MAX as f32).round() as i32))
    };
    Some((map_one(axis_x, value_x)?, map_one(axis_y, value_y)?))
}

/// Session clock for first-frame and stall budgets: time without a Surface does not count,
/// so leaving the app does not turn into a "no frame" fallback.
#[derive(Debug, Default)]
pub(crate) struct SuspendClock {
    suspended_ms: u64,
    detached_at: Option<u64>,
}

impl SuspendClock {
    /// Session time at wall time `wall_ms`, given whether a Surface is attached now.
    pub(crate) fn tick(&mut self, wall_ms: u64, attached: bool) -> u64 {
        match (attached, self.detached_at) {
            (false, None) => self.detached_at = Some(wall_ms),
            (true, Some(since)) => {
                self.suspended_ms += wall_ms.saturating_sub(since);
                self.detached_at = None;
            }
            _ => {}
        }
        let pending = self
            .detached_at
            .map_or(0, |since| wall_ms.saturating_sub(since));
        wall_ms.saturating_sub(self.suspended_ms + pending)
    }
}

#[cfg(test)]
#[path = "linux_guest_tests.rs"]
mod tests;
