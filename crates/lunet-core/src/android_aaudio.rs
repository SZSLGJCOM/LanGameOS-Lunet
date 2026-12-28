//! Low-latency output for the guest PCM ring through Android AAudio.
//!
//! The Linux guest `PlaySession` plays its PCM ring through a low-latency AAudio data callback
//! instead of a Kotlin `AudioTrack` pump. The callback must not block: the source is expected to
//! use `try_lock` and fill silence when it cannot read.

use std::ffi::c_void;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::ptr::NonNull;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

#[repr(C)]
struct AAudioStreamBuilder {
    _private: [u8; 0],
}
#[repr(C)]
struct AAudioStream {
    _private: [u8; 0],
}

type DataCallback = unsafe extern "C" fn(*mut AAudioStream, *mut c_void, *mut c_void, i32) -> i32;
type ErrorCallback = unsafe extern "C" fn(*mut AAudioStream, *mut c_void, i32);

const AAUDIO_OK: i32 = 0;
const AAUDIO_FORMAT_PCM_I16: i32 = 1;
const AAUDIO_PERFORMANCE_MODE_LOW_LATENCY: i32 = 12;
const AAUDIO_USAGE_GAME: i32 = 14;
const AAUDIO_CALLBACK_RESULT_CONTINUE: i32 = 0;

#[link(name = "aaudio")]
unsafe extern "C" {
    fn AAudio_createStreamBuilder(builder: *mut *mut AAudioStreamBuilder) -> i32;
    fn AAudioStreamBuilder_setFormat(builder: *mut AAudioStreamBuilder, format: i32);
    fn AAudioStreamBuilder_setChannelCount(builder: *mut AAudioStreamBuilder, channels: i32);
    fn AAudioStreamBuilder_setSampleRate(builder: *mut AAudioStreamBuilder, rate: i32);
    fn AAudioStreamBuilder_setPerformanceMode(builder: *mut AAudioStreamBuilder, mode: i32);
    fn AAudioStreamBuilder_setUsage(builder: *mut AAudioStreamBuilder, usage: i32);
    fn AAudioStreamBuilder_setDataCallback(
        builder: *mut AAudioStreamBuilder,
        callback: DataCallback,
        user: *mut c_void,
    );
    fn AAudioStreamBuilder_setErrorCallback(
        builder: *mut AAudioStreamBuilder,
        callback: ErrorCallback,
        user: *mut c_void,
    );
    fn AAudioStreamBuilder_openStream(
        builder: *mut AAudioStreamBuilder,
        stream: *mut *mut AAudioStream,
    ) -> i32;
    fn AAudioStreamBuilder_delete(builder: *mut AAudioStreamBuilder) -> i32;
    fn AAudioStream_getFramesPerBurst(stream: *mut AAudioStream) -> i32;
    fn AAudioStream_getBufferCapacityInFrames(stream: *mut AAudioStream) -> i32;
    fn AAudioStream_setBufferSizeInFrames(stream: *mut AAudioStream, num_frames: i32) -> i32;
    fn AAudioStream_requestStart(stream: *mut AAudioStream) -> i32;
    fn AAudioStream_requestPause(stream: *mut AAudioStream) -> i32;
    fn AAudioStream_requestFlush(stream: *mut AAudioStream) -> i32;
    fn AAudioStream_requestStop(stream: *mut AAudioStream) -> i32;
    fn AAudioStream_close(stream: *mut AAudioStream) -> i32;
}

type Source = Box<dyn FnMut(&mut [i16]) + Send>;

struct Callback {
    channels: usize,
    source: Source,
    disconnected: Arc<AtomicBool>,
}

unsafe extern "C" fn on_error(_stream: *mut AAudioStream, user: *mut c_void, _error: i32) {
    if user.is_null() {
        return;
    }
    // SAFETY: `user` is the `Callback` boxed by `AAudioOut::open`, alive until `Drop` closes the
    // stream; we only touch the thread-safe `disconnected` flag.
    let callback = unsafe { &*user.cast::<Callback>() };
    callback.disconnected.store(true, Ordering::Release);
}

unsafe extern "C" fn on_data(
    _stream: *mut AAudioStream,
    user: *mut c_void,
    audio: *mut c_void,
    frames: i32,
) -> i32 {
    let len = usize::try_from(frames).unwrap_or(0);
    if user.is_null() || audio.is_null() || len == 0 {
        return AAUDIO_CALLBACK_RESULT_CONTINUE;
    }
    // SAFETY: `user` is the `Callback` boxed by `AAudioOut::open`, alive until the stream is
    // closed in `Drop`; AAudio calls this from one callback thread at a time.
    let callback = unsafe { &mut *user.cast::<Callback>() };
    // SAFETY: AAudio hands an I16 buffer of `frames * channelCount` samples.
    let out =
        unsafe { std::slice::from_raw_parts_mut(audio.cast::<i16>(), len * callback.channels) };
    if catch_unwind(AssertUnwindSafe(|| (callback.source)(out))).is_err() {
        out.fill(0);
    }
    AAUDIO_CALLBACK_RESULT_CONTINUE
}

