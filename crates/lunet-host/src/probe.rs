//! `lunet-host probe-encoders`: runs synthetic NV12/P010 frames through hardware and software
//! H.264 / H.265 / AV1 paths and reports what each produced.

use std::time::{Duration, Instant};

use lunet_stream_protocol::{SofaMediaProfile, SofaVideoCodec};
use serde::Serialize;

use crate::{
    bitstream::{has_parameter_sets, split_access_unit},
    convert::bgra_to_nv12,
    win::{
        encoder::{
            EncodedAccessUnit, EncoderConfig, EncoderInfo, EncoderPreference, EncoderQuality,
            VideoEncoder, list_encoders_for, startup_thread,
        },
        gpu_convert::GpuColorConverter,
    },
};
use windows::{
    Win32::{
        Foundation::HMODULE,
        Graphics::{
            Direct3D::D3D_DRIVER_TYPE_HARDWARE,
            Direct3D11::{
                D3D11_BIND_RENDER_TARGET, D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                D3D11_CREATE_DEVICE_VIDEO_SUPPORT, D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC,
                D3D11_USAGE_DEFAULT, D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext,
                ID3D11Multithread, ID3D11Texture2D,
            },
            Dxgi::Common::{
                DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_R10G10B10A2_UNORM, DXGI_SAMPLE_DESC,
            },
        },
    },
    core::Interface,
};

#[derive(Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
struct PathProbe {
    codec: String,
    hdr: bool,
    path: &'static str,
    candidates: Vec<String>,
    encoder: Option<EncoderInfo>,
    frames_in: u32,
    access_units: u32,
    key_frames: u32,
    forced_key_frame_honoured: bool,
    first_key_has_sps_pps: bool,
    live_bitrate_applied: bool,
    live_bitrate_error: Option<String>,
    bytes: u64,
    encode_ms_avg: f64,
    encode_ms_max: f64,
    error: Option<String>,
    works: bool,
}

impl PathProbe {
    fn new(config: EncoderConfig, path: &'static str, hardware: bool) -> Self {
        Self {
            codec: config.codec.label().to_owned(),
            hdr: config.media_profile.is_hdr(),
            path,
            candidates: list_encoders_for(config.codec, config.media_profile, hardware),
            ..Self::default()
        }
    }

    fn record_output(
        &mut self,
        codec: SofaVideoCodec,
        sequence_header: &[u8],
        force_at: u32,
        units: Vec<EncodedAccessUnit>,
    ) {
        // An asynchronous encoder can deliver several pictures on one call.
        // Count key-frame latency in output pictures, not input submissions.
        for unit in units {
            let bytes = unit.data.len() as u64;
            let Some(access_unit) = split_access_unit(codec, unit.data) else {
                continue;
            };
            self.access_units += 1;
            self.bytes += bytes;
            if !access_unit.key_frame {
                continue;
            }
            if self.key_frames == 0 {
                self.first_key_has_sps_pps = has_parameter_sets(codec, &access_unit.decoder_config)
                    || has_parameter_sets(codec, sequence_header);
            }
            self.key_frames += 1;
            self.forced_key_frame_honoured |=
                self.access_units > force_at && self.access_units <= force_at + 4;
        }
    }

    fn measure(
        mut self,
        encoder: &mut VideoEncoder,
        config: EncoderConfig,
        frames: u32,
        mut encode: impl FnMut(
            &mut VideoEncoder,
            u32,
            bool,
        ) -> Result<(Duration, Vec<EncodedAccessUnit>), String>,
    ) -> Self {
        let force_at = frames / 2;
        let mut total_ms = 0.0;
        for index in 0..frames {
            let force = index == force_at;
            if force {
                match encoder.set_bitrate((config.bitrate_bps / 2).max(1)) {
                    Ok(()) => self.live_bitrate_applied = true,
                    Err(error) => self.live_bitrate_error = Some(error),
                }
            }
            let (elapsed, units) = match encode(encoder, index, force) {
                Ok(result) => result,
                Err(error) => {
                    self.error = Some(format!("frame {index}: {error}"));
                    break;
                }
            };
            let ms = elapsed.as_secs_f64() * 1000.0;
            total_ms += ms;
            self.encode_ms_max = self.encode_ms_max.max(ms);
            self.frames_in += 1;
            self.record_output(config.codec, encoder.sequence_header(), force_at, units);
        }
        self.encode_ms_avg = total_ms / f64::from(self.frames_in.max(1));
        self.works = self.error.is_none()
            && self.access_units + 4 >= self.frames_in
            && self.first_key_has_sps_pps
            && self.key_frames >= 2;
        self
    }
}

