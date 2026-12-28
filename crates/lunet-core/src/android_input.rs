use super::SESSION;
use crate::LunetInputSender;
use jni::{
    Env, EnvUnowned,
    objects::{JClass, JString},
    sys::{jboolean, jint, jlong, jstring},
};
use lunet_stream_protocol::{
    GamepadAxis, GamepadButton, GamepadButtonState, KeyModifiers, KeyboardKeyState,
    KeyboardPhysicalKey, MouseButton, MouseButtonState, SofaInputCapabilities,
};
use lunet_stream_transport::{StreamClientSession, TransportError};
use std::num::NonZeroU64;
use std::sync::Arc;
use tokio_util::sync::CancellationToken;

pub(super) enum InputTransport {
    Nearby(Arc<dyn StreamClientSession>),
}
impl crate::LunetInputTransport for InputTransport {
    fn input_permissions(&self) -> lunet_stream_transport::SofaInputPermissionSnapshot {
        match self {
            Self::Nearby(session) => {
                crate::LunetInputTransport::input_permissions(session.as_ref())
            }
        }
    }
    fn send(
        &self,
        packet: lunet_stream_transport::InputDatagram,
        delivery: lunet_stream_transport::InputDeliveryMode,
    ) -> Result<(), TransportError> {
        match self {
            Self::Nearby(session) => {
                crate::LunetInputTransport::send(session.as_ref(), packet, delivery)
            }
        }
    }
    fn close(&self) {
        match self {
            Self::Nearby(session) => crate::LunetInputTransport::close(session.as_ref()),
        }
    }
}

pub(super) struct AndroidInputOwner {
    capabilities: Option<SofaInputCapabilities>,
    sender: Option<LunetInputSender<InputTransport>>,
    fenced: bool,
    clipboard: Option<Arc<dyn StreamClientSession>>,
    cancellation: CancellationToken,
}

impl AndroidInputOwner {
    pub(super) fn new(capabilities: Option<SofaInputCapabilities>) -> Self {
        Self {
            capabilities,
            sender: None,
            fenced: false,
            clipboard: None,
            cancellation: CancellationToken::new(),
        }
    }

    pub(super) fn attach(
        &mut self,
        session: Arc<dyn StreamClientSession>,
        video_session: NonZeroU64,
    ) -> Result<(), TransportError> {
        if self.fenced {
            return Err(TransportError::Input(
                "Lunet input generation was cancelled".to_owned(),
            ));
        }
        // Keep the owner while viewing so an authenticated host grant can enable input
        // without reconnecting the video/audio session. The live snapshot remains final.
        self.clipboard = Some(session.clone());
        self.sender = Some(LunetInputSender::new(
            InputTransport::Nearby(session),
            self.capabilities
                .unwrap_or_else(|| SofaInputCapabilities::new(false, false)),
            video_session,
        )?);
        Ok(())
    }

    pub(super) fn close(&mut self) {
        self.fenced = true;
        self.cancellation.cancel();
        self.clipboard = None;
        // This requests reliable releases before connection cancellation. It is
        // an enqueue receipt; host disconnect neutralization is the final fence.
        if let Some(mut sender) = self.sender.take() {
            let _ = sender.close();
        }
    }
}

fn apply(
    handle: jlong,
    operation: impl FnOnce(&mut LunetInputSender<InputTransport>) -> Result<(), TransportError>,
) -> Result<(), String> {
    let slot = SESSION.lock().map_err(|_| "Lunet session lock poisoned")?;
    let session = slot
        .as_ref()
        .filter(|value| value.id == handle as u64)
        .ok_or("Lunet input generation is closed")?;
    let mut owner = session
        .input
        .lock()
        .map_err(|_| "Lunet input owner lock poisoned")?;
    if owner.fenced {
        return Err("Lunet input generation is closed".to_owned());
    }
    let sender = owner
        .sender
        .as_mut()
        .ok_or("Host has not authorized a connected input session")?;
    operation(sender).map_err(|error| error.to_string())
}

