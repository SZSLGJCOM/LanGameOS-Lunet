//! The capture worker owns the active encoder, its reference chain and converted
//! frame cache. Session timing and sequence numbers outlive changes of encoder.
use super::{
    CaptureInfo, DesktopCapture, EncoderConfig, EncoderInfo, KeyFrameWatchdog, LiveVideoCounters,
    MediaFrameDatagram, QueuedFrame, SofaChannel, VideoRate, VideoStats,
    cadence::CaptureClock,
    frame_try_send,
    quality::{self, Pipeline, VideoInput, encoder_config, open_pipeline},
    startup_thread,
};
use crate::{
    bitstream::{decoder_configuration, split_access_unit},
    convert::{
        bgra_to_nv12, rgb10a2_to_nv12, rgb10a2_to_p010_bt2020_pq, rgba16f_to_nv12_bt709_tonemapped,
        rgba16f_to_p010_bt2020_pq,
    },
    host_state::{EncoderPath, VideoChange},
    win::{
        capture::{CaptureOutcome, CapturedPixelFormat},
        encoder::{CaptureSample, EncodedAccessUnit},
    },
};
use lunet_stream_protocol::{
    SofaHdrStaticMetadata, SofaHostFramePath, SofaMediaProfile, SofaVideoFrame, encode_video_frame,
};
use std::{
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::Receiver,
    },
    time::Instant,
};
use tokio::sync::mpsc;

fn convert_cpu_frame(
    capture: &mut DesktopCapture,
    config: &EncoderConfig,
    frame_buf: &mut Vec<u8>,
) -> Result<(), String> {
    let frame = capture.map_frame()?;
    let src_sz = frame.size();
    let dst_sz = (config.width as usize, config.height as usize);
    let row = |y| frame.row(y);
    match (frame.format(), config.media_profile.is_hdr()) {
        (CapturedPixelFormat::Bgra8, false) => bgra_to_nv12(row, src_sz, dst_sz, frame_buf),
        (CapturedPixelFormat::Rgba16F, true) => {
            rgba16f_to_p010_bt2020_pq(row, src_sz, dst_sz, frame_buf)
        }
        (CapturedPixelFormat::Rgba16F, false) => {
            rgba16f_to_nv12_bt709_tonemapped(row, src_sz, dst_sz, frame_buf)
        }
        (CapturedPixelFormat::Rgb10A2, true) => {
            rgb10a2_to_p010_bt2020_pq(row, src_sz, dst_sz, frame_buf)
        }
        (CapturedPixelFormat::Rgb10A2, false) => rgb10a2_to_nv12(row, src_sz, dst_sz, frame_buf),
        (CapturedPixelFormat::Bgra8, true) => {
            return Err("captured SDR BGRA desktop while P010 HDR encoder was open".to_owned());
        }
    }
    Ok(())
}

/// Only a previously converted GPU surface can carry the protocol cache flag.
fn frame_path_and_cached(used_gpu: bool, reused_surface: bool) -> (SofaHostFramePath, bool) {
    match (used_gpu, reused_surface) {
        (true, false) => (SofaHostFramePath::GpuColorConversion, false),
        (true, true) => (SofaHostFramePath::GpuColorConversionWithCache, true),
        (false, _) => (SofaHostFramePath::SystemMemoryConversion, false),
    }
}

fn default_hdr_static_metadata(profile: SofaMediaProfile) -> Option<SofaHdrStaticMetadata> {
    profile.is_hdr().then_some(SofaHdrStaticMetadata {
        max_content_light_level: 1_000,
        max_frame_average_light_level: 400,
        max_display_mastering_luminance: 1_000,
        min_display_mastering_luminance: 50,
    })
}

/// Keep Android's PTS keys unique even if an MFT emits extra samples for
/// an input. Reconfigurations replace the transform but keep this timeline.
fn video_timestamp_us(session_started: Instant, sampled_at: Instant, previous: Option<u64>) -> u64 {
    let pts = sampled_at.duration_since(session_started).as_micros() as u64;
    previous.map_or(pts, |last| pts.max(last.saturating_add(1)))
}

#[derive(Default)]
struct ConversionTime {
    total_us: u128,
    count: u128,
}

impl ConversionTime {
    fn record(&mut self, start: Instant) {
        self.total_us += start.elapsed().as_micros();
        self.count += 1;
    }
}

