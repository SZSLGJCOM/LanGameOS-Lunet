//! Media Foundation video encoder supporting H.264, H.265 (HEVC 8-bit SDR & 10-bit P010 HDR10),
//! and AV1, with two paths:
//! * hardware: the first `MFT_ENUM_FLAG_HARDWARE` encoder MFT (vendor NVENC/AMF/QSV behind
//!   Media Foundation; asynchronous, event driven);
//! * software: synchronous MFT (`MFT_ENUM_FLAG_SYNCMFT`, available for H.264/HEVC).
//!
//! Both input paths share the MFT clock and associate each output with its original capture.

use std::{
    collections::VecDeque,
    mem::ManuallyDrop,
    ptr::null_mut,
    slice,
    time::{Duration, Instant},
};

use crate::bitstream::{decoder_configuration, has_parameter_sets, split_access_unit};
use lunet_stream_protocol::{SofaMediaProfile, SofaVideoCodec};
use windows::{
    Win32::{
        Foundation::{S_OK, VARIANT_BOOL},
        Graphics::{
            Direct3D11::{
                D3D11_BIND_RENDER_TARGET, D3D11_SUBRESOURCE_DATA, D3D11_TEXTURE2D_DESC,
                ID3D11Device, ID3D11Texture2D,
            },
            Dxgi::Common::{DXGI_FORMAT_NV12, DXGI_FORMAT_P010, DXGI_SAMPLE_DESC},
        },
        Media::MediaFoundation::{
            CODECAPI_AVEncCommonMeanBitRate, CODECAPI_AVEncCommonQualityVsSpeed,
            CODECAPI_AVEncCommonRateControlMode, CODECAPI_AVEncH264CABACEnable,
            CODECAPI_AVEncMPVDefaultBPictureCount, CODECAPI_AVEncMPVGOPSize,
            CODECAPI_AVEncVideoForceKeyFrame, CODECAPI_AVLowLatencyMode, ICodecAPI, IMF2DBuffer,
            IMFActivate, IMFAttributes, IMFDXGIDeviceManager, IMFMediaBuffer,
            IMFMediaEventGenerator, IMFMediaType, IMFSample, IMFShutdown, IMFTransform,
            METransformHaveOutput, METransformNeedInput, MF_E_NO_EVENTS_AVAILABLE,
            MF_E_NOTACCEPTING, MF_E_TRANSFORM_NEED_MORE_INPUT, MF_E_TRANSFORM_STREAM_CHANGE,
            MF_EVENT_FLAG_NO_WAIT, MF_MT_AVG_BITRATE, MF_MT_FRAME_RATE, MF_MT_FRAME_SIZE,
            MF_MT_INTERLACE_MODE, MF_MT_MAJOR_TYPE, MF_MT_MPEG_SEQUENCE_HEADER,
            MF_MT_MPEG2_PROFILE, MF_MT_SUBTYPE, MF_MT_TRANSFER_FUNCTION, MF_MT_VIDEO_NOMINAL_RANGE,
            MF_MT_VIDEO_PRIMARIES, MF_MT_YUV_MATRIX, MF_SA_D3D11_AWARE, MF_TRANSFORM_ASYNC,
            MF_TRANSFORM_ASYNC_UNLOCK, MF_VERSION, MFCreateDXGIDeviceManager,
            MFCreateDXGISurfaceBuffer, MFCreateMediaType, MFCreateMemoryBuffer, MFCreateSample,
            MFMediaType_Video, MFNominalRange_0_255, MFNominalRange_16_235, MFSTARTUP_FULL,
            MFShutdown, MFStartup, MFT_CATEGORY_VIDEO_ENCODER, MFT_ENUM_FLAG,
            MFT_ENUM_FLAG_HARDWARE, MFT_ENUM_FLAG_SORTANDFILTER, MFT_ENUM_FLAG_SYNCMFT,
            MFT_FRIENDLY_NAME_Attribute, MFT_MESSAGE_COMMAND_FLUSH,
            MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, MFT_MESSAGE_NOTIFY_END_OF_STREAM,
            MFT_MESSAGE_NOTIFY_END_STREAMING, MFT_MESSAGE_NOTIFY_START_OF_STREAM,
            MFT_MESSAGE_SET_D3D_MANAGER, MFT_OUTPUT_DATA_BUFFER,
            MFT_OUTPUT_STREAM_CAN_PROVIDE_SAMPLES, MFT_OUTPUT_STREAM_PROVIDES_SAMPLES,
            MFT_REGISTER_TYPE_INFO, MFTEnumEx, MFVideoFormat_H264, MFVideoFormat_HEVC,
            MFVideoFormat_NV12, MFVideoFormat_P010, MFVideoInterlace_Progressive,
            MFVideoPrimaries_BT709, MFVideoPrimaries_BT2020, MFVideoTransFunc_709,
            MFVideoTransFunc_2084, MFVideoTransferMatrix_BT709, MFVideoTransferMatrix_BT2020_10,
            eAVEncCommonRateControlMode_CBR, eAVEncH264VProfile_High,
        },
        System::{
            Com::{COINIT_MULTITHREADED, CoInitializeEx, CoTaskMemFree, CoUninitialize},
            Variant::{VARIANT, VT_BOOL},
        },
    },
    core::{GUID, HRESULT, Interface, PWSTR},
};

/// Standard Media Foundation FOURCC subtype GUID for AV1 (`'AV01'` = `0x31305641`,
/// base GUID `xxxxxxxx-0000-0010-8000-00AA00389B71` from Windows `mfapi.h`).
const MF_VIDEO_FORMAT_AV1: GUID = GUID::from_values(
    0x3130_5641,
    0x0000,
    0x0010,
    [0x80, 0x00, 0x00, 0xAA, 0x00, 0x38, 0x9B, 0x71],
);

/// `eAVEncH265VProfile_Main_420_8` and `eAVEncH265VProfile_Main_420_10` from `codecapi.h`.
const HEVC_PROFILE_MAIN_420_8: u32 = 1;
const HEVC_PROFILE_MAIN_420_10: u32 = 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EncoderPreference {
    Auto,
    Hardware,
    Software,
}

