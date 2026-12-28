//! Lunet gamepad state mapped to the public XInput report layout. Protocol Y axes are already
//! positive upward; trigger axes are 0..32767. Motion/touch need a different backend.

use crate::input_map::InputRejection;
use lunet_stream_protocol::{
    GamepadAxis, GamepadButton, GamepadButtonState, GuestGamepadInputEvent,
};

pub fn validate(event: &GuestGamepadInputEvent) -> Result<(), InputRejection> {
    let id = event.controller_id();
    if id.trim().is_empty() || id.len() > 128 {
        return Err(InputRejection::Malformed(
            "Controller identity must contain 1..128 bytes".to_owned(),
        ));
    }
    if matches!(
        event,
        GuestGamepadInputEvent::Motion { .. } | GuestGamepadInputEvent::Touchpad { .. }
    ) {
        return Err(InputRejection::Unsupported(
            "The Xbox-compatible backend does not support motion or touchpad input".to_owned(),
        ));
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct GamepadState {
    pub buttons: u16,
    pub left_trigger: u8,
    pub right_trigger: u8,
    pub left_x: i16,
    pub left_y: i16,
    pub right_x: i16,
    pub right_y: i16,
}

impl GamepadState {
    pub fn apply(&mut self, event: &GuestGamepadInputEvent) -> Result<(), InputRejection> {
        validate(event)?;
        match *event {
            GuestGamepadInputEvent::Axis { axis, value, .. } => match axis {
                GamepadAxis::LeftX => self.left_x = value,
                GamepadAxis::LeftY => self.left_y = value,
                GamepadAxis::RightX => self.right_x = value,
                GamepadAxis::RightY => self.right_y = value,
                GamepadAxis::LeftTrigger => self.left_trigger = trigger(value),
                GamepadAxis::RightTrigger => self.right_trigger = trigger(value),
            },
            GuestGamepadInputEvent::Button { button, state, .. } => {
                let pressed = state == GamepadButtonState::Press;
                match button {
                    GamepadButton::LeftTrigger => self.left_trigger = if pressed { 255 } else { 0 },
                    GamepadButton::RightTrigger => {
                        self.right_trigger = if pressed { 255 } else { 0 }
                    }
                    _ => {
                        let mask = button_mask(button);
                        if pressed {
                            self.buttons |= mask;
                        } else {
                            self.buttons &= !mask;
                        }
                    }
                }
            }
            _ => unreachable!("validate excludes touch and motion"),
        }
        Ok(())
    }
}

fn trigger(value: i16) -> u8 {
    ((i32::from(value.max(0)) * 255 + 16_383) / 32_767) as u8
}

fn button_mask(button: GamepadButton) -> u16 {
    match button {
        GamepadButton::DPadUp => 0x0001,
        GamepadButton::DPadDown => 0x0002,
        GamepadButton::DPadLeft => 0x0004,
        GamepadButton::DPadRight => 0x0008,
        GamepadButton::Start => 0x0010,
        GamepadButton::Select => 0x0020,
        GamepadButton::LeftStick => 0x0040,
        GamepadButton::RightStick => 0x0080,
        GamepadButton::LeftShoulder => 0x0100,
        GamepadButton::RightShoulder => 0x0200,
        GamepadButton::Mode => 0x0400,
        GamepadButton::South => 0x1000,
        GamepadButton::East => 0x2000,
        GamepadButton::West => 0x4000,
        GamepadButton::North => 0x8000,
        GamepadButton::LeftTrigger | GamepadButton::RightTrigger => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn xinput_buttons_axes_and_trigger_extremes_match_the_public_contract() {
        let mut pad = GamepadState::default();
        let button = |button, state| GuestGamepadInputEvent::Button {
            controller_id: "phone".into(),
            button,
            state,
        };
        pad.apply(&button(GamepadButton::South, GamepadButtonState::Press))
            .unwrap();
        pad.apply(&button(GamepadButton::DPadUp, GamepadButtonState::Press))
            .unwrap();
        assert_eq!(pad.buttons, 0x1001);
        pad.apply(&button(GamepadButton::South, GamepadButtonState::Release))
            .unwrap();
        assert_eq!(pad.buttons, 1);
        for (value, expected) in [(i16::MIN, 0), (0, 0), (16_384, 128), (i16::MAX, 255)] {
            pad.apply(&GuestGamepadInputEvent::Axis {
                controller_id: "phone".into(),
                axis: GamepadAxis::LeftTrigger,
                value,
            })
            .unwrap();
            assert_eq!(pad.left_trigger, expected);
        }
        pad.apply(&GuestGamepadInputEvent::Axis {
            controller_id: "phone".into(),
            axis: GamepadAxis::LeftY,
            value: i16::MIN,
        })
        .unwrap();
        assert_eq!(pad.left_y, i16::MIN);
    }
}