impl Pipeline {
    fn encode(
        &mut self,
        capture: &mut DesktopCapture,
        config: &EncoderConfig,
        repeated: bool,
        sampled_at: Instant,
        conversion: &mut ConversionTime,
    ) -> Result<(Vec<EncodedAccessUnit>, u128), String> {
        let started;
        let units = match &mut self.input {
            VideoInput::Gpu { converter, surface } => {
                let reused_surface = repeated && surface.is_some();
                if !reused_surface {
                    let converting = Instant::now();
                    let texture = capture
                        .gpu_texture()
                        .ok_or("no GPU desktop texture available")?;
                    *surface = Some(
                        converter
                            .convert(texture)
                            .map_err(|error| format!("GPU colour conversion failed: {error}"))?,
                    );
                    conversion.record(converting);
                }
                started = Instant::now();
                self.encoder
                    .encode_d3d11_texture_at(
                        surface.as_ref().expect("converted surface"),
                        self.pending_key,
                        CaptureSample {
                            sampled_at,
                            reused_surface,
                        },
                    )
                    .map_err(|error| format!("D3D11 encode submission failed: {error}"))?
            }
            VideoInput::Memory(pixels) => {
                if !repeated || pixels.is_empty() {
                    let converting = Instant::now();
                    convert_cpu_frame(capture, config, pixels)?;
                    conversion.record(converting);
                }
                started = Instant::now();
                self.encoder
                    .encode_at(pixels, self.pending_key, sampled_at)?
            }
        };
        Ok((units, started.elapsed().as_micros()))
    }
}

pub(super) struct VideoWorker<'a> {
    pub session_id: u64,
    pub session_started: Instant,
    pub stop: &'a AtomicBool,
    pub force_key: &'a AtomicBool,
    pub rate: &'a Mutex<VideoRate>,
    pub changes: Receiver<VideoChange>,
    pub shared: &'a Mutex<(Option<EncoderInfo>, Option<CaptureInfo>)>,
    pub sender: &'a mpsc::Sender<QueuedFrame>,
    pub stats: &'a mut VideoStats,
    pub live: &'a LiveVideoCounters,
}