impl EncoderPreference {
    pub fn parse(value: &str) -> Result<Self, String> {
        match value {
            "auto" => Ok(Self::Auto),
            "hardware" => Ok(Self::Hardware),
            "software" => Ok(Self::Software),
            other => Err(format!(
                "unknown encoder {other:?} (auto|hardware|software)"
            )),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum EncoderQuality {
    Latency,
    #[default]
    Balanced,
    Quality,
}

impl EncoderQuality {
    pub fn parse(raw: &str) -> Result<Self, String> {
        match raw {
            "latency" => Ok(Self::Latency),
            "balanced" => Ok(Self::Balanced),
            "quality" => Ok(Self::Quality),
            _ => Err(format!(
                "unknown encoder quality {raw:?} (latency|balanced|quality)"
            )),
        }
    }

    /// AVEncCommonQualityVsSpeed is independent of the CBR target. These fall into
    /// the low, medium and high complexity bands of the Windows H.264 encoder.
    fn quality_vs_speed(self) -> u32 {
        match self {
            Self::Latency => 0,
            Self::Balanced => 50,
            Self::Quality => 80,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct EncoderConfig {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub bitrate_bps: u32,
    pub gop_frames: u32,
    pub codec: SofaVideoCodec,
    pub media_profile: SofaMediaProfile,
    pub quality: EncoderQuality,
}

impl EncoderConfig {
    fn frame_bytes(self) -> u32 {
        let pixels = self.width * self.height;
        if self.media_profile.is_hdr() {
            pixels * 3 // P010
        } else {
            pixels * 3 / 2 // NV12, multiply before integer division
        }
    }

    /// Neutral gray NV12 or P010. Both encoder checks start with the same plane layout.
    pub(crate) fn neutral_frame(self) -> Vec<u8> {
        let mut frame = vec![128; self.frame_bytes() as usize];
        if self.media_profile.is_hdr() {
            let (words, _) = frame.as_chunks_mut::<2>();
            words.fill((512u16 << 6).to_le_bytes());
        }
        frame
    }
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EncoderInfo {
    pub name: String,
    pub hardware: bool,
    pub asynchronous: bool,
    #[serde(default)]
    pub d3d11_input: bool,
    pub codec: String,
    #[serde(default)]
    pub requested_quality: Option<EncoderQuality>,
    /// Driver readback after both media types are set. Some MFTs quantize the
    /// request or do not support readback even when SetValue returns S_OK.
    #[serde(default)]
    pub quality_vs_speed: Option<u32>,
    /// DXGI's PQ YCbCr output is studio range. These observations distinguish the
    /// converter and MFT requests from the protocol's full-range HDR profile.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub range_warnings: Vec<String>,
    /// ICodecAPI settings that were confirmed with S_OK.
    pub applied: Vec<String>,
    /// ICodecAPI settings the encoder did not accept (best effort).
    pub not_applied: Vec<String>,
    /// Candidates tried before this one and why they were skipped.
    pub skipped: Vec<String>,
}

pub struct EncodedAccessUnit {
    pub data: Vec<u8>,
    pub input: Option<CaptureSample>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CaptureSample {
    pub sampled_at: Instant,
    pub reused_surface: bool,
}

/// An MFT can return an earlier input or several pictures in one call. Its
/// nominal 100 ns clock is only a lookup key, never the session's media clock.
/// Each new transform gets its own history, including after a GPU fallback.
#[derive(Default)]
struct PendingInputs {
    pending: VecDeque<(i64, CaptureSample)>,
}

impl PendingInputs {
    fn submit(&mut self, sample_time: i64, input: CaptureSample) {
        if self.pending.len() == super::gpu_convert::OUTPUT_POOL_SIZE {
            self.pending.pop_front();
        }
        self.pending.push_back((sample_time, input));
    }

    fn take(&mut self, sample_time: Option<i64>) -> Option<CaptureSample> {
        // Low-latency encoders are configured for no B frames. If the driver
        // omits or rewrites sample times, consume the oldest pending input.
        // A later exact match retires inputs the transform skipped.
        let index = sample_time
            .and_then(|pts| self.pending.iter().position(|&(key, _)| key == pts))
            .unwrap_or(0);
        self.pending.drain(..index);
        self.pending.pop_front().map(|(_, input)| input)
    }
}

/// Own exactly one MF reference and (unless the thread uses a different
/// apartment) one COM initialization. Drop on the calling thread after the MFT.
#[must_use]
pub struct MediaRuntime {
    owns_com: bool,
    _thread_bound: std::marker::PhantomData<*mut ()>,
}

impl Drop for MediaRuntime {
    fn drop(&mut self) {
        unsafe {
            if let Err(error) = MFShutdown() {
                eprintln!("lunet-host: MFShutdown: {error}");
            }
            if self.owns_com {
                CoUninitialize();
            }
        }
    }
}

pub fn startup_thread() -> Result<MediaRuntime, String> {
    let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
    if hr.is_err() && hr != windows::Win32::Foundation::RPC_E_CHANGED_MODE {
        hr.ok()
            .map_err(|error| format!("CoInitializeEx: {error}"))?;
    }
    // Both S_OK and S_FALSE increment COM's per-thread reference count.
    let owns_com = hr.is_ok();
    if let Err(error) = unsafe { MFStartup(MF_VERSION, MFSTARTUP_FULL) } {
        if owns_com {
            unsafe { CoUninitialize() };
        }
        return Err(format!("MFStartup: {error}"));
    }
    Ok(MediaRuntime {
        owns_com,
        _thread_bound: std::marker::PhantomData,
    })
}

pub struct VideoEncoder {
    activation: IMFActivate,
    transform: IMFTransform,
    events: Option<IMFMediaEventGenerator>,
    codec_api: Option<ICodecAPI>,
    _dxgi_manager: Option<IMFDXGIDeviceManager>,
    info: EncoderInfo,
    config: EncoderConfig,
    input_credits: u32,
    provides_samples: bool,
    output_buffer_size: u32,
    sequence_header: Vec<u8>,
    frame_index: i64,
    inputs: PendingInputs,
    outstanding_surfaces: usize,
}

impl Drop for VideoEncoder {
    fn drop(&mut self) {
        unsafe {
            let _ = self
                .transform
                .ProcessMessage(MFT_MESSAGE_NOTIFY_END_OF_STREAM, 0);
            let _ = self.transform.ProcessMessage(MFT_MESSAGE_COMMAND_FLUSH, 0);
            let _ = self
                .transform
                .ProcessMessage(MFT_MESSAGE_NOTIFY_END_STREAMING, 0);
        }
        if let Ok(shutdown) = self.transform.cast::<IMFShutdown>() {
            let _ = unsafe { shutdown.Shutdown() };
        }
        let _ = unsafe { self.activation.ShutdownObject() };
    }
}

fn input_subtype(profile: SofaMediaProfile) -> GUID {
    if profile.is_hdr() {
        MFVideoFormat_P010
    } else {
        MFVideoFormat_NV12
    }
}

fn output_subtype(codec: SofaVideoCodec) -> Result<GUID, String> {
    match codec {
        SofaVideoCodec::H264 => Ok(MFVideoFormat_H264),
        SofaVideoCodec::H265 => Ok(MFVideoFormat_HEVC),
        SofaVideoCodec::Av1 => Ok(MF_VIDEO_FORMAT_AV1),
        SofaVideoCodec::Pyrowave => Err("Pyrowave is not a Media Foundation codec".to_owned()),
    }
}

/// Lists encoder MFT names for `codec` / `profile` on `hardware` or software path.
pub fn list_encoders_for(
    codec: SofaVideoCodec,
    profile: SofaMediaProfile,
    hardware: bool,
) -> Vec<String> {
    enumerate(codec, profile, hardware)
        .map(|activations| activations.iter().map(friendly_name).collect())
        .unwrap_or_default()
}

/// Verify the negotiated mode on the capture adapter before admitting a subscriber.
/// The calling thread has already started MF. No desktop pixels enter the probe.
/// Returns true for a verified D3D11 input path and false for system-memory input.
/// Preserve that path when opening the live encoder, including GPU fallbacks.
pub fn probe_target(
    config: EncoderConfig,
    preference: EncoderPreference,
    device: &ID3D11Device,
) -> Result<bool, String> {
    let mut encoder = VideoEncoder::open_with_d3d11(preference, config, Some(device))?;
    // Reuse the immutable input while waiting for an asynchronous encoder to yield an IDR.
    let frame = config.neutral_frame();
    if !encoder.info.d3d11_input {
        return encoder.probe_first_key(&frame, None).map(|()| false);
    }
    let gpu = probe_texture(config, device, &frame)
        .and_then(|texture| encoder.probe_first_key(&frame, Some(&texture)));
    let Err(gpu_error) = gpu else { return Ok(true) };
    // The streaming loop also reopens system-memory input on surface failures.
    // Close the hardware session first for adapters with a small encoder quota.
    drop(encoder);
    VideoEncoder::open(preference, config)
        .and_then(|mut cpu| cpu.probe_first_key(&frame, None))
        .map(|()| false)
        .map_err(|memory_error| format!("D3D11: {gpu_error}; system memory: {memory_error}"))
}

fn probe_texture(
    config: EncoderConfig,
    device: &ID3D11Device,
    frame: &[u8],
) -> Result<ID3D11Texture2D, String> {
    let hdr = config.media_profile.is_hdr();
    let desc = D3D11_TEXTURE2D_DESC {
        Width: config.width,
        Height: config.height,
        MipLevels: 1,
        ArraySize: 1,
        Format: if hdr {
            DXGI_FORMAT_P010
        } else {
            DXGI_FORMAT_NV12
        },
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        BindFlags: D3D11_BIND_RENDER_TARGET.0 as u32,
        ..Default::default()
    };
    let data = D3D11_SUBRESOURCE_DATA {
        pSysMem: frame.as_ptr().cast(),
        SysMemPitch: config.width * if hdr { 2 } else { 1 },
        SysMemSlicePitch: config.frame_bytes(),
    };
    let mut texture = None;
    unsafe { device.CreateTexture2D(&desc, Some(&raw const data), Some(&mut texture)) }
        .map_err(|error| format!("CreateTexture2D(probe): {error}"))?;
    texture.ok_or_else(|| "CreateTexture2D(probe) returned no texture".to_owned())
}

fn usable_key_frame(codec: SofaVideoCodec, bytes: Vec<u8>, sequence_header: &[u8]) -> bool {
    let Some(unit) = split_access_unit(codec, bytes) else {
        return false;
    };
    if !unit.key_frame {
        return false;
    }
    let header = if unit.decoder_config.is_empty() {
        sequence_header.to_vec()
    } else {
        unit.decoder_config
    };
    has_parameter_sets(codec, &header) && decoder_configuration(codec, header).is_ok()
}

impl VideoEncoder {
    fn probe_first_key(
        &mut self,
        frame: &[u8],
        texture: Option<&ID3D11Texture2D>,
    ) -> Result<(), String> {
        for _ in 0..super::gpu_convert::OUTPUT_POOL_SIZE {
            let units = match texture {
                Some(texture) => self.encode_d3d11_texture(texture, false)?,
                None => self.encode(frame, false)?,
            };
            if units
                .into_iter()
                .any(|unit| usable_key_frame(self.config.codec, unit.data, self.sequence_header()))
            {
                return Ok(());
            }
        }
        Err(format!(
            "{} encoder did not produce a decodable key frame at {}x{}@{}",
            self.config.codec.label(),
            self.config.width,
            self.config.height,
            self.config.fps
        ))
    }

    /// Tries the preferred path(s) in order; `Auto` is hardware first, then software.
    pub fn open(preference: EncoderPreference, config: EncoderConfig) -> Result<Self, String> {
        Self::open_with_d3d11(preference, config, None)
    }

    /// Tries the preferred path(s) in order; when `d3d11_device` is supplied and a hardware MFT
    /// advertises `MF_SA_D3D11_AWARE`, binds an `IMFDXGIDeviceManager` for zero-readback D3D11
    /// surface input, cleanly falling back to system-memory mode when unsupported or rejected.
    pub fn open_with_d3d11(
        preference: EncoderPreference,
        config: EncoderConfig,
        d3d11_device: Option<&ID3D11Device>,
    ) -> Result<Self, String> {
        config.media_profile.validate_for_codec(config.codec)?;
        if config.media_profile.is_yuv444()
            || config.width < 2
            || config.height < 2
            || !config.width.is_multiple_of(2)
            || !config.height.is_multiple_of(2)
            || config
                .width
                .checked_mul(config.height)
                .and_then(|pixels| pixels.checked_mul(3))
                .is_none()
        {
            return Err("NV12/P010 input requires valid even 4:2:0 dimensions".to_owned());
        }
        let mut failures = Vec::new();
        // Try every D3D11-capable hardware transform before settling for a
        // system-memory path. The first enumerated MFT may be on a different GPU.
        let paths = d3d11_device
            .into_iter()
            .map(|device| (true, Some(device)))
            .chain([(true, None), (false, None)]);
        for (hardware, device_for_mft) in paths {
            if (hardware && preference == EncoderPreference::Software)
                || (!hardware && preference == EncoderPreference::Hardware)
            {
                continue;
            }
            let activations = match enumerate(config.codec, config.media_profile, hardware) {
                Ok(activations) => activations,
                Err(error) => {
                    failures.push(format!("{} enumeration: {error}", label(hardware)));
                    continue;
                }
            };
            for activation in activations {
                let name = friendly_name(&activation);
                match Self::configure(activation, name.clone(), hardware, config, device_for_mft) {
                    Ok(mut encoder) => {
                        if hardware && d3d11_device.is_some() && device_for_mft.is_none() {
                            encoder.info.not_applied.push("d3d11Input".to_owned());
                        }
                        encoder.info.skipped = failures;
                        return Ok(encoder);
                    }
                    Err(error) if device_for_mft.is_some() => {
                        failures.push(format!("{name} (D3D11): {error}"));
                    }
                    Err(error) => failures.push(format!("{name}: {error}")),
                }
            }
        }
        Err(format!(
            "no usable {} encoder: {}",
            config.codec.label(),
            failures.join("; ")
        ))
    }

    fn configure(
        activation: IMFActivate,
        name: String,
        hardware: bool,
        config: EncoderConfig,
        d3d11_device: Option<&ID3D11Device>,
    ) -> Result<Self, String> {
        let transform = unsafe { activation.ActivateObject::<IMFTransform>() }
            .map_err(|error| format!("ActivateObject: {error}"))?;
        let mut encoder = Self {
            activation,
            transform,
            events: None,
            codec_api: None,
            _dxgi_manager: None,
            info: EncoderInfo {
                name,
                hardware,
                asynchronous: false,
                d3d11_input: false,
                codec: config.codec.label().to_owned(),
                requested_quality: Some(config.quality),
                quality_vs_speed: None,
                range_warnings: Vec::new(),
                applied: Vec::new(),
                not_applied: Vec::new(),
                skipped: Vec::new(),
            },
            config,
            input_credits: 0,
            provides_samples: false,
            output_buffer_size: 0,
            sequence_header: Vec::new(),
            frame_index: 0,
            inputs: PendingInputs::default(),
            outstanding_surfaces: 0,
        };
        encoder.info.asynchronous = unlock_async_transform(&encoder.transform)?;
        if encoder.info.asynchronous {
            encoder.events = Some(
                encoder
                    .transform
                    .cast::<IMFMediaEventGenerator>()
                    .map_err(|error| format!("IMFMediaEventGenerator: {error}"))?,
            );
        }
        if hardware && let Some(device) = d3d11_device {
            encoder._dxgi_manager = Some(bind_d3d11_manager(&encoder.transform, device)?);
            encoder.info.d3d11_input = true;
            encoder.info.applied.push("d3d11Input".to_owned());
            if config.media_profile.is_hdr() {
                encoder.info.range_warnings.push(
                    "D3D11 PQ conversion uses studio range; full-range HDR output is unverified"
                        .to_owned(),
                );
            }
        }
        encoder.codec_api = encoder.transform.cast::<ICodecAPI>().ok();
        encoder.apply_codec_settings();

        let output_type = create_output_type(&config)?;
        if let Err(error) = unsafe { encoder.transform.SetOutputType(0, &output_type, 0) } {
            if !config.media_profile.is_hdr() {
                return Err(format!("SetOutputType: {error}"));
            }
            let fallback = create_output_type(&config)?;
            unsafe {
                fallback
                    .SetUINT32(&MF_MT_VIDEO_NOMINAL_RANGE, MFNominalRange_16_235.0 as u32)
                    .and_then(|_| encoder.transform.SetOutputType(0, &fallback, 0))
            }
            .map_err(|fallback| format!("SetOutputType: {error}; fallback: {fallback}"))?;
            encoder
                .info
                .range_warnings
                .push("HDR encoder output rejected full range; using studio range".to_owned());
        }
        let input_type = create_input_type(&config)?;
        if let Err(error) = unsafe { encoder.transform.SetInputType(0, &input_type, 0) } {
            if !config.media_profile.is_hdr() {
                return Err(format!("SetInputType: {error}"));
            }
            let fallback = create_input_type(&config)?;
            unsafe {
                fallback
                    .SetUINT32(&MF_MT_VIDEO_NOMINAL_RANGE, MFNominalRange_16_235.0 as u32)
                    .and_then(|_| encoder.transform.SetInputType(0, &fallback, 0))
            }
            .map_err(|fallback| format!("SetInputType: {error}; fallback: {fallback}"))?;
            encoder
                .info
                .range_warnings
                .push("HDR encoder input rejected full range; using studio range".to_owned());
        }

        encoder.refresh_output_type()?;
        encoder.info.quality_vs_speed = encoder.codec_api.as_ref().and_then(|api| {
            let value = unsafe { api.GetValue(&CODECAPI_AVEncCommonQualityVsSpeed) }.ok()?;
            u32::try_from(&value).ok()
        });
        unsafe {
            encoder
                .transform
                .ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)
                .and_then(|_| {
                    encoder
                        .transform
                        .ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)
                })
        }
        .map_err(|error| format!("begin streaming: {error}"))?;
        Ok(encoder)
    }

    pub fn info(&self) -> &EncoderInfo {
        &self.info
    }

    /// Apply a live target rate on this encoder's owning thread. Unsupported runtime
    /// control is reported to the caller; it must not claim adaptation was applied.
    pub fn set_bitrate(&mut self, bitrate_bps: u32) -> Result<(), String> {
        let applied = bitrate_bps > 0
            && self.codec_api.as_ref().is_some_and(|api| {
                set_codec_u32(api, &CODECAPI_AVEncCommonMeanBitRate, bitrate_bps)
            });
        if !applied {
            return Err("Encoder does not accept live mean bitrate changes".to_owned());
        }
        self.config.bitrate_bps = bitrate_bps;
        Ok(())
    }

    /// Sequence parameter sets / sequence header advertised by the encoder output type.
    pub fn sequence_header(&self) -> &[u8] {
        &self.sequence_header
    }

    fn apply_codec_settings(&mut self) {
        let complexity = self.config.quality.quality_vs_speed();
        let quality_setting = format!("qualityVsSpeed={complexity}");
        let Some(codec_api) = self.codec_api.clone() else {
            self.info.not_applied.push("ICodecAPI".to_owned());
            self.info.not_applied.push(quality_setting);
            return;
        };
        let mut record = |name: &str, applied: bool| {
            if applied {
                self.info.applied.push(name.to_owned());
            } else {
                self.info.not_applied.push(name.to_owned());
            }
        };
        record(
            "lowLatency",
            set_codec_bool(&codec_api, &CODECAPI_AVLowLatencyMode),
        );
        record(
            "rateControl=CBR",
            set_codec_u32(
                &codec_api,
                &CODECAPI_AVEncCommonRateControlMode,
                eAVEncCommonRateControlMode_CBR.0 as u32,
            ),
        );
        record(
            "meanBitrate",
            set_codec_u32(
                &codec_api,
                &CODECAPI_AVEncCommonMeanBitRate,
                self.config.bitrate_bps,
            ),
        );
        let gop_applied = set_codec_u32(
            &codec_api,
            &CODECAPI_AVEncMPVGOPSize,
            self.config.gop_frames.max(1),
        );
        record("gopSize", gop_applied);
        // Some MFTs only accept a small range. Restore the periodic setting
        // used during admission if the live long GOP was rejected.
        let periodic = self.config.fps.saturating_mul(4);
        if !gop_applied && self.config.gop_frames > periodic {
            record(
                "periodicGop",
                set_codec_u32(&codec_api, &CODECAPI_AVEncMPVGOPSize, periodic),
            );
        }
        record(
            "bFrames=0",
            set_codec_u32(&codec_api, &CODECAPI_AVEncMPVDefaultBPictureCount, 0),
        );
        record(
            &quality_setting,
            set_codec_u32(&codec_api, &CODECAPI_AVEncCommonQualityVsSpeed, complexity),
        );
        // This encoder explicitly requests H.264 High. Keep the driver's entropy
        // coding default in latency mode, and avoid AVC properties on other codecs.
        if self.config.codec == SofaVideoCodec::H264
            && self.config.quality != EncoderQuality::Latency
        {
            record(
                "cabac",
                set_codec_bool(&codec_api, &CODECAPI_AVEncH264CABACEnable),
            );
        }
    }

    fn refresh_output_type(&mut self) -> Result<(), String> {
        let stream_info = unsafe { self.transform.GetOutputStreamInfo(0) }
            .map_err(|error| format!("GetOutputStreamInfo: {error}"))?;
        self.provides_samples = stream_info.dwFlags
            & (MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0 as u32
                | MFT_OUTPUT_STREAM_CAN_PROVIDE_SAMPLES.0 as u32)
            != 0;
        self.output_buffer_size = stream_info
            .cbSize
            .max(self.config.frame_bytes())
            .max(1 << 20);
        if let Ok(current) = unsafe { self.transform.GetOutputCurrentType(0) } {
            let header = read_decoder_config(&current);
            if !header.is_empty() {
                self.sequence_header = header;
            }
        }
        Ok(())
    }

    fn force_key_frame(&mut self) -> bool {
        let applied = self
            .codec_api
            .as_ref()
            .is_some_and(|api| set_codec_u32(api, &CODECAPI_AVEncVideoForceKeyFrame, 1));
        if !applied
            && !self
                .info
                .not_applied
                .iter()
                .any(|name| name == "forceKeyFrame")
        {
            self.info.not_applied.push("forceKeyFrame".to_owned());
        }
        applied
    }

    /// Submits one NV12 or P010 frame and returns any access units the encoder produced.
    pub fn encode(
        &mut self,
        frame_bytes: &[u8],
        force_key: bool,
    ) -> Result<Vec<EncodedAccessUnit>, String> {
        self.encode_at(frame_bytes, force_key, Instant::now())
    }

    pub fn encode_at(
        &mut self,
        frame_bytes: &[u8],
        force_key: bool,
        sampled_at: Instant,
    ) -> Result<Vec<EncodedAccessUnit>, String> {
        let expected = self.config.frame_bytes() as usize;
        if frame_bytes.len() != expected {
            return Err(format!(
                "{} frame is {} bytes, expected {expected}",
                if self.config.media_profile.is_hdr() {
                    "P010"
                } else {
                    "NV12"
                },
                frame_bytes.len()
            ));
        }
        let buffer = unsafe { MFCreateMemoryBuffer(expected as u32) }.map_err(|e| e.to_string())?;
        copy_to_media_buffer(&buffer, frame_bytes)?;
        self.submit(
            &buffer,
            force_key,
            CaptureSample {
                sampled_at,
                reused_surface: false,
            },
        )
    }

    /// Submits one GPU-resident NV12 or P010 `ID3D11Texture2D` through `MFCreateDXGISurfaceBuffer`
    /// without CPU readback, returning any access units produced by the encoder.
    pub fn encode_d3d11_texture(
        &mut self,
        texture: &ID3D11Texture2D,
        force_key: bool,
    ) -> Result<Vec<EncodedAccessUnit>, String> {
        self.encode_d3d11_texture_at(
            texture,
            force_key,
            CaptureSample {
                sampled_at: Instant::now(),
                reused_surface: false,
            },
        )
    }

    pub fn encode_d3d11_texture_at(
        &mut self,
        texture: &ID3D11Texture2D,
        force_key: bool,
        input: CaptureSample,
    ) -> Result<Vec<EncodedAccessUnit>, String> {
        if !self.info.d3d11_input {
            return Err("encoder was not opened with D3D11 surface input".to_owned());
        }
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        unsafe { texture.GetDesc(&mut desc) };
        if desc.Width != self.config.width || desc.Height != self.config.height {
            return Err(format!(
                "D3D11 input texture is {}x{}, expected {}x{}",
                desc.Width, desc.Height, self.config.width, self.config.height
            ));
        }
        let expected_format = if self.config.media_profile.is_hdr() {
            DXGI_FORMAT_P010
        } else {
            DXGI_FORMAT_NV12
        };
        if desc.Format != expected_format {
            return Err(format!(
                "D3D11 input texture format is {:?}, expected {expected_format:?}",
                desc.Format
            ));
        }
        let buffer = d3d11_surface_buffer(texture)?;
        let output = self.submit(&buffer, force_key, input)?;
        // A transform can keep accepting input without producing output. Stop
        // before the converter wraps onto an unconsumed slot in its texture ring.
        self.outstanding_surfaces = (self.outstanding_surfaces + 1).saturating_sub(output.len());
        if self.outstanding_surfaces >= super::gpu_convert::OUTPUT_POOL_SIZE {
            return Err("D3D11 encoder backlog reached the surface pool capacity".to_owned());
        }
        Ok(output)
    }

    fn submit(
        &mut self,
        buffer: &IMFMediaBuffer,
        force_key: bool,
        input: CaptureSample,
    ) -> Result<Vec<EncodedAccessUnit>, String> {
        if force_key || self.frame_index == 0 {
            self.force_key_frame();
        }
        let duration = 10_000_000 / i64::from(self.config.fps.max(1));
        let timestamp = self.frame_index * duration;
        let sample = unsafe { MFCreateSample() }.map_err(|error| error.to_string())?;
        unsafe {
            sample
                .AddBuffer(buffer)
                .and_then(|_| sample.SetSampleTime(timestamp))
                .and_then(|_| sample.SetSampleDuration(duration))
        }
        .map_err(|error| error.to_string())?;
        self.frame_index += 1;
        self.inputs.submit(timestamp, input);
        let mut output = Vec::new();
        if self.info.asynchronous {
            self.encode_async(&sample, &mut output)?;
        } else {
            self.encode_sync(&sample, &mut output)?;
        }
        Ok(output)
    }

    fn encode_sync(
        &mut self,
        sample: &IMFSample,
        output: &mut Vec<EncodedAccessUnit>,
    ) -> Result<(), String> {
        loop {
            match unsafe { self.transform.ProcessInput(0, sample, 0) } {
                Ok(()) => break,
                Err(error) if error.code() == MF_E_NOTACCEPTING => {
                    if !self.drain_sync(output)? {
                        return Err("encoder refused input without pending output".to_owned());
                    }
                }
                Err(error) => return Err(format!("ProcessInput: {error}")),
            }
        }
        self.drain_sync(output)?;
        Ok(())
    }

    fn drain_sync(&mut self, output: &mut Vec<EncodedAccessUnit>) -> Result<bool, String> {
        let mut produced = false;
        while let Some(unit) = self.process_output()? {
            output.push(unit);
            produced = true;
        }
        Ok(produced)
    }

    fn poll_events(&mut self, output: &mut Vec<EncodedAccessUnit>) -> Result<(), String> {
        let Some(events) = self.events.clone() else {
            return Ok(());
        };
        loop {
            let event = match unsafe { events.GetEvent(MF_EVENT_FLAG_NO_WAIT) } {
                Ok(event) => event,
                Err(error) if error.code() == MF_E_NO_EVENTS_AVAILABLE => return Ok(()),
                Err(error) => return Err(format!("GetEvent: {error}")),
            };
            let kind = unsafe { event.GetType() }.map_err(|error| error.to_string())?;
            if kind == METransformNeedInput.0 as u32 {
                self.input_credits += 1;
            } else if kind == METransformHaveOutput.0 as u32
                && let Some(unit) = self.process_output()?
            {
                output.push(unit);
            }
        }
    }

    fn encode_async(
        &mut self,
        sample: &IMFSample,
        output: &mut Vec<EncodedAccessUnit>,
    ) -> Result<(), String> {
        let deadline = Instant::now() + Duration::from_millis(500);
        self.poll_events(output)?;
        while self.input_credits == 0 {
            if Instant::now() >= deadline {
                return Err("hardware encoder did not request input within 500 ms".to_owned());
            }
            std::thread::sleep(Duration::from_millis(1));
            self.poll_events(output)?;
        }
        unsafe { self.transform.ProcessInput(0, sample, 0) }
            .map_err(|error| format!("ProcessInput: {error}"))?;
        self.input_credits -= 1;
        // Low-latency hardware encoders emit the access unit within a few milliseconds.
        let before = output.len();
        let wait_until = Instant::now() + Duration::from_millis(40);
        loop {
            self.poll_events(output)?;
            if output.len() > before || Instant::now() >= wait_until {
                return Ok(());
            }
            std::thread::sleep(Duration::from_micros(500));
        }
    }

    fn process_output(&mut self) -> Result<Option<EncodedAccessUnit>, String> {
        loop {
            let sample = if self.provides_samples {
                None
            } else {
                Some(create_output_sample(self.output_buffer_size)?)
            };
            let mut buffer = MFT_OUTPUT_DATA_BUFFER {
                dwStreamID: 0,
                pSample: ManuallyDrop::new(sample),
                dwStatus: 0,
                pEvents: ManuallyDrop::new(None),
            };
            let mut status = 0u32;
            let result = unsafe {
                self.transform
                    .ProcessOutput(0, slice::from_mut(&mut buffer), &mut status)
            };
            let sample = unsafe { ManuallyDrop::take(&mut buffer.pSample) };
            let _events = unsafe { ManuallyDrop::take(&mut buffer.pEvents) };
            match result {
                Ok(()) => {
                    let sample = sample.ok_or("ProcessOutput succeeded without a sample")?;
                    return sample_output(&sample, &mut self.inputs).map(Some);
                }
                Err(error) if error.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => return Ok(None),
                Err(error) if error.code() == MF_E_TRANSFORM_STREAM_CHANGE => {
                    let available = unsafe { self.transform.GetOutputAvailableType(0, 0) }
                        .map_err(|error| format!("GetOutputAvailableType: {error}"))?;
                    unsafe { self.transform.SetOutputType(0, &available, 0) }
                        .map_err(|error| format!("SetOutputType after stream change: {error}"))?;
                    self.refresh_output_type()?;
                }
                Err(error) => return Err(format!("ProcessOutput: {error}")),
            }
        }
    }
}

fn label(hardware: bool) -> &'static str {
    if hardware { "hardware" } else { "software" }
}

fn enumerate(
    codec: SofaVideoCodec,
    profile: SofaMediaProfile,
    hardware: bool,
) -> Result<Vec<IMFActivate>, String> {
    let input_type = MFT_REGISTER_TYPE_INFO {
        guidMajorType: MFMediaType_Video,
        guidSubtype: input_subtype(profile),
    };
    let output_type = MFT_REGISTER_TYPE_INFO {
        guidMajorType: MFMediaType_Video,
        guidSubtype: output_subtype(codec)?,
    };
    let mut activations_ptr: *mut Option<IMFActivate> = null_mut();
    let mut count = 0u32;
    let flags: MFT_ENUM_FLAG = if hardware {
        MFT_ENUM_FLAG_HARDWARE | MFT_ENUM_FLAG_SORTANDFILTER
    } else {
        MFT_ENUM_FLAG_SYNCMFT | MFT_ENUM_FLAG_SORTANDFILTER
    };
    unsafe {
        MFTEnumEx(
            MFT_CATEGORY_VIDEO_ENCODER,
            flags,
            Some(&input_type),
            Some(&output_type),
            &mut activations_ptr,
            &mut count,
        )
    }
    .map_err(|error| format!("MFTEnumEx: {error}"))?;
    let activations = if activations_ptr.is_null() || count == 0 {
        Vec::new()
    } else {
        unsafe { slice::from_raw_parts_mut(activations_ptr, count as usize) }
            .iter_mut()
            .filter_map(Option::take)
            .collect()
    };
    unsafe { CoTaskMemFree(Some(activations_ptr.cast())) };
    if activations.is_empty() {
        return Err("no encoder MFT registered".to_owned());
    }
    Ok(activations)
}

fn friendly_name(activation: &IMFActivate) -> String {
    let mut value = PWSTR::null();
    let mut length = 0u32;
    if unsafe {
        activation.GetAllocatedString(&MFT_FRIENDLY_NAME_Attribute, &mut value, &mut length)
    }
    .is_err()
        || value.is_null()
    {
        return "unnamed encoder MFT".to_owned();
    }
    let name = unsafe { value.to_string() }.unwrap_or_else(|_| "unnamed encoder MFT".to_owned());
    unsafe { CoTaskMemFree(Some(value.0.cast())) };
    name
}

fn codec_property_confirmed(status: HRESULT) -> bool {
    status == S_OK
}

fn set_codec_u32(codec_api: &ICodecAPI, key: &GUID, value: u32) -> bool {
    let supported = unsafe { (codec_api.vtable().IsSupported)(codec_api.as_raw(), key) };
    if !codec_property_confirmed(supported) {
        return false;
    }
    let parameter = VARIANT::from(value);
    codec_property_confirmed(unsafe {
        (codec_api.vtable().SetValue)(codec_api.as_raw(), key, &parameter)
    })
}

fn set_codec_bool(codec_api: &ICodecAPI, key: &GUID) -> bool {
    let supported = unsafe { (codec_api.vtable().IsSupported)(codec_api.as_raw(), key) };
    if !codec_property_confirmed(supported) {
        return false;
    }
    let mut value = VARIANT::default();
    unsafe {
        let inner = &mut *value.Anonymous.Anonymous;
        inner.vt = VT_BOOL;
        inner.Anonymous.boolVal = VARIANT_BOOL(-1);
        codec_property_confirmed((codec_api.vtable().SetValue)(
            codec_api.as_raw(),
            key,
            &value,
        ))
    }
}

fn unlock_async_transform(transform: &IMFTransform) -> Result<bool, String> {
    let Ok(attributes) = (unsafe { transform.GetAttributes() }) else {
        return Ok(false);
    };
    let asynchronous = unsafe { attributes.GetUINT32(&MF_TRANSFORM_ASYNC) }.unwrap_or(0) != 0;
    match unsafe { attributes.SetUINT32(&MF_TRANSFORM_ASYNC_UNLOCK, 1) } {
        Ok(()) => Ok(asynchronous),
        Err(error) if asynchronous => Err(format!("unlock asynchronous encoder: {error}")),
        Err(_) => Ok(false),
    }
}

fn bind_d3d11_manager(
    transform: &IMFTransform,
    device: &ID3D11Device,
) -> Result<IMFDXGIDeviceManager, String> {
    let attributes =
        unsafe { transform.GetAttributes() }.map_err(|error| format!("GetAttributes: {error}"))?;
    let aware = unsafe { attributes.GetUINT32(&MF_SA_D3D11_AWARE) }.unwrap_or(0);
    if aware == 0 {
        return Err("MFT does not advertise MF_SA_D3D11_AWARE".to_owned());
    }
    let mut reset_token = 0u32;
    let mut manager: Option<IMFDXGIDeviceManager> = None;
    unsafe { MFCreateDXGIDeviceManager(&mut reset_token, &mut manager) }
        .map_err(|error| format!("MFCreateDXGIDeviceManager: {error}"))?;
    let manager = manager.ok_or("MFCreateDXGIDeviceManager returned no manager")?;
    unsafe { manager.ResetDevice(device, reset_token) }
        .map_err(|error| format!("IMFDXGIDeviceManager::ResetDevice: {error}"))?;
    unsafe { transform.ProcessMessage(MFT_MESSAGE_SET_D3D_MANAGER, manager.as_raw() as usize) }
        .map_err(|error| format!("MFT_MESSAGE_SET_D3D_MANAGER: {error}"))?;
    Ok(manager)
}

fn set_sdr_bt709_color(attributes: &IMFAttributes) -> windows::core::Result<()> {
    unsafe {
        attributes.SetUINT32(&MF_MT_VIDEO_PRIMARIES, MFVideoPrimaries_BT709.0 as u32)?;
        attributes.SetUINT32(&MF_MT_TRANSFER_FUNCTION, MFVideoTransFunc_709.0 as u32)?;
        attributes.SetUINT32(&MF_MT_YUV_MATRIX, MFVideoTransferMatrix_BT709.0 as u32)?;
        attributes.SetUINT32(&MF_MT_VIDEO_NOMINAL_RANGE, MFNominalRange_16_235.0 as u32)
    }
}

fn set_hdr_bt2020_pq_color(attributes: &IMFAttributes) -> windows::core::Result<()> {
    unsafe {
        attributes.SetUINT32(&MF_MT_VIDEO_PRIMARIES, MFVideoPrimaries_BT2020.0 as u32)?;
        attributes.SetUINT32(&MF_MT_TRANSFER_FUNCTION, MFVideoTransFunc_2084.0 as u32)?;
        attributes.SetUINT32(&MF_MT_YUV_MATRIX, MFVideoTransferMatrix_BT2020_10.0 as u32)?;
        attributes.SetUINT32(&MF_MT_VIDEO_NOMINAL_RANGE, MFNominalRange_0_255.0 as u32)
    }
}

fn packed(high: u32, low: u32) -> u64 {
    (u64::from(high) << 32) | u64::from(low)
}

fn create_output_type(config: &EncoderConfig) -> Result<IMFMediaType, String> {
    let subtype = output_subtype(config.codec)?;
    let media_type = unsafe { MFCreateMediaType() }.map_err(|error| error.to_string())?;
    unsafe {
        media_type
            .SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)
            .and_then(|_| media_type.SetGUID(&MF_MT_SUBTYPE, &subtype))
            .and_then(|_| {
                if config.media_profile.is_hdr() {
                    set_hdr_bt2020_pq_color(&media_type)
                } else {
                    set_sdr_bt709_color(&media_type)
                }
            })
            .and_then(|_| media_type.SetUINT32(&MF_MT_AVG_BITRATE, config.bitrate_bps))
            .and_then(|_| {
                media_type.SetUINT64(&MF_MT_FRAME_SIZE, packed(config.width, config.height))
            })
            .and_then(|_| media_type.SetUINT64(&MF_MT_FRAME_RATE, packed(config.fps, 1)))
            .and_then(|_| {
                media_type.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)
            })
            .and_then(|_| match config.codec {
                SofaVideoCodec::H264 => {
                    media_type.SetUINT32(&MF_MT_MPEG2_PROFILE, eAVEncH264VProfile_High.0 as u32)
                }
                SofaVideoCodec::H265 => {
                    let prof = if config.media_profile.is_hdr() {
                        HEVC_PROFILE_MAIN_420_10
                    } else {
                        HEVC_PROFILE_MAIN_420_8
                    };
                    media_type.SetUINT32(&MF_MT_MPEG2_PROFILE, prof)
                }
                SofaVideoCodec::Av1 | SofaVideoCodec::Pyrowave => Ok(()),
            })
    }
    .map_err(|error| format!("{} output type: {error}", config.codec.label()))?;
    Ok(media_type)
}

fn create_input_type(config: &EncoderConfig) -> Result<IMFMediaType, String> {
    let subtype = input_subtype(config.media_profile);
    let media_type = unsafe { MFCreateMediaType() }.map_err(|error| error.to_string())?;
    unsafe {
        media_type
            .SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)
            .and_then(|_| media_type.SetGUID(&MF_MT_SUBTYPE, &subtype))
            .and_then(|_| {
                if config.media_profile.is_hdr() {
                    set_hdr_bt2020_pq_color(&media_type)
                } else {
                    set_sdr_bt709_color(&media_type)
                }
            })
            .and_then(|_| {
                media_type.SetUINT64(&MF_MT_FRAME_SIZE, packed(config.width, config.height))
            })
            .and_then(|_| media_type.SetUINT64(&MF_MT_FRAME_RATE, packed(config.fps, 1)))
            .and_then(|_| {
                media_type.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)
            })
    }
    .map_err(|error| format!("input type: {error}"))?;
    Ok(media_type)
}

fn read_decoder_config(media_type: &IMFMediaType) -> Vec<u8> {
    let Ok(size) = (unsafe { media_type.GetBlobSize(&MF_MT_MPEG_SEQUENCE_HEADER) }) else {
        return Vec::new();
    };
    let mut blob = vec![0u8; size as usize];
    if unsafe { media_type.GetBlob(&MF_MT_MPEG_SEQUENCE_HEADER, &mut blob, None) }.is_ok() {
        blob
    } else {
        Vec::new()
    }
}

fn d3d11_surface_buffer(texture: &ID3D11Texture2D) -> Result<IMFMediaBuffer, String> {
    let buffer = unsafe { MFCreateDXGISurfaceBuffer(&ID3D11Texture2D::IID, texture, 0, false) }
        .map_err(|error| format!("MFCreateDXGISurfaceBuffer: {error}"))?;
    let buffer_2d = buffer
        .cast::<IMF2DBuffer>()
        .map_err(|error| format!("DXGI IMF2DBuffer: {error}"))?;
    let length = unsafe { buffer_2d.GetContiguousLength() }
        .map_err(|error| format!("DXGI GetContiguousLength: {error}"))?;
    unsafe { buffer.SetCurrentLength(length) }
        .map_err(|error| format!("DXGI SetCurrentLength: {error}"))?;
    Ok(buffer)
}

fn copy_to_media_buffer(buffer: &IMFMediaBuffer, bytes: &[u8]) -> Result<(), String> {
    let mut target = null_mut();
    unsafe { buffer.Lock(&mut target, None, None) }.map_err(|error| error.to_string())?;
    unsafe {
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), target, bytes.len());
        buffer
            .Unlock()
            .and_then(|_| buffer.SetCurrentLength(bytes.len() as u32))
    }
    .map_err(|error| error.to_string())
}

