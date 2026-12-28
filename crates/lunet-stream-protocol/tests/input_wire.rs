use lunet_stream_protocol::{
    AppliedGuestInputEvent, GamepadAxis, GamepadButton, GamepadButtonState, GamepadMotionSensor,
    GamepadTouchState, GuestInputEvent, InputDestination, KeyCode, KeyModifiers,
    KeyboardPhysicalKey, MouseButton, MouseButtonState,
};

fn assert_host_wire(event: GuestInputEvent, expected_event: &str) {
    let input = AppliedGuestInputEvent {
        destination: InputDestination::Host,
        event,
    };
    let expected = format!(r#"{{"destination":"host","event":{expected_event}}}"#);
    assert_eq!(
        serde_json::to_vec(&input).expect("encode shared input wire"),
        expected.as_bytes()
    );
    assert_eq!(
        serde_json::from_slice::<AppliedGuestInputEvent>(expected.as_bytes())
            .expect("decode shared input wire"),
        input
    );
}

#[test]
fn text_is_committed_unicode_without_physical_keyboard_fields() {
    assert_host_wire(
        GuestInputEvent::Text(lunet_stream_protocol::GuestTextInputEvent {
            text: "中🙂".to_owned(),
        }),
        r#"{"text":"中🙂"}"#,
    );
    assert!(serde_json::from_str::<GuestInputEvent>(r#"{"text":"ok","unexpected":1}"#).is_err());
}

#[test]
fn shared_keyboard_input_preserves_physical_key_and_transition_wire() {
    let physical = KeyboardPhysicalKey::new(0x11, false);
    let modifiers = KeyModifiers::default();
    for (event, expected) in [
        (
            GuestInputEvent::key_press(KeyCode::Character("w".to_owned()), physical, modifiers),
            r#"{"key":{"character":"w"},"physicalKey":{"scanCode":17,"extended":false},"state":"press","modifiers":{"ctrl":false,"alt":false,"shift":false,"meta":false}}"#,
        ),
        (
            GuestInputEvent::key_release(KeyCode::Character("w".to_owned()), physical, modifiers),
            r#"{"key":{"character":"w"},"physicalKey":{"scanCode":17,"extended":false},"state":"release","modifiers":{"ctrl":false,"alt":false,"shift":false,"meta":false}}"#,
        ),
    ] {
        assert_host_wire(event, expected);
    }
}

#[test]
fn shared_mouse_input_preserves_all_action_wire_shapes() {
    for (event, expected) in [
        (
            GuestInputEvent::mouse_move(18, -7),
            r#"{"mouse":{"action":"move","deltaX":18,"deltaY":-7}}"#,
        ),
        (
            GuestInputEvent::mouse_button(MouseButton::Left, MouseButtonState::Press),
            r#"{"mouse":{"action":"button","button":"left","state":"press"}}"#,
        ),
        (
            GuestInputEvent::mouse_wheel(0, -2),
            r#"{"mouse":{"action":"wheel","deltaX":0,"deltaY":-2}}"#,
        ),
    ] {
        assert_host_wire(event, expected);
    }
}

#[test]
fn shared_gamepad_input_preserves_all_action_wire_shapes() {
    for (event, expected) in [
        (
            GuestInputEvent::gamepad_button(
                "pad-1",
                GamepadButton::South,
                GamepadButtonState::Press,
            ),
            r#"{"gamepad":{"action":"button","controllerId":"pad-1","button":"south","state":"press"}}"#,
        ),
        (
            GuestInputEvent::gamepad_axis("pad-1", GamepadAxis::LeftX, -32768),
            r#"{"gamepad":{"action":"axis","controllerId":"pad-1","axis":"leftX","value":-32768}}"#,
        ),
        (
            GuestInputEvent::gamepad_touchpad("pad-1", 1, GamepadTouchState::Move, 120, 240),
            r#"{"gamepad":{"action":"touchpad","controllerId":"pad-1","fingerId":1,"state":"move","x":120,"y":240}}"#,
        ),
        (
            GuestInputEvent::gamepad_motion("pad-1", GamepadMotionSensor::Gyroscope, -1, 0, 32767),
            r#"{"gamepad":{"action":"motion","controllerId":"pad-1","sensor":"gyroscope","x":-1,"y":0,"z":32767}}"#,
        ),
    ] {
        assert_host_wire(event, expected);
    }
}

#[test]
fn shared_input_destination_preserves_all_routing_values() {
    for (destination, expected) in [
        (InputDestination::Host, r#""host""#),
        (InputDestination::Client, r#""client""#),
        (InputDestination::Blocked, r#""blocked""#),
    ] {
        assert_eq!(
            serde_json::to_string(&destination).expect("encode input destination"),
            expected
        );
        assert_eq!(
            serde_json::from_str::<InputDestination>(expected).expect("decode input destination"),
            destination
        );
    }
}
