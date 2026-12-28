//! Shared ANativeWindow presenter for guest frames, arcade and the Wine probe.
//! The probe also reads BMP output from DXVK and exercises gamepad and audio input.

use crate::android_jni::{native_entry, throw_state};
use crate::bmp;
use jni::{
    EnvUnowned,
    objects::{JClass, JObject, JString},
    sys::{jfloat, jint, jlong, jobject, jstring},
};
use lunet_pc_runtime::audio::LinearResampler;
use lunet_pc_runtime::compositor::{FramePacer, PaceDecision};
use lunet_pc_runtime::gamepad::{
    AndroidKey, EventKind, InputRecord, map_key, recv_event, send_event,
};
use lunet_pc_runtime::overlay::{FrameStats, Metrics, OverlayAnchor, build_overlay};
use lunet_pc_runtime::ringbuf::{self, Consumer, Producer};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering},
};
use std::thread::JoinHandle;
use std::time::Instant;

const AUDIO_RATE: u32 = 48_000;
const AUDIO_CHANNELS: usize = 2;
const SOURCE_RATE: u32 = 44_100;

/// Pad bit layout shared with the Kotlin `WinePresentNative` constants.
const PAD_UP: u32 = 1 << 0;
const PAD_DOWN: u32 = 1 << 1;
const PAD_LEFT: u32 = 1 << 2;
const PAD_RIGHT: u32 = 1 << 3;
const PAD_A: u32 = 1 << 4;
const PAD_B: u32 = 1 << 5;
const PAD_X: u32 = 1 << 6;
const PAD_Y: u32 = 1 << 7;
const PAD_L: u32 = 1 << 8;
const PAD_R: u32 = 1 << 9;
const PAD_START: u32 = 1 << 10;
const PAD_SELECT: u32 = 1 << 11;

/// Translate the Kotlin pad bitmask into an XInput mask via `gamepad::map_key`.
fn pad_bits_to_xinput(bits: u32) -> u16 {
    let mut mask = 0u16;
    let table = [
        (PAD_UP, AndroidKey::DpadUp),
        (PAD_DOWN, AndroidKey::DpadDown),
        (PAD_LEFT, AndroidKey::DpadLeft),
        (PAD_RIGHT, AndroidKey::DpadRight),
        (PAD_A, AndroidKey::A),
        (PAD_B, AndroidKey::B),
        (PAD_X, AndroidKey::X),
        (PAD_Y, AndroidKey::Y),
        (PAD_L, AndroidKey::L1),
        (PAD_R, AndroidKey::R1),
        (PAD_START, AndroidKey::Start),
        (PAD_SELECT, AndroidKey::Select),
    ];
    for (bit, key) in table {
        if bits & bit != 0 {
            mask |= map_key(key) as u16;
        }
    }
    mask
}

struct Shared {
    stop: AtomicBool,
    pad_xinput: AtomicU32,
    presented: AtomicU64,
    cube_fps_milli: AtomicU32,
    stats: Mutex<FrameStats>,
    status: Mutex<String>,
    input_tx: Mutex<Producer>,
    audio: Mutex<AudioGen>,
}

struct AudioGen {
    resampler: LinearResampler,
    phase: f32,
    src: Vec<f32>,
}

impl AudioGen {
    fn new() -> Self {
        Self {
            resampler: LinearResampler::new(SOURCE_RATE, AUDIO_RATE, AUDIO_CHANNELS),
            phase: 0.0,
            src: Vec::new(),
        }
    }

    /// Generate `frames` stereo source frames of a soft 440 Hz tone and resample to the device rate.
    fn next_block(&mut self, frames: usize, out: &mut Vec<f32>) {
        self.src.clear();
        let step = 2.0 * std::f32::consts::PI * 440.0 / SOURCE_RATE as f32;
        for _ in 0..frames {
            let s = self.phase.sin() * 0.05;
            self.src.push(s);
            self.src.push(s);
            self.phase += step;
            if self.phase > 2.0 * std::f32::consts::PI {
                self.phase -= 2.0 * std::f32::consts::PI;
            }
        }
        out.clear();
        self.resampler.process(&self.src, out);
    }
}

