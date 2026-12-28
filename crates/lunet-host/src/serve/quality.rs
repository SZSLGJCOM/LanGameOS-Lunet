//! Admission runs on a blocking control worker. Only the video thread owns
//! the streaming MFT, converter, reference chain and configuration generation.
use super::*;
use crate::host_state::{EncoderPath, VideoChange, VideoSelection};
use lunet_stream_protocol::SofaVideoMode;
use windows::Win32::Graphics::Direct3D11::{ID3D11Device, ID3D11Texture2D};

impl EncoderPath {
    pub(super) fn preference(self) -> EncoderPreference {
        match self {
            Self::HardwareD3d11 | Self::HardwareMemory => EncoderPreference::Hardware,
            Self::Software => EncoderPreference::Software,
        }
    }
}

pub(super) fn encoder_config(
    mode: SofaVideoMode,
    bitrate_bps: u32,
    quality: EncoderQuality,
) -> EncoderConfig {
    EncoderConfig {
        width: mode.width,
        height: mode.height,
        fps: u32::from(mode.fps),
        bitrate_bps,
        gop_frames: u32::from(mode.fps) * 4,
        codec: mode.codec,
        media_profile: mode.media_profile,
        quality,
    }
}

pub(super) fn install_selector(
    state: &HostState,
    options: &ServeOptions,
    device: ID3D11Device,
    display: Option<String>,
    startup_hdr: bool,
) {
    let settings = options.settings.clone();
    let parity = options.media_fec.map(MediaFecConfig::parity_percent);
    let audio = if options.audio {
        audio_media_bps(options.opus_frame_duration, parity.is_some())
    } else {
        0
    };
    state.set_video_selector(Box::new(move |host, request, running| {
        // Apply pending next-session settings only through a fresh subscription.
        let cfg = settings.session_config();
        let new_subscription = running.is_some_and(|(_, active)| active != &cfg);
        let reuse = running.filter(|_| !new_subscription);
        let codec = CodecPreference::parse(&cfg.codec)?;
        let preference = EncoderPreference::parse(&cfg.encoder)?;
        let quality = EncoderQuality::parse(&cfg.encoder_quality)?;
        let _media_runtime = startup_thread()?;
        let hdr = cfg.hdr
            && request.video_capabilities.hdr_display
            && if running.is_some() {
                startup_hdr || running.is_some_and(|(old, _)| old.video_mode.media_profile.is_hdr())
            } else {
                DesktopCapture::open(display.as_deref(), true)?
                    .info()
                    .hdr_source
            };
        let modes = host.ranked_modes(request, codec, hdr);
        if modes.is_empty() {
            return Err("主机和接收端没有共同支持的画面比例、分辨率、帧率和编码组合".to_owned());
        }
        let aggregate = host.bitrate_bps.min(request.max_bitrate_bps);
        let limit = video_ceiling(aggregate, audio, parity);
        // A pairing exchange has a finite deadline. Do not walk a receiver's
        // entire capability inventory on an unsupported adapter.
        let started = Instant::now();
        let paths: &[EncoderPreference] = match preference {
            EncoderPreference::Auto => &[EncoderPreference::Hardware, EncoderPreference::Software],
            _ => std::slice::from_ref(&preference),
        };
        for &path in paths {
            let mut failures = 0;
            let mut support = Vec::new();
            for &mode in &modes {
                if started.elapsed() >= Duration::from_secs(4) {
                    return Err("主机试编码超时，请降低分辨率或帧率".to_owned());
                }
                if let Some((old, _)) = reuse
                    && old.video_mode == mode
                {
                    return Ok(VideoSelection {
                        mode,
                        path: old.encoder_path,
                        new_subscription,
                    });
                }
                let key = (mode.codec, mode.media_profile);
                let available = match support.iter().find(|(k, _)| *k == key) {
                    Some((_, available)) => *available,
                    None => {
                        let available = !crate::win::encoder::list_encoders_for(
                            mode.codec,
                            mode.media_profile,
                            path == EncoderPreference::Hardware,
                        )
                        .is_empty();
                        support.push((key, available));
                        available
                    }
                };
                if !available {
                    continue;
                }
                let config = encoder_config(mode, limit, quality);
                match crate::win::encoder::probe_target(config, path, &device) {
                    Ok(d3d11) => {
                        let input = match (path, d3d11) {
                            (EncoderPreference::Software, _) => EncoderPath::Software,
                            (_, true) => EncoderPath::HardwareD3d11,
                            (_, false) => EncoderPath::HardwareMemory,
                        };
                        return Ok(VideoSelection {
                            mode,
                            path: input,
                            new_subscription,
                        });
                    }
                    Err(error) => {
                        failures += 1;
                        eprintln!(
                            "lunet-host: target {}x{}@{} {} {path:?} rejected: {error}",
                            mode.width,
                            mode.height,
                            mode.fps,
                            mode.codec.label()
                        );
                        if failures >= 8 {
                            break;
                        }
                    }
                }
            }
        }
        Err("主机无法以协商的档位输出可解码关键帧，请调整编码格式或分辨率".to_owned())
    }));
}