fn create_output_sample(buffer_size: u32) -> Result<IMFSample, String> {
    let buffer = unsafe { MFCreateMemoryBuffer(buffer_size) }.map_err(|e| e.to_string())?;
    let sample = unsafe { MFCreateSample() }.map_err(|error| error.to_string())?;
    unsafe { sample.AddBuffer(&buffer) }.map_err(|error| error.to_string())?;
    Ok(sample)
}

fn sample_output(
    sample: &IMFSample,
    inputs: &mut PendingInputs,
) -> Result<EncodedAccessUnit, String> {
    let buffer = unsafe { sample.ConvertToContiguousBuffer() }.map_err(|e| e.to_string())?;
    let length = unsafe { buffer.GetCurrentLength() }.map_err(|error| error.to_string())?;
    if length == 0 {
        return Err("encoder returned an empty output sample".to_owned());
    }
    let mut source = null_mut();
    unsafe { buffer.Lock(&mut source, None, None) }.map_err(|error| error.to_string())?;
    let data = unsafe { slice::from_raw_parts(source, length as usize) }.to_vec();
    unsafe { buffer.Unlock() }.map_err(|error| error.to_string())?;
    let input = inputs.take(unsafe { sample.GetSampleTime() }.ok());
    Ok(EncodedAccessUnit { data, input })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn batched_output_keeps_capture_times_and_surface_reuse_and_retires_skips() {
        let mut times = PendingInputs::default();
        let first = CaptureSample {
            sampled_at: Instant::now(),
            reused_surface: false,
        };
        let second = CaptureSample {
            sampled_at: first.sampled_at + Duration::from_millis(17),
            reused_surface: false,
        };
        let third = CaptureSample {
            sampled_at: second.sampled_at + Duration::from_millis(35),
            reused_surface: true,
        };
        times.submit(0, first);
        times.submit(166_666, second);
        times.submit(333_332, third);
        assert_eq!(times.take(Some(0)), Some(first));
        assert_eq!(times.take(Some(333_332)), Some(third));
        assert_eq!(times.take(None), None);
    }

    #[test]
    fn missing_or_invalid_mft_times_use_bounded_input_history() {
        let mut times = PendingInputs::default();
        let first = Instant::now();
        let sample = |ms| CaptureSample {
            sampled_at: first + Duration::from_millis(ms),
            reused_surface: false,
        };
        for i in 0..=super::super::gpu_convert::OUTPUT_POOL_SIZE {
            times.submit(i as i64, sample(i as u64));
        }
        assert_eq!(times.take(None), Some(sample(1)));
        assert_eq!(times.take(Some(-1)), Some(sample(2)));
        assert_eq!(times.take(Some(i64::MAX)), Some(sample(3)));
    }

    #[test]
    fn quality_modes_request_distinct_complexity_bands() {
        assert_eq!(EncoderQuality::default(), EncoderQuality::Balanced);
        for (argument, expected) in [
            ("latency", 0..=33),
            ("balanced", 34..=66),
            ("quality", 67..=100),
        ] {
            let quality = EncoderQuality::parse(argument).unwrap();
            assert!(expected.contains(&quality.quality_vs_speed()));
            assert_eq!(serde_json::to_value(quality).unwrap(), argument);
        }
        assert!(EncoderQuality::parse("max").is_err());
    }

    #[test]
    fn target_verification_requires_both_random_access_and_decoder_configuration() {
        let sps_pps = [0, 0, 1, 0x67, 1, 0, 0, 1, 0x68, 2];
        let key = [0, 0, 1, 0x65, 3];
        let delta = [0, 0, 1, 0x41, 4];
        let codec = SofaVideoCodec::H264;
        assert!(!usable_key_frame(codec, Vec::new(), &sps_pps));
        assert!(!usable_key_frame(codec, delta.to_vec(), &sps_pps));
        assert!(!usable_key_frame(codec, key.to_vec(), &[]));
        assert!(!usable_key_frame(codec, key.to_vec(), &sps_pps[..5]));
        assert!(usable_key_frame(codec, key.to_vec(), &sps_pps));
        assert!(usable_key_frame(
            codec,
            [sps_pps.as_slice(), key.as_slice()].concat(),
            &[]
        ));
    }

    #[test]
    fn nv12_and_p010_frame_sizes_include_chroma_planes() {
        let mut config = EncoderConfig {
            width: 1920,
            height: 1080,
            fps: 60,
            bitrate_bps: 12_000_000,
            gop_frames: 240,
            codec: SofaVideoCodec::H264,
            media_profile: SofaMediaProfile::sdr8_bt709_limited_420(),
            quality: EncoderQuality::default(),
        };
        assert_eq!(config.frame_bytes(), 3_110_400);
        config.codec = SofaVideoCodec::H265;
        config.media_profile = SofaMediaProfile::hdr10_main10_bt2020_pq_full_420();
        assert_eq!(config.frame_bytes(), 6_220_800);
        config.width = 2;
        config.height = 2;
        assert_eq!(config.neutral_frame(), [0, 128].repeat(6));
    }

    #[test]
    fn encoder_info_defaults_d3d11_input_to_false_for_legacy_json() {
        let legacy = serde_json::json!({
            "name": "H264 Encoder MFT",
            "hardware": false,
            "asynchronous": false,
            "codec": "h264",
            "applied": [],
            "notApplied": [],
            "skipped": []
        });
        let parsed: EncoderInfo = serde_json::from_value(legacy).unwrap();
        assert!(!parsed.d3d11_input);
        assert!(parsed.requested_quality.is_none());
        assert!(parsed.quality_vs_speed.is_none());
        assert!(parsed.range_warnings.is_empty());

        let serialized = serde_json::to_value(&parsed).unwrap();
        assert_eq!(serialized["d3d11Input"], serde_json::json!(false));
    }
}
