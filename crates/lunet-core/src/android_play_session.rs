//! JNI lifecycle for PC streams and Linux guests. Each backend owns its handles
//! and the resources associated with them.

use crate::android_jni::{native_entry, throw_state};
use crate::android_wine_present::native::Window as GuestWindow;
use crate::play_session::LaunchSpec;
use crate::android_session as stream;
use crate::{android_guest_session as guest, linux_guest};
use jni::{
    Env, EnvUnowned,
    objects::{JByteArray, JClass, JObject, JObjectArray, JString},
    sys::{jboolean, jint, jintArray, jlong, jstring},
};

/// Bound for launch blobs (streaming client certificate and private key).
const MAX_BLOB_BYTES: usize = 8 * 1024 * 1024;

/// Who owns the Surface after `setSurface`; mirrors `PlaySessionNative.SURFACE_*`.
#[derive(Clone, Copy)]
enum SurfaceOwner {
    /// Kotlin MediaCodec renders into it; native only receives compressed frames.
    PlatformDecoder = 0,
    /// Native code presents decoded frames into its `ANativeWindow`.
    NativePresenter = 1,
}

fn blob(
    env: &mut Env<'_>,
    blobs: &JObjectArray<'_, JByteArray<'_>>,
    index: usize,
) -> Result<Vec<u8>, String> {
    if blobs.len(env).map_err(|e| e.to_string())? <= index {
        return Err(format!("Launch blob {index} is missing"));
    }
    let value = blobs.get_element(env, index).map_err(|e| e.to_string())?;
    let length = value.len(env).map_err(|e| e.to_string())?;
    if length > MAX_BLOB_BYTES {
        return Err(format!("Launch blob {index} is too large ({length} bytes)"));
    }
    env.convert_byte_array(&value).map_err(|e| e.to_string())
}

fn guest_window(env: &mut Env<'_>, surface: &JObject<'_>) -> Result<Option<GuestWindow>, String> {
    if surface.as_raw().is_null() {
        Ok(None)
    } else {
        GuestWindow::from_surface(env, surface).map(Some)
    }
}

fn start(
    env: &mut Env<'_>,
    spec: &JString<'_>,
    blobs: &JObjectArray<'_, JByteArray<'_>>,
    surface: &JObject<'_>,
) -> Result<u64, String> {
    let spec: String = spec.mutf8_chars(env).map_err(|e| e.to_string())?.into();
    match LaunchSpec::parse(&spec)? {
        LaunchSpec::PcStream(spec) => {
            if !surface.as_raw().is_null() {
                return Err("Streaming renders through the platform decoder; pass no Surface".into());
            }
            let launch = (*spec).resolve()?;
            stream::start(launch, blob(env, blobs, 0)?, blob(env, blobs, 1)?)
        }
        LaunchSpec::LinuxGuest(spec) => {
            let config = guest::SessionConfig::from_launch(*spec)?;
            let window = guest_window(env, surface)?;
            guest::start_session(window, config)
        }
    }
}

/// Starts a session from a JSON `LaunchSpec`. Returns a non-zero handle or throws.
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_langame_lunet_PlaySessionNative_start(
    unowned_env: EnvUnowned<'_>,
    _class: JClass<'_>,
    spec: JString<'_>,
    blobs: JObjectArray<'_, JByteArray<'_>>,
    surface: JObject<'_>,
) -> jlong {
    native_entry(unowned_env, |env| {
        match start(env, &spec, &blobs, &surface) {
            Ok(handle) => handle as jlong,
            Err(message) => {
                if !env.exception_check() {
                    throw_state(env, message);
                }
                0
            }
        }
    })
}

fn set_surface(
    env: &mut Env<'_>,
    handle: u64,
    surface: &JObject<'_>,
) -> Result<SurfaceOwner, String> {
    if stream::owns(handle) {
        return Ok(SurfaceOwner::PlatformDecoder);
    }
    if guest::is_live(handle) {
        let window = guest_window(env, surface)?;
        guest::set_surface(handle, window)?;
        return Ok(SurfaceOwner::NativePresenter);
    }
    Err("Play session is closed".into())
}