pub(super) struct VideoRate {
    pub mode: SofaVideoMode,
    pub controller: BitrateController,
    pub adapting: bool,
    pub generation: u64,
    audio_bps: u32,
    parity: Option<u8>,
    request_driven: bool,
}

impl VideoRate {
    pub fn new(
        mode: SofaVideoMode,
        ceiling: u32,
        audio_bps: u32,
        parity: Option<u8>,
        initial: NetworkSample,
        session_id: Option<u64>,
    ) -> Self {
        let mut controller = BitrateController::new(ceiling, initial, session_id);
        controller.set_video_mode(mode);
        if parity.is_some() {
            controller.start_fec_window(mode.fps);
        }
        Self {
            mode,
            controller,
            adapting: true,
            generation: 1,
            audio_bps,
            parity,
            request_driven: session_id.is_some(),
        }
    }

    pub fn stream_config(
        &self,
        mode: SofaVideoMode,
        bitrate: u32,
        quality: EncoderQuality,
    ) -> EncoderConfig {
        let mut config = encoder_config(mode, bitrate, quality);
        // A periodic desktop IDR can be over 1 MiB. Its reliable ACK stalls
        // sampling even on a lossless LAN. Feedback peers request a refresh
        // on reference loss. Keep a finite backstop, and retain the normal
        // four-second GOP for probes and peers without playback feedback.
        if self.request_driven {
            config.gop_frames = (config.fps * 600).min(u16::MAX.into());
        }
        config
    }

    pub fn disable_request_driven(&mut self) {
        self.request_driven = false;
        self.generation += 1;
    }

    pub fn period(&self) -> Duration {
        Duration::from_micros(1_000_000 / u64::from(self.mode.fps.max(1)))
    }

    pub fn budget(&self, aggregate: u32) -> u32 {
        video_ceiling(aggregate, self.audio_bps, self.parity)
    }

    pub fn commit(&mut self, change: &VideoChange, replaced: bool) {
        self.mode = change.mode;
        self.controller
            .reconfigure(self.budget(change.aggregate_bps));
        self.controller.set_video_mode(change.mode);
        if self.parity.is_some() {
            self.controller.start_fec_window(change.mode.fps);
        }
        if replaced {
            self.generation += 1;
            self.adapting = true;
        }
    }
}

pub(super) struct Pipeline {
    pub encoder: VideoEncoder,
    pub input: VideoInput,
    pub fallback: Option<String>,
    pub decoder_config: Vec<u8>,
    pub pending_key: bool,
    pub key_watchdog: KeyFrameWatchdog,
}

/// The converted frame belongs to its encoder. Replacing the pipeline invalidates
/// the cache even if DXGI has no new desktop image for the next sampling tick.
pub(super) enum VideoInput {
    Gpu {
        converter: GpuColorConverter,
        surface: Option<ID3D11Texture2D>,
    },
    Memory(Vec<u8>),
}

impl Pipeline {
    pub fn uses_gpu(&self) -> bool {
        matches!(self.input, VideoInput::Gpu { .. })
    }
}

pub(super) fn open_pipeline(
    capture: &DesktopCapture,
    preference: EncoderPreference,
    config: EncoderConfig,
    allow_gpu: bool,
) -> Result<Pipeline, String> {
    let mut encoder =
        VideoEncoder::open_with_d3d11(preference, config, allow_gpu.then(|| capture.device()))?;
    let mut fallback = None;
    let input = if encoder.info().d3d11_input {
        match GpuColorConverter::new(
            capture.device(),
            capture.context(),
            config.width,
            config.height,
            config.media_profile.is_hdr(),
            config.fps,
            config.quality,
        ) {
            Ok(converter) => VideoInput::Gpu {
                converter,
                surface: None,
            },
            Err(error) => {
                fallback = Some(format!("D3D11 VideoProcessor unavailable: {error}"));
                drop(encoder);
                encoder = VideoEncoder::open(preference, config)
                    .map_err(|error| format!("open system-memory encoder: {error}"))?;
                VideoInput::Memory(Vec::new())
            }
        }
    } else {
        fallback = Some(if encoder.info().hardware && !allow_gpu {
            "system-memory input selected during probe or fallback".to_owned()
        } else if encoder.info().hardware {
            "hardware encoder MFT does not accept D3D11 input".to_owned()
        } else {
            "software encoder requires system-memory input".to_owned()
        });
        VideoInput::Memory(Vec::new())
    };
    Ok(Pipeline {
        encoder,
        input,
        fallback,
        decoder_config: Vec::new(),
        pending_key: true,
        key_watchdog: KeyFrameWatchdog::default(),
    })
}

