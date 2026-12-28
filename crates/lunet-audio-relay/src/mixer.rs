//! Multi-client PCM audio mixer and low-latency Unix socket server.
//!
//! Multiple guest processes (e.g. Steam CEF `AudioService` and Wine/Proton `winealsa.drv`) open
//! ALSA simultaneously, each spawning a `lunet-audio-export` process. Writing concurrently into the
//! lock-free SPSC `audio.ring` races on the single producer cursor and causes distortion or dropped
//! audio.
//!
//! Instead, each `lunet-audio-export` connects to `$LUNET_AUDIO_SOCK` (`/run/lunet/audio.sock`),
//! sends a 12-byte little-endian `LNAM` v1 format header, and streams raw `S16_LE` PCM. The host
//! [`AudioMixerServer`] mixes up to [`MAX_MIXER_STREAMS`] concurrent streams (with mono/surround
//! downmix to stereo, optional resampling, and saturating `i32` accumulation) and feeds the single
//! SPSC `audio.ring` producer paced to a low-latency watermark (~35 ms), leaving the real-time
//! AAudio callback 100% lock-free.

use std::collections::VecDeque;

use lunet_pc_runtime::audio::{LinearResampler, buffer_f32_to_i16};

use crate::{AudioError, PcmFormat, SAMPLE_BYTES};

/// Default runtime-dir socket file name (`guest /run/lunet/audio.sock`).
pub const AUDIO_SOCK_NAME: &str = "audio.sock";
/// Environment variable pointing guest `lunet-audio-export` at the host mixer socket.
pub const AUDIO_SOCK_ENV: &str = "LUNET_AUDIO_SOCK";

pub const AUDIO_RING_NAME: &str = "audio.ring";

/// Exactly one writer owns the SPSC ring. When the mixer owns it, a guest that
/// loses its socket must not attach a second producer to the same ring.
pub fn guest_audio_env(mixer_bound: bool, rate: u32) -> Vec<(String, String)> {
    let (key, name) = if mixer_bound {
        (AUDIO_SOCK_ENV, AUDIO_SOCK_NAME)
    } else {
        ("LUNET_AUDIO_RING", AUDIO_RING_NAME)
    };
    vec![
        (key.into(), format!("/run/lunet/{name}")),
        ("LUNET_AUDIO_RATE".into(), rate.to_string()),
    ]
}

/// Wire handshake magic (`LNAM`: Lunet Audio Mixer).
pub const MIXER_MAGIC: [u8; 4] = *b"LNAM";
/// Wire handshake version.
pub const MIXER_VERSION: u8 = 1;
/// Wire header size in bytes: `magic[4] + version[1] + channels[1] + reserved[2] + rate_le[4]`.
pub const MIXER_HEADER_LEN: usize = 12;

/// Maximum simultaneous guest audio streams accepted by one session mixer.
pub const MAX_MIXER_STREAMS: usize = 16;
/// Per-stream input queue depth before backpressuring the client's Unix socket.
pub const DEFAULT_STREAM_BUFFER_MS: u32 = 80;
/// Target SPSC ring fill watermark fed to AAudio (trades 1.36 s worst-case ring latency for ~35 ms).
pub const DEFAULT_TARGET_RING_MS: u32 = 35;

/// Fixed-point gain `1 / sqrt(2) * 1024 ≈ 724` for ITU-R surround/center fold-down.
const INV_SQRT2_Q10: i32 = 724;

/// Encode a 12-byte `LNAM` v1 stream handshake header.
pub fn encode_stream_header(format: PcmFormat) -> Result<[u8; MIXER_HEADER_LEN], AudioError> {
    let format = format.validate()?;
    let mut out = [0u8; MIXER_HEADER_LEN];
    out[0..4].copy_from_slice(&MIXER_MAGIC);
    out[4] = MIXER_VERSION;
    out[5] = format.channels as u8;
    out[6..8].copy_from_slice(&0u16.to_le_bytes());
    out[8..12].copy_from_slice(&format.sample_rate.to_le_bytes());
    Ok(out)
}

/// Decode and validate a 12-byte `LNAM` v1 stream handshake header.
pub fn decode_stream_header(raw: &[u8; MIXER_HEADER_LEN]) -> Option<PcmFormat> {
    if raw[0..4] != MIXER_MAGIC || raw[4] != MIXER_VERSION || raw[6] != 0 || raw[7] != 0 {
        return None;
    }
    PcmFormat {
        channels: u16::from(raw[5]),
        sample_rate: u32::from_le_bytes([raw[8], raw[9], raw[10], raw[11]]),
    }
    .validate()
    .ok()
}

