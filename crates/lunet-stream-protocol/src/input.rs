//! Shared guest input wire types; platform capture and injection stay in their owners.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum InputDestination {
    Host,
    Client,
    Blocked,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum KeyCode {
    Alt,
    Control,
    Meta,
    Shift,
    Tab,
    Escape,
    Character(String),
    Other(String),
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KeyModifiers {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub meta: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum KeyboardKeyState {
    Press,
    Release,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KeyboardPhysicalKey {
    pub scan_code: u16,
    pub extended: bool,
}

impl KeyboardPhysicalKey {
    pub const fn new(scan_code: u16, extended: bool) -> Self {
        Self {
            scan_code,
            extended,
        }
    }

    pub const fn is_supported(self) -> bool {
        matches!(
            (self.extended, self.scan_code),
            (false, 0x01..=0x53)
                | (false, 0x56..=0x58)
                | (false, 0x64..=0x6E)
                | (false, 0x70)
                | (false, 0x73)
                | (false, 0x76)
                | (false, 0x79)
                | (false, 0x7B)
                | (false, 0x7D)
                | (true, 0x1C)
                | (true, 0x1D)
                | (true, 0x35)
                | (true, 0x37)
                | (true, 0x38)
                | (true, 0x47..=0x49)
                | (true, 0x4B)
                | (true, 0x4D)
                | (true, 0x4F..=0x53)
                | (true, 0x5B..=0x5D)
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GuestKeyboardInputEvent {
    pub key: KeyCode,
    pub physical_key: KeyboardPhysicalKey,
    pub state: KeyboardKeyState,
    pub modifiers: KeyModifiers,
}

pub const MAX_GUEST_TEXT_BYTES: usize = 768;

/// Committed IME text, independent of physical scan codes and the host keyboard layout.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct GuestTextInputEvent {
    pub text: String,
}

impl GuestTextInputEvent {
    pub fn validate(&self) -> Result<(), String> {
        if self.text.is_empty() || self.text.len() > MAX_GUEST_TEXT_BYTES {
            return Err(format!("Committed text must contain 1..={MAX_GUEST_TEXT_BYTES} UTF-8 bytes"));
        }
        if self.text.chars().any(|character| character.is_control()) {
            return Err("Committed text cannot contain control characters; use keyboard events".to_owned());
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MouseButton {
    Left,
    Middle,
    Right,
    Back,
    Forward,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MouseButtonState {
    Press,
    Release,
    Click,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "action",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum GuestMouseInputEvent {
    /// Position in the complete captured image, independent of receiver resolution.
    /// Only the host may map this range onto its authorized desktop display.
    Absolute { x: u16, y: u16 },
    Move {
        delta_x: i32,
        delta_y: i32,
    },
    Button {
        button: MouseButton,
        state: MouseButtonState,
    },
    Wheel {
        delta_x: i32,
        delta_y: i32,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GuestMouseInputEnvelope {
    pub mouse: GuestMouseInputEvent,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum GamepadButton {
    South,
    East,
    West,
    North,
    LeftShoulder,
    RightShoulder,
    LeftTrigger,
    RightTrigger,
    Select,
    Start,
    Mode,
    LeftStick,
    RightStick,
    DPadUp,
    DPadDown,
    DPadLeft,
    DPadRight,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum GamepadButtonState {
    Press,
    Release,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum GamepadAxis {
    LeftX,
    LeftY,
    RightX,
    RightY,
    LeftTrigger,
    RightTrigger,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum GamepadTouchState {
    Press,
    Move,
    Release,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum GamepadMotionSensor {
    Accelerometer,
    Gyroscope,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "action",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum GuestGamepadInputEvent {
    Button {
        controller_id: String,
        button: GamepadButton,
        state: GamepadButtonState,
    },
    Axis {
        controller_id: String,
        axis: GamepadAxis,
        value: i16,
    },
    Touchpad {
        controller_id: String,
        finger_id: u8,
        state: GamepadTouchState,
        x: u16,
        y: u16,
    },
    Motion {
        controller_id: String,
        sensor: GamepadMotionSensor,
        x: i16,
        y: i16,
        z: i16,
    },
}

impl GuestGamepadInputEvent {
    pub fn controller_id(&self) -> &str {
        match self {
            Self::Button { controller_id, .. }
            | Self::Axis { controller_id, .. }
            | Self::Touchpad { controller_id, .. }
            | Self::Motion { controller_id, .. } => controller_id,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GuestGamepadInputEnvelope {
    pub gamepad: GuestGamepadInputEvent,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum GuestInputEvent {
    Keyboard(GuestKeyboardInputEvent),
    Text(GuestTextInputEvent),
    Mouse(GuestMouseInputEnvelope),
    Gamepad(GuestGamepadInputEnvelope),
}

impl GuestInputEvent {
    pub fn key_press(
        key: KeyCode,
        physical_key: KeyboardPhysicalKey,
        modifiers: KeyModifiers,
    ) -> Self {
        Self::keyboard_key(key, physical_key, KeyboardKeyState::Press, modifiers)
    }

    pub fn key_release(
        key: KeyCode,
        physical_key: KeyboardPhysicalKey,
        modifiers: KeyModifiers,
    ) -> Self {
        Self::keyboard_key(key, physical_key, KeyboardKeyState::Release, modifiers)
    }

    pub fn keyboard_key(
        key: KeyCode,
        physical_key: KeyboardPhysicalKey,
        state: KeyboardKeyState,
        modifiers: KeyModifiers,
    ) -> Self {
        Self::Keyboard(GuestKeyboardInputEvent {
            key,
            physical_key,
            state,
            modifiers,
        })
    }

    pub fn mouse_move(delta_x: i32, delta_y: i32) -> Self {
        Self::Mouse(GuestMouseInputEnvelope {
            mouse: GuestMouseInputEvent::Move { delta_x, delta_y },
        })
    }

    pub fn mouse_absolute(x: u16, y: u16) -> Self {
        Self::Mouse(GuestMouseInputEnvelope { mouse: GuestMouseInputEvent::Absolute { x, y } })
    }

    pub fn mouse_button(button: MouseButton, state: MouseButtonState) -> Self {
        Self::Mouse(GuestMouseInputEnvelope {
            mouse: GuestMouseInputEvent::Button { button, state },
        })
    }

    pub fn mouse_wheel(delta_x: i32, delta_y: i32) -> Self {
        Self::Mouse(GuestMouseInputEnvelope {
            mouse: GuestMouseInputEvent::Wheel { delta_x, delta_y },
        })
    }

    pub fn gamepad_button(
        controller_id: impl Into<String>,
        button: GamepadButton,
        state: GamepadButtonState,
    ) -> Self {
        Self::Gamepad(GuestGamepadInputEnvelope {
            gamepad: GuestGamepadInputEvent::Button {
                controller_id: controller_id.into(),
                button,
                state,
            },
        })
    }

    pub fn gamepad_axis(controller_id: impl Into<String>, axis: GamepadAxis, value: i16) -> Self {
        Self::Gamepad(GuestGamepadInputEnvelope {
            gamepad: GuestGamepadInputEvent::Axis {
                controller_id: controller_id.into(),
                axis,
                value,
            },
        })
    }

    pub fn gamepad_touchpad(
        controller_id: impl Into<String>,
        finger_id: u8,
        state: GamepadTouchState,
        x: u16,
        y: u16,
    ) -> Self {
        Self::Gamepad(GuestGamepadInputEnvelope {
            gamepad: GuestGamepadInputEvent::Touchpad {
                controller_id: controller_id.into(),
                finger_id,
                state,
                x,
                y,
            },
        })
    }

    pub fn gamepad_motion(
        controller_id: impl Into<String>,
        sensor: GamepadMotionSensor,
        x: i16,
        y: i16,
        z: i16,
    ) -> Self {
        Self::Gamepad(GuestGamepadInputEnvelope {
            gamepad: GuestGamepadInputEvent::Motion {
                controller_id: controller_id.into(),
                sensor,
                x,
                y,
                z,
            },
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppliedGuestInputEvent {
    pub destination: InputDestination,
    pub event: GuestInputEvent,
}