impl VideoWorker<'_> {
    fn publish(&mut self, pipeline: &mut Pipeline, capture: &DesktopCapture) {
        self.stats.gpu_fallback_reason = pipeline.fallback.take();
        if let Ok(mut guard) = self.shared.lock() {
            *guard = (
                Some(pipeline.encoder.info().clone()),
                Some(capture.info().clone()),
            );
        }
    }

    pub fn run(
        mut self,
        mut config: EncoderConfig,
        path: EncoderPath,
        capture_device: Option<&str>,
        prefer_hdr_capture: bool,
    ) -> Result<(), String> {
        let _media_runtime = startup_thread()?;
        let mut capture = DesktopCapture::open(capture_device, prefer_hdr_capture)?;
        let mut preference = path.preference();
        let allow_gpu = path == EncoderPath::HardwareD3d11;
        let mut pipeline = open_pipeline(&capture, preference, config, allow_gpu)?;
        self.publish(&mut pipeline, &capture);
        self.stats.final_bitrate_bps = config.bitrate_bps;
        self.live
            .applied_bitrate_bps
            .store(u64::from(config.bitrate_bps), Ordering::Relaxed);
        let info = pipeline.encoder.info();
        eprintln!(
            "lunet-host: encoder {} ({}, {}, d3d11={}, hdr={}), capture {:?}",
            info.name,
            info.codec,
            if info.hardware {
                "hardware"
            } else {
                "software"
            },
            pipeline.uses_gpu(),
            config.media_profile.is_hdr(),
            capture.info()
        );
        let mut period = self.rate.lock().expect("video rate lock").period();
        let mut sequence = 0u64;
        let mut clock = CaptureClock::new(config.fps, Instant::now());
        let mut conversion = ConversionTime::default();
        let mut encode_total = 0u128;
        let mut previous_pts = None;
        let mut configuration_generation = 1;
        let mut hdr_static_metadata = default_hdr_static_metadata(config.media_profile);
        'frames: while !self.stop.load(Ordering::Relaxed) && !self.sender.is_closed() {
            if let Ok(change) = self.changes.try_recv() {
                let prepared = quality::prepare_change(
                    &change,
                    self.rate,
                    &mut capture,
                    config.quality,
                    &mut pipeline,
                    self.stats.final_bitrate_bps,
                );
                match prepared {
                    Err(error) => {
                        let _ = change.reply.send(Err(format!("主机未能切换画质：{error}")));
                    }
                    Ok((next, candidate)) => {
                        let replaced = candidate.is_some();
                        if let Some(replacement) = candidate {
                            preference = change.path.preference();
                            pipeline = replacement;
                            self.publish(&mut pipeline, &capture);
                            self.stats.adaptation_error = None;
                            clock = CaptureClock::new(next.fps, Instant::now());
                            hdr_static_metadata = default_hdr_static_metadata(next.media_profile);
                        }
                        config = next;
                        if self.stats.final_bitrate_bps != config.bitrate_bps {
                            self.stats.bitrate_updates += 1;
                        }
                        self.stats.final_bitrate_bps = config.bitrate_bps;
                        self.live
                            .applied_bitrate_bps
                            .store(u64::from(config.bitrate_bps), Ordering::Relaxed);
                        let mut current = self.rate.lock().expect("video rate lock");
                        current.commit(&change, replaced);
                        period = current.period();
                        configuration_generation = current.generation;
                        let _ = change.reply.send(Ok(()));
                    }
                }
            }
            if pipeline.key_watchdog.expired(Instant::now()) {
                // Some drivers acknowledge ForceKeyFrame but continue emitting deltas.
                // Switch to a short periodic GOP while preserving the session timeline.
                let mode = self.rate.lock().expect("video rate lock").mode;
                config = encoder_config(mode, self.stats.final_bitrate_bps, config.quality);
                let gpu = pipeline.uses_gpu();
                drop(pipeline);
                pipeline = open_pipeline(&capture, preference, config, gpu)?;
                if gpu && !pipeline.uses_gpu() && capture.has_frame() {
                    capture.stage_gpu_frame()?;
                }
                self.publish(&mut pipeline, &capture);
                let mut current = self.rate.lock().expect("video rate lock");
                current.disable_request_driven();
                configuration_generation = current.generation;
            }
            let (sampled_at, missed) = clock.wait();
            if self.stop.load(Ordering::Relaxed) || self.sender.is_closed() {
                break;
            }
            if missed != 0 {
                self.live.skipped_ticks.fetch_add(missed, Ordering::Relaxed);
            }
            // Recheck capacity on the tick, after the sender had a chance to
            // drain. Never encode a reference that cannot fit in the queue.
            if self.sender.capacity() == 0 {
                self.live.skipped_ticks.fetch_add(1, Ordering::Relaxed);
                continue;
            }
            // Take the latest desktop at the scheduled instant. Waiting inside
            // DXGI could select an older frame and hold it until this tick.
            let outcome = if pipeline.uses_gpu() {
                capture.acquire_gpu(0)?
            } else {
                capture.acquire(0)?
            };
            if self.stats.access_lost != capture.access_lost {
                self.stats.access_lost = capture.access_lost;
                self.live
                    .capture_generation
                    .store(capture.access_lost, Ordering::Relaxed);
            }
            let is_repeated = match outcome {
                CaptureOutcome::NewFrame => {
                    self.stats.captured += 1;
                    false
                }
                CaptureOutcome::Unchanged if capture.has_frame() => {
                    self.stats.repeated += 1;
                    true
                }
                CaptureOutcome::Unchanged => {
                    // No desktop frame yet: nothing to encode on this tick.
                    self.live.skipped_ticks.fetch_add(1, Ordering::Relaxed);
                    continue;
                }
            };
            let (target_bitrate, adapting) = {
                let current = self.rate.lock().expect("video rate lock");
                (current.controller.target(), current.adapting)
            };
            if adapting && target_bitrate != self.stats.final_bitrate_bps {
                match pipeline.encoder.set_bitrate(target_bitrate) {
                    Ok(()) => {
                        self.stats.bitrate_updates += 1;
                        self.stats.final_bitrate_bps = target_bitrate;
                        self.live
                            .applied_bitrate_bps
                            .store(u64::from(target_bitrate), Ordering::Relaxed);
                    }
                    Err(error) => {
                        eprintln!("lunet-host: adaptive bitrate disabled: {error}");
                        self.stats.adaptation_error = Some(error);
                        self.rate.lock().expect("video rate lock").adapting = false;
                    }
                }
            }
            pipeline.pending_key |= self.force_key.swap(false, Ordering::Relaxed);
            if pipeline.pending_key && config.gop_frames > config.fps * 4 {
                pipeline.key_watchdog.request(Instant::now());
            }
            let attempt = pipeline.encode(
                &mut capture,
                &config,
                is_repeated,
                sampled_at,
                &mut conversion,
            );
            let (units, encode_us) = match attempt {
                Err(reason) if pipeline.uses_gpu() => {
                    // Release the failed MFT before opening another hardware session.
                    // A fresh encoder always starts an independent reference chain.
                    eprintln!("lunet-host: falling back to CPU video path: {reason}");
                    drop(pipeline);
                    config.bitrate_bps = self.stats.final_bitrate_bps;
                    pipeline = open_pipeline(&capture, preference, config, false)
                        .map_err(|error| format!("reopen system-memory encoder: {error}"))?;
                    pipeline.fallback = Some(reason);
                    capture.stage_gpu_frame()?;
                    self.publish(&mut pipeline, &capture);
                    {
                        let mut current = self.rate.lock().expect("video rate lock");
                        current.generation += 1;
                        configuration_generation = current.generation;
                    }
                    pipeline.encode(&mut capture, &config, false, sampled_at, &mut conversion)?
                }
                result => result?,
            };
            if pipeline.pending_key {
                self.stats.forced_key_frames += 1;
            }
            if pipeline.uses_gpu() {
                self.stats.gpu_frames += 1;
            } else {
                self.stats.cpu_fallback_frames += 1;
            }
            encode_total += encode_us;
            self.live.encode_calls.fetch_add(1, Ordering::Relaxed);
            self.live.encode_us_total.fetch_add(
                encode_us.min(u128::from(u64::MAX)) as u64,
                Ordering::Relaxed,
            );
            for unit in units {
                let Some(access_unit) = split_access_unit(config.codec, unit.data) else {
                    continue;
                };
                self.stats.encoded += 1;
                self.live.encoded_frames.fetch_add(1, Ordering::Relaxed);
                if !access_unit.decoder_config.is_empty() {
                    pipeline.decoder_config =
                        decoder_configuration(config.codec, access_unit.decoder_config)?;
                } else if pipeline.decoder_config.is_empty()
                    && !pipeline.encoder.sequence_header().is_empty()
                {
                    pipeline.decoder_config = decoder_configuration(
                        config.codec,
                        pipeline.encoder.sequence_header().to_vec(),
                    )?;
                }
                if access_unit.key_frame {
                    if pipeline.decoder_config.is_empty() {
                        pipeline.pending_key = true;
                        self.live
                            .discarded_before_key
                            .fetch_add(1, Ordering::Relaxed);
                        continue;
                    }
                    self.stats.key_frames += 1;
                    pipeline.pending_key = false;
                    pipeline.key_watchdog = KeyFrameWatchdog::default();
                } else if pipeline.pending_key {
                    // Receivers cannot start on a delta frame.
                    self.live
                        .discarded_before_key
                        .fetch_add(1, Ordering::Relaxed);
                    continue;
                }
                sequence += 1;
                let timestamp_us = video_timestamp_us(
                    self.session_started,
                    unit.input.map_or(sampled_at, |sample| sample.sampled_at),
                    previous_pts,
                );
                previous_pts = Some(timestamp_us);
                let (host_frame_path, cached_frame) = frame_path_and_cached(
                    pipeline.uses_gpu(),
                    unit.input.is_some_and(|sample| sample.reused_surface),
                );
                let frame = SofaVideoFrame {
                    configuration_generation,
                    codec: config.codec,
                    media_profile: config.media_profile,
                    hdr_static_metadata,
                    width: config.width,
                    height: config.height,
                    timestamp_us,
                    duration_us: period.as_micros() as u64,
                    key_frame: access_unit.key_frame,
                    source_discontinuity: false,
                    cached_frame,
                    host_frame_path,
                    decoder_config: if access_unit.key_frame {
                        pipeline.decoder_config.clone()
                    } else {
                        Vec::new()
                    },
                    payload: access_unit.payload,
                };
                let payload = encode_video_frame(&frame)?;
                self.stats.bytes += payload.len() as u64;
                self.live
                    .encoded_bytes
                    .fetch_add(payload.len() as u64, Ordering::Relaxed);
                let datagram = MediaFrameDatagram {
                    channel: SofaChannel::Video,
                    key_frame: Some(frame.key_frame),
                    session_id: self.session_id,
                    sequence,
                    frame_id: sequence as u32,
                    payload,
                };
                match frame_try_send(self.sender, datagram) {
                    Ok(()) => self.stats.queued += 1,
                    Err(false) => {
                        self.stats.queue_full_dropped += 1;
                        self.live.queue_dropped.fetch_add(1, Ordering::Relaxed);
                        // The receiver will miss a reference; restart from an IDR.
                        pipeline.pending_key = true;
                    }
                    Err(true) => break 'frames,
                }
            }
        }
        let frames = (self.stats.gpu_frames + self.stats.cpu_fallback_frames).max(1) as u128;
        self.stats.convert_us_avg = (conversion.total_us / conversion.count.max(1)) as u64;
        self.stats.encode_us_avg = (encode_total / frames) as u64;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lunet_stream_protocol::SofaVideoCodec;
    use std::time::Duration;

    #[test]
    fn video_pts_keep_session_time_through_startup_and_encoder_changes() {
        let session = Instant::now();
        let first = session + Duration::from_millis(95);
        assert_eq!(video_timestamp_us(session, first, None), 95_000);
        let restarted = first + Duration::from_millis(210);
        let pts = video_timestamp_us(session, restarted, Some(95_000));
        assert_eq!(pts, 305_000);
        assert_eq!(video_timestamp_us(session, restarted, Some(pts)), 305_001);
        assert_eq!(video_timestamp_us(session, first, Some(pts)), 305_001);
    }

    #[test]
    fn gpu_and_cpu_host_frame_paths_satisfy_video_envelope_invariants() {
        let cases = [
            (
                true,
                false,
                SofaHostFramePath::GpuColorConversion,
                false,
                SofaVideoCodec::H264,
                SofaMediaProfile::sdr8_bt709_limited_420(),
            ),
            (
                true,
                true,
                SofaHostFramePath::GpuColorConversionWithCache,
                true,
                SofaVideoCodec::H265,
                SofaMediaProfile::hdr10_main10_bt2020_pq_full_420(),
            ),
            (
                false,
                false,
                SofaHostFramePath::SystemMemoryConversion,
                false,
                SofaVideoCodec::H264,
                SofaMediaProfile::sdr8_bt709_limited_420(),
            ),
            (
                false,
                true,
                SofaHostFramePath::SystemMemoryConversion,
                false,
                SofaVideoCodec::H264,
                SofaMediaProfile::sdr8_bt709_limited_420(),
            ),
        ];
        for (used_gpu, repeated, expected_path, expected_cached, codec, media_profile) in cases {
            let (host_frame_path, cached_frame) = frame_path_and_cached(used_gpu, repeated);
            assert_eq!(host_frame_path, expected_path);
            assert_eq!(cached_frame, expected_cached);
            let frame = SofaVideoFrame {
                configuration_generation: 1,
                codec,
                media_profile,
                hdr_static_metadata: default_hdr_static_metadata(media_profile),
                width: 1280,
                height: 720,
                timestamp_us: 16_666,
                duration_us: 16_666,
                key_frame: true,
                source_discontinuity: false,
                cached_frame,
                host_frame_path,
                decoder_config: vec![0, 0, 0, 1, 0x67],
                payload: vec![0, 0, 0, 1, 0x65],
            };
            let wire = encode_video_frame(&frame).expect("valid envelope pairing");
            let decoded = lunet_stream_protocol::decode_video_frame(&wire).unwrap();
            assert_eq!(decoded.host_frame_path, expected_path);
            assert_eq!(decoded.cached_frame, expected_cached);
        }

        let stats = VideoStats {
            gpu_frames: 42,
            cpu_fallback_frames: 3,
            gpu_fallback_reason: Some("test fallback".to_owned()),
            ..VideoStats::default()
        };
        let json = serde_json::to_value(&stats).unwrap();
        assert_eq!(json["gpuFrames"], 42);
        assert_eq!(json["cpuFallbackFrames"], 3);
        assert_eq!(json["gpuFallbackReason"], "test fallback");
    }
}
