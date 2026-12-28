use lunet_core::{LunetInputSender, LunetInputTransport};
use lunet_stream_protocol::{
    AppliedGuestInputEvent, GamepadAxis, GamepadButton, GamepadButtonState, GuestInputEvent,
    InputDestination, KeyModifiers, KeyboardKeyState, KeyboardPhysicalKey, MouseButton,
    MouseButtonState, SofaInputCapabilities,
};
use lunet_stream_transport::{
    InputDatagram, InputDeliveryMode, SofaInputPermissionSnapshot, TransportError,
};
use std::{
    num::NonZeroU64,
    sync::{Arc, Mutex},
};

#[derive(Default)]
struct Trace {
    sent: Vec<(InputDatagram, InputDeliveryMode)>,
    closes: usize,
    fail_at: Option<usize>,
    permissions: Option<SofaInputPermissionSnapshot>,
}
#[derive(Clone, Default)]
struct Transport(Arc<Mutex<Trace>>);
impl LunetInputTransport for Transport {
    fn input_permissions(&self) -> SofaInputPermissionSnapshot {
        self.0
            .lock()
            .unwrap()
            .permissions
            .unwrap_or(SofaInputPermissionSnapshot {
                generation: 1,
                allow_gamepad: false,
                allow_keyboard_mouse: true,
                allow_keyboard: true,
                allow_mouse: true,
                allow_clipboard: true,
            })
    }
    fn send(
        &self,
        packet: InputDatagram,
        delivery: InputDeliveryMode,
    ) -> Result<(), TransportError> {
        let mut trace = self.0.lock().unwrap();
        assert_eq!(trace.closes, 0, "send after connection close");
        if trace.fail_at == Some(trace.sent.len()) {
            return Err(TransportError::Input("queue full".to_owned()));
        }
        trace.sent.push((packet, delivery));
        Ok(())
    }
    fn close(&self) {
        self.0.lock().unwrap().closes += 1;
    }
}
fn sender(transport: Transport) -> LunetInputSender<Transport> {
    LunetInputSender::new(
        transport,
        SofaInputCapabilities::new(false, true),
        NonZeroU64::new(1).unwrap(),
    )
    .unwrap()
}

#[test]
fn unknown_input_capabilities_cannot_create_sender() {
    let capabilities = SofaInputCapabilities {
        version: 2,
        allow_gamepad_input: false,
        allow_keyboard_mouse_input: true,
    };
    let transport = Transport::default();
    assert!(
        LunetInputSender::new(transport.clone(), capabilities, NonZeroU64::new(1).unwrap())
            .is_err()
    );
    assert!(transport.0.lock().unwrap().sent.is_empty());
}

#[test]
fn host_input_generation_replaces_local_session_ids_without_restarting_media() {
    let transport = Transport::default();
    let mut owner = sender(transport.clone());
    owner
        .button(MouseButton::Left, MouseButtonState::Press)
        .unwrap();
    transport.0.lock().unwrap().permissions = Some(SofaInputPermissionSnapshot {
        generation: 2,
        allow_gamepad: false,
        allow_keyboard_mouse: false,
        allow_keyboard: false,
        allow_mouse: false,
        allow_clipboard: false,
    });
    assert!(owner.move_relative(1, 1).is_err());
    owner.release_all().unwrap();
    assert_eq!(transport.0.lock().unwrap().closes, 0);
    transport.0.lock().unwrap().permissions = Some(SofaInputPermissionSnapshot {
        generation: 3,
        allow_gamepad: false,
        allow_keyboard_mouse: true,
        allow_keyboard: true,
        allow_mouse: true,
        allow_clipboard: true,
    });
    owner.move_relative(1, 1).unwrap();
    let trace = transport.0.lock().unwrap();
    assert_eq!(
        trace
            .sent
            .iter()
            .map(|(packet, _)| packet.session_id)
            .collect::<Vec<_>>(),
        vec![1, 3]
    );
    assert!(owner.is_open());
}