/// Fold 1..=8 interleaved channels of one PCM frame into stereo `[left, right]` in `i32` headroom.
///
/// Follows standard ALSA / Windows WAVEFORMATEXTENSIBLE channel order:
/// - 1ch: Mono -> `[M, M]`
/// - 2ch: Stereo -> `[FL, FR]`
/// - 3ch: FL, FR, FC -> `[FL + 0.707*FC, FR + 0.707*FC]`
/// - 4ch: FL, FR, RL, RR -> `[FL + 0.707*RL, FR + 0.707*RR]`
/// - 5ch: FL, FR, FC, RL, RR -> `[FL + 0.707*FC + 0.707*RL, FR + 0.707*FC + 0.707*RR]`
/// - 6ch (5.1): FL, FR, FC, LFE, RL, RR
/// - 7ch/8ch (7.1): FL, FR, FC, LFE, RL, RR, SL, SR
pub fn downmix_frame_to_stereo(samples: &[i16]) -> [i32; 2] {
    let atten = |s: i16| (i32::from(s) * INV_SQRT2_Q10) >> 10;
    match samples.len() {
        0 => [0, 0],
        1 => {
            let m = i32::from(samples[0]);
            [m, m]
        }
        2 => [i32::from(samples[0]), i32::from(samples[1])],
        3 => {
            let c = atten(samples[2]);
            [i32::from(samples[0]) + c, i32::from(samples[1]) + c]
        }
        4 => [
            i32::from(samples[0]) + atten(samples[2]),
            i32::from(samples[1]) + atten(samples[3]),
        ],
        5 => {
            let c = atten(samples[2]);
            [
                i32::from(samples[0]) + c + atten(samples[3]),
                i32::from(samples[1]) + c + atten(samples[4]),
            ]
        }
        6 => {
            let c = atten(samples[2]);
            let lfe = i32::from(samples[3]) >> 1;
            [
                i32::from(samples[0]) + c + lfe + atten(samples[4]),
                i32::from(samples[1]) + c + lfe + atten(samples[5]),
            ]
        }
        7 => {
            let c = atten(samples[2]);
            let lfe = i32::from(samples[3]) >> 1;
            let rear_c = atten(samples[6]);
            [
                i32::from(samples[0]) + c + lfe + atten(samples[4]) + rear_c,
                i32::from(samples[1]) + c + lfe + atten(samples[5]) + rear_c,
            ]
        }
        _ => {
            let c = atten(samples[2]);
            let lfe = i32::from(samples[3]) >> 1;
            [
                i32::from(samples[0]) + c + lfe + atten(samples[4]) + atten(samples[6]),
                i32::from(samples[1]) + c + lfe + atten(samples[5]) + atten(samples[7]),
            ]
        }
    }
}

struct MixerStream {
    id: usize,
    input_format: PcmFormat,
    resampler: Option<LinearResampler>,
    /// Leftover bytes from an incomplete incoming frame.
    partial: Vec<u8>,
    /// Scratch buffers reused across pushes (avoids per-chunk heap churn).
    f32_in: Vec<f32>,
    f32_out: Vec<f32>,
    i16_out: Vec<i16>,
    /// Queued frames already converted to the mixer's `device` format (`i16` interleaved).
    queue: VecDeque<i16>,
    /// Closed by the remote peer; removed automatically once `queue` drains to empty.
    eof: bool,
}

impl MixerStream {
    fn new(id: usize, input_format: PcmFormat, device_rate: u32) -> Self {
        let resampler = (input_format.sample_rate != device_rate).then(|| {
            LinearResampler::new(
                input_format.sample_rate,
                device_rate,
                usize::from(input_format.channels),
            )
        });
        Self {
            id,
            input_format,
            resampler,
            partial: Vec::with_capacity(input_format.frame_bytes()),
            f32_in: Vec::new(),
            f32_out: Vec::new(),
            i16_out: Vec::new(),
            queue: VecDeque::new(),
            eof: false,
        }
    }

    fn queued_frames(&self, out_channels: usize) -> usize {
        self.queue.len() / out_channels
    }