fn synthetic_bgra(pixels: &mut [u8], width: usize, frame: usize) {
    for (y, row) in pixels.chunks_exact_mut(width * 4).enumerate() {
        for (x, pixel) in row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            *pixel = [
                (x + frame * 4) as u8,
                (y + frame * 2) as u8,
                ((x ^ y) + frame) as u8,
                255,
            ];
        }
    }
}

fn synthetic_p010_luma(luma: &mut [u8], width: usize, frame: usize) {
    for (y, row) in luma.chunks_exact_mut(width * 2).enumerate() {
        for (x, word) in row.as_chunks_mut::<2>().0.iter_mut().enumerate() {
            let v10 = (((x + y + frame * 8) & 0x3ff) as u16) << 6;
            *word = v10.to_le_bytes();
        }
    }
}

fn probe_path(preference: EncoderPreference, config: EncoderConfig, frames: u32) -> PathProbe {
    let hardware = preference == EncoderPreference::Hardware;
    let path = if hardware { "hardware" } else { "software" };
    let mut probe = PathProbe::new(config, path, hardware);
    let mut encoder = match VideoEncoder::open(preference, config) {
        Ok(encoder) => encoder,
        Err(error) => {
            probe.error = Some(error);
            return probe;
        }
    };
    probe.encoder = Some(encoder.info().clone());
    let (width, height) = (config.width as usize, config.height as usize);
    let hdr = config.media_profile.is_hdr();
    let mut frame_buf = config.neutral_frame();
    let mut bgra = if hdr {
        Vec::new()
    } else {
        vec![0; width * height * 4]
    };
    probe.measure(&mut encoder, config, frames, |encoder, index, force| {
        if hdr {
            // The P010 chroma plane is neutral for the entire run.
            synthetic_p010_luma(&mut frame_buf[..width * height * 2], width, index as usize);
        } else {
            synthetic_bgra(&mut bgra, width, index as usize);
            bgra_to_nv12(
                |y| &bgra[y * width * 4..][..width * 4],
                (width, height),
                (width, height),
                &mut frame_buf,
            );
        }
        let started = Instant::now();
        let units = encoder.encode(&frame_buf, force)?;
        Ok((started.elapsed(), units))
    })
}

fn synthetic_rgb10a2(pixels: &mut [u8], width: usize, frame: usize) {
    for (y, row) in pixels.chunks_exact_mut(width * 4).enumerate() {
        for (x, pixel) in row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let r = ((x + frame * 4) & 0x3ff) as u32;
            let g = ((y + frame * 2) & 0x3ff) as u32;
            let b = (((x ^ y) + frame) & 0x3ff) as u32;
            let packed = r | (g << 10) | (b << 20) | (3u32 << 30);
            *pixel = packed.to_le_bytes();
        }
    }
}