#[test]
fn direct_touch_orders_positions_with_buttons_and_respects_mouse_revocation() {
    let transport = Transport::default();
    let mut owner = sender(transport.clone());
    owner.move_absolute(0, u16::MAX).unwrap();
    owner.button(MouseButton::Left, MouseButtonState::Press).unwrap();
    owner.move_absolute(32_768, 15).unwrap();
    owner.release_all().unwrap();
    let mut permissions = transport.input_permissions();
    permissions.generation += 1;
    permissions.allow_mouse = false;
    transport.0.lock().unwrap().permissions = Some(permissions);
    assert!(owner.move_absolute(1, 2).is_err());
    assert!(owner.is_open());
    let trace = transport.0.lock().unwrap();
    let expected = [
        GuestInputEvent::mouse_absolute(0, u16::MAX),
        GuestInputEvent::mouse_button(MouseButton::Left, MouseButtonState::Press),
        GuestInputEvent::mouse_absolute(32_768, 15),
        GuestInputEvent::mouse_button(MouseButton::Left, MouseButtonState::Release),
    ];
    assert_eq!(trace.sent.len(), expected.len());
    for (i, (packet, delivery)) in trace.sent.iter().enumerate() {
        assert_eq!(packet.sequence, i as u64 + 1);
        assert_eq!(*delivery, InputDeliveryMode::ReliableOrderedStream);
        let applied: AppliedGuestInputEvent = serde_json::from_slice(&packet.payload).unwrap();
        assert_eq!(applied.destination, InputDestination::Host);
        assert_eq!(applied.event, expected[i]);
    }
}

#[test]
fn moves_are_sequenced_datagrams_but_buttons_and_scroll_are_reliable() {
    let transport = Transport::default();
    let mut owner = sender(transport.clone());
    owner
        .button(MouseButton::Left, MouseButtonState::Press)
        .unwrap();
    owner.move_relative(12, -8).unwrap();
    owner.wheel(0, 1).unwrap();
    owner.close().unwrap();
    let trace = transport.0.lock().unwrap();
    assert_eq!(trace.closes, 1);
    assert_eq!(
        trace
            .sent
            .iter()
            .map(|(packet, _)| packet.sequence)
            .collect::<Vec<_>>(),
        vec![1, 2, 3, 4]
    );
    assert_eq!(
        trace.sent[1].1,
        InputDeliveryMode::UnreliableSequencedDatagram
    );
    for index in [0, 2, 3] {
        assert_eq!(
            trace.sent[index].1,
            InputDeliveryMode::ReliableOrderedStream
        );
    }
    let release: AppliedGuestInputEvent = serde_json::from_slice(&trace.sent[3].0.payload).unwrap();
    assert_eq!(release.destination, InputDestination::Host);
    assert_eq!(
        release.event,
        GuestInputEvent::mouse_button(MouseButton::Left, MouseButtonState::Release)
    );
    drop(trace);
    assert!(owner.move_relative(1, 1).is_err());
}

#[test]
fn lost_release_enqueue_closes_connection_for_host_neutralization() {
    let transport = Transport::default();
    transport.0.lock().unwrap().fail_at = Some(1);
    let mut owner = sender(transport.clone());
    owner
        .button(MouseButton::Right, MouseButtonState::Press)
        .unwrap();
    assert!(owner.close().is_err());
    assert!(owner.wheel(0, 1).is_err());
    drop(owner);
    let trace = transport.0.lock().unwrap();
    assert_eq!(
        trace.sent.len(),
        1,
        "a failed release is not an applied receipt"
    );
    assert_eq!(trace.closes, 1);
}

#[test]
fn focus_release_is_idempotent_and_keeps_generation_open() {
    let transport = Transport::default();
    let mut owner = sender(transport.clone());
    owner
        .button(MouseButton::Left, MouseButtonState::Press)
        .unwrap();
    owner
        .button(MouseButton::Left, MouseButtonState::Press)
        .unwrap();
    assert!(
        owner
            .button(MouseButton::Left, MouseButtonState::Click)
            .is_err()
    );
    owner.release_all().unwrap();
    owner.release_all().unwrap();
    owner.move_relative(1, 1).unwrap();
    assert_eq!(transport.0.lock().unwrap().sent.len(), 3);
}

