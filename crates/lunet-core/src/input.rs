use lunet_stream_protocol::{
    AppliedGuestInputEvent, GamepadAxis, GamepadButton, GamepadButtonState, GuestInputEvent,
    InputDestination, KeyCode, KeyModifiers, KeyboardKeyState, KeyboardPhysicalKey, MouseButton,
    MouseButtonState, SofaInputCapabilities,
};
use lunet_stream_transport::{
    InputDatagram, InputDeliveryMode, SofaInputPermissionSnapshot, StreamClientSession,
    TransportError,
};
use std::num::NonZeroU64;

/// A successful reliable send means enqueued, not acknowledged by the host.
pub trait LunetInputTransport {
    fn input_permissions(&self) -> SofaInputPermissionSnapshot;
    fn send(
        &self,
        packet: InputDatagram,
        delivery: InputDeliveryMode,
    ) -> Result<(), TransportError>;
    fn close(&self);
}

impl LunetInputTransport for dyn StreamClientSession {
    fn input_permissions(&self) -> SofaInputPermissionSnapshot {
        StreamClientSession::input_permissions(self)
    }
    fn send(
        &self,
        packet: InputDatagram,
        delivery: InputDeliveryMode,
    ) -> Result<(), TransportError> {
        match delivery {
            InputDeliveryMode::ReliableOrderedStream => self.send_reliable_input(packet),
            InputDeliveryMode::UnreliableSequencedDatagram => self.send_input_datagram(packet),
        }
    }
    fn close(&self) {
        StreamClientSession::close(self, b"Lunet input owner released or failed");
    }
}

/// One authorized connection generation. The host independently validates every
/// event and neutralizes applied buttons on connection close.
pub struct LunetInputSender<T: LunetInputTransport> {
    transport: T,
    permission_generation: u64,
    next_sequence: u64,
    held_left: bool,
    held_right: bool,
    held_keys: Vec<(KeyboardPhysicalKey, KeyModifiers)>,
    capabilities: SofaInputCapabilities,
    held_gamepad: Vec<GamepadButton>,
    gamepad_axes: Vec<(GamepadAxis, i16)>,
    closed: bool,
}

impl<T: LunetInputTransport> LunetInputSender<T> {
    pub fn new(
        transport: T,
        capabilities: SofaInputCapabilities,
        _video_session: NonZeroU64,
    ) -> Result<Self, TransportError> {
        let capabilities = capabilities.validate().map_err(TransportError::Input)?;
        Ok(Self {
            transport,
            permission_generation: 0,
            next_sequence: 1,
            held_left: false,
            held_right: false,
            held_keys: Vec::new(),
            capabilities,
            held_gamepad: Vec::new(),
            gamepad_axes: Vec::new(),
            closed: false,
        })
    }

    pub fn session_id(&self) -> Option<NonZeroU64> {
        NonZeroU64::new(self.transport.input_permissions().generation)
    }

    pub fn current_capabilities(&mut self) -> SofaInputCapabilities {
        let current = self.transport.input_permissions();
        if self.permission_generation != current.generation {
            self.permission_generation = current.generation;
            self.held_left = false;
            self.held_right = false;
            self.held_keys.clear();
            self.held_gamepad.clear();
            self.gamepad_axes.clear();
        }
        if !current.allow_gamepad {
            self.held_gamepad.clear();
            self.gamepad_axes.clear();
        }
        self.capabilities = SofaInputCapabilities::new(
            current.generation != 0 && current.allow_gamepad,
            current.generation != 0 && current.allow_keyboard_mouse,
        );
        self.capabilities
    }

    pub fn permission_snapshot(&mut self) -> SofaInputPermissionSnapshot {
        self.current_capabilities();
        self.transport.input_permissions()
    }

    pub fn is_open(&self) -> bool {
        !self.closed
    }

    pub fn move_relative(&mut self, delta_x: i32, delta_y: i32) -> Result<(), TransportError> {
        self.send(
            GuestInputEvent::mouse_move(delta_x, delta_y),
            InputDeliveryMode::UnreliableSequencedDatagram,
        )
    }