    fn push_raw(
        &mut self,
        mut raw: &[u8],
        device_channels: u16,
        max_queued_samples: usize,
    ) -> usize {
        let in_frame_bytes = self.input_format.frame_bytes();
        let in_ch = usize::from(self.input_format.channels);
        let out_ch = usize::from(device_channels);

        // Complete only the split frame. Keep the rest of the socket read in place.
        if !self.partial.is_empty() {
            let needed = in_frame_bytes - self.partial.len();
            if raw.len() < needed {
                self.partial.extend_from_slice(raw);
                return 0;
            }
            self.partial.extend_from_slice(&raw[..needed]);
            raw = &raw[needed..];
        }
        let whole_bytes = raw.len() / in_frame_bytes * in_frame_bytes;
        let samples = self
            .partial
            .as_chunks::<SAMPLE_BYTES>()
            .0
            .iter()
            .chain(raw[..whole_bytes].as_chunks::<SAMPLE_BYTES>().0)
            .map(|&bytes| i16::from_le_bytes(bytes));

        let before = self.queue.len();
        let free_frames = (max_queued_samples - before) / out_ch;
        if self.resampler.is_none() && in_ch == out_ch {
            self.queue.extend(samples.take(free_frames * out_ch));
        } else {
            if let Some(resampler) = self.resampler.as_mut() {
                self.f32_in.clear();
                self.f32_in.extend(samples.map(|s| f32::from(s) / 32768.0));
                self.f32_out.clear();
                resampler.process(&self.f32_in, &mut self.f32_out);
                buffer_f32_to_i16(&self.f32_out, &mut self.i16_out);
            } else {
                self.i16_out.clear();
                self.i16_out.extend(samples.take(free_frames * in_ch));
            }
            Self::enqueue_converted(&self.i16_out, in_ch, out_ch, free_frames, &mut self.queue);
        }
        self.partial.clear();
        self.partial.extend_from_slice(&raw[whole_bytes..]);
        (self.queue.len() - before) / out_ch
    }

    fn enqueue_converted(
        interleaved: &[i16],
        in_ch: usize,
        out_ch: usize,
        free_frames: usize,
        queue: &mut VecDeque<i16>,
    ) {
        if in_ch == out_ch {
            queue.extend(interleaved.iter().take(free_frames * out_ch).copied());
            return;
        }
        for frame in interleaved.chunks_exact(in_ch).take(free_frames) {
            if out_ch == 2 {
                let [l, r] = downmix_frame_to_stereo(frame);
                queue.push_back(l.clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16);
                queue.push_back(r.clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16);
            } else if out_ch == 1 {
                let sum: i32 = frame.iter().map(|&s| i32::from(s)).sum();
                queue.push_back((sum / in_ch as i32) as i16);
            } else {
                for ch in 0..out_ch {
                    queue.push_back(frame.get(ch).copied().unwrap_or(0));
                }
            }
        }
    }
}

/// Pure, platform-independent multi-stream PCM mixer.
pub struct AudioMixer {
    device: PcmFormat,
    max_stream_frames: usize,
    next_id: usize,
    streams: Vec<MixerStream>,
    accum: Vec<i32>,
}

impl AudioMixer {
    pub fn new(device: PcmFormat, max_stream_buffer_ms: u32) -> Result<Self, AudioError> {
        let device = device.validate()?;
        let ms = max_stream_buffer_ms.max(10);
        let max_stream_frames = ((u64::from(device.sample_rate) * u64::from(ms)) / 1_000).max(256) as usize;
        Ok(Self {
            device,
            max_stream_frames,
            next_id: 1,
            streams: Vec::new(),
            accum: Vec::new(),
        })
    }

    pub fn device_format(&self) -> PcmFormat {
        self.device
    }

    pub fn stream_count(&self) -> usize {
        self.streams.len()
    }

    /// Register a new input stream. Returns `None` if [`MAX_MIXER_STREAMS`] is reached.
    pub fn add_stream(&mut self, input: PcmFormat) -> Result<Option<usize>, AudioError> {
        let input = input.validate()?;
        if self.streams.len() >= MAX_MIXER_STREAMS {
            return Ok(None);
        }
        let id = self.next_id;
        self.next_id = self.next_id.wrapping_add(1).max(1);
        self.streams
            .push(MixerStream::new(id, input, self.device.sample_rate));
        Ok(Some(id))
    }

    /// Mark a stream as EOF; its remaining buffered audio drains cleanly before removal.
    pub fn mark_eof(&mut self, id: usize) {
        if let Some(s) = self.streams.iter_mut().find(|s| s.id == id) {
            s.eof = true;
        }
        self.reap_finished();
    }

