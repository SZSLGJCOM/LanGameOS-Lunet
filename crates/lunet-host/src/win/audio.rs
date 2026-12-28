//! WASAPI shared-mode loopback capture of the default render endpoint, converted by the audio
//! engine to 48 kHz stereo float and encoded as negotiated Opus packets on a wall-clock cadence
//! with silence padding when nothing plays. Lunet-owned.

use std::{
    collections::VecDeque,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use lunet_stream_protocol::{
    AudioChannels, AudioMediaTimestamp, EncodedOpusPacket, OpusFrameDuration, OpusPacketTiming,
};
use windows::{
    Win32::{
        Media::Audio::{
            AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_SHAREMODE_SHARED,
            AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM, AUDCLNT_STREAMFLAGS_LOOPBACK,
            AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, IAudioCaptureClient, IAudioClient,
            IAudioRenderClient, IMMDeviceEnumerator, MMDeviceEnumerator, WAVEFORMATEX,
            WAVEFORMATEXTENSIBLE, WAVEFORMATEXTENSIBLE_0, eConsole, eRender,
        },
        System::Com::{CLSCTX_ALL, CoCreateInstance, CoTaskMemFree},
    },
    core::GUID,
};

use super::opus::NativeOpusEncoder;

const SAMPLE_RATE: u32 = 48_000;
const CHANNELS: usize = 2;
/// Legacy packet duration when short Opus frames were not negotiated.
pub const DEFAULT_OPUS_FRAME_DURATION: OpusFrameDuration = OpusFrameDuration::Millis20;
const MAX_BUFFERED_SAMPLES: usize = SAMPLE_RATE as usize / 5; // 200 ms per channel
const WAVE_FORMAT_EXTENSIBLE: u16 = 0xFFFE;
const KSDATAFORMAT_SUBTYPE_IEEE_FLOAT: GUID =
    GUID::from_u128(0x00000003_0000_0010_8000_00aa00389b71);

/// Number of PCM samples per channel for `frame_duration` at 48 kHz.
pub const fn opus_frame_samples(frame_duration: OpusFrameDuration) -> usize {
    frame_duration.samples_per_channel() as usize
}

/// Parses a frame duration token (`"2.5ms"`, `"5ms"`, `"10ms"`, `"20ms"`, or bare milliseconds)
/// into an [`OpusFrameDuration`].
pub fn parse_opus_frame_duration(value: &str) -> Result<OpusFrameDuration, String> {
    let normalized = value.trim().to_ascii_lowercase();
    let trimmed = normalized.strip_suffix("ms").unwrap_or(&normalized).trim();
    match trimmed {
        "2.5" => Ok(OpusFrameDuration::Millis2_5),
        "5" => Ok(OpusFrameDuration::Millis5),
        "10" => Ok(OpusFrameDuration::Millis10),
        "20" => Ok(OpusFrameDuration::Millis20),
        _ => Err(format!(
            "unsupported Opus frame duration {value:?} (expected 2.5ms, 5ms, 10ms, or 20ms)"
        )),
    }
}

const fn poll_sleep_duration(frame_duration: OpusFrameDuration) -> Duration {
    match frame_duration {
        OpusFrameDuration::Millis2_5 | OpusFrameDuration::Millis5 => Duration::from_millis(1),
        OpusFrameDuration::Millis10 => Duration::from_millis(2),
        OpusFrameDuration::Millis20 => Duration::from_millis(5),
    }
}

#[derive(Clone, Debug, Default, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AudioStats {
    pub frame_duration_us: u64,
    pub skipped_packets: u64,
    pub queue_full_dropped: u64,
    pub packets: u64,
    pub captured_frames: u64,
    pub padded_frames: u64,
    pub dropped_frames: u64,
}

struct Loopback {
    client: IAudioClient,
    capture: IAudioCaptureClient,
}