#[test]
fn keyboard_shortcut_repeats_and_focus_release_preserve_order() {
    let transport = Transport::default();
    let mut owner = sender(transport.clone());
    let ctrl = KeyboardPhysicalKey::new(0x1d, false);
    let a = KeyboardPhysicalKey::new(0x1e, false);
    let modifiers = KeyModifiers {
        ctrl: true,
        ..KeyModifiers::default()
    };
    for physical in [ctrl, a, a] {
        owner
            .key(physical, KeyboardKeyState::Press, modifiers)
            .unwrap();
    }
    owner.release_all().unwrap();
    owner.release_all().unwrap();
    assert!(owner.is_open());
    let trace = transport.0.lock().unwrap();
    let events = trace
        .sent
        .iter()
        .map(|(packet, delivery)| {
            assert_eq!(*delivery, InputDeliveryMode::ReliableOrderedStream);
            let applied: AppliedGuestInputEvent = serde_json::from_slice(&packet.payload).unwrap();
            assert_eq!(applied.destination, InputDestination::Host);
            let GuestInputEvent::Keyboard(key) = applied.event else {
                panic!("expected keyboard")
            };
            (key.physical_key, key.state)
        })
        .collect::<Vec<_>>();
    assert_eq!(
        events,
        vec![
            (ctrl, KeyboardKeyState::Press),
            (a, KeyboardKeyState::Press),
            (a, KeyboardKeyState::Press),
            (a, KeyboardKeyState::Release),
            (ctrl, KeyboardKeyState::Release),
        ]
    );
}

#[test]
fn keyboard_invalid_scan_and_failed_release_never_leave_a_live_generation() {
    let transport = Transport::default();
    let mut owner = sender(transport.clone());
    assert!(
        owner
            .key(
                KeyboardPhysicalKey::new(0, false),
                KeyboardKeyState::Press,
                KeyModifiers::default()
            )
            .is_err()
    );
    assert!(transport.0.lock().unwrap().sent.is_empty());
    owner
        .key(
            KeyboardPhysicalKey::new(0x1d, true),
            KeyboardKeyState::Press,
            KeyModifiers::default(),
        )
        .unwrap();
    transport.0.lock().unwrap().fail_at = Some(1);
    assert!(owner.release_all().is_err());
    assert!(!owner.is_open());
    assert_eq!(transport.0.lock().unwrap().closes, 1);
    assert!(
        owner
            .key(
                KeyboardPhysicalKey::new(0x1e, false),
                KeyboardKeyState::Press,
                KeyModifiers::default()
            )
            .is_err()
    );
}

#[test]
fn gamepad_only_grant_rejects_keyboard_mouse_and_releases_controller_state() {
    let transport = Transport::default();
    transport.0.lock().unwrap().permissions = Some(SofaInputPermissionSnapshot {
        generation: 1,
        allow_gamepad: true,
        allow_keyboard_mouse: false,
        allow_keyboard: false,
        allow_mouse: false,
        allow_clipboard: false,
    });
    let mut owner = LunetInputSender::new(
        transport.clone(),
        SofaInputCapabilities::new(true, false),
        NonZeroU64::new(4).unwrap(),
    )
    .unwrap();
    assert!(owner.move_relative(1, 1).is_err());
    assert!(
        owner
            .key(
                KeyboardPhysicalKey::new(0x1e, false),
                KeyboardKeyState::Press,
                KeyModifiers::default()
            )
            .is_err()
    );
    assert!(
        owner
            .button(MouseButton::Left, MouseButtonState::Press)
            .is_err()
    );
    owner
        .gamepad_button(GamepadButton::South, GamepadButtonState::Press)
        .unwrap();
    owner.gamepad_axis(GamepadAxis::LeftX, 24_000).unwrap();
    owner
        .gamepad_button(GamepadButton::South, GamepadButtonState::Press)
        .unwrap();
    owner.gamepad_axis(GamepadAxis::LeftX, 24_000).unwrap();
    owner.close().unwrap();
    let trace = transport.0.lock().unwrap();
    assert_eq!(trace.sent.len(), 4);
    assert_eq!(trace.closes, 1);
    assert!(
        trace
            .sent
            .iter()
            .all(|(_, mode)| *mode == InputDeliveryMode::ReliableOrderedStream)
    );
    let released: AppliedGuestInputEvent =
        serde_json::from_slice(&trace.sent[2].0.payload).unwrap();
    let neutral: AppliedGuestInputEvent = serde_json::from_slice(&trace.sent[3].0.payload).unwrap();
    assert_eq!(
        released.event,
        GuestInputEvent::gamepad_button(
            "lunet-controller",
            GamepadButton::South,
            GamepadButtonState::Release
        )
    );
    assert_eq!(
        neutral.event,
        GuestInputEvent::gamepad_axis("lunet-controller", GamepadAxis::LeftX, 0)
    );
}