    /// Immediately remove a stream without draining.
    pub fn remove_stream(&mut self, id: usize) {
        self.streams.retain(|s| s.id != id);
    }

    /// Approximate free input bytes before this stream hits its bounded buffer limit.
    pub fn stream_free_input_bytes(&self, id: usize) -> usize {
        let Some(s) = self.streams.iter().find(|s| s.id == id) else {
            return 0;
        };
        let out_ch = usize::from(self.device.channels);
        let queued = s.queued_frames(out_ch);
        let free_out_frames = self.max_stream_frames.saturating_sub(queued);
        if free_out_frames == 0 {
            return 0;
        }
        let free_in_frames = (free_out_frames as u64 * u64::from(s.input_format.sample_rate))
            / u64::from(self.device.sample_rate).max(1);
        let bytes = usize::try_from(free_in_frames).unwrap_or(usize::MAX)
            .saturating_mul(s.input_format.frame_bytes());
        bytes.max(s.input_format.frame_bytes())
    }

    /// Queue raw interleaved `S16_LE` bytes from stream `id`. Returns device frames queued.
    pub fn push_pcm_bytes(&mut self, id: usize, raw: &[u8]) -> usize {
        let out_ch = self.device.channels;
        let max_samples = self.max_stream_frames * usize::from(out_ch);
        let Some(s) = self.streams.iter_mut().find(|s| s.id == id) else {
            return 0;
        };
        s.push_raw(raw, out_ch, max_samples)
    }

    /// Maximum device frames ready across all active streams.
    pub fn ready_frames(&self) -> usize {
        let out_ch = usize::from(self.device.channels);
        self.streams
            .iter()
            .map(|s| s.queued_frames(out_ch))
            .max()
            .unwrap_or(0)
    }

    /// Mix up to `max_frames` across all streams with ready PCM, appending little-endian `i16`
    /// frames into `out_bytes`. Returns the number of device frames produced (`0` if all idle).
    pub fn mix_frames(&mut self, max_frames: usize, out_bytes: &mut Vec<u8>) -> usize {
        let out_ch = usize::from(self.device.channels);
        let frames = self.ready_frames().min(max_frames);
        if frames == 0 {
            self.reap_finished();
            return 0;
        }
        let total_samples = frames * out_ch;
        out_bytes.reserve(total_samples * 2);
        // Fast path for the common single-stream case: copy directly out of the stream's ring
        // without widening/accumulating/clamping per sample.
        if self.streams.len() == 1 {
            let s = &mut self.streams[0];
            for sample in s.queue.drain(..total_samples) {
                out_bytes.extend_from_slice(&sample.to_le_bytes());
            }
            self.reap_finished();
            return frames;
        }
        self.accum.clear();
        self.accum.resize(total_samples, 0);

        for s in &mut self.streams {
            let take_frames = s.queued_frames(out_ch).min(frames);
            let take_samples = take_frames * out_ch;
            for (dst, sample) in self.accum.iter_mut().take(take_samples).zip(s.queue.drain(..take_samples)) {
                *dst += i32::from(sample);
            }
        }
        for &sum in &self.accum {
            let clamped = sum.clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16;
            out_bytes.extend_from_slice(&clamped.to_le_bytes());
        }
        self.reap_finished();
        frames
    }

    fn reap_finished(&mut self) {
        let out_ch = usize::from(self.device.channels);
        self.streams
            .retain(|s| !s.eof || s.queued_frames(out_ch) > 0);
    }
}

#[cfg(unix)]
mod unix_io {
    use std::io::{self, ErrorKind, Read, Write};
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::path::{Path, PathBuf};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::thread::{self, JoinHandle};
    use std::time::Duration;

    use lunet_ipc_ring::Producer;

    use super::*;
    use crate::GuestRelay;

    const ACTIVE_TICK: Duration = Duration::from_millis(8);
    const IDLE_TICK: Duration = Duration::from_millis(40);
    const MAX_READ_CHUNK: usize = 16 * 1024;

    struct ClientConn {
        stream: UnixStream,
        header_buf: [u8; MIXER_HEADER_LEN],
        header_len: usize,
        stream_id: Option<usize>,
    }