/// The GPU measurement includes D3D11 color conversion but excludes the synthetic upload.
fn probe_path_d3d11(config: EncoderConfig, frames: u32) -> PathProbe {
    let mut probe = PathProbe::new(config, "hardware_d3d11", true);
    let (device, context): (ID3D11Device, ID3D11DeviceContext) = {
        let mut dev = None;
        let mut ctx = None;
        if let Err(err) = unsafe {
            D3D11CreateDevice(
                None,
                D3D_DRIVER_TYPE_HARDWARE,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut dev),
                None,
                Some(&mut ctx),
            )
        } {
            probe.error = Some(format!("D3D11CreateDevice(HARDWARE|VIDEO): {err}"));
            return probe;
        }
        let Some(device) = dev else {
            probe.error = Some("D3D11CreateDevice returned no device".to_owned());
            return probe;
        };
        let Some(context) = ctx else {
            probe.error = Some("D3D11CreateDevice returned no context".to_owned());
            return probe;
        };
        if let Ok(mt) = device
            .cast::<ID3D11Multithread>()
            .or_else(|_| context.cast::<ID3D11Multithread>())
        {
            let _ = unsafe { mt.SetMultithreadProtected(true) };
        }
        (device, context)
    };

    let mut converter = match GpuColorConverter::new(
        &device,
        &context,
        config.width,
        config.height,
        config.media_profile.is_hdr(),
        config.fps,
        config.quality,
    ) {
        Ok(c) => c,
        Err(err) => {
            probe.error = Some(format!("GpuColorConverter::new: {err}"));
            return probe;
        }
    };

    let mut encoder =
        match VideoEncoder::open_with_d3d11(EncoderPreference::Hardware, config, Some(&device)) {
            Ok(enc) => enc,
            Err(err) => {
                probe.error = Some(err);
                return probe;
            }
        };
    probe.encoder = Some(encoder.info().clone());
    if !encoder.info().d3d11_input {
        probe.error = Some("hardware encoder did not accept D3D11 surface input".to_owned());
        return probe;
    }

    let src_fmt = if config.media_profile.is_hdr() {
        DXGI_FORMAT_R10G10B10A2_UNORM
    } else {
        DXGI_FORMAT_B8G8R8A8_UNORM
    };
    let src_desc = D3D11_TEXTURE2D_DESC {
        Width: config.width,
        Height: config.height,
        MipLevels: 1,
        ArraySize: 1,
        Format: src_fmt,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Usage: D3D11_USAGE_DEFAULT,
        BindFlags: D3D11_BIND_RENDER_TARGET.0 as u32,
        CPUAccessFlags: 0,
        MiscFlags: 0,
    };
    let src_tex: ID3D11Texture2D = {
        let mut tex = None;
        if let Err(err) = unsafe { device.CreateTexture2D(&src_desc, None, Some(&mut tex)) } {
            probe.error = Some(format!("CreateTexture2D(src): {err}"));
            return probe;
        }
        match tex {
            Some(t) => t,
            None => {
                probe.error = Some("CreateTexture2D(src) returned no texture".to_owned());
                return probe;
            }
        }
    };

    let (width, height) = (config.width as usize, config.height as usize);
    let mut upload = vec![0; width * height * 4];
    probe.measure(&mut encoder, config, frames, |encoder, index, force| {
        if config.media_profile.is_hdr() {
            synthetic_rgb10a2(&mut upload, width, index as usize);
        } else {
            synthetic_bgra(&mut upload, width, index as usize);
        }
        unsafe {
            context.UpdateSubresource(
                &src_tex,
                0,
                None,
                upload.as_ptr().cast(),
                (width * 4) as u32,
                0,
            );
        }
        let started = Instant::now();
        let gpu_yuv = converter
            .convert(&src_tex)
            .map_err(|error| format!("convert: {error}"))?;
        let units = encoder
            .encode_d3d11_texture(&gpu_yuv, force)
            .map_err(|error| format!("encode_d3d11: {error}"))?;
        Ok((started.elapsed(), units))
    })
}

/// Strict probing requires D3D11 input, output with a valid decoder configuration,
/// key-frame recovery and a live bitrate change on that same hardware encoder.
pub fn path_works(report: &serde_json::Value, require_d3d11: bool) -> bool {
    let gpu = &report["hardwareD3d11"];
    if require_d3d11 {
        gpu["works"] == true
            && gpu["encoder"]["hardware"] == true
            && gpu["encoder"]["d3d11Input"] == true
            && gpu["forcedKeyFrameHonoured"] == true
            && gpu["liveBitrateApplied"] == true
    } else {
        gpu["works"] == true
            || report["hardware"]["works"] == true
            || report["software"]["works"] == true
    }
}