impl Loopback {
    fn open() -> Result<Self, String> {
        let enumerator: IMMDeviceEnumerator =
            unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }
                .map_err(|error| format!("MMDeviceEnumerator: {error}"))?;
        let device = unsafe { enumerator.GetDefaultAudioEndpoint(eRender, eConsole) }
            .map_err(|error| format!("default render endpoint: {error}"))?;
        let client: IAudioClient = unsafe { device.Activate(CLSCTX_ALL, None) }
            .map_err(|error| format!("IAudioClient: {error}"))?;
        let format = WAVEFORMATEXTENSIBLE {
            Format: WAVEFORMATEX {
                wFormatTag: WAVE_FORMAT_EXTENSIBLE,
                nChannels: CHANNELS as u16,
                nSamplesPerSec: SAMPLE_RATE,
                nAvgBytesPerSec: SAMPLE_RATE * (CHANNELS as u32) * 4,
                nBlockAlign: (CHANNELS as u16) * 4,
                wBitsPerSample: 32,
                cbSize: 22,
            },
            Samples: WAVEFORMATEXTENSIBLE_0 {
                wValidBitsPerSample: 32,
            },
            dwChannelMask: 0x3,
            SubFormat: KSDATAFORMAT_SUBTYPE_IEEE_FLOAT,
        };
        unsafe {
            client.Initialize(
                AUDCLNT_SHAREMODE_SHARED,
                AUDCLNT_STREAMFLAGS_LOOPBACK
                    | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM
                    | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY,
                1_000_000,
                0,
                (&raw const format).cast::<WAVEFORMATEX>(),
                None,
            )
        }
        .map_err(|error| format!("IAudioClient::Initialize(loopback): {error}"))?;
        let capture: IAudioCaptureClient = unsafe { client.GetService() }
            .map_err(|error| format!("IAudioCaptureClient: {error}"))?;
        unsafe { client.Start() }.map_err(|error| format!("IAudioClient::Start: {error}"))?;
        Ok(Self { client, capture })
    }

    fn drain(&self, buffer: &mut VecDeque<f32>, stats: &mut AudioStats) -> Result<(), String> {
        loop {
            let pending = unsafe { self.capture.GetNextPacketSize() }
                .map_err(|error| format!("GetNextPacketSize: {error}"))?;
            if pending == 0 {
                return Ok(());
            }
            let mut data = std::ptr::null_mut();
            let mut frames = 0u32;
            let mut flags = 0u32;
            unsafe {
                self.capture
                    .GetBuffer(&mut data, &mut frames, &mut flags, None, None)
            }
            .map_err(|error| format!("GetBuffer: {error}"))?;
            let count = frames as usize * CHANNELS;
            if flags & (AUDCLNT_BUFFERFLAGS_SILENT.0 as u32) != 0 || data.is_null() {
                buffer.extend(std::iter::repeat_n(0.0, count));
            } else {
                let samples = unsafe { std::slice::from_raw_parts(data.cast::<f32>(), count) };
                buffer.extend(samples.iter().copied());
            }
            unsafe { self.capture.ReleaseBuffer(frames) }
                .map_err(|error| format!("ReleaseBuffer: {error}"))?;
            stats.captured_frames += u64::from(frames);
            let excess = buffer.len().saturating_sub(MAX_BUFFERED_SAMPLES * CHANNELS);
            if excess > 0 {
                buffer.drain(..excess);
                stats.dropped_frames += (excess / CHANNELS) as u64;
            }
        }
    }
}

impl Drop for Loopback {
    fn drop(&mut self) {
        let _ = unsafe { self.client.Stop() };
    }
}