    /// Host-side multi-client audio mixer server listening on `/run/lunet/audio.sock`.
    ///
    /// Owns the single SPSC `Producer` for `/run/lunet/audio.ring` and paces mixed output to a
    /// low-latency watermark (~35 ms) so the AAudio callback remains 100% lock-free.
    pub struct AudioMixerServer {
        path: PathBuf,
        stop: Arc<AtomicBool>,
        handle: Option<JoinHandle<()>>,
    }

    impl AudioMixerServer {
        pub fn bind(path: &Path, device: PcmFormat, producer: Producer) -> io::Result<Self> {
            let device = device.validate().map_err(|e| {
                io::Error::new(io::ErrorKind::InvalidInput, format!("invalid audio format: {e:?}"))
            })?;
            match std::fs::remove_file(path) {
                Ok(()) => {}
                Err(e) if e.kind() == ErrorKind::NotFound => {}
                Err(e) => return Err(e),
            }
            let listener = UnixListener::bind(path)?;
            listener.set_nonblocking(true)?;
            let stop = Arc::new(AtomicBool::new(false));
            let worker_stop = Arc::clone(&stop);
            let sock_path = path.to_path_buf();
            let handle = thread::Builder::new()
                .name("lunet-audio-mix".into())
                .spawn(move || run_server(listener, device, producer, worker_stop))?;
            Ok(Self {
                path: sock_path,
                stop,
                handle: Some(handle),
            })
        }
    }

    impl Drop for AudioMixerServer {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::Release);
            if let Some(handle) = self.handle.take() {
                let _ = handle.join();
            }
            let _ = std::fs::remove_file(&self.path);
        }
    }

    fn run_server(
        listener: UnixListener,
        device: PcmFormat,
        producer: Producer,
        stop: Arc<AtomicBool>,
    ) {
        let Ok(mut mixer) = AudioMixer::new(device, DEFAULT_STREAM_BUFFER_MS) else {
            return;
        };
        let frame_bytes = device.frame_bytes();
        let target_ring_frames =
            ((u64::from(device.sample_rate) * u64::from(DEFAULT_TARGET_RING_MS)) / 1_000)
                .max(256) as usize;
        let target_ring_bytes = (target_ring_frames * frame_bytes).min(producer.capacity());

        let mut clients: Vec<ClientConn> = Vec::new();
        let mut read_buf = vec![0u8; MAX_READ_CHUNK];
        let mut mix_out = Vec::with_capacity(target_ring_bytes);

        while !stop.load(Ordering::Acquire) {
            // 1. Accept any newly connected `lunet-audio-export` clients.
            loop {
                match listener.accept() {
                    Ok((stream, _)) => {
                        if clients.len() >= MAX_MIXER_STREAMS
                            || stream.set_nonblocking(true).is_err()
                        {
                            continue;
                        }
                        clients.push(ClientConn {
                            stream,
                            header_buf: [0u8; MIXER_HEADER_LEN],
                            header_len: 0,
                            stream_id: None,
                        });
                    }
                    Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                    Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                    Err(_) => break,
                }
            }

            // 2. Read handshake headers and bounded PCM chunks from connected clients.
            let mut idx = 0;
            while idx < clients.len() {
                let mut drop_client = false;
                if clients[idx].stream_id.is_none() {
                    let client = &mut clients[idx];
                    let pos = client.header_len;
                    let want = MIXER_HEADER_LEN - pos;
                    match client.stream.read(&mut client.header_buf[pos..MIXER_HEADER_LEN]) {
                        Ok(0) => drop_client = true,
                        Ok(n) => {
                            client.header_len += n.min(want);
                            if client.header_len == MIXER_HEADER_LEN {
                                if let Some(fmt) = decode_stream_header(&client.header_buf) {
                                    match mixer.add_stream(fmt) {
                                        Ok(Some(id)) => client.stream_id = Some(id),
                                        _ => drop_client = true,
                                    }
                                } else {
                                    drop_client = true;
                                }
                            }
                        }
                        Err(e) if e.kind() == ErrorKind::WouldBlock => {}
                        Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                        Err(_) => drop_client = true,
                    }
                }
                if !drop_client
                    && let Some(id) = clients[idx].stream_id
                {
                    let free = mixer.stream_free_input_bytes(id);
                    if free > 0 {
                        let cap = free.min(read_buf.len());
                        match clients[idx].stream.read(&mut read_buf[..cap]) {
                            Ok(0) => {
                                mixer.mark_eof(id);
                                drop_client = true;
                            }
                            Ok(n) => {
                                mixer.push_pcm_bytes(id, &read_buf[..n]);
                            }
                            Err(e) if e.kind() == ErrorKind::WouldBlock => {}
                            Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                            Err(_) => {
                                mixer.mark_eof(id);
                                drop_client = true;
                            }
                        }
                    }
                }
                if drop_client {
                    clients.swap_remove(idx);
                } else {
                    idx += 1;
                }
            }

            // 3. Mix into the single SPSC ring only up to the low-latency watermark (~35 ms).
            // Never writes when all mixer streams are idle, preserving direct-ring compatibility.
            if mixer.ready_frames() > 0 {
                let used = producer.capacity().saturating_sub(producer.free());
                let budget_bytes = target_ring_bytes.saturating_sub(used);
                let budget_frames = budget_bytes / frame_bytes;
                if budget_frames > 0 {
                    mix_out.clear();
                    let mixed = mixer.mix_frames(budget_frames, &mut mix_out);
                    if mixed > 0 {
                        let _ = producer.write(&mix_out[..mixed * frame_bytes]);
                    }
                }
            }

            let wait = if clients.is_empty() && mixer.ready_frames() == 0 {
                IDLE_TICK
            } else {
                ACTIVE_TICK
            };
            thread::sleep(wait);
        }
    }

    /// Guest exporter loop targeting the host [`AudioMixerServer`] Unix socket.
    ///
    /// Reads raw interleaved `S16_LE` PCM from `input`, resamples through `relay` to the device
    /// sample rate, and writes whole frames over `stream`. Blocking socket writes provide natural
    /// backpressure from the host mixer so guest audio stays locked to real-time playback.
    pub fn export_s16le_socket(
        input: &mut impl Read,
        stream: &mut UnixStream,
        relay: &mut GuestRelay,
    ) -> io::Result<u64> {
        let device = relay.device_format();
        let header = encode_stream_header(device)
            .map_err(|e| io::Error::new(ErrorKind::InvalidInput, format!("{e:?}")))?;
        stream.write_all(&header)?;

        crate::relay_s16le(input, relay, |bytes| stream.write_all(bytes))
    }
}