fn check(what: &str, result: i32) -> Result<(), String> {
    if result == AAUDIO_OK {
        Ok(())
    } else {
        Err(format!("AAudio {what} failed ({result})"))
    }
}

/// An open AAudio stream; stopped and closed on drop.
pub(crate) struct AAudioOut {
    stream: NonNull<AAudioStream>,
    callback: *mut Callback,
    disconnected: Arc<AtomicBool>,
}

// SAFETY: AAudio stream calls are thread-safe; the callback box is only touched by the AAudio
// callback thread until `Drop` closes the stream, after which it is freed.
unsafe impl Send for AAudioOut {}

impl AAudioOut {
    /// Opens an interleaved I16 stream; `source` fills each callback buffer.
    pub(crate) fn open(
        sample_rate: u32,
        channels: u16,
        source: impl FnMut(&mut [i16]) + Send + 'static,
    ) -> Result<Self, String> {
        let disconnected = Arc::new(AtomicBool::new(false));
        let callback = Box::into_raw(Box::new(Callback {
            channels: usize::from(channels.max(1)),
            source: Box::new(source),
            disconnected: Arc::clone(&disconnected),
        }));
        let mut builder = std::ptr::null_mut();
        // SAFETY: plain NDK builder calls on a builder this function owns and deletes; the
        // callback pointer outlives the stream (freed only after close).
        let opened = unsafe {
            let created = check(
                "createStreamBuilder",
                AAudio_createStreamBuilder(&mut builder),
            );
            created.and_then(|()| {
                AAudioStreamBuilder_setFormat(builder, AAUDIO_FORMAT_PCM_I16);
                AAudioStreamBuilder_setChannelCount(builder, i32::from(channels));
                AAudioStreamBuilder_setSampleRate(
                    builder,
                    i32::try_from(sample_rate).unwrap_or(48_000),
                );
                AAudioStreamBuilder_setPerformanceMode(
                    builder,
                    AAUDIO_PERFORMANCE_MODE_LOW_LATENCY,
                );
                AAudioStreamBuilder_setUsage(builder, AAUDIO_USAGE_GAME);
                AAudioStreamBuilder_setDataCallback(builder, on_data, callback.cast());
                AAudioStreamBuilder_setErrorCallback(builder, on_error, callback.cast());
                let mut stream = std::ptr::null_mut();
                let result = check(
                    "openStream",
                    AAudioStreamBuilder_openStream(builder, &mut stream),
                );
                AAudioStreamBuilder_delete(builder);
                result.and_then(|()| {
                    let nn = NonNull::new(stream)
                        .ok_or_else(|| "AAudio returned no stream".to_owned())?;
                    // Tune AAudio buffer size to 2 hardware bursts (low latency without 1-burst
                    // big.LITTLE underruns on both MediaTek Dimensity and Qualcomm Snapdragon).
                    let burst = AAudioStream_getFramesPerBurst(nn.as_ptr());
                    let cap = AAudioStream_getBufferCapacityInFrames(nn.as_ptr());
                    if burst > 0 && cap > 0 {
                        let target = burst.saturating_mul(2).min(cap);
                        let _ = AAudioStream_setBufferSizeInFrames(nn.as_ptr(), target);
                    }
                    Ok(nn)
                })
            })
        };
        match opened {
            Ok(stream) => Ok(Self {
                stream,
                callback,
                disconnected,
            }),
            Err(error) => {
                // SAFETY: no stream references the callback; reclaim the box.
                drop(unsafe { Box::from_raw(callback) });
                Err(error)
            }
        }
    }

    /// True after Android reports an audio route disconnect (e.g. Bluetooth/USB-C headset swap).
    pub(crate) fn is_disconnected(&self) -> bool {
        self.disconnected.load(Ordering::Acquire)
    }

    pub(crate) fn start(&self) -> Result<(), String> {
        // SAFETY: the stream is open until drop.
        check("requestStart", unsafe {
            AAudioStream_requestStart(self.stream.as_ptr())
        })
    }

    /// Pauses and drops buffered audio (used while no Surface is attached).
    pub(crate) fn pause(&self) -> Result<(), String> {
        // SAFETY: the stream is open until drop.
        unsafe {
            check(
                "requestPause",
                AAudioStream_requestPause(self.stream.as_ptr()),
            )?;
            check(
                "requestFlush",
                AAudioStream_requestFlush(self.stream.as_ptr()),
            )
        }
    }
}

impl Drop for AAudioOut {
    fn drop(&mut self) {
        // SAFETY: stop then close the owned stream; close returns after the callback thread has
        // finished, so the callback box can be freed afterwards.
        unsafe {
            AAudioStream_requestStop(self.stream.as_ptr());
            AAudioStream_close(self.stream.as_ptr());
            drop(Box::from_raw(self.callback));
        }
    }
}
