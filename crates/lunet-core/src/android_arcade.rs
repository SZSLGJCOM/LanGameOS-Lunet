//! JNI boundary for ArcadeNative. A stale Activity cannot manipulate a newer
//! session. The registry lock never spans window presentation or snapshot I/O.

#[cfg(target_os = "android")]
mod gles;

use crate::{
    android_jni::{native_entry, throw_state},
    android_wine_present::native::Window,
    arcade::{self, Controller, Presenter, Session, Surface},
};
use jni::{
    Env, EnvUnowned,
    objects::{JClass, JObject, JString},
    sys::{JNI_FALSE, jboolean, jint, jlong, jlongArray, jshortArray, jstring},
};
use std::{path::PathBuf, sync::Mutex};

static ACTIVE: Mutex<Option<(jlong, Session)>> = Mutex::new(None);
const CLOSED: &str = "街机会话已结束";

fn entry<'local, T: Default>(
    env: EnvUnowned<'local>,
    call: impl FnOnce(&mut Env<'local>) -> Result<T, String>,
) -> T {
    native_entry(env, |env| match call(env) {
        Ok(value) => value,
        Err(message) => {
            if !env.exception_check() {
                throw_state(env, message);
            }
            T::default()
        }
    })
}

fn string(env: &mut Env<'_>, value: &JString<'_>) -> Result<String, String> {
    Ok(value.mutf8_chars(env).map_err(|e| e.to_string())?.into())
}

fn path(env: &mut Env<'_>, value: &JString<'_>) -> Result<PathBuf, String> {
    string(env, value).map(PathBuf::from)
}