/// Renders digital silence on the default endpoint until `stop` is set, so the shared-mode
/// engine keeps producing loopback packets even when no application is playing. Inaudible.
pub fn render_silence(stop: Arc<AtomicBool>) -> Result<u64, String> {
    let enumerator: IMMDeviceEnumerator =
        unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }
            .map_err(|error| format!("MMDeviceEnumerator: {error}"))?;
    let device = unsafe { enumerator.GetDefaultAudioEndpoint(eRender, eConsole) }
        .map_err(|error| format!("default render endpoint: {error}"))?;
    let client: IAudioClient = unsafe { device.Activate(CLSCTX_ALL, None) }
        .map_err(|error| format!("IAudioClient: {error}"))?;
    let mix = unsafe { client.GetMixFormat() }.map_err(|error| format!("GetMixFormat: {error}"))?;
    let initialized =
        unsafe { client.Initialize(AUDCLNT_SHAREMODE_SHARED, 0, 1_000_000, 0, mix, None) };
    unsafe { CoTaskMemFree(Some(mix.cast())) };
    initialized.map_err(|error| format!("IAudioClient::Initialize(render): {error}"))?;
    let render: IAudioRenderClient =
        unsafe { client.GetService() }.map_err(|error| format!("IAudioRenderClient: {error}"))?;
    let capacity = unsafe { client.GetBufferSize() }.map_err(|error| error.to_string())?;
    unsafe { client.Start() }.map_err(|error| format!("render Start: {error}"))?;
    let mut rendered = 0u64;
    let result = (|| {
        while !stop.load(Ordering::Relaxed) {
            let padding = unsafe { client.GetCurrentPadding() }.map_err(|e| e.to_string())?;
            let available = capacity.saturating_sub(padding);
            if available > 0 {
                unsafe { render.GetBuffer(available) }.map_err(|e| e.to_string())?;
                unsafe { render.ReleaseBuffer(available, AUDCLNT_BUFFERFLAGS_SILENT.0 as u32) }
                    .map_err(|e| e.to_string())?;
                rendered += u64::from(available);
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        Ok(rendered)
    })();
    let _ = unsafe { client.Stop() };
    result
}

/// Keep a stalled capture worker from replaying old audio or padding seconds of silence
/// on resume. Leave an explicit sequence and timestamp gap for the receiver.
fn skip_stale_audio(
    due: u64,
    max_pending: u64,
    timing: &mut OpusPacketTiming,
    buffer: &mut VecDeque<f32>,
    stats: &mut AudioStats,
) {
    let skip = due.saturating_sub(timing.sequence - 1 + max_pending);
    if skip == 0 {
        return;
    }
    let samples = u64::from(timing.frame_duration.samples_per_channel());
    timing.sequence += skip;
    timing.timestamp.media_time_us += skip * timing.frame_duration.duration_us();
    timing.timestamp.sample_index += skip * samples;
    stats.skipped_packets += skip;
    let keep = (max_pending * samples) as usize * CHANNELS;
    let excess = buffer.len().saturating_sub(keep);
    buffer.drain(..excess);
    stats.dropped_frames += (excess / CHANNELS) as u64;
}

/// Presentation time shares the video epoch, but packet cadence and sample
/// indices start when WASAPI starts. Setup time never becomes silence to send.
struct OpusCaptureClock {
    capture_started: Instant,
    timing: OpusPacketTiming,
}

impl OpusCaptureClock {
    fn new(
        session_started: Instant,
        capture_started: Instant,
        frame_duration: OpusFrameDuration,
    ) -> Self {
        Self {
            capture_started,
            timing: OpusPacketTiming {
                sequence: 1,
                timestamp: AudioMediaTimestamp {
                    media_time_us: capture_started.duration_since(session_started).as_micros()
                        as u64,
                    sample_index: 0,
                },
                channels: AudioChannels::Stereo,
                frame_duration,
            },
        }
    }

    fn due(&self, now: Instant) -> u64 {
        now.duration_since(self.capture_started).as_micros() as u64
            / self.timing.frame_duration.duration_us()
    }
}

/// Runs until `stop` is set or `deliver` returns false using `frame_duration` to size each Opus
/// packet at 48 kHz. Must run on a COM-initialized thread.
pub fn run_loopback_opus_with_frame_duration(
    bitrate_bps: u32,
    frame_duration: OpusFrameDuration,
    max_pending: usize,
    session_started: Instant,
    stop: Arc<AtomicBool>,
    mut deliver: impl FnMut(EncodedOpusPacket) -> Result<bool, String>,
) -> Result<AudioStats, String> {
    let mut encoder = NativeOpusEncoder::new(CHANNELS as u8, bitrate_bps, 5)
        .map_err(|error| error.to_string())?;
    let frame_samples = opus_frame_samples(frame_duration);
    let poll_sleep = poll_sleep_duration(frame_duration);
    let mut stats = AudioStats {
        frame_duration_us: frame_duration.duration_us(),
        ..AudioStats::default()
    };
    let mut buffer = VecDeque::with_capacity(MAX_BUFFERED_SAMPLES * CHANNELS);
    let mut frame = vec![0f32; frame_samples * CHANNELS];
    let mut packet = [0u8; 4000];
    let loopback = Loopback::open()?;
    let mut clock = OpusCaptureClock::new(session_started, Instant::now(), frame_duration);
    while !stop.load(Ordering::Relaxed) {
        loopback.drain(&mut buffer, &mut stats)?;
        let due = clock.due(Instant::now());
        skip_stale_audio(
            due,
            max_pending as u64,
            &mut clock.timing,
            &mut buffer,
            &mut stats,
        );
        while clock.timing.sequence <= due {
            let available = buffer.len().min(frame.len());
            for (slot, sample) in frame.iter_mut().zip(buffer.drain(..available)) {
                *slot = sample;
            }
            frame[available..].fill(0.0);
            stats.padded_frames += ((frame.len() - available) / CHANNELS) as u64;
            let length = encoder
                .encode_float(&frame, frame_duration.samples_per_channel(), &mut packet)
                .map_err(|error| error.to_string())?;
            stats.packets += 1;
            if !deliver(EncodedOpusPacket {
                timing: clock.timing,
                payload: packet[..length].to_vec(),
            })? {
                return Ok(stats);
            }
            clock.timing = clock.timing.next();
        }
        std::thread::sleep(poll_sleep);
    }
    Ok(stats)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::win::opus::NativeOpusDecoder;
    use lunet_stream_protocol::{decode_opus_audio_payload, encode_opus_audio_payload};

    #[test]
    fn delayed_capture_uses_session_pts_without_sending_startup_silence() {
        let session = Instant::now();
        let capture = session + Duration::from_micros(86_321);
        let clock = OpusCaptureClock::new(session, capture, OpusFrameDuration::Millis5);
        assert_eq!(clock.due(capture), 0);
        assert_eq!(clock.due(capture + Duration::from_micros(4_999)), 0);
        assert_eq!(clock.due(capture + Duration::from_millis(5)), 1);
        let first = clock.timing;
        assert_eq!(first.sequence, 1);
        assert_eq!(first.timestamp.sample_index, 0);
        assert_eq!(first.timestamp.media_time_us, 86_321);
        let second = first.next();
        assert_eq!(second.timestamp.media_time_us, 91_321);
        assert_eq!(second.timestamp.sample_index, 240);
        assert!(first.is_followed_by(second));
        let wire = encode_opus_audio_payload(&EncodedOpusPacket {
            timing: first,
            payload: vec![0xf8, 0xff, 0xfe],
        })
        .unwrap();
        assert_eq!(decode_opus_audio_payload(&wire).unwrap().timing, first);
    }

    #[test]
    fn late_capture_preserves_newest_samples_and_marks_the_gap() {
        let mut timing = OpusPacketTiming {
            sequence: 1,
            timestamp: AudioMediaTimestamp {
                media_time_us: 0,
                sample_index: 0,
            },
            channels: AudioChannels::Stereo,
            frame_duration: OpusFrameDuration::Millis5,
        };
        let mut buffer = (0..4800).map(|n| n as f32).collect();
        let mut stats = AudioStats::default();
        skip_stale_audio(10, 6, &mut timing, &mut buffer, &mut stats);
        assert_eq!(timing.sequence, 5);
        assert_eq!(timing.timestamp.media_time_us, 20_000);
        assert_eq!(timing.timestamp.sample_index, 960);
        assert_eq!(stats.skipped_packets, 4);
        assert_eq!(stats.dropped_frames, 960);
        assert_eq!(buffer.front(), Some(&1920.0));
        skip_stale_audio(10, 6, &mut timing, &mut buffer, &mut stats);
        assert_eq!(timing.sequence, 5);
    }

    #[test]
    fn default_opus_frame_duration_stays_20ms_960_samples() {
        assert_eq!(DEFAULT_OPUS_FRAME_DURATION, OpusFrameDuration::Millis20);
        assert_eq!(opus_frame_samples(DEFAULT_OPUS_FRAME_DURATION), 960);
        assert_eq!(poll_sleep_duration(DEFAULT_OPUS_FRAME_DURATION), Duration::from_millis(5));
    }

    #[test]
    fn opus_frame_duration_sample_counts_and_parser() {
        assert_eq!(opus_frame_samples(OpusFrameDuration::Millis2_5), 120);
        assert_eq!(opus_frame_samples(OpusFrameDuration::Millis5), 240);
        assert_eq!(opus_frame_samples(OpusFrameDuration::Millis10), 480);
        assert_eq!(opus_frame_samples(OpusFrameDuration::Millis20), 960);

        assert_eq!(parse_opus_frame_duration("2.5ms"), Ok(OpusFrameDuration::Millis2_5));
        assert_eq!(parse_opus_frame_duration("5ms"), Ok(OpusFrameDuration::Millis5));
        assert_eq!(parse_opus_frame_duration("10ms"), Ok(OpusFrameDuration::Millis10));
        assert_eq!(parse_opus_frame_duration("20ms"), Ok(OpusFrameDuration::Millis20));
        assert_eq!(parse_opus_frame_duration(" 10 MS "), Ok(OpusFrameDuration::Millis10));
        assert_eq!(parse_opus_frame_duration("5"), Ok(OpusFrameDuration::Millis5));
        assert!(parse_opus_frame_duration("15ms").is_err());
        assert!(parse_opus_frame_duration("40ms").is_err());
        assert!(parse_opus_frame_duration("").is_err());
    }

    #[test]
    fn opus_encodes_and_decodes_5ms_10ms_and_20ms_frames() {
        for (duration, expected_samples) in [
            (OpusFrameDuration::Millis5, 240usize),
            (OpusFrameDuration::Millis10, 480usize),
            (OpusFrameDuration::Millis20, 960usize),
        ] {
            assert_eq!(opus_frame_samples(duration), expected_samples);
            let mut encoder = NativeOpusEncoder::new(CHANNELS as u8, 128_000, 5).unwrap();
            let mut decoder = NativeOpusDecoder::new(CHANNELS as u8).unwrap();
            let mut packet_buf = [0u8; 4000];
            let mut decoded_pcm = Vec::new();
            let mut timing = OpusPacketTiming {
                sequence: 1,
                timestamp: AudioMediaTimestamp {
                    media_time_us: 0,
                    sample_index: 0,
                },
                channels: AudioChannels::Stereo,
                frame_duration: duration,
            };
            let mut prev_timing: Option<OpusPacketTiming> = None;
            for frame_idx in 0..4usize {
                let pcm: Vec<f32> = (0..expected_samples * CHANNELS)
                    .map(|idx| {
                        let sample_idx = frame_idx * expected_samples + idx / CHANNELS;
                        let t = sample_idx as f32 / SAMPLE_RATE as f32;
                        (t * 440.0 * std::f32::consts::TAU).sin() * 0.4
                    })
                    .collect();
                let len = encoder
                    .encode_float(&pcm, duration.samples_per_channel(), &mut packet_buf)
                    .unwrap();
                assert!(len > 0 && len <= packet_buf.len());
                let wire = encode_opus_audio_payload(&EncodedOpusPacket {
                    timing,
                    payload: packet_buf[..len].to_vec(),
                })
                .unwrap();
                let parsed = decode_opus_audio_payload(&wire).unwrap();
                assert_eq!(parsed.timing, timing);
                if let Some(prev) = prev_timing {
                    assert!(prev.is_followed_by(parsed.timing));
                }
                let decoded_samples = decoder
                    .decode_float(&parsed.payload, &mut decoded_pcm)
                    .unwrap();
                assert_eq!(decoded_samples, expected_samples);
                prev_timing = Some(timing);
                timing = timing.next();
            }
        }
    }
}