    /// Direct touch uses coordinates normalized to the captured display. Keep the
    /// position and the following press/click on the same ordered stream.
    pub fn move_absolute(&mut self, x: u16, y: u16) -> Result<(), TransportError> {
        self.send(
            GuestInputEvent::mouse_absolute(x, y),
            InputDeliveryMode::ReliableOrderedStream,
        )
    }

    pub fn wheel(&mut self, delta_x: i32, delta_y: i32) -> Result<(), TransportError> {
        self.send(
            GuestInputEvent::mouse_wheel(delta_x, delta_y),
            InputDeliveryMode::ReliableOrderedStream,
        )
    }

    pub fn button(
        &mut self,
        button: MouseButton,
        state: MouseButtonState,
    ) -> Result<(), TransportError> {
        self.current_capabilities();
        let (was_held, is_left) = match button {
            MouseButton::Left => (self.held_left, true),
            MouseButton::Right => (self.held_right, false),
            _ => {
                return Err(TransportError::Input(
                    "Unsupported Lunet touchpad button".to_owned(),
                ));
            }
        };
        if (state == MouseButtonState::Press && was_held)
            || (state == MouseButtonState::Release && !was_held)
        {
            return self.ensure_open();
        }
        if state == MouseButtonState::Click && was_held {
            return Err(TransportError::Input(
                "Release the held button before clicking".to_owned(),
            ));
        }
        self.send(
            GuestInputEvent::mouse_button(button, state),
            InputDeliveryMode::ReliableOrderedStream,
        )?;
        let held = state == MouseButtonState::Press;
        if is_left {
            self.held_left = held;
        } else {
            self.held_right = held;
        }
        Ok(())
    }

    pub fn release_all(&mut self) -> Result<(), TransportError> {
        self.current_capabilities();
        if self.closed {
            return Ok(());
        }
        while let Some(button) = self.held_gamepad.last().copied() {
            self.gamepad_button(button, GamepadButtonState::Release)?;
        }
        while let Some((axis, _)) = self.gamepad_axes.last().copied() {
            self.gamepad_axis(axis, 0)?;
        }
        // Release in reverse press order, so shortcut modifiers outlive their keys.
        while let Some((physical, modifiers)) = self.held_keys.last().copied() {
            self.key(physical, KeyboardKeyState::Release, modifiers)?;
        }
        for (button, held) in [
            (MouseButton::Left, self.held_left),
            (MouseButton::Right, self.held_right),
        ] {
            if held {
                self.button(button, MouseButtonState::Release)?;
            }
        }
        Ok(())
    }

    pub fn gamepad_button(
        &mut self,
        button: GamepadButton,
        state: GamepadButtonState,
    ) -> Result<(), TransportError> {
        self.ensure_open()?;
        let held = self.held_gamepad.iter().position(|value| *value == button);
        if (state == GamepadButtonState::Press) == held.is_some() {
            return Ok(());
        }
        self.send(
            GuestInputEvent::gamepad_button("lunet-controller", button, state),
            InputDeliveryMode::ReliableOrderedStream,
        )?;
        match state {
            GamepadButtonState::Press => self.held_gamepad.push(button),
            GamepadButtonState::Release => {
                self.held_gamepad.retain(|value| *value != button);
            }
        }
        Ok(())
    }

    pub fn gamepad_axis(&mut self, axis: GamepadAxis, value: i16) -> Result<(), TransportError> {
        self.ensure_open()?;
        if self
            .gamepad_axes
            .iter()
            .find(|(item, _)| *item == axis)
            .map_or(0, |(_, value)| *value)
            == value
        {
            return Ok(());
        }
        // A reliable ordered neutral sample cannot be overtaken by an older deflection.
        self.send(
            GuestInputEvent::gamepad_axis("lunet-controller", axis, value),
            InputDeliveryMode::ReliableOrderedStream,
        )?;
        self.gamepad_axes.retain(|(item, _)| *item != axis);
        if value != 0 {
            self.gamepad_axes.push((axis, value));
        }
        Ok(())
    }

