use super::{AndroidMediaSink, SESSION};
use crate::{
    LunetVideoIngress,
    playback_feedback::{PlaybackFeedback, PlaybackMeasurements},
    video_ingress::VideoFeedbackSnapshot,
};
use jni::{
    EnvUnowned,
    objects::{JClass, JString},
    sys::{jint, jlong, jstring},
};
use std::sync::Mutex;

/// One decoder/Surface owner. Public observations are published only through its
/// authenticated stream session; host adaptation is owned by the host.
pub(super) struct AndroidPlaybackFeedback {
    observations: Mutex<Observations>,
    publication: Mutex<Publication>,
}

#[derive(Default)]
struct Publication {
    sequence: u64,
    sent: u64,
    failures: u64,
    last_error: Option<String>,
}

#[derive(Default)]
struct Observations {
    generation: u64,
    feedback: PlaybackFeedback,
}

impl Observations {
    fn synchronize(&mut self, generation: u64) -> &mut PlaybackFeedback {
        if generation != self.generation {
            self.feedback.begin_configuration();
            self.generation = generation;
        }
        &mut self.feedback
    }
}

impl AndroidPlaybackFeedback {
    pub fn new() -> Self {
        Self {
            observations: Mutex::new(Observations::default()),
            publication: Mutex::new(Publication::default()),
        }
    }

    pub fn observe<T>(
        &self,
        video: &LunetVideoIngress,
        generation: u64,
        operation: impl FnOnce(&mut PlaybackFeedback) -> T,
    ) -> Result<Option<T>, String> {
        let mut observations = self
            .observations
            .lock()
            .map_err(|_| "Playback observations lock poisoned")?;
        let current = video
            .feedback_snapshot()
            .map_err(|error| error.to_string())?;
        let feedback = observations.synchronize(current.generation);
        if current.stats.closed || generation == 0 || generation != current.generation {
            return Ok(None);
        }
        Ok(Some(operation(feedback)))
    }

    fn snapshot(
        &self,
        video: &LunetVideoIngress,
    ) -> Result<(VideoFeedbackSnapshot, PlaybackMeasurements), String> {
        let mut observations = self
            .observations
            .lock()
            .map_err(|_| "Playback observations lock poisoned")?;
        let current = video
            .feedback_snapshot()
            .map_err(|error| error.to_string())?;
        let measurements = observations
            .synchronize(current.generation)
            .snapshot(current.cadence.frame_period());
        Ok((current, measurements))
    }

    /// Nonblocking publication on the existing bounded control channel. A busy
    /// channel keeps only diagnostics here; the next cumulative report catches up.
    pub fn publish(
        &self,
        video: &LunetVideoIngress,
        transport: &dyn lunet_stream_transport::StreamClientSession,
    ) {
        let snapshot = self.snapshot(video);
        let mut publication = self
            .publication
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let result = snapshot.and_then(|(current, measured)| {
            publication.sequence = publication.sequence.saturating_add(1);
            match crate::playback_report::playback_report(&current, &measured, publication.sequence)
            {
                Some(report) => transport
                    .send_playback_report(report)
                    .map_err(|error| error.to_string()),
                None => Ok(false),
            }
        });
        match result {
            Ok(true) => {
                publication.sent = publication.sent.saturating_add(1);
                publication.last_error = None;
            }
            Ok(false) => {}
            Err(error) => {
                publication.failures = publication.failures.saturating_add(1);
                publication.last_error = Some(error);
            }
        }
    }

    /// Decoder-output and Surface-presentation cadence (fps x100) for the streaming HUD;
    /// `None` until two usable timestamps exist.
    pub fn hud_cadence(&self, video: &LunetVideoIngress) -> (Option<u32>, Option<u32>) {
        self.snapshot(video)
            .map(|(_, measured)| {
                (
                    measured.decode_cadence.map(|cadence| cadence.fps_x100),
                    measured.present_cadence.map(|cadence| cadence.fps_x100),
                )
            })
            .unwrap_or((None, None))
    }

    pub fn close(&self) {
        self.observations
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .feedback
            .close();
    }

    pub fn close_with_reason(&self, reason: String) {
        self.observations
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .feedback
            .close_with_reason(reason);
        self.close();
    }

    pub fn details(&self, sink: &AndroidMediaSink) -> String {
        let (current, observations) = match self.snapshot(&sink.video) {
            Ok(snapshot) => snapshot,
            Err(error) => return format!("播放反馈不可用：{error}"),
        };
        let drops = {
            let stats = current.stats;
            format!(
                "队列丢帧 {} · 等待关键帧 {} · 传输失效 {} · 突发缓冲 {}",
                stats.queue_pressure_dropped_frames,
                stats.keyframe_wait_dropped_frames,
                stats.transport_loss_dropped_frames,
                stats.burst_buffered_frames
            )
        };
        let publication = self
            .publication
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        format!(
            "反馈 {} 次 · 提交 {} · 输出 {} · Surface {} · 呈现过期丢弃 {}\n{}\n解码执行/渲染耗时：未测{}",
            publication.sent,
            observations.submitted_frames,
            observations.decoded_frames,
            observations.presented_frames,
            observations.presentation_dropped_frames,
            drops,
            publication
                .last_error
                .as_ref()
                .map(|error| format!("\n反馈暂不可用（{}）：{error}", publication.failures))
                .unwrap_or_default(),
        )
    }
}