#[test]
fn keyboard_mouse_grant_cannot_send_gamepad_and_failed_neutral_closes_owner() {
    let transport = Transport::default();
    let mut keyboard = sender(transport.clone());
    assert!(
        keyboard
            .gamepad_button(GamepadButton::South, GamepadButtonState::Press)
            .is_err()
    );
    assert!(keyboard.gamepad_axis(GamepadAxis::LeftX, 1).is_err());
    assert!(transport.0.lock().unwrap().sent.is_empty());
    let gamepad_transport = Transport::default();
    gamepad_transport.0.lock().unwrap().permissions = Some(SofaInputPermissionSnapshot {
        generation: 1,
        allow_gamepad: true,
        allow_keyboard_mouse: false,
        allow_keyboard: false,
        allow_mouse: false,
        allow_clipboard: false,
    });
    let mut gamepad = LunetInputSender::new(
        gamepad_transport.clone(),
        SofaInputCapabilities::new(true, false),
        NonZeroU64::new(2).unwrap(),
    )
    .unwrap();
    gamepad.gamepad_axis(GamepadAxis::RightY, -10_000).unwrap();
    gamepad_transport.0.lock().unwrap().fail_at = Some(1);
    assert!(gamepad.release_all().is_err());
    assert!(!gamepad.is_open());
    assert_eq!(gamepad_transport.0.lock().unwrap().closes, 1);
    assert!(gamepad.gamepad_axis(GamepadAxis::RightY, 200).is_err());
}

#[test]
fn committed_unicode_uses_keyboard_permission_and_ordered_shared_wire() {
    let transport = Transport::default();
    let mut owner = sender(transport.clone());
    owner.commit_text("你好🙂".to_owned()).unwrap();
    let packet = &transport.0.lock().unwrap().sent[0];
    assert_eq!(packet.1, InputDeliveryMode::ReliableOrderedStream);
    let event: AppliedGuestInputEvent = serde_json::from_slice(&packet.0.payload).unwrap();
    assert_eq!(
        event.event,
        GuestInputEvent::Text(lunet_stream_protocol::GuestTextInputEvent {
            text: "你好🙂".to_owned()
        })
    );
    drop(event);
}

#[test]
fn text_rejects_invalid_commit_and_revocation_without_stopping_media() {
    let transport = Transport::default();
    let mut owner = sender(transport.clone());
    for text in [
        "".to_owned(),
        "界".repeat(257),
        "unsafe\0text".to_owned(),
        "\n".to_owned(),
    ] {
        assert!(owner.commit_text(text).is_err());
    }
    let mut permissions = transport.input_permissions();
    permissions.generation = 2;
    permissions.allow_keyboard = false;
    // Mouse and clipboard remain independent grants.
    transport.0.lock().unwrap().permissions = Some(permissions);
    assert!(owner.commit_text("denied".to_owned()).is_err());
    owner.move_relative(2, 3).unwrap();
    assert!(owner.is_open());
    assert_eq!(transport.0.lock().unwrap().sent.len(), 1);
    owner.close().unwrap();
    assert!(owner.commit_text("closed".to_owned()).is_err());
}