/// Attaches (or with null detaches) the Surface; the session keeps running either way.
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_langame_lunet_PlaySessionNative_setSurface(
    unowned_env: EnvUnowned<'_>,
    _class: JClass<'_>,
    handle: jlong,
    surface: JObject<'_>,
) -> jint {
    native_entry(unowned_env, |env| {
        match set_surface(env, handle as u64, &surface) {
            Ok(owner) => owner as jint,
            Err(message) => {
                if !env.exception_check() {
                    throw_state(env, message);
                }
                -1
            }
        }
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_langame_lunet_PlaySessionNative_status(
    unowned_env: EnvUnowned<'_>,
    _class: JClass<'_>,
    handle: jlong,
) -> jstring {
    native_entry(unowned_env, |env| {
        let handle = handle as u64;
        let text = stream::status(handle)
            .or_else(|| guest::status_line(handle))
            .unwrap_or_else(|| "会话已停止".to_owned());
        env.new_string(text)
            .map(|value| value.into_raw())
            .unwrap_or(std::ptr::null_mut())
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_langame_lunet_PlaySessionNative_stop(
    unowned_env: EnvUnowned<'_>,
    _class: JClass<'_>,
    handle: jlong,
) {
    native_entry(unowned_env, |_env| {
        let handle = handle as u64;
        let _ = stream::stop(handle) || guest::stop_handle(handle);
    });
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_langame_lunet_PlaySessionNative_awaitGuestStop(
    unowned_env: EnvUnowned<'_>,
    _class: JClass<'_>,
    timeout_ms: jlong,
) -> jboolean {
    native_entry(unowned_env, |_env| {
        u64::try_from(timeout_ms)
            .is_ok_and(|ms| guest::await_stop(std::time::Duration::from_millis(ms)))
    })
}

/// Desktop sessions only: asks KDE Plasma to log out (`plasma-quit`) and records that the app
/// asked, so the end reads `session_end=host_stop`. False for any other or closed session, or
/// when the request cannot be written; the app then stops the session.
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_langame_lunet_PlaySessionNative_requestLogout(
    unowned_env: EnvUnowned<'_>,
    _class: JClass<'_>,
    handle: jlong,
) -> jboolean {
    native_entry(unowned_env, |_env| guest::request_logout(handle as u64))
}

/// Publish Android's effective cap and whether thermal throttling is active.
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_langame_lunet_PlaySessionNative_setFrameBudget(
    unowned_env: EnvUnowned<'_>,
    _class: JClass<'_>,
    handle: jlong,
    fps: jint,
    thermal_limited: jboolean,
) -> jboolean {
    native_entry(unowned_env, |_env| {
        guest::set_frame_budget(handle as u64, fps, thermal_limited)
    })
}

/// Android may reject a requested mode. Use the actual display refresh only.
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_langame_lunet_PlaySessionNative_setDisplayRefreshMilliHz(
    unowned_env: EnvUnowned<'_>,
    _class: JClass<'_>,
    handle: jlong,
    milli_hz: jint,
) -> jboolean {
    native_entry(unowned_env, |_env| {
        guest::set_display_refresh_mhz(handle as u64, milli_hz)
    })
}

/// Linux guest only: updates the live GLES2 spatial upscaler mode (`0=off, 1=cas, 2=fsr1`) and
/// RCAS/CAS sharpening percent (`0..=100`). Takes effect on the next presented frame.
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_langame_lunet_PlaySessionNative_setPresentUpscale(
    unowned_env: EnvUnowned<'_>,
    _class: JClass<'_>,
    handle: jlong,
    mode: jint,
    sharpen_pct: jint,
) -> jboolean {
    native_entry(unowned_env, |_env| {
        guest::set_present_upscale(handle as u64, mode, sharpen_pct)
    })
}

/// Linux guest only: updates live host-side GPU optical-flow frame generation (`0=off, 2=2x, 3=adaptive`).
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_langame_lunet_PlaySessionNative_setFrameGen(
    unowned_env: EnvUnowned<'_>,
    _class: JClass<'_>,
    handle: jlong,
    mode: jint,
) -> jboolean {
    native_entry(unowned_env, |_env| {
        guest::set_frame_gen(handle as u64, mode)
    })
}

fn int_array(env: &mut Env<'_>, values: &[i32]) -> jintArray {
    let result = env.new_int_array(values.len()).and_then(|array| {
        if !values.is_empty() {
            array.set_region(env, 0, values)?;
        }
        Ok(array)
    });
    match result {
        Ok(array) => array.into_raw(),
        Err(error) => {
            if !env.exception_check() {
                throw_state(env, error.to_string());
            }
            std::ptr::null_mut()
        }
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_langame_lunet_PlaySessionNative_frameTimesUs(
    unowned_env: EnvUnowned<'_>,
    _class: JClass<'_>,
    handle: jlong,
) -> jintArray {
    native_entry(unowned_env, |env| {
        int_array(env, &guest::frame_times_us(handle as u64))
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_langame_lunet_PlaySessionNative_gameTrialWindow(
    unowned_env: EnvUnowned<'_>,
    _class: JClass<'_>,
    handle: jlong,
) -> jstring {
    native_entry(unowned_env, |env| {
        guest::game_trial_window(handle as u64)
            .and_then(|text| env.new_string(text).ok())
            .map_or(std::ptr::null_mut(), |value| value.into_raw())
    })
}

/// Linux guest only: returns non-zero Linux kernel TIDs (`[compositor, present]`) so Android
/// ADPF `PerformanceHintManager.Session` boosts the actual render threads on Dimensity & Snapdragon.
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_langame_lunet_PlaySessionNative_sessionThreadIds(
    unowned_env: EnvUnowned<'_>,
    _class: JClass<'_>,
    handle: jlong,
) -> jintArray {
    native_entry(unowned_env, |env| {
        int_array(env, &guest::session_thread_ids(handle as u64))
    })
}

/// Linux guest only: an Android gamepad key (`KeyEvent.getKeyCode`). Returns true when the key
/// maps to the guest pad (the Activity then consumes it).
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_langame_lunet_PlaySessionNative_linuxPadKey(
    unowned_env: EnvUnowned<'_>,
    _class: JClass<'_>,
    handle: jlong,
    key_code: jint,
    pressed: jboolean,
) -> jboolean {
    native_entry(unowned_env, |_env| {
        let handle = handle as u64;
        match linux_guest::key_event(key_code, pressed) {
            Some(event) if guest::is_live(handle) => {
                let accepted = guest::pad_event(handle, event);
                // A full ring retains the requested state for resync. An unowned
                // press has no later UI release, so undo that state as well.
                if !accepted && pressed && let Some(up) = linux_guest::key_event(key_code, false) {
                    guest::pad_event(handle, up);
                }
                accepted
            }
            _ => false,
        }
    })
}

/// Linux guest only: one `MotionEvent` axis value (`MotionEvent.AXIS_*`).
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_langame_lunet_PlaySessionNative_linuxPadMotion(
    unowned_env: EnvUnowned<'_>,
    _class: JClass<'_>,
    handle: jlong,
    axis: jint,
    value: f32,
) {
    native_entry(unowned_env, |_env| {
        let handle = handle as u64;
        if guest::is_live(handle) {
            for event in linux_guest::motion_events(axis, value) {
                guest::pad_event(handle, event);
            }
        }
    });
}

/// Linux guest only: paired stick axes (`axisX`, `axisY`) written atomically with a single `SYN`.
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_langame_lunet_PlaySessionNative_linuxPadStick(
    unowned_env: EnvUnowned<'_>,
    _class: JClass<'_>,
    handle: jlong,
    axis_x: jint,
    value_x: f32,
    axis_y: jint,
    value_y: f32,
) {
    native_entry(unowned_env, |_env| {
        let handle = handle as u64;
        if !guest::is_live(handle) {
            return;
        }
        if let Some(((idx_x, val_x), (idx_y, val_y))) =
            linux_guest::stick_axis_pair(axis_x, value_x, axis_y, value_y)
        {
            guest::gamepad_axis_pair(handle as jlong, idx_x, val_x, idx_y, val_y);
        } else {
            for event in linux_guest::motion_events(axis_x, value_x)
                .into_iter()
                .chain(linux_guest::motion_events(axis_y, value_y))
            {
                guest::pad_event(handle, event);
            }
        }
    });
}