#[cfg(test)]
#[path = "android_feedback_tests.rs"]
mod tests;

fn observe(handle: jlong, generation: jlong, operation: impl FnOnce(&mut PlaybackFeedback)) {
    if let Ok(slot) = SESSION.lock()
        && let Some(session) = slot.as_ref().filter(|session| session.id == handle as u64)
    {
        let _ = session
            .sink
            .feedback
            .observe(&session.sink.video, generation as u64, operation);
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_langame_lunet_NativeBridge_recordVideoPresentationDrop(
    unowned_env: EnvUnowned<'_>,
    _: JClass<'_>,
    handle: jlong,
    generation: jlong,
    presentation_time_us: jlong,
) {
    crate::android_jni::native_entry(unowned_env, |_env| {
        observe(handle, generation, |observer| {
            observer.record_presentation_drop(presentation_time_us);
        });
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_langame_lunet_NativeBridge_recordVideoSubmitted(
    unowned_env: EnvUnowned<'_>,
    _: JClass<'_>,
    handle: jlong,
    generation: jlong,
) {
    crate::android_jni::native_entry(unowned_env, |_env| {
        observe(handle, generation, |observer| {
            observer.record_submitted();
        });
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_langame_lunet_NativeBridge_recordVideoDecoded(
    unowned_env: EnvUnowned<'_>,
    _: JClass<'_>,
    handle: jlong,
    generation: jlong,
    pts: jlong,
    width: jint,
    height: jint,
    nanos: jlong,
) {
    crate::android_jni::native_entry(unowned_env, |env| {
        let mut result = Ok(());
        observe(handle, generation, |observer| {
            result = match (
                u32::try_from(width),
                u32::try_from(height),
                u64::try_from(nanos),
            ) {
                (Ok(width), Ok(height), Ok(nanos)) => {
                    observer.record_decoded(pts, width, height, nanos)
                }
                _ => Err("Invalid decoded output observation".to_owned()),
            };
        });
        if let Err(error) = result {
            crate::android_jni::throw_state(env, error);
        }
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_langame_lunet_NativeBridge_recordVideoDecoderFault(
    unowned_env: EnvUnowned<'_>,
    _: JClass<'_>,
    handle: jlong,
    generation: jlong,
) {
    crate::android_jni::native_entry(unowned_env, |_env| {
        if let Ok(slot) = SESSION.lock()
            && let Some(session) = slot.as_ref().filter(|session| session.id == handle as u64)
        {
            let _ =
                session
                    .sink
                    .feedback
                    .observe(&session.sink.video, generation as u64, |observer| {
                        observer.record_decoder_fault()
                    });
        }
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_langame_lunet_NativeBridge_requestVideoRecovery(
    unowned_env: EnvUnowned<'_>,
    _: JClass<'_>,
    handle: jlong,
) {
    crate::android_jni::native_entry(unowned_env, |env| {
        let result = (|| {
            let slot = SESSION
                .lock()
                .map_err(|_| "Lunet session lock poisoned".to_owned())?;
            let session = slot
                .as_ref()
                .filter(|session| session.id == handle as u64)
                .ok_or_else(|| "Lunet session is closed".to_owned())?;
            let generation = session
                .sink
                .video
                .feedback_snapshot()
                .map_err(|error| error.to_string())?
                .generation;
            session
                .sink
                .feedback
                .observe(&session.sink.video, generation, |observer| {
                    observer.discard_decoder_outputs()
                })?;
            session
                .sink
                .video
                .restart_decoder()
                .map_err(|error| error.to_string())
        })();
        if let Err(error) = result {
            crate::android_jni::throw_state(env, error);
        }
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_langame_lunet_NativeBridge_gameplayFeedbackStatus(
    unowned_env: EnvUnowned<'_>,
    _: JClass<'_>,
    handle: jlong,
) -> jstring {
    crate::android_jni::native_entry(unowned_env, |env| {
        let details = SESSION
            .lock()
            .ok()
            .and_then(|slot| {
                slot.as_ref()
                    .filter(|session| session.id == handle as u64)
                    .map(|session| session.sink.feedback.details(&session.sink))
            })
            .unwrap_or_default();
        match env.new_string(details) {
            Ok(value) => JString::into_raw(value),
            Err(error) => {
                crate::android_jni::throw_state(env, error.to_string());
                std::ptr::null_mut()
            }
        }
    })
}