/// Build against the same DXGI owner. Failed changes do not retire its working
/// encoder. A rate-only change keeps the existing reference frames when supported.
pub(super) fn prepare_change(
    change: &VideoChange,
    rate: &Mutex<VideoRate>,
    capture: &mut DesktopCapture,
    quality: EncoderQuality,
    pipeline: &mut Pipeline,
    applied: u32,
) -> Result<(EncoderConfig, Option<Pipeline>), String> {
    if Instant::now() >= change.deadline {
        return Err("视频切档请求已过期".to_owned());
    }
    let (same_mode, config) = {
        let current = rate.lock().expect("video rate lock");
        let ceiling = current.budget(change.aggregate_bps);
        let mut target = current.controller.target_for_ceiling(ceiling);
        if current.parity.is_some() {
            target = target.min(BitrateController::initial_fec_target(change.mode.fps));
        }
        (
            current.mode == change.mode,
            current.stream_config(change.mode, target, quality),
        )
    };
    if same_mode
        && (config.bitrate_bps == applied
            || pipeline.encoder.set_bitrate(config.bitrate_bps).is_ok())
    {
        return Ok((config, None));
    }
    // CPU capture can hold an older GPU texture and vice versa. Read back once
    // on a GPU -> CPU transition and keep CPU capture until a new session.
    let allow_gpu = pipeline.uses_gpu() && change.path == EncoderPath::HardwareD3d11;
    let candidate = open_pipeline(capture, change.path.preference(), config, allow_gpu)?;
    if pipeline.uses_gpu() && !candidate.uses_gpu() && capture.has_frame() {
        capture.stage_gpu_frame()?;
        // A readback failure must leave the working pipeline and its mode active.
        drop(capture.map_frame()?);
    }
    if Instant::now() >= change.deadline {
        return Err("主机准备新编码器超时，已保留原档位".to_owned());
    }
    Ok((config, Some(candidate)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use lunet_stream_protocol::{SofaMediaProfile, SofaVideoCodec};

    fn request(mode: SofaVideoMode, aggregate_bps: u32) -> VideoChange {
        VideoChange {
            path: EncoderPath::HardwareD3d11,
            mode,
            aggregate_bps,
            deadline: Instant::now() + Duration::from_secs(4),
            reply: std::sync::mpsc::sync_channel(1).0,
        }
    }

    fn full_hd() -> SofaVideoMode {
        SofaVideoMode {
            width: 1920,
            height: 1080,
            fps: 60,
            codec: SofaVideoCodec::H264,
            media_profile: SofaMediaProfile::sdr8_bt709_limited_420(),
        }
    }

    #[test]
    fn only_feedback_sessions_use_long_gops_and_failed_recovery_stays_disabled() {
        let mode = full_hd();
        let bitrate = 40_000_000;
        let make = |session| {
            VideoRate::new(
                mode,
                bitrate,
                0,
                Some(20),
                NetworkSample::default(),
                session,
            )
        };
        let config = |rate: &VideoRate| rate.stream_config(mode, bitrate, EncoderQuality::Latency);
        assert_eq!(config(&make(None)).gop_frames, 240);
        let mut rate = make(Some(4));
        assert!(config(&rate).gop_frames > 60 * 60);
        rate.disable_request_driven();
        assert_eq!(rate.generation, 2);
        rate.commit(&request(mode, bitrate), false);
        assert_eq!(config(&rate).gop_frames, 240);
    }

    #[test]
    fn fec_sessions_reserve_peak_space_at_startup_and_on_mode_changes() {
        let mode = SofaVideoMode {
            width: 2560,
            height: 1440,
            ..full_hd()
        };
        let ceiling = 124_224_000;
        let make =
            |parity| VideoRate::new(mode, ceiling, 0, parity, NetworkSample::default(), Some(4));
        let mut rate = make(Some(20));
        assert_eq!(rate.controller.ceiling(), ceiling);
        assert_eq!(rate.controller.target(), 62_914_560);
        assert_eq!(make(None).controller.target(), ceiling);
        rate.commit(
            &request(SofaVideoMode { fps: 30, ..mode }, 150_000_000),
            true,
        );
        assert_eq!(rate.controller.target(), 31_457_280);
        rate.commit(&request(mode, 12_000_000), true);
        assert_eq!(rate.controller.target(), 10_000_000);
    }

    #[test]
    fn frame_size_feedback_handles_lossless_stalls_without_chasing_one_scene_cut() {
        let mut rate = VideoRate::new(
            full_hd(),
            124_224_000,
            0,
            Some(20),
            NetworkSample::default(),
            None,
        );
        let initial = rate.controller.target();
        let mut network = NetworkSample::default();
        let mut tick = |first, second| {
            rate.controller.observe_delta(first);
            rate.controller.observe_delta(second);
            network.sent_packets += 8000;
            rate.controller.observe(network, None, Instant::now());
            rate.controller.target()
        };
        for _ in 0..8 {
            assert_eq!(tick(2048, 1024), initial);
        }
        let raised = tick(300_000, 120_000);
        assert!(raised > initial);
        assert_eq!(tick(165_000, 175_000), raised);
        let reduced = tick(265_000, 270_000);
        assert!(reduced < raised);
        assert_eq!(tick(2048, 1024), reduced);
        assert_eq!(rate.controller.reduction_reason(), Some("fec-frame-size"));
    }

    #[test]
    fn changing_limits_reserves_audio_and_fec_without_resetting_decoder_or_congestion() {
        let audio = audio_media_bps(OpusFrameDuration::Millis5, true);
        let mut rate = VideoRate::new(
            full_hd(),
            32_557_333,
            audio,
            Some(20),
            NetworkSample::default(),
            None,
        );
        rate.commit(&request(full_hd(), 24_000_000), false);
        assert_eq!(rate.controller.ceiling(), 19_224_000);
        assert_eq!(rate.controller.target(), 19_224_000);
        assert_eq!(rate.generation, 1);
        let loss = NetworkSample {
            sent_packets: 1000,
            lost_packets: 30,
            ..Default::default()
        };
        assert_eq!(
            rate.controller.observe(loss, None, Instant::now()),
            Some(15_379_200)
        );
        let fast = SofaVideoMode {
            fps: 120,
            ..full_hd()
        };
        rate.commit(&request(fast, 40_000_000), true);
        assert_eq!(rate.controller.ceiling(), 32_557_333);
        assert_eq!(rate.controller.target(), 15_379_200);
        assert_eq!(rate.period(), Duration::from_micros(8333));
        assert_eq!(rate.generation, 2);
        assert_eq!(rate.mode, fast);
    }

    // This probes the real adapter and a second MFT while the previous encoder
    // is still open. No desktop frame is acquired and no media leaves the process.
    #[test]
    #[ignore = "requires a Windows desktop and concurrent H.264/AV1 D3D11 encoders"]
    fn live_hardware_path_can_prepare_1440p_before_retiring_1080p() {
        use crate::win::encoder::probe_target;
        let _runtime = startup_thread().unwrap();
        let mut capture = DesktopCapture::open(None, false).unwrap();
        let quality = EncoderQuality::Balanced;
        let hardware = EncoderPreference::Hardware;
        let config = encoder_config(full_hd(), 19_224_000, quality);
        assert!(probe_target(config, hardware, capture.device()).unwrap());
        let mut original = open_pipeline(&capture, hardware, config, true).unwrap();
        assert!(original.uses_gpu());
        let rate = Mutex::new(VideoRate::new(
            full_hd(),
            config.bitrate_bps,
            audio_media_bps(OpusFrameDuration::Millis5, true),
            Some(20),
            NetworkSample::default(),
            None,
        ));
        let next = SofaVideoMode {
            width: 2560,
            height: 1440,
            codec: SofaVideoCodec::Av1,
            ..full_hd()
        };
        assert!(
            probe_target(
                encoder_config(next, 32_557_333, quality),
                hardware,
                capture.device()
            )
            .unwrap()
        );
        let change = request(next, 40_000_000);
        let (candidate, replacement) = prepare_change(
            &change,
            &rate,
            &mut capture,
            quality,
            &mut original,
            config.bitrate_bps,
        )
        .unwrap();
        assert_eq!(candidate.bitrate_bps, 32_557_333);
        assert!(replacement.unwrap().uses_gpu());
        // Preparing a new pipeline cannot mutate the published mode, or retire
        // the old encoder in case the control request is cancelled.
        assert_eq!(rate.lock().unwrap().mode, full_hd());
        original.encoder.set_bitrate(12_000_000).unwrap();
    }
}