#[cfg(unix)]
pub use unix_io::{AudioMixerServer, export_s16le_socket};

#[cfg(test)]
mod tests {
    use super::*;

    const STEREO_48K: PcmFormat = PcmFormat {
        sample_rate: 48_000,
        channels: 2,
    };

    fn i16s_to_le(samples: &[i16]) -> Vec<u8> {
        samples.iter().flat_map(|s| s.to_le_bytes()).collect()
    }

    fn le_to_i16s(bytes: &[u8]) -> Vec<i16> {
        let (samples, tail) = bytes.as_chunks::<2>();
        assert!(tail.is_empty(), "incomplete PCM sample");
        samples.iter().copied().map(i16::from_le_bytes).collect()
    }

    #[test]
    fn guest_audio_exposes_only_the_active_writer() {
        for (bound, key, endpoint) in [
            (true, "LUNET_AUDIO_SOCK", "/run/lunet/audio.sock"),
            (false, "LUNET_AUDIO_RING", "/run/lunet/audio.ring"),
        ] {
            let env: std::collections::HashMap<_, _> = guest_audio_env(bound, 48_000).into_iter().collect();
            assert_eq!(env.len(), 2);
            assert_eq!(env[key], endpoint);
            assert_eq!(env["LUNET_AUDIO_RATE"], "48000");
        }
    }

    #[test]
    fn header_round_trips_and_rejects_corrupt_frames() {
        let hdr = encode_stream_header(STEREO_48K).expect("encode");
        assert_eq!(decode_stream_header(&hdr), Some(STEREO_48K));

        let mut bad_magic = hdr;
        bad_magic[0] = b'X';
        assert_eq!(decode_stream_header(&bad_magic), None);

        let mut bad_ver = hdr;
        bad_ver[4] = 99;
        assert_eq!(decode_stream_header(&bad_ver), None);

        let mut bad_ch = hdr;
        bad_ch[5] = 0;
        assert_eq!(decode_stream_header(&bad_ch), None);
    }