    pub fn key(
        &mut self,
        physical: KeyboardPhysicalKey,
        state: KeyboardKeyState,
        modifiers: KeyModifiers,
    ) -> Result<(), TransportError> {
        self.ensure_open()?;
        if !physical.is_supported() {
            return Err(TransportError::Input(
                "Unsupported keyboard scan code".to_owned(),
            ));
        }
        let held = self.held_keys.iter().position(|(key, _)| *key == physical);
        if state == KeyboardKeyState::Release && held.is_none() {
            return Ok(());
        }
        let key = match (physical.scan_code, physical.extended) {
            (0x1d, _) => KeyCode::Control,
            (0x38, _) => KeyCode::Alt,
            (0x2a | 0x36, false) => KeyCode::Shift,
            (0x5b | 0x5c, true) => KeyCode::Meta,
            (0x01, false) => KeyCode::Escape,
            (0x0f, false) => KeyCode::Tab,
            _ => KeyCode::Other(format!("ScanCode{:X}", physical.scan_code)),
        };
        self.send(
            GuestInputEvent::keyboard_key(key, physical, state, modifiers),
            InputDeliveryMode::ReliableOrderedStream,
        )?;
        match (state, held) {
            (KeyboardKeyState::Press, None) => self.held_keys.push((physical, modifiers)),
            (KeyboardKeyState::Release, Some(index)) => {
                self.held_keys.remove(index);
            }
            _ => {} // Repeated presses reach the host but own only one eventual release.
        }
        Ok(())
    }

    pub fn commit_text(&mut self, text: String) -> Result<(), TransportError> {
        let event = lunet_stream_protocol::GuestTextInputEvent { text };
        event.validate().map_err(TransportError::Input)?;
        self.send(
            GuestInputEvent::Text(event),
            InputDeliveryMode::ReliableOrderedStream,
        )
    }

    pub fn close(&mut self) -> Result<(), TransportError> {
        if self.closed {
            return Ok(());
        }
        let released = self.release_all();
        if !self.closed {
            self.transport.close();
        }
        self.closed = true;
        self.held_left = false;
        self.held_right = false;
        self.held_keys.clear();
        self.held_gamepad.clear();
        self.gamepad_axes.clear();
        released
    }

    fn ensure_open(&mut self) -> Result<(), TransportError> {
        self.current_capabilities();
        if self.closed {
            Err(TransportError::Input(
                "Lunet input generation is closed".to_owned(),
            ))
        } else {
            Ok(())
        }
    }

    fn send(
        &mut self,
        event: GuestInputEvent,
        delivery: InputDeliveryMode,
    ) -> Result<(), TransportError> {
        self.ensure_open()?;
        let permissions = self.transport.input_permissions();
        let permitted = permissions.generation != 0
            && match &event {
                GuestInputEvent::Gamepad(_) => permissions.allow_gamepad,
                GuestInputEvent::Keyboard(_) | GuestInputEvent::Text(_) => {
                    permissions.allow_keyboard
                }
                GuestInputEvent::Mouse(_) => permissions.allow_mouse,
            };
        if !permitted {
            return Err(TransportError::Input(
                "Host has not authorized this input category".to_owned(),
            ));
        }
        let sequence = self.next_sequence;
        let Some(next) = sequence.checked_add(1) else {
            self.closed = true;
            self.transport.close();
            return Err(TransportError::Input(
                "Lunet input sequence exhausted".to_owned(),
            ));
        };
        let payload = serde_json::to_vec(&AppliedGuestInputEvent {
            destination: InputDestination::Host,
            event,
        })
        .map_err(|error| TransportError::Input(error.to_string()))?;
        self.next_sequence = next;
        if let Err(error) = self.transport.send(
            InputDatagram {
                session_id: self.permission_generation,
                sequence,
                payload,
            },
            delivery,
        ) {
            // A missing release cannot be reported as applied. Closing the real
            // connection invokes the host's existing pressed-input neutralizer.
            self.closed = true;
            self.held_left = false;
            self.held_right = false;
            self.held_keys.clear();
            self.held_gamepad.clear();
            self.gamepad_axes.clear();
            self.transport.close();
            return Err(error);
        }
        Ok(())
    }
}

impl<T: LunetInputTransport> Drop for LunetInputSender<T> {
    fn drop(&mut self) {
        let _ = self.close();
    }
}