fn controller(handle: jlong) -> Result<Controller, String> {
    ACTIVE
        .lock()
        .map_err(|_| CLOSED)?
        .as_ref()
        .filter(|(id, _)| *id == handle)
        .map(|(_, session)| session.controller.clone())
        .ok_or_else(|| CLOSED.into())
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_langame_lunet_ArcadeNative_inspect(
    env: EnvUnowned<'_>,
    _class: JClass<'_>,
    file: JString<'_>,
) -> jstring {
    entry(env, |env| {
        let info = arcade::inspect(&path(env, &file)?)?;
        env.new_string(info)
            .map(|s| s.into_raw())
            .map_err(|e| e.to_string())
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_langame_lunet_ArcadeNative_validateFirmware(
    env: EnvUnowned<'_>,
    _class: JClass<'_>,
    file: JString<'_>,
) {
    entry(env, |env| arcade::validate_firmware(&path(env, &file)?));
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_langame_lunet_ArcadeNative_start(
    env: EnvUnowned<'_>,
    _class: JClass<'_>,
    file: JString<'_>,
) -> jlong {
    entry(env, |env| start(path(env, &file)?, None))
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_langame_lunet_ArcadeNative_startLan(
    env: EnvUnowned<'_>,
    _class: JClass<'_>,
    file: JString<'_>,
    hosting: jboolean,
    address: JString<'_>,
    code: JString<'_>,
) -> jlong {
    entry(env, |env| {
        let config = arcade::LanConfig::new(
            hosting != JNI_FALSE,
            &string(env, &address)?,
            string(env, &code)?,
        )?;
        start(path(env, &file)?, Some(config))
    })
}

fn start(path: PathBuf, config: Option<arcade::LanConfig>) -> Result<jlong, String> {
    let mut active = ACTIVE.lock().map_err(|_| CLOSED)?;
    if active.is_some() {
        return Err("请先退出正在运行的街机游戏".into());
    }
    let session = Session::open(path, config)?;
    let handle = crate::play_session::next_handle() as jlong;
    *active = Some((handle, session));
    Ok(handle)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_langame_lunet_ArcadeNative_lanMetrics(
    env: EnvUnowned<'_>,
    _class: JClass<'_>,
    handle: jlong,
) -> jlongArray {
    entry(env, |env| {
        let metrics = controller(handle)?.lan_metrics()?;
        let out = env
            .new_long_array(metrics.len())
            .map_err(|e| e.to_string())?;
        out.set_region(env, 0, &metrics)
            .map_err(|e| e.to_string())?;
        Ok(out.into_raw())
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_langame_lunet_ArcadeNative_lanStatus(
    env: EnvUnowned<'_>,
    _class: JClass<'_>,
    handle: jlong,
) -> jint {
    entry(env, |_| controller(handle)?.lan_status().map(jint::from))
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_langame_lunet_ArcadeNative_lanRoomAction(
    env: EnvUnowned<'_>,
    _class: JClass<'_>,
    handle: jlong,
    action: jint,
) {
    entry(env, |_| controller(handle)?.lan_room_action(action));
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_langame_lunet_ArcadeNative_setSurface(
    env: EnvUnowned<'_>,
    _class: JClass<'_>,
    handle: jlong,
    surface: JObject<'_>,
) {
    entry(env, |env| {
        let display: Option<Surface> = if surface.as_raw().is_null() {
            None
        } else {
            let window = Window::from_surface(env, &surface)?;
            Some(Box::new(move || open_display(window)))
        };
        controller(handle)?.set_surface(display)
    });
}

fn open_display(mut window: Window) -> Presenter {
    #[cfg(target_os = "android")]
    let mut gpu = match gles::Display::new(window.clone()) {
        Ok(display) => Some(display),
        Err(error) => {
            lunet_wl_compositor::android::log::warn(&format!("arcade: CPU fallback: {error}"));
            None
        }
    };
    let mut rotated = Vec::new();
    Box::new(move |frame| {
        #[cfg(target_os = "android")]
        if let Some(display) = &mut gpu {
            match display.draw(frame) {
                Ok(()) => return Ok(()),
                Err(error) => {
                    // Disconnect EGL before trying the CPU producer. Retry GPU
                    // only on a new Surface, never on every failed frame.
                    gpu = None;
                    lunet_wl_compositor::android::log::warn(&format!(
                        "arcade: CPU fallback: {error}"
                    ));
                }
            }
        }
        window
            .present_frame(None, |blitter, canvas, window| {
                frame.blit(blitter, canvas, window, &mut rotated)
            })
            .map(|_| ())
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_langame_lunet_ArcadeNative_setPaused(
    env: EnvUnowned<'_>,
    _class: JClass<'_>,
    handle: jlong,
    paused: jboolean,
) {
    entry(env, |_| controller(handle)?.set_paused(paused != JNI_FALSE));
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_langame_lunet_ArcadeNative_setPad(
    env: EnvUnowned<'_>,
    _class: JClass<'_>,
    handle: jlong,
    player1: jint,
    player2: jint,
) {
    entry(env, |_| {
        controller(handle)?.set_pad(player1 as u32, player2 as u32)
    });
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_langame_lunet_ArcadeNative_localPlayers(
    env: EnvUnowned<'_>,
    _class: JClass<'_>,
    handle: jlong,
) -> jint {
    entry(env, |_| Ok(jint::from(controller(handle)?.local_players)))
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_langame_lunet_ArcadeNative_setPads(
    env: EnvUnowned<'_>,
    _class: JClass<'_>,
    handle: jlong,
    player1: jint,
    player2: jint,
    player3: jint,
    player4: jint,
) {
    entry(env, |_| {
        controller(handle)?.set_pads([player1, player2, player3, player4].map(|v| v as u32))
    });
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_langame_lunet_ArcadeNative_pollAudio(
    env: EnvUnowned<'_>,
    _class: JClass<'_>,
    handle: jlong,
) -> jshortArray {
    entry(env, |env| {
        let pcm = controller(handle)?.poll_audio()?;
        if pcm.is_empty() {
            return Ok(std::ptr::null_mut());
        }
        let out = env.new_short_array(pcm.len()).map_err(|e| e.to_string())?;
        out.set_region(env, 0, &pcm).map_err(|e| e.to_string())?;
        Ok(out.into_raw())
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_langame_lunet_ArcadeNative_status(
    env: EnvUnowned<'_>,
    _class: JClass<'_>,
    handle: jlong,
) -> jstring {
    entry(env, |env| {
        let status = ACTIVE
            .lock()
            .map_err(|_| CLOSED)?
            .as_ref()
            .filter(|(id, _)| *id == handle)
            .map(|(_, session)| session.status())
            .unwrap_or_else(|| CLOSED.into());
        env.new_string(status)
            .map(|s| s.into_raw())
            .map_err(|e| e.to_string())
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_langame_lunet_ArcadeNative_saveState(
    env: EnvUnowned<'_>,
    _class: JClass<'_>,
    handle: jlong,
    file: JString<'_>,
) {
    entry(env, |env| {
        controller(handle)?.state(path(env, &file)?, true)
    });
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_langame_lunet_ArcadeNative_loadState(
    env: EnvUnowned<'_>,
    _class: JClass<'_>,
    handle: jlong,
    file: JString<'_>,
) {
    entry(env, |env| {
        controller(handle)?.state(path(env, &file)?, false)
    });
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_langame_lunet_ArcadeNative_stop(
    env: EnvUnowned<'_>,
    _class: JClass<'_>,
    handle: jlong,
) {
    entry(env, |_| {
        let stopped = ACTIVE
            .lock()
            .map_err(|_| CLOSED)?
            .take_if(|(id, _)| *id == handle);
        if let Some((_, session)) = stopped {
            session.stop()?;
        }
        Ok(())
    });
}

/// Read the kernel estimate on the live game socket. A missing sample is zero.
#[cfg(target_os = "android")]
pub(crate) fn tcp_rtt_us(socket: &tokio::net::TcpStream) -> u32 {
    use std::os::fd::AsRawFd;
    unsafe extern "C" {
        fn getsockopt(
            fd: i32,
            level: i32,
            option: i32,
            value: *mut std::ffi::c_void,
            len: *mut u32,
        ) -> i32;
    }
    // Android NDK linux/tcp.h: tcp_info.tcpi_rtt is a native-endian u32 at
    // offset 68 in the stable prefix. It is smoothed ACK time, not time
    // spent waiting for a game loop or an Android presentation.
    const IPPROTO_TCP: i32 = 6;
    const TCP_INFO: i32 = 11;
    let mut prefix = [0u32; 18];
    let bytes = size_of_val(&prefix) as u32;
    let mut len = bytes;
    // SAFETY: the live socket is borrowed and the kernel writes at most
    // len bytes to the initialized prefix. Short reads do not supply RTT.
    let ok = unsafe {
        getsockopt(
            socket.as_raw_fd(),
            IPPROTO_TCP,
            TCP_INFO,
            prefix.as_mut_ptr().cast(),
            &mut len,
        )
    };
    if ok == 0 && len >= bytes {
        prefix[17]
    } else {
        0
    }
}