    #[test]
    fn downmix_handles_mono_stereo_51_and_71() {
        assert_eq!(downmix_frame_to_stereo(&[1000]), [1000, 1000]);
        assert_eq!(downmix_frame_to_stereo(&[1000, -2000]), [1000, -2000]);
        // 5.1: FL=1000, FR=2000, FC=1024 (~724 each), LFE=200 (100 each), RL=1024 (724 L), RR=-1024 (-724 R)
        let dm51 = downmix_frame_to_stereo(&[1000, 2000, 1024, 200, 1024, -1024]);
        assert_eq!(dm51, [1000 + 724 + 100 + 724, 2000 + 724 + 100 - 724]);
        // 7.1 adds SL=1024 (+724 L), SR=1024 (+724 R)
        let dm71 = downmix_frame_to_stereo(&[1000, 2000, 0, 0, 0, 0, 1024, 1024]);
        assert_eq!(dm71, [1724, 2724]);
    }

    #[test]
    fn mixes_concurrent_streams_with_saturation_and_no_stall() {
        let mut mixer = AudioMixer::new(STEREO_48K, 80).expect("mixer");
        let s1 = mixer.add_stream(STEREO_48K).unwrap().unwrap();
        let s2 = mixer.add_stream(STEREO_48K).unwrap().unwrap();

        // Stream 1 has 3 frames; Stream 2 has 2 frames with large amplitudes that saturate.
        mixer.push_pcm_bytes(s1, &i16s_to_le(&[1000, -1000, 25_000, -25_000, 500, -500]));
        mixer.push_pcm_bytes(s2, &i16s_to_le(&[500, 200, 20_000, -20_000]));

        let mut out = Vec::new();
        let mixed = mixer.mix_frames(8, &mut out);
        assert_eq!(mixed, 3);
        assert_eq!(
            le_to_i16s(&out),
            vec![1500, -800, i16::MAX, i16::MIN, 500, -500]
        );
        // Idle mixer yields 0 frames (never overwrites direct-ring callers).
        out.clear();
        assert_eq!(mixer.mix_frames(8, &mut out), 0);
        assert!(out.is_empty());
    }

    #[test]
    fn mixer_preserves_frames_split_across_socket_reads() {
        let stereo = i16s_to_le(&[i16::MIN, 80, -1, i16::MAX, 42, -42]);
        for chunk_size in 1..=stereo.len() {
            let mut mixer = AudioMixer::new(STEREO_48K, 80).unwrap();
            let id = mixer.add_stream(STEREO_48K).unwrap().unwrap();
            let queued: usize = stereo
                .chunks(chunk_size)
                .map(|chunk| mixer.push_pcm_bytes(id, chunk))
                .sum();
            assert_eq!(queued, 3);
            let mut output = Vec::new();
            assert_eq!(mixer.mix_frames(3, &mut output), 3);
            assert_eq!(output, stereo, "chunk size {chunk_size}");
        }
    }

    #[test]
    fn channel_conversion_respects_device_queue_capacity() {
        let mono = PcmFormat {
            channels: 1,
            ..STEREO_48K
        };
        let mut mixer = AudioMixer::new(mono, 10).unwrap();
        let id = mixer.add_stream(STEREO_48K).unwrap().unwrap();
        let stereo = i16s_to_le(&[100, 300].repeat(481));
        assert_eq!(mixer.push_pcm_bytes(id, &stereo), 480);
        assert_eq!(mixer.stream_free_input_bytes(id), 0);
        assert_eq!(mixer.push_pcm_bytes(id, &stereo), 0);
        let mut out = Vec::new();
        assert_eq!(mixer.mix_frames(481, &mut out), 480);
        assert_eq!(le_to_i16s(&out), vec![200; 480]);
    }

    #[test]
    fn handles_partial_frames_and_mono_downmix_plus_resampling() {
        let mut mixer = AudioMixer::new(STEREO_48K, 80).expect("mixer");
        let mono_24k = PcmFormat {
            sample_rate: 24_000,
            channels: 1,
        };
        let s = mixer.add_stream(mono_24k).unwrap().unwrap();
        let bytes = i16s_to_le(&[1200; 20]);
        // Split across an odd byte boundary so partial-frame carry is exercised.
        mixer.push_pcm_bytes(s, &bytes[..11]);
        mixer.push_pcm_bytes(s, &bytes[11..]);
        let ready = mixer.ready_frames();
        assert!((38..=42).contains(&ready), "expected ~40 upsampled frames, got {ready}");

        let mut out = Vec::new();
        let mixed = mixer.mix_frames(ready, &mut out);
        assert_eq!(mixed, ready);
        let stereo = le_to_i16s(&out);
        let (frames, tail) = stereo.as_chunks::<2>();
        assert!(tail.is_empty(), "incomplete stereo frame");
        assert_eq!(frames.len(), mixed);
        for &[left, right] in frames {
            assert_eq!(left, right, "mono downmix must duplicate L/R");
            assert!((left - 1200).abs() <= 2, "got {left}");
        }
    }

