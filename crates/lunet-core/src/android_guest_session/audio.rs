use super::{Shared, WorkerFailure, invalid};
use crate::android_aaudio::AAudioOut;
use lunet_audio_relay::mixer::AudioMixerServer;
use lunet_audio_relay::{DevicePump, PcmFormat};
use lunet_ipc_ring::RingRegion;
use std::path::Path;
use std::sync::Arc;

const AUDIO_RING_BYTES: usize = 1 << 18;
pub(super) const AUDIO_FORMAT: PcmFormat = PcmFormat {
    sample_rate: 48_000,
    channels: 2,
};

pub(super) fn start_mixer(
    ring_path: &Path,
    audio_sock_path: &Path,
    shared: &Shared,
) -> Result<Option<AudioMixerServer>, WorkerFailure> {
    let ring = RingRegion::create_file(ring_path, AUDIO_RING_BYTES)
        .map_err(|e| invalid(format!("audio ring: {e:?}")))?;
    let (audio_producer, audio_consumer) = ring.split();
    let pump = DevicePump::new(AUDIO_FORMAT).map_err(|e| invalid(format!("audio: {e:?}")))?;
    if let Ok(mut audio) = shared.audio.lock() {
        *audio = Some((pump, audio_consumer));
    }
    let audio_mixer = match AudioMixerServer::bind(audio_sock_path, AUDIO_FORMAT, audio_producer) {
        Ok(server) => {
            #[cfg(target_os = "android")]
            lunet_wl_compositor::android::log::info(&format!(
                "lunet-audio-mix: listening on /run/lunet/{} rate={} ch={}",
                lunet_audio_relay::mixer::AUDIO_SOCK_NAME,
                AUDIO_FORMAT.sample_rate,
                AUDIO_FORMAT.channels,
            ));
            Some(server)
        }
        Err(e) => {
            #[cfg(target_os = "android")]
            lunet_wl_compositor::android::log::warn(&format!(
                "lunet-audio-mix: bind failed ({e}); falling back to direct audio.ring"
            ));
            #[cfg(not(target_os = "android"))]
            let _ = e;
            None
        }
    };
    Ok(audio_mixer)
}

// PlaySession routes PCM through AAudio. The callback must never block on the session lock.
fn open_aaudio(shared: &Arc<Shared>) -> Result<AAudioOut, String> {
    let source = Arc::clone(shared);
    let mut scratch = Vec::<u8>::with_capacity(4096);
    AAudioOut::open(
        AUDIO_FORMAT.sample_rate,
        AUDIO_FORMAT.channels,
        move |out| {
            let filled = source.audio.try_lock().ok().and_then(|mut audio| {
                let (pump, consumer) = audio.as_mut()?;
                let need = out.len() * 2;
                if scratch.len() != need {
                    scratch.resize(need, 0);
                }
                pump.fill(consumer, &mut scratch);
                for (sample, pair) in out.iter_mut().zip(scratch.chunks_exact(2)) {
                    *sample = i16::from_le_bytes([pair[0], pair[1]]);
                }
                Some(())
            });
            if filled.is_none() {
                out.fill(0);
            }
        },
    )
}

pub(super) struct Playback {
    stream: Option<AAudioOut>,
    playing: bool,
    last_recover_ms: u64,
}

impl Playback {
    pub(super) fn open(shared: &Arc<Shared>) -> Result<Self, WorkerFailure> {
        let stream = open_aaudio(shared).map_err(|e| invalid(format!("aaudio: {e}")))?;
        Ok(Self {
            stream: Some(stream),
            playing: false,
            last_recover_ms: 0,
        })
    }

    pub(super) fn sync(&mut self, shared: &Arc<Shared>, now: u64, attached: bool) {
        let needs_reopen = self.stream.as_ref().is_none_or(AAudioOut::is_disconnected);
        if needs_reopen && now.saturating_sub(self.last_recover_ms) >= 500 {
            self.last_recover_ms = now;
            self.stream = None;
            self.playing = false;
            match open_aaudio(shared) {
                Ok(reopened) => {
                    #[cfg(target_os = "android")]
                    lunet_wl_compositor::android::log::info(
                        "lunet-aaudio: recovered stream after audio route change",
                    );
                    self.stream = Some(reopened);
                }
                Err(e) => {
                    #[cfg(target_os = "android")]
                    lunet_wl_compositor::android::log::warn(&format!(
                        "lunet-aaudio: reopen deferred ({e})"
                    ));
                    #[cfg(not(target_os = "android"))]
                    let _ = e;
                }
            }
        }
        if let Some(out) = &self.stream
            && attached != self.playing
        {
            let result = if attached { out.start() } else { out.pause() };
            if let Err(e) = result {
                shared.set_status(format!("aaudio: {e}"));
            }
            self.playing = attached;
        }
    }
}