pub fn run(config: EncoderConfig, frames: u32) -> Result<serde_json::Value, String> {
    let _media_runtime = startup_thread()?;
    let hardware_d3d11 = probe_path_d3d11(config, frames);
    let hardware = probe_path(EncoderPreference::Hardware, config, frames);
    let software = probe_path(EncoderPreference::Software, config, frames);
    Ok(serde_json::json!({
        "config": {
            "width": config.width,
            "height": config.height,
            "fps": config.fps,
            "bitrateBps": config.bitrate_bps,
            "gopFrames": config.gop_frames,
            "codec": config.codec.label(),
            "hdr": config.media_profile.is_hdr(),
            "quality": config.quality,
        },
        "frames": frames,
        "hardwareD3d11": hardware_d3d11,
        "hardware": hardware,
        "software": software,
    }))
}

pub fn run_all(
    width: u32,
    height: u32,
    fps: u32,
    bitrate_bps: u32,
    frames: u32,
    include_hdr: bool,
    quality: EncoderQuality,
) -> Result<serde_json::Value, String> {
    let _media_runtime = startup_thread()?;
    let sdr = SofaMediaProfile::sdr8_bt709_limited_420();
    let mut profiles = vec![
        (SofaVideoCodec::H264, sdr),
        (SofaVideoCodec::H265, sdr),
        (SofaVideoCodec::Av1, sdr),
    ];
    if include_hdr {
        profiles.push((
            SofaVideoCodec::H265,
            SofaMediaProfile::hdr10_main10_bt2020_pq_full_420(),
        ));
        profiles.push((
            SofaVideoCodec::Av1,
            SofaMediaProfile::hdr10_main10_bt2020_pq_full_420(),
        ));
    }
    let mut results = Vec::new();
    for (codec, media_profile) in profiles {
        let config = EncoderConfig {
            width,
            height,
            fps,
            bitrate_bps,
            gop_frames: fps * 4,
            codec,
            media_profile,
            quality,
        };
        results.push(serde_json::json!({
            "codec": codec.label(),
            "hdr": media_profile.is_hdr(),
            "hardwareD3d11": probe_path_d3d11(config, frames),
            "hardware": probe_path(EncoderPreference::Hardware, config, frames),
            "software": probe_path(EncoderPreference::Software, config, frames),
        }));
    }
    Ok(serde_json::json!({
        "config": {
            "width": width,
            "height": height,
            "fps": fps,
            "bitrateBps": bitrate_bps,
            "gopFrames": fps * 4,
            "quality": quality,
        },
        "frames": frames,
        "results": results,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn batched_output_counts_pictures_and_uses_the_first_keys_configuration() {
        let codec = SofaVideoCodec::H264;
        let config = [0, 0, 1, 0x67, 1, 0, 0, 1, 0x68, 2];
        let picture = |kind| EncodedAccessUnit {
            data: vec![0, 0, 1, kind, 1],
            input: None,
        };
        let mut probe = PathProbe::default();
        let first = vec![picture(0x09), picture(0x65), picture(0x41)];
        probe.record_output(codec, &config, 2, first);
        assert!(probe.first_key_has_sps_pps);
        assert!(!probe.forced_key_frame_honoured);
        assert_eq!(
            (probe.access_units, probe.key_frames, probe.bytes),
            (2, 1, 10)
        );

        let next = vec![picture(0x41), picture(0x65)];
        probe.record_output(codec, &[], 2, next);
        assert!(probe.first_key_has_sps_pps);
        assert!(probe.forced_key_frame_honoured);
        assert_eq!(
            (probe.access_units, probe.key_frames, probe.bytes),
            (4, 2, 20)
        );
    }

    #[test]
    fn strict_d3d11_requires_output_recovery_and_rate_control_on_the_gpu_path() {
        let mut report = serde_json::json!({
            "hardware": { "works": true },
            "hardwareD3d11": {
                "works": true,
                "encoder": { "hardware": true, "d3d11Input": true },
                "forcedKeyFrameHonoured": true,
                "liveBitrateApplied": true,
            },
        });
        assert!(path_works(&report, true));
        for field in ["works", "forcedKeyFrameHonoured", "liveBitrateApplied"] {
            report["hardwareD3d11"][field] = false.into();
            assert!(path_works(&report, false));
            assert!(!path_works(&report, true));
            report["hardwareD3d11"][field] = true.into();
        }
        report["hardwareD3d11"]["encoder"]["d3d11Input"] = false.into();
        assert!(!path_works(&report, true));
    }
}
