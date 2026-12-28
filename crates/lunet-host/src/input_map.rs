//! Maps authorized guest events to Windows input. Wheel movement uses 120 units
//! per detent. A click emits both the press and release packets.

use lunet_stream_protocol::{
    AppliedGuestInputEvent, GuestGamepadInputEvent, GuestInputEvent, GuestMouseInputEvent,
    InputDestination, KeyboardKeyState, MouseButton, MouseButtonState,
};
use lunet_stream_transport::SofaInputPermissionSnapshot;
use serde::Serialize;

pub const WHEEL_DELTA: i32 = 120;

/// Content-free category of a receiver input event, used by the per-event injection log.
/// It never carries key codes, text, coordinates or button identities.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum InputEventKind {
    Key,
    Text,
    MouseMove,
    MouseAbsolute,
    MouseButton,
    MouseWheel,
    Gamepad,
    /// The payload did not decode as an input event.
    Unparsed,
}

impl InputEventKind {
    pub fn of(event: &GuestInputEvent) -> Self {
        match event {
            GuestInputEvent::Keyboard(_) => Self::Key,
            GuestInputEvent::Text(_) => Self::Text,
            GuestInputEvent::Mouse(mouse) => match mouse.mouse {
                GuestMouseInputEvent::Absolute { .. } => Self::MouseAbsolute,
                GuestMouseInputEvent::Move { .. } => Self::MouseMove,
                GuestMouseInputEvent::Button { .. } => Self::MouseButton,
                GuestMouseInputEvent::Wheel { .. } => Self::MouseWheel,
            },
            GuestInputEvent::Gamepad(_) => Self::Gamepad,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InjectAction {
    /// Relative motion. A zero delta is still emitted so the injection path can be verified
    /// without moving the pointer.
    MouseMove {
        dx: i32,
        dy: i32,
    },
    /// Normalized 0..=65535 position on the captured (primary) output.
    MouseAbsolute {
        x: u16,
        y: u16,
    },
    MouseButton {
        button: MouseButton,
        down: bool,
    },
    Wheel {
        horizontal: bool,
        amount: i32,
    },
    Key {
        scan_code: u16,
        extended: bool,
        down: bool,
    },
    Text(String),
    Gamepad(GuestGamepadInputEvent),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InputRejection {
    NotForHost,
    Stale,
    NotPermitted(&'static str),
    Unsupported(String),
    Malformed(String),
}

/// Decodes a datagram payload and checks the generation and per-category grants. The event
/// category is returned even for rejected events so the injection log can count them; a stale
/// generation still wins over a malformed payload.
pub fn actions_for_payload(
    payload: &[u8],
    datagram_generation: u64,
    permissions: SofaInputPermissionSnapshot,
) -> (InputEventKind, Result<Vec<InjectAction>, InputRejection>) {
    let applied = serde_json::from_slice::<AppliedGuestInputEvent>(payload);
    let kind = applied
        .as_ref()
        .map_or(InputEventKind::Unparsed, |applied| {
            InputEventKind::of(&applied.event)
        });
    if permissions.generation == 0 || datagram_generation != permissions.generation {
        return (kind, Err(InputRejection::Stale));
    }
    let applied = match applied {
        Ok(applied) => applied,
        Err(error) => return (kind, Err(InputRejection::Malformed(error.to_string()))),
    };
    if applied.destination != InputDestination::Host {
        return (kind, Err(InputRejection::NotForHost));
    }
    (kind, actions_for_event(&applied.event, permissions))
}

pub fn actions_for_event(
    event: &GuestInputEvent,
    permissions: SofaInputPermissionSnapshot,
) -> Result<Vec<InjectAction>, InputRejection> {
    match event {
        GuestInputEvent::Keyboard(key) => {
            if !permissions.allow_keyboard {
                return Err(InputRejection::NotPermitted("keyboard"));
            }
            if !key.physical_key.is_supported() {
                return Err(InputRejection::Unsupported(format!(
                    "scan code {:#x} (extended {})",
                    key.physical_key.scan_code, key.physical_key.extended
                )));
            }
            Ok(vec![InjectAction::Key {
                scan_code: key.physical_key.scan_code,
                extended: key.physical_key.extended,
                down: key.state == KeyboardKeyState::Press,
            }])
        }
        GuestInputEvent::Text(text) => {
            if !permissions.allow_keyboard {
                return Err(InputRejection::NotPermitted("keyboard"));
            }
            text.validate().map_err(InputRejection::Malformed)?;
            Ok(vec![InjectAction::Text(text.text.clone())])
        }
        GuestInputEvent::Mouse(mouse) => {
            if !permissions.allow_mouse {
                return Err(InputRejection::NotPermitted("mouse"));
            }
            Ok(match &mouse.mouse {
                GuestMouseInputEvent::Absolute { x, y } => {
                    vec![InjectAction::MouseAbsolute { x: *x, y: *y }]
                }
                GuestMouseInputEvent::Move { delta_x, delta_y } => vec![InjectAction::MouseMove {
                    dx: *delta_x,
                    dy: *delta_y,
                }],
                GuestMouseInputEvent::Button { button, state } => match state {
                    MouseButtonState::Press => vec![InjectAction::MouseButton {
                        button: *button,
                        down: true,
                    }],
                    MouseButtonState::Release => vec![InjectAction::MouseButton {
                        button: *button,
                        down: false,
                    }],
                    MouseButtonState::Click => vec![
                        InjectAction::MouseButton {
                            button: *button,
                            down: true,
                        },
                        InjectAction::MouseButton {
                            button: *button,
                            down: false,
                        },
                    ],
                },
                GuestMouseInputEvent::Wheel { delta_x, delta_y } => {
                    let mut actions = Vec::new();
                    if *delta_x != 0 {
                        actions.push(InjectAction::Wheel {
                            horizontal: true,
                            amount: delta_x.saturating_mul(WHEEL_DELTA),
                        });
                    }
                    if *delta_y != 0 {
                        actions.push(InjectAction::Wheel {
                            horizontal: false,
                            amount: delta_y.saturating_mul(WHEEL_DELTA),
                        });
                    }
                    actions
                }
            })
        }
        GuestInputEvent::Gamepad(envelope) => {
            if !permissions.allow_gamepad {
                return Err(InputRejection::NotPermitted("gamepad"));
            }
            crate::gamepad::validate(&envelope.gamepad)?;
            Ok(vec![InjectAction::Gamepad(envelope.gamepad.clone())])
        }
    }
}

/// Tracks pressed keys and buttons so a closing session never leaves them held down.
#[derive(Debug, Default)]
pub struct HeldInputs {
    keys: Vec<(u16, bool)>,
    buttons: Vec<MouseButton>,
}

impl HeldInputs {
    pub fn observe(&mut self, action: &InjectAction) {
        match *action {
            InjectAction::Key {
                scan_code,
                extended,
                down,
            } => {
                self.keys.retain(|key| *key != (scan_code, extended));
                if down {
                    self.keys.push((scan_code, extended));
                }
            }
            InjectAction::MouseButton { button, down } => {
                self.buttons.retain(|held| *held != button);
                if down {
                    self.buttons.push(button);
                }
            }
            _ => {}
        }
    }

    pub fn release_all(&mut self) -> Vec<InjectAction> {
        let mut actions: Vec<InjectAction> = self
            .keys
            .drain(..)
            .rev()
            .map(|(scan_code, extended)| InjectAction::Key {
                scan_code,
                extended,
                down: false,
            })
            .collect();
        actions.extend(
            self.buttons
                .drain(..)
                .rev()
                .map(|button| InjectAction::MouseButton {
                    button,
                    down: false,
                }),
        );
        actions
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lunet_stream_protocol::{GuestTextInputEvent, KeyCode, KeyModifiers, KeyboardPhysicalKey};

    const GRANT: SofaInputPermissionSnapshot = SofaInputPermissionSnapshot {
        generation: 3,
        allow_gamepad: false,
        allow_keyboard_mouse: true,
        allow_keyboard: true,
        allow_mouse: true,
        allow_clipboard: false,
    };

    fn payload(event: GuestInputEvent, destination: InputDestination) -> Vec<u8> {
        serde_json::to_vec(&AppliedGuestInputEvent { destination, event }).unwrap()
    }

    #[test]
    fn generation_destination_and_category_grants_are_enforced() {
        let moved = payload(GuestInputEvent::mouse_move(0, 0), InputDestination::Host);
        assert_eq!(
            actions_for_payload(&moved, 3, GRANT),
            (
                InputEventKind::MouseMove,
                Ok(vec![InjectAction::MouseMove { dx: 0, dy: 0 }])
            )
        );
        assert_eq!(
            actions_for_payload(&moved, 2, GRANT),
            (InputEventKind::MouseMove, Err(InputRejection::Stale))
        );
        assert_eq!(
            actions_for_payload(&moved, 0, SofaInputPermissionSnapshot::PENDING),
            (InputEventKind::MouseMove, Err(InputRejection::Stale))
        );
        let client = payload(GuestInputEvent::mouse_move(1, 1), InputDestination::Client);
        assert_eq!(
            actions_for_payload(&client, 3, GRANT),
            (InputEventKind::MouseMove, Err(InputRejection::NotForHost))
        );
        let no_mouse = SofaInputPermissionSnapshot {
            allow_mouse: false,
            ..GRANT
        };
        assert_eq!(
            actions_for_payload(&moved, 3, no_mouse),
            (
                InputEventKind::MouseMove,
                Err(InputRejection::NotPermitted("mouse"))
            )
        );
        assert!(matches!(
            actions_for_payload(b"{", 3, GRANT),
            (InputEventKind::Unparsed, Err(InputRejection::Malformed(_)))
        ));
        assert_eq!(
            actions_for_payload(b"{", 2, GRANT),
            (InputEventKind::Unparsed, Err(InputRejection::Stale))
        );
    }

    #[test]
    fn event_kinds_cover_every_input_category() {
        let key = GuestInputEvent::key_press(
            KeyCode::Character("a".into()),
            KeyboardPhysicalKey::new(0x1e, false),
            KeyModifiers::default(),
        );
        let mouse = |mouse| {
            GuestInputEvent::Mouse(lunet_stream_protocol::GuestMouseInputEnvelope { mouse })
        };
        for (event, kind) in [
            (key, InputEventKind::Key),
            (
                GuestInputEvent::Text(GuestTextInputEvent { text: "x".into() }),
                InputEventKind::Text,
            ),
            (GuestInputEvent::mouse_move(1, 2), InputEventKind::MouseMove),
            (
                mouse(GuestMouseInputEvent::Absolute { x: 1, y: 2 }),
                InputEventKind::MouseAbsolute,
            ),
            (
                GuestInputEvent::mouse_button(MouseButton::Left, MouseButtonState::Press),
                InputEventKind::MouseButton,
            ),
            (
                mouse(GuestMouseInputEvent::Wheel {
                    delta_x: 0,
                    delta_y: 1,
                }),
                InputEventKind::MouseWheel,
            ),
        ] {
            assert_eq!(InputEventKind::of(&event), kind);
            let (decoded, _) =
                actions_for_payload(&payload(event, InputDestination::Host), 3, GRANT);
            assert_eq!(decoded, kind);
        }
    }

    #[test]
    fn keyboard_text_wheel_and_click_mapping() {
        let key = GuestInputEvent::key_press(
            KeyCode::Character("a".into()),
            KeyboardPhysicalKey::new(0x1e, false),
            KeyModifiers::default(),
        );
        assert_eq!(
            actions_for_event(&key, GRANT).unwrap(),
            vec![InjectAction::Key {
                scan_code: 0x1e,
                extended: false,
                down: true
            }]
        );
        let unsupported = GuestInputEvent::key_press(
            KeyCode::Other("x".into()),
            KeyboardPhysicalKey::new(0x99, true),
            KeyModifiers::default(),
        );
        assert!(matches!(
            actions_for_event(&unsupported, GRANT),
            Err(InputRejection::Unsupported(_))
        ));
        let text = GuestInputEvent::Text(GuestTextInputEvent {
            text: "你好".into(),
        });
        assert_eq!(
            actions_for_event(&text, GRANT).unwrap(),
            vec![InjectAction::Text("你好".into())]
        );
        let control = GuestInputEvent::Text(GuestTextInputEvent { text: "a\n".into() });
        assert!(actions_for_event(&control, GRANT).is_err());
        let wheel = GuestInputEvent::Mouse(lunet_stream_protocol::GuestMouseInputEnvelope {
            mouse: GuestMouseInputEvent::Wheel {
                delta_x: 1,
                delta_y: -2,
            },
        });
        assert_eq!(
            actions_for_event(&wheel, GRANT).unwrap(),
            vec![
                InjectAction::Wheel {
                    horizontal: true,
                    amount: 120
                },
                InjectAction::Wheel {
                    horizontal: false,
                    amount: -240
                }
            ]
        );
        let click = GuestInputEvent::mouse_button(MouseButton::Back, MouseButtonState::Click);
        assert_eq!(actions_for_event(&click, GRANT).unwrap().len(), 2);
    }

    #[test]
    fn held_inputs_are_released_in_reverse_order() {
        let mut held = HeldInputs::default();
        for action in [
            InjectAction::Key {
                scan_code: 0x2a,
                extended: false,
                down: true,
            },
            InjectAction::Key {
                scan_code: 0x1e,
                extended: false,
                down: true,
            },
            InjectAction::Key {
                scan_code: 0x1e,
                extended: false,
                down: false,
            },
            InjectAction::MouseButton {
                button: MouseButton::Left,
                down: true,
            },
        ] {
            held.observe(&action);
        }
        assert_eq!(
            held.release_all(),
            vec![
                InjectAction::Key {
                    scan_code: 0x2a,
                    extended: false,
                    down: false
                },
                InjectAction::MouseButton {
                    button: MouseButton::Left,
                    down: false
                }
            ]
        );
        assert!(held.release_all().is_empty());
    }

    #[test]
    fn gamepad_requires_its_own_grant_and_rejects_unknown_controller_capabilities() {
        use lunet_stream_protocol::{
            GamepadButton, GamepadButtonState, GamepadMotionSensor, GuestGamepadInputEnvelope,
        };
        let event = GuestGamepadInputEvent::Button {
            controller_id: "phone".into(),
            button: GamepadButton::South,
            state: GamepadButtonState::Press,
        };
        let guest = GuestInputEvent::Gamepad(GuestGamepadInputEnvelope {
            gamepad: event.clone(),
        });
        assert_eq!(
            actions_for_event(&guest, GRANT),
            Err(InputRejection::NotPermitted("gamepad"))
        );
        let grant = SofaInputPermissionSnapshot {
            allow_gamepad: true,
            ..GRANT
        };
        assert_eq!(
            actions_for_event(&guest, grant).unwrap(),
            vec![InjectAction::Gamepad(event)]
        );
        let motion = GuestInputEvent::Gamepad(GuestGamepadInputEnvelope {
            gamepad: GuestGamepadInputEvent::Motion {
                controller_id: "phone".into(),
                sensor: GamepadMotionSensor::Gyroscope,
                x: 0,
                y: 0,
                z: 0,
            },
        });
        assert!(matches!(
            actions_for_event(&motion, grant),
            Err(InputRejection::Unsupported(_))
        ));
    }
}