struct Host {
    id: u64,
    shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
}

impl Host {
    fn stop(mut self) {
        self.shared.stop.store(true, Ordering::Release);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

static HOST: Mutex<Option<Host>> = Mutex::new(None);
static NEXT_ID: AtomicU64 = AtomicU64::new(1);

fn with_host<T>(handle: jlong, call: impl FnOnce(&Host) -> T) -> Option<T> {
    let slot = HOST.lock().ok()?;
    slot.as_ref().filter(|h| h.id == handle as u64).map(call)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_langame_lunet_WinePresentNative_start(
    unowned_env: EnvUnowned<'_>,
    _class: JClass<'_>,
    surface: JObject<'_>,
    bmp_path: JString<'_>,
) -> jlong {
    native_entry(unowned_env, |env| {
        if let Some(prev) = HOST.lock().ok().and_then(|mut s| s.take()) {
            prev.stop();
        }
        let result = (|| -> Result<jlong, String> {
            let path: String = bmp_path.mutf8_chars(env).map_err(|e| e.to_string())?.into();
            let window = native::Window::from_surface(env, &surface)?;
            let (tx, rx) = ringbuf::channel(4096).map_err(|e| format!("input ring: {e:?}"))?;
            let shared = Arc::new(Shared {
                stop: AtomicBool::new(false),
                pad_xinput: AtomicU32::new(0),
                presented: AtomicU64::new(0),
                cube_fps_milli: AtomicU32::new(0),
                stats: Mutex::new(FrameStats::new(240)),
                status: Mutex::new(String::from("starting")),
                input_tx: Mutex::new(tx),
                audio: Mutex::new(AudioGen::new()),
            });
            let worker = Arc::clone(&shared);
            let thread = std::thread::Builder::new()
                .name("lunet-wine-present".into())
                .spawn(move || drive(window, &worker, rx, &path))
                .map_err(|e| e.to_string())?;
            let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
            *HOST.lock().map_err(|_| "present lock poisoned")? = Some(Host {
                id,
                shared,
                thread: Some(thread),
            });
            jlong::try_from(id).map_err(|_| "present id overflow".to_owned())
        })();
        result.unwrap_or_else(|message| {
            if !env.exception_check() {
                throw_state(env, message);
            }
            0
        })
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_langame_lunet_WinePresentNative_setPad(
    unowned_env: EnvUnowned<'_>,
    _class: JClass<'_>,
    handle: jlong,
    bits: jint,
) {
    native_entry(unowned_env, |_env| {
        with_host(handle, |host| {
            let mask = pad_bits_to_xinput(bits as u32);
            let record = InputRecord {
                player: 0,
                kind: EventKind::Buttons,
                code: 0,
                value: mask as i32,
                timestamp_ns: 0,
            };
            if let Ok(tx) = host.shared.input_tx.lock() {
                let _ = send_event(&tx, &record);
            }
        });
    });
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_langame_lunet_WinePresentNative_pushCubeFps(
    unowned_env: EnvUnowned<'_>,
    _class: JClass<'_>,
    handle: jlong,
    fps: jfloat,
) {
    native_entry(unowned_env, |_env| {
        with_host(handle, |host| {
            let milli = (fps.max(0.0) * 1000.0) as u32;
            host.shared.cube_fps_milli.store(milli, Ordering::Relaxed);
        });
    });
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_langame_lunet_WinePresentNative_pollAudio(
    unowned_env: EnvUnowned<'_>,
    _class: JClass<'_>,
    handle: jlong,
) -> jobject {
    native_entry(unowned_env, |env| {
        let samples = with_host(handle, |host| {
            let mut out = Vec::new();
            if let Ok(mut tone) = host.shared.audio.lock() {
                tone.next_block(1024, &mut out);
            }
            out
        })
        .unwrap_or_default();
        if samples.is_empty() {
            return std::ptr::null_mut();
        }
        let result = env.new_float_array(samples.len()).and_then(|array| {
            array.set_region(env, 0, &samples)?;
            Ok(array)
        });
        match result {
            Ok(array) => array.into_raw(),
            Err(error) => {
                throw_state(env, error.to_string());
                std::ptr::null_mut()
            }
        }
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_langame_lunet_WinePresentNative_status(
    unowned_env: EnvUnowned<'_>,
    _class: JClass<'_>,
    handle: jlong,
) -> jstring {
    native_entry(unowned_env, |env| {
        let text = with_host(handle, |host| {
            host.shared
                .status
                .lock()
                .map(|s| s.clone())
                .unwrap_or_default()
        })
        .unwrap_or_else(|| "closed".to_owned());
        match env.new_string(text) {
            Ok(value) => value.into_raw(),
            Err(_) => std::ptr::null_mut(),
        }
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_langame_lunet_WinePresentNative_stop(
    unowned_env: EnvUnowned<'_>,
    _class: JClass<'_>,
    handle: jlong,
) {
    native_entry(unowned_env, |_env| {
        let host = HOST.lock().ok().and_then(|mut slot| {
            if slot.as_ref().is_some_and(|h| h.id == handle as u64) {
                slot.take()
            } else {
                None
            }
        });
        if let Some(host) = host {
            host.stop();
        }
    });
}

fn mtime_of(path: &str) -> Option<u64> {
    std::fs::metadata(path)
        .ok()?
        .modified()
        .ok()?
        .duration_since(std::time::UNIX_EPOCH)
        .ok()
        .map(|d| d.as_nanos() as u64)
}

fn drive(mut window: native::Window, shared: &Shared, input: Consumer, path: &str) {
    let mut pacer = FramePacer::new(60);
    let start = Instant::now();
    let mut last_mtime: Option<u64> = None;
    let mut frame: Option<bmp::RgbaImage> = None;
    while !shared.stop.load(Ordering::Acquire) {
        // Drain the input ring; keep the latest button mask for the overlay/status.
        while let Some(record) = recv_event(&input) {
            if record.kind == EventKind::Buttons {
                shared
                    .pad_xinput
                    .store(record.value as u32, Ordering::Relaxed);
            }
        }
        // Reload the CPU-readback frame when the probe rewrites cube.bmp.
        if let Some(m) = mtime_of(path)
            && last_mtime != Some(m)
            && let Ok(bytes) = std::fs::read(path)
            && let Ok(img) = bmp::decode(&bytes)
        {
            frame = Some(img);
            last_mtime = Some(m);
        }
        let now = start.elapsed().as_nanos() as u64;
        match pacer.decide(now, frame.is_some()) {
            PaceDecision::WaitUntil(ts) => {
                let wait = ts.saturating_sub(now).min(16_000_000);
                if wait > 0 {
                    std::thread::sleep(std::time::Duration::from_nanos(wait));
                }
                continue;
            }
            PaceDecision::Present | PaceDecision::Repeat => {}
        }
        if let Err(message) = window.present(frame.as_ref(), shared) {
            if let Ok(mut status) = shared.status.lock() {
                *status = format!("present error: {message}");
            }
            break;
        }
        if let Ok(mut stats) = shared.stats.lock() {
            stats.record_present(now);
        }
        shared.presented.fetch_add(1, Ordering::Relaxed);
        refresh_status(shared);
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
}

fn refresh_status(shared: &Shared) {
    let summary = shared.stats.lock().ok().map(|s| s.summary());
    let metrics = Metrics {
        frame: summary,
        cpu_percent: None,
        gpu_percent: None,
        temperature_c: None,
        used_mem_mib: None,
    };
    let graph = shared
        .stats
        .lock()
        .ok()
        .map(|s| s.graph(16.666))
        .unwrap_or_default();
    let model = build_overlay(&metrics, OverlayAnchor::TopLeft, graph);
    let mut lines = model.lines;
    let cube_fps = shared.cube_fps_milli.load(Ordering::Relaxed) as f32 / 1000.0;
    if cube_fps > 0.0 {
        lines.push(format!("cube {cube_fps:.1} fps"));
    }
    let pad = shared.pad_xinput.load(Ordering::Relaxed);
    lines.push(format!("pad 0x{pad:04X}"));
    lines.push(format!(
        "present {}",
        shared.presented.load(Ordering::Relaxed)
    ));
    if let Ok(mut status) = shared.status.lock() {
        *status = lines.join("\n");
    }
}

pub(crate) use crate::overlay_blit::FrameView;

/// Android present backend: owns one `ANativeWindow` reference acquired from the Surface.
/// Shared by the debug Wine probe and the official guest session (`android_guest_session`).
#[cfg(target_os = "android")]
pub(crate) mod native {
    use crate::bmp::RgbaImage;
    use crate::overlay_blit::{self, GraphLayout};
    use jni::{
        Env,
        objects::JObject,
        sys::{JNIEnv, jobject},
    };
    use lunet_wl_compositor::guest_output::present_rect;
    use lunet_wl_compositor::present_cpu_stats::CpuStageSample;
    use std::ptr::NonNull;
    use std::time::Instant;

    const WINDOW_FORMAT_RGBA_8888: i32 = 1;

    #[repr(C)]
    struct ANativeWindow {
        _private: [u8; 0],
    }

    #[repr(C)]
    struct ANativeWindowBuffer {
        width: i32,
        height: i32,
        stride: i32,
        format: i32,
        bits: *mut u8,
        reserved: [u32; 6],
    }

    #[link(name = "android")]
    unsafe extern "C" {
        fn ANativeWindow_fromSurface(env: *mut JNIEnv, surface: jobject) -> *mut ANativeWindow;
        fn ANativeWindow_acquire(window: *mut ANativeWindow);
        fn ANativeWindow_release(window: *mut ANativeWindow);
        fn ANativeWindow_setBuffersGeometry(
            window: *mut ANativeWindow,
            width: i32,
            height: i32,
            format: i32,
        ) -> i32;
        fn ANativeWindow_lock(
            window: *mut ANativeWindow,
            buffer: *mut ANativeWindowBuffer,
            dirty: *mut core::ffi::c_void,
        ) -> i32;
        fn ANativeWindow_unlockAndPost(window: *mut ANativeWindow) -> i32;
        fn ANativeWindow_getWidth(window: *mut ANativeWindow) -> i32;
        fn ANativeWindow_getHeight(window: *mut ANativeWindow) -> i32;
    }

    pub(crate) struct Window {
        ptr: NonNull<ANativeWindow>,
        blitter: overlay_blit::CpuBlitter,
    }

    // SAFETY: ANativeWindow is a reference-counted, thread-safe NDK object; only the present
    // thread uses this reference after creation.
    unsafe impl Send for Window {}

    impl Window {
        pub(crate) fn as_native_ptr(&self) -> *mut core::ffi::c_void {
            self.ptr.as_ptr().cast()
        }

        pub(crate) fn native_size(&self) -> (u32, u32) {
            // SAFETY: window reference is live.
            let (w, h) = unsafe {
                (
                    ANativeWindow_getWidth(self.ptr.as_ptr()),
                    ANativeWindow_getHeight(self.ptr.as_ptr()),
                )
            };
            (u32::try_from(w).unwrap_or(0), u32::try_from(h).unwrap_or(0))
        }

        pub(crate) fn from_surface(
            env: &mut Env<'_>,
            surface: &JObject<'_>,
        ) -> Result<Self, String> {
            if surface.as_raw().is_null() {
                return Err("present Surface is null".into());
            }
            // SAFETY: the Java method accepts android.view.Surface; the JNIEnv and local ref are
            // valid for the call and success yields one owned reference.
            let window = unsafe { ANativeWindow_fromSurface(env.get_raw(), surface.as_raw()) };
            // Let the window keep its native size; we read geometry back from the locked buffer.
            NonNull::new(window)
                .map(|ptr| Self { ptr, blitter: overlay_blit::CpuBlitter::for_surface() })
                .ok_or_else(|| "Surface has no native window".into())
        }

        pub(super) fn present(
            &mut self,
            frame: Option<&RgbaImage>,
            shared: &super::Shared,
        ) -> Result<(), String> {
            let view = frame.map(|img| super::FrameView {
                rgba: &img.rgba,
                width: img.width,
                height: img.height,
                // BMP path already stores top-down R,G,B,A; force opaque like the old blit.
                swizzle: crate::overlay_blit::SrcSwizzle::Rgbx,
            });
            self.present_frame(view, |_, canvas, (win_w, win_h, stride_px)| {
                let graph = shared
                    .stats
                    .lock()
                    .ok()
                    .map(|s| s.graph(16.666))
                    .unwrap_or_default();
                let pixels =
                    overlay_blit::graph_pixels(&graph, win_w, win_h, GraphLayout::default());
                overlay_blit::paint_pixels_strided(canvas, win_w, win_h, stride_px, &pixels);
            })
            .map(|_| ())
        }

        /// Scale `frame` into the locked window (stride-aware), decorate, then post.
        pub(crate) fn present_frame(
            &mut self,
            frame: Option<super::FrameView<'_>>,
            decorate: impl FnOnce(&mut crate::overlay_blit::CpuBlitter, &mut [u8], (u32, u32, u32)),
        ) -> Result<CpuStageSample, String> {
            // SAFETY: the window reference is live; geometry/format are NDK-defined values.
            unsafe {
                ANativeWindow_setBuffersGeometry(self.ptr.as_ptr(), 0, 0, WINDOW_FORMAT_RGBA_8888);
            }
            let mut buffer = ANativeWindowBuffer {
                width: 0,
                height: 0,
                stride: 0,
                format: 0,
                bits: std::ptr::null_mut(),
                reserved: [0; 6],
            };
            // SAFETY: the window is live; `buffer` is a valid out-parameter; a null dirty rect
            // locks the full buffer.
            let t_lock = Instant::now();
            let status =
                unsafe { ANativeWindow_lock(self.ptr.as_ptr(), &mut buffer, std::ptr::null_mut()) };
            let win_lock_us = u64::try_from(t_lock.elapsed().as_micros()).unwrap_or(u64::MAX);
            if status != 0 {
                return Err(format!("ANativeWindow_lock failed: {status}"));
            }
            let compose = self.compose(&buffer, frame, decorate);
            // SAFETY: paired with the successful lock above.
            let t_unlock = Instant::now();
            let post = unsafe { ANativeWindow_unlockAndPost(self.ptr.as_ptr()) };
            let win_unlock_us = u64::try_from(t_unlock.elapsed().as_micros()).unwrap_or(u64::MAX);
            let mut sample = compose?;
            if post != 0 {
                return Err(format!("ANativeWindow_unlockAndPost failed: {post}"));
            }
            sample.win_lock_us = win_lock_us;
            sample.win_unlock_us = win_unlock_us;
            Ok(sample)
        }

        fn compose(
            &mut self,
            buffer: &ANativeWindowBuffer,
            frame: Option<super::FrameView<'_>>,
            decorate: impl FnOnce(&mut crate::overlay_blit::CpuBlitter, &mut [u8], (u32, u32, u32)),
        ) -> Result<CpuStageSample, String> {
            if buffer.format != WINDOW_FORMAT_RGBA_8888 || buffer.bits.is_null() {
                return Err(format!("Unexpected window format {}", buffer.format));
            }
            let win_w = u32::try_from(buffer.width).unwrap_or(0);
            let win_h = u32::try_from(buffer.height).unwrap_or(0);
            let stride = usize::try_from(buffer.stride).unwrap_or(0);
            if win_w == 0 || win_h == 0 || stride < win_w as usize {
                return Err("degenerate window buffer".into());
            }
            let stride_px = stride as u32;
            let bytes = stride
                .checked_mul(win_h as usize)
                .and_then(|n| n.checked_mul(4))
                .ok_or("window buffer size overflow")?;
            // SAFETY: NDK lock guarantees `bits` points at `height * stride` RGBA pixels for the
            // duration of the lock; we unlock only after this function returns.
            let canvas = unsafe { std::slice::from_raw_parts_mut(buffer.bits, bytes) };
            // Validate the frame against the computed dest rect before choosing to skip
            // the visible pre-clear, so a later blit cannot present skipped uncleared pixels.
            let planned = frame.map(|img| {
                let rect = present_rect((img.width, img.height), (win_w, win_h));
                (img, rect)
            });
            let decision = overlay_blit::decide_skip_visible_clear(
                self.blitter.skip_clear,
                canvas.len(),
                win_w,
                win_h,
                stride_px,
                planned,
            );
            let t_clear = Instant::now();
            overlay_blit::apply_visible_clear(
                canvas,
                win_w,
                win_h,
                stride_px,
                0x101014FF,
                decision,
            );
            let clear_us = u64::try_from(t_clear.elapsed().as_micros()).unwrap_or(u64::MAX);
            let t_blit = Instant::now();
            if let Some((img, rect)) = planned {
                self.blitter.draw(canvas, (win_w, win_h, stride_px), img, rect);
            }
            let blit_us = u64::try_from(t_blit.elapsed().as_micros()).unwrap_or(u64::MAX);
            overlay_blit::sample_skip_visible_clear(
                decision,
                clear_us,
                (win_w, win_h, stride_px),
                planned.map(|(img, _)| (img.width, img.height)).unwrap_or_default(),
                planned.map(|(_, rect)| rect),
                planned.map(|(img, _)| img.swizzle),
            );
            decorate(&mut self.blitter, canvas, (win_w, win_h, stride_px));
            Ok(CpuStageSample {
                path: "present_cpu",
                width: win_w,
                height: win_h,
                src_bytes: frame.map_or(0, |img| img.rgba.len() as u64),
                dst_bytes: bytes as u64,
                win_clear_us: clear_us,
                win_blit_us: blit_us,
                ..Default::default()
            })
        }
    }

    impl Clone for Window {
        fn clone(&self) -> Self {
            // SAFETY: `self.ptr` is a live ANativeWindow; acquiring increments its NDK refcount so
            // the clone remains valid independently of `set_surface(None)` releasing the original.
            unsafe { ANativeWindow_acquire(self.ptr.as_ptr()) };
            Self { ptr: self.ptr, blitter: self.blitter.without_scratch() }
        }
    }

    impl Drop for Window {
        fn drop(&mut self) {
            // SAFETY: `fromSurface` / `acquire` acquired exactly this reference.
            unsafe { ANativeWindow_release(self.ptr.as_ptr()) };
        }
    }
}

/// Host builds (unit tests on Windows/Linux) compile the JNI surface but cannot present.
#[cfg(not(target_os = "android"))]
pub(crate) mod native {
    use crate::bmp::RgbaImage;
    use jni::{Env, objects::JObject};

    #[derive(Clone)]
    pub(crate) struct Window;

    impl Window {
        pub(crate) fn from_surface(
            _env: &mut Env<'_>,
            _surface: &JObject<'_>,
        ) -> Result<Self, String> {
            Err("Wine present requires Android".into())
        }
        pub(super) fn present(
            &mut self,
            _frame: Option<&RgbaImage>,
            _shared: &super::Shared,
        ) -> Result<(), String> {
            Err("Wine present requires Android".into())
        }
        pub(crate) fn present_frame(
            &mut self,
            _frame: Option<super::FrameView<'_>>,
            _decorate: impl FnOnce(&mut crate::overlay_blit::CpuBlitter, &mut [u8], (u32, u32, u32)),
        ) -> Result<lunet_wl_compositor::present_cpu_stats::CpuStageSample, String> {
            Err("Window presentation requires Android".into())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lunet_pc_runtime::gamepad::XInputButton;

    #[test]
    fn pad_bits_map_to_xinput_mask() {
        assert_eq!(pad_bits_to_xinput(0), 0);
        assert_eq!(
            pad_bits_to_xinput(PAD_A) & XInputButton::A as u16,
            XInputButton::A as u16
        );
        // Start + Dpad-up must set both corresponding XInput bits.
        let combo = pad_bits_to_xinput(PAD_START | PAD_UP);
        assert_ne!(combo & XInputButton::Start as u16, 0);
        assert_ne!(combo & XInputButton::DpadUp as u16, 0);
    }

    #[test]
    fn audio_block_is_resampled_and_stereo() {
        let mut tone = AudioGen::new();
        let mut out = Vec::new();
        tone.next_block(1024, &mut out);
        assert!(!out.is_empty(), "resampler produced no samples");
        assert_eq!(out.len() % AUDIO_CHANNELS, 0, "output not frame-aligned");
    }
}