fn finish(env: &mut Env<'_>, result: Result<(), String>) {
    if let Err(error) = result {
        crate::android_jni::throw_state(env, error);
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_langame_lunet_NativeBridge_commitText(
    unowned_env: EnvUnowned<'_>,
    _: JClass<'_>,
    handle: jlong,
    text: JString<'_>,
) {
    crate::android_jni::native_entry(unowned_env, |env| {
        let result = text
            .mutf8_chars(env)
            .map(String::from)
            .map_err(|error| error.to_string())
            .and_then(|text| {
                if handle == 0 {
                    Err("no-handle".into())
                } else if crate::android_guest_session::owns(handle) {
                    crate::android_guest_session::commit_text(handle, text)
                } else {
                    apply(handle, |sender| sender.commit_text(text)).map_err(|error| {
                        if error.contains("closed") || error.contains("not authorized") {
                            format!("no-route ({error})")
                        } else {
                            error
                        }
                    })
                }
            });
        finish(env, result);
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_langame_lunet_NativeBridge_setGuestFormInput(
    unowned_env: EnvUnowned<'_>,
    _: JClass<'_>,
    handle: jlong,
    enabled: jboolean,
) {
    crate::android_jni::native_entry(unowned_env, |_env| {
        if crate::android_guest_session::owns(handle) {
            crate::android_guest_session::set_form_input(handle, enabled);
        }
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_langame_lunet_NativeBridge_setGuestPreedit(
    unowned_env: EnvUnowned<'_>,
    _: JClass<'_>,
    handle: jlong,
    text: JString<'_>,
) {
    crate::android_jni::native_entry(unowned_env, |env| {
        let result = text
            .mutf8_chars(env)
            .map(String::from)
            .map_err(|error| error.to_string())
            .and_then(|text| {
                if crate::android_guest_session::owns(handle) {
                    crate::android_guest_session::set_preedit(handle, text)
                } else {
                    Ok(())
                }
            });
        finish(env, result);
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_langame_lunet_NativeBridge_finishGuestComposition(
    unowned_env: EnvUnowned<'_>,
    _: JClass<'_>,
    handle: jlong,
) {
    crate::android_jni::native_entry(unowned_env, |env| {
        let result = if crate::android_guest_session::owns(handle) {
            crate::android_guest_session::finish_composing(handle)
        } else {
            Ok(())
        };
        finish(env, result);
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_langame_lunet_NativeBridge_deleteSurroundingTextInCodePoints(
    unowned_env: EnvUnowned<'_>,
    _: JClass<'_>,
    handle: jlong,
    before: jint,
    after: jint,
) {
    crate::android_jni::native_entry(unowned_env, |env| {
        let result = (|| {
            let before = u32::try_from(before).map_err(|_| "Invalid delete before count")?;
            let after = u32::try_from(after).map_err(|_| "Invalid delete after count")?;
            if crate::android_guest_session::owns(handle) {
                return crate::android_guest_session::delete_surrounding(handle, before, after);
            }
            Err("Guest text delete is only available on a local Linux session".to_owned())
        })();
        finish(env, result);
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_langame_lunet_NativeBridge_moveGuestTextCursor(
    unowned_env: EnvUnowned<'_>,
    _: JClass<'_>,
    handle: jlong,
    steps: jint,
) {
    crate::android_jni::native_entry(unowned_env, |env| {
        finish(env, crate::android_guest_session::move_text_cursor(handle, steps));
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_langame_lunet_NativeBridge_beginGuestTextBatch(
    unowned_env: EnvUnowned<'_>,
    _: JClass<'_>,
    handle: jlong,
) {
    crate::android_jni::native_entry(unowned_env, |env| {
        if crate::android_guest_session::owns(handle) {
            crate::android_guest_session::begin_text_batch(handle);
        }
        finish(env, Ok(()));
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_langame_lunet_NativeBridge_endGuestTextBatch(
    unowned_env: EnvUnowned<'_>,
    _: JClass<'_>,
    handle: jlong,
) {
    crate::android_jni::native_entry(unowned_env, |env| {
        let result = if crate::android_guest_session::owns(handle) {
            crate::android_guest_session::end_text_batch(handle)
        } else {
            Ok(())
        };
        finish(env, result);
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_langame_lunet_NativeBridge_editorEnter(
    unowned_env: EnvUnowned<'_>,
    _: JClass<'_>,
    handle: jlong,
) {
    crate::android_jni::native_entry(unowned_env, |env| {
        if crate::android_guest_session::owns(handle) {
            finish(env, crate::android_guest_session::editor_enter(handle));
        } else {
            finish(env, Err("Guest editor enter is only available on a local Linux session".to_owned()));
        }
    })
}

fn clipboard(
    handle: jlong,
) -> Result<(Arc<dyn StreamClientSession>, CancellationToken), String> {
    let slot = SESSION.lock().map_err(|_| "Lunet session lock poisoned")?;
    let session = slot
        .as_ref()
        .filter(|value| value.id == handle as u64)
        .ok_or("Lunet input generation is closed")?;
    let owner = session
        .input
        .lock()
        .map_err(|_| "Lunet input owner lock poisoned")?;
    if owner.fenced {
        return Err("Lunet input generation is closed".to_owned());
    }
    owner
        .clipboard
        .clone()
        .map(|session| (session, owner.cancellation.clone()))
        .ok_or_else(|| "Host has not authorized a connected input session".to_owned())
}

/// Called only from Android's bounded clipboard worker; never hold SESSION across network I/O.
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_langame_lunet_NativeBridge_readClipboard(
    unowned_env: EnvUnowned<'_>,
    _: JClass<'_>,
    handle: jlong,
) -> jstring {
    crate::android_jni::native_entry(unowned_env, |env| {
        let result = (|| {
            let (client, cancellation) = clipboard(handle)?;
            let text = super::runtime()?
                .block_on(client.read_clipboard_text(cancellation))
                .map_err(|error| error.to_string())?;
            env.new_string(text)
                .map(|value| value.into_raw())
                .map_err(|error| error.to_string())
        })();
        match result {
            Ok(value) => value,
            Err(error) => {
                crate::android_jni::throw_state(env, error);
                std::ptr::null_mut()
            }
        }
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_langame_lunet_NativeBridge_writeClipboard(
    unowned_env: EnvUnowned<'_>,
    _: JClass<'_>,
    handle: jlong,
    text: JString<'_>,
) {
    crate::android_jni::native_entry(unowned_env, |env| {
        let result = (|| {
            let text: String = text
                .mutf8_chars(env)
                .map_err(|error| error.to_string())?
                .into();
            let (client, cancellation) = clipboard(handle)?;
            super::runtime()?
                .block_on(client.write_clipboard_text(text, cancellation))
                .map_err(|error| error.to_string())
        })();
        finish(env, result);
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_langame_lunet_NativeBridge_inputReady(
    unowned_env: EnvUnowned<'_>,
    _: JClass<'_>,
    handle: jlong,
) -> jboolean {
    crate::android_jni::native_entry(unowned_env, |_env| {
        let Ok(slot) = SESSION.lock() else {
            return false;
        };
        let Some(session) = slot.as_ref().filter(|value| value.id == handle as u64) else {
            return false;
        };
        let Ok(owner) = session.input.lock() else {
            return false;
        };
        !owner.fenced && owner.sender.as_ref().is_some_and(LunetInputSender::is_open)
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_langame_lunet_NativeBridge_inputPermissions(
    unowned_env: EnvUnowned<'_>,
    _: JClass<'_>,
    handle: jlong,
) -> jint {
    crate::android_jni::native_entry(unowned_env, |_env| {
        let Ok(slot) = SESSION.lock() else {
            return 0;
        };
        let Some(session) = slot.as_ref().filter(|value| value.id == handle as u64) else {
            return 0;
        };
        let Ok(mut owner) = session.input.lock() else {
            return 0;
        };
        if owner.fenced {
            return 0;
        }
        let Some(sender) = owner.sender.as_mut().filter(|sender| sender.is_open()) else {
            return 0;
        };
        input_permission_bits(sender.permission_snapshot())
    })
}

fn input_permission_bits(permissions: lunet_stream_transport::SofaInputPermissionSnapshot) -> jint {
    if permissions.generation == 0 {
        return 0;
    }
    // One JNI observation distinguishes a current view-only grant from PENDING;
    // separate readiness and permission queries could straddle a recovery epoch.
    const PERMISSION_KNOWN: jint = 16;
    PERMISSION_KNOWN
        | i32::from(permissions.allow_gamepad)
        | (i32::from(permissions.allow_mouse) << 1)
        | (i32::from(permissions.allow_keyboard) << 2)
        | (i32::from(permissions.allow_clipboard) << 3)
        // SOFA carries wheel events under the mouse grant, so the scroll bit follows it.
        | (i32::from(permissions.allow_mouse) << 5)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_langame_lunet_NativeBridge_movePointer(
    unowned_env: EnvUnowned<'_>,
    _: JClass<'_>,
    handle: jlong,
    x: jint,
    y: jint,
) -> jlong {
    crate::android_jni::native_entry(unowned_env, |env| {
        if crate::android_guest_session::owns(handle) {
            return crate::android_guest_session::pointer_move(handle, x, y);
        }
        finish(env, apply(handle, |sender| sender.move_relative(x, y)));
        crate::guest_pointer::SEAT_NONE
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_langame_lunet_NativeBridge_movePointerAbsolute(
    unowned_env: EnvUnowned<'_>,
    _: JClass<'_>,
    handle: jlong,
    x: jint,
    y: jint,
) -> jlong {
    crate::android_jni::native_entry(unowned_env, |env| {
        if crate::android_guest_session::owns(handle) {
            return crate::android_guest_session::pointer_move_absolute(handle, x, y);
        }
        let result = match (u16::try_from(x), u16::try_from(y)) {
            (Ok(x), Ok(y)) => apply(handle, |sender| sender.move_absolute(x, y)),
            _ => Err("Stream pointer coordinates must be in 0..=65535".to_owned()),
        };
        finish(env, result);
        crate::guest_pointer::SEAT_NONE
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_langame_lunet_NativeBridge_scrollPointer(
    unowned_env: EnvUnowned<'_>,
    _: JClass<'_>,
    handle: jlong,
    x: jint,
    y: jint,
) {
    crate::android_jni::native_entry(unowned_env, |env| {
        if crate::android_guest_session::owns(handle) {
            crate::android_guest_session::pointer_axis(handle, x, y);
            return;
        }
        finish(env, apply(handle, |sender| sender.wheel(x, y)));
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_langame_lunet_NativeBridge_mouseButton(
    unowned_env: EnvUnowned<'_>,
    _: JClass<'_>,
    handle: jlong,
    button: jint,
    state: jint,
) {
    crate::android_jni::native_entry(unowned_env, |env| {
        if crate::android_guest_session::owns(handle) {
            crate::android_guest_session::pointer_button(handle, button, state);
            return;
        }
        let result = (|| {
            let button = match button {
                0 => MouseButton::Left,
                1 => MouseButton::Right,
                _ => return Err("Unsupported pointer button".to_owned()),
            };
            let state = match state {
                0 => MouseButtonState::Press,
                1 => MouseButtonState::Release,
                2 => MouseButtonState::Click,
                _ => return Err("Unsupported pointer action".to_owned()),
            };
            apply(handle, |sender| sender.button(button, state))
        })();
        finish(env, result);
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_langame_lunet_NativeBridge_releasePointer(
    unowned_env: EnvUnowned<'_>,
    _: JClass<'_>,
    handle: jlong,
) {
    crate::android_jni::native_entry(unowned_env, |env| {
        finish(
            env,
            crate::android_guest_session::release_pointer_for_handle(handle, || {
                apply(handle, |sender| sender.release_all())
            }),
        );
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_langame_lunet_NativeBridge_keyboardKey(
    unowned_env: EnvUnowned<'_>,
    _: JClass<'_>,
    handle: jlong,
    scan_code: jint,
    extended: jboolean,
    pressed: jboolean,
    modifiers: jint,
) {
    crate::android_jni::native_entry(unowned_env, |env| {
        let result = (|| {
            let scan_code = u16::try_from(scan_code).map_err(|_| "Invalid keyboard scan code")?;
            if !(0..=15).contains(&modifiers) {
                return Err("Invalid keyboard action or modifiers".to_owned());
            }
            if crate::android_guest_session::owns(handle) {
                crate::android_guest_session::key(handle, scan_code, extended, pressed);
                return Ok(());
            }
            apply(handle, |sender| {
                sender.key(
                    KeyboardPhysicalKey::new(scan_code, extended),
                    if pressed {
                        KeyboardKeyState::Press
                    } else {
                        KeyboardKeyState::Release
                    },
                    KeyModifiers {
                        ctrl: modifiers & 1 != 0,
                        alt: modifiers & 2 != 0,
                        shift: modifiers & 4 != 0,
                        meta: modifiers & 8 != 0,
                    },
                )
            })
        })();
        finish(env, result);
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_langame_lunet_NativeBridge_gamepadButton(
    unowned_env: EnvUnowned<'_>,
    _: JClass<'_>,
    handle: jlong,
    button: jint,
    pressed: jboolean,
) {
    crate::android_jni::native_entry(unowned_env, |env| {
        if crate::android_guest_session::owns(handle) {
            crate::android_guest_session::gamepad_button(handle, button, pressed);
            return;
        }
        let buttons = [
            GamepadButton::South,
            GamepadButton::East,
            GamepadButton::West,
            GamepadButton::North,
            GamepadButton::LeftShoulder,
            GamepadButton::RightShoulder,
            GamepadButton::Select,
            GamepadButton::Start,
            GamepadButton::LeftStick,
            GamepadButton::RightStick,
            GamepadButton::DPadUp,
            GamepadButton::DPadDown,
            GamepadButton::DPadLeft,
            GamepadButton::DPadRight,
        ];
        let result = (|| {
            let button = usize::try_from(button)
                .ok()
                .and_then(|index| buttons.get(index))
                .copied()
                .ok_or("Unsupported gamepad button")?;
            apply(handle, |sender| {
                sender.gamepad_button(
                    button,
                    if pressed {
                        GamepadButtonState::Press
                    } else {
                        GamepadButtonState::Release
                    },
                )
            })
        })();
        finish(env, result);
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_langame_lunet_NativeBridge_gamepadAxis(
    unowned_env: EnvUnowned<'_>,
    _: JClass<'_>,
    handle: jlong,
    axis: jint,
    value: jint,
) {
    crate::android_jni::native_entry(unowned_env, |env| {
        if crate::android_guest_session::owns(handle) {
            crate::android_guest_session::gamepad_axis(handle, axis, value);
            return;
        }
        let axes = [
            GamepadAxis::LeftX,
            GamepadAxis::LeftY,
            GamepadAxis::RightX,
            GamepadAxis::RightY,
            GamepadAxis::LeftTrigger,
            GamepadAxis::RightTrigger,
        ];
        let result = (|| {
            let axis = usize::try_from(axis)
                .ok()
                .and_then(|index| axes.get(index))
                .copied()
                .ok_or("Unsupported gamepad axis")?;
            let value = i16::try_from(value).map_err(|_| "Invalid gamepad axis value")?;
            apply(handle, |sender| sender.gamepad_axis(axis, value))
        })();
        finish(env, result);
    })
}

#[cfg(test)]
mod permission_tests {
    use super::*;
    use lunet_stream_transport::SofaInputPermissionSnapshot;

    #[test]
    fn pending_and_authoritative_view_only_have_distinct_jni_snapshots() {
        let mut snapshot = SofaInputPermissionSnapshot::PENDING;
        assert_eq!(input_permission_bits(snapshot), 0);
        snapshot.allow_keyboard = true;
        assert_eq!(
            input_permission_bits(snapshot),
            0,
            "unknown epochs cannot expose grants"
        );
        snapshot.generation = 1;
        assert_eq!(input_permission_bits(snapshot), 20);
        snapshot.generation = 2;
        snapshot.allow_keyboard = false;
        assert_eq!(
            input_permission_bits(snapshot),
            16,
            "current revocation stays authoritative"
        );
        snapshot.allow_mouse = true;
        assert_eq!(
            input_permission_bits(snapshot),
            16 | 2 | 32,
            "the wheel follows the mouse grant"
        );
        snapshot.allow_mouse = false;
        snapshot.generation = 0;
        assert_eq!(
            input_permission_bits(snapshot),
            0,
            "transport recovery retires old authority"
        );
    }
}