    #[test]
    fn eof_stream_drains_remaining_samples_before_reap() {
        let mut mixer = AudioMixer::new(STEREO_48K, 80).expect("mixer");
        let s = mixer.add_stream(STEREO_48K).unwrap().unwrap();
        mixer.push_pcm_bytes(s, &i16s_to_le(&[42, -42, 84, -84]));
        mixer.mark_eof(s);
        assert_eq!(mixer.stream_count(), 1);

        let mut out = Vec::new();
        assert_eq!(mixer.mix_frames(1, &mut out), 1);
        assert_eq!(le_to_i16s(&out), vec![42, -42]);
        assert_eq!(mixer.stream_count(), 1);

        out.clear();
        assert_eq!(mixer.mix_frames(4, &mut out), 1);
        assert_eq!(le_to_i16s(&out), vec![84, -84]);
        assert_eq!(mixer.stream_count(), 0);
    }

    #[test]
    fn single_stream_fast_path_preserves_exact_samples() {
        let mut mixer = AudioMixer::new(STEREO_48K, 80).expect("mixer");
        let s = mixer.add_stream(STEREO_48K).unwrap().unwrap();
        let samples = [i16::MIN, i16::MAX, -12345, 23456, 0, -1];
        mixer.push_pcm_bytes(s, &i16s_to_le(&samples));

        let mut out = Vec::new();
        assert_eq!(mixer.mix_frames(3, &mut out), 3);
        assert_eq!(le_to_i16s(&out), samples.to_vec());
    }

    #[cfg(unix)]
    #[test]
    fn unix_mixer_server_mixes_two_concurrent_clients_into_ring() {
        use std::os::unix::net::UnixStream;
        use std::time::{Duration, Instant};

        use lunet_ipc_ring::RingRegion;

        let dir = std::env::temp_dir().join(format!("lunet-audio-mix-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp dir");
        let sock = dir.join(AUDIO_SOCK_NAME);

        let (producer, consumer) = RingRegion::anonymous(1 << 16).expect("ring").split();
        let server = AudioMixerServer::bind(&sock, STEREO_48K, producer).expect("bind mixer");

        let mut c1 = UnixStream::connect(&sock).expect("connect c1");
        let mut c2 = UnixStream::connect(&sock).expect("connect c2");
        let mut r1 = crate::GuestRelay::new(STEREO_48K, 48_000).unwrap();
        let mut r2 = crate::GuestRelay::new(STEREO_48K, 48_000).unwrap();

        let p1 = i16s_to_le(&[1000, -1000, 1000, -1000, 1000, -1000, 1000, -1000]);
        let p2 = i16s_to_le(&[500, 500, 500, 500, 500, 500, 500, 500]);
        let t1 = std::thread::spawn(move || export_s16le_socket(&mut p1.as_slice(), &mut c1, &mut r1));
        let t2 = std::thread::spawn(move || export_s16le_socket(&mut p2.as_slice(), &mut c2, &mut r2));
        assert_eq!(t1.join().unwrap().unwrap(), 4);
        assert_eq!(t2.join().unwrap().unwrap(), 4);

        let deadline = Instant::now() + Duration::from_secs(2);
        let mut collected = Vec::new();
        while Instant::now() < deadline {
            let avail = consumer.available();
            if avail > 0 {
                let start = collected.len();
                collected.resize(start + avail, 0);
                let got = consumer.read(&mut collected[start..]);
                collected.truncate(start + got);
            }
            if collected.len() >= 16 {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        drop(server);
        let _ = std::fs::remove_dir_all(&dir);

        let samples = le_to_i16s(&collected);
        assert!(samples.len() >= 8, "expected mixed frames, got {}", samples.len());
        // Total L energy across both streams equals 4*(1000+500)=6000 regardless of thread overlap.
        let sum_l: i64 = samples.iter().step_by(2).map(|&s| i64::from(s)).sum();
        let sum_r: i64 = samples.iter().skip(1).step_by(2).map(|&s| i64::from(s)).sum();
        assert_eq!(sum_l, 6000, "samples={samples:?}");
        assert_eq!(sum_r, -2000, "samples={samples:?}");
    }
}
