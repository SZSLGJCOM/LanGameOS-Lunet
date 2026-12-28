//! D3D11 VideoProcessor scales BGRA8, RGB10A2 or scRGB RGBA16F into NV12 (BT.709)
//! or P010 (BT.2020 PQ) without desktop readback. The encoder bounds in-flight
//! submissions to the output texture pool so a slot can be reused safely.

use std::{mem::ManuallyDrop, ptr::null_mut, slice};

use super::encoder::EncoderQuality;
use windows::{
    Win32::{
        Foundation::RECT,
        Graphics::{
            Direct3D11::{
                D3D11_BIND_RENDER_TARGET, D3D11_TEX2D_VPIV, D3D11_TEX2D_VPOV, D3D11_TEXTURE2D_DESC,
                D3D11_USAGE_DEFAULT, D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
                D3D11_VIDEO_PROCESSOR_CAPS, D3D11_VIDEO_PROCESSOR_COLOR_SPACE,
                D3D11_VIDEO_PROCESSOR_CONTENT_DESC,
                D3D11_VIDEO_PROCESSOR_FILTER_CAPS_EDGE_ENHANCEMENT,
                D3D11_VIDEO_PROCESSOR_FILTER_EDGE_ENHANCEMENT, D3D11_VIDEO_PROCESSOR_FILTER_RANGE,
                D3D11_VIDEO_PROCESSOR_FORMAT_SUPPORT_INPUT,
                D3D11_VIDEO_PROCESSOR_FORMAT_SUPPORT_OUTPUT, D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC,
                D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0, D3D11_VIDEO_PROCESSOR_NOMINAL_RANGE_0_255,
                D3D11_VIDEO_PROCESSOR_NOMINAL_RANGE_16_235, D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC,
                D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC_0, D3D11_VIDEO_PROCESSOR_STREAM,
                D3D11_VIDEO_USAGE_PLAYBACK_NORMAL, D3D11_VPIV_DIMENSION_TEXTURE2D,
                D3D11_VPOV_DIMENSION_TEXTURE2D, ID3D11Device, ID3D11DeviceContext, ID3D11Texture2D,
                ID3D11VideoContext, ID3D11VideoContext1, ID3D11VideoDevice, ID3D11VideoProcessor,
                ID3D11VideoProcessorEnumerator, ID3D11VideoProcessorEnumerator1,
                ID3D11VideoProcessorInputView, ID3D11VideoProcessorOutputView,
            },
            Dxgi::Common::{
                DXGI_COLOR_SPACE_RGB_FULL_G10_NONE_P709, DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709,
                DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020, DXGI_COLOR_SPACE_TYPE,
                DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P709,
                DXGI_COLOR_SPACE_YCBCR_STUDIO_G2084_LEFT_P2020,
                DXGI_COLOR_SPACE_YCBCR_STUDIO_G2084_TOPLEFT_P2020, DXGI_FORMAT,
                DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_NV12, DXGI_FORMAT_P010,
                DXGI_FORMAT_R10G10B10A2_UNORM, DXGI_FORMAT_R16G16B16A16_FLOAT, DXGI_RATIONAL,
                DXGI_SAMPLE_DESC,
            },
        },
    },
    core::{BOOL, Interface},
};

/// Number of NV12/P010 output textures kept in rotation to avoid overwriting a frame
/// still being read by an asynchronous hardware Media Foundation encoder.
pub const OUTPUT_POOL_SIZE: usize = 4;

enum ColorSpaceMode {
    Modern {
        input: DXGI_COLOR_SPACE_TYPE,
        output: DXGI_COLOR_SPACE_TYPE,
    },
    LegacySdrBt709,
}

struct ProcessorState {
    enumerator: ID3D11VideoProcessorEnumerator,
    processor: ID3D11VideoProcessor,
    output_views: Vec<ID3D11VideoProcessorOutputView>,
    input_width: u32,
    input_height: u32,
    input_format: DXGI_FORMAT,
    edge_enhancement: bool,
}

pub struct GpuColorConverter {
    context: ID3D11DeviceContext,
    video_device: ID3D11VideoDevice,
    video_context: ID3D11VideoContext,
    video_context1: Option<ID3D11VideoContext1>,
    output_width: u32,
    output_height: u32,
    hdr: bool,
    fps: u32,
    quality: EncoderQuality,
    output_format: DXGI_FORMAT,
    output_textures: Vec<ID3D11Texture2D>,
    processor: Option<ProcessorState>,
    cached_input: Option<(ID3D11Texture2D, ID3D11VideoProcessorInputView)>,
    next_slot: usize,
    frame_index: u32,
}

impl GpuColorConverter {
    /// Creates a D3D11 VideoProcessor converter outputting a 4-slot ring of `NV12` (SDR BT.709
    /// limited) or `P010` (HDR10 BT.2020 PQ) textures on `device`/`context`.
    pub fn new(
        device: &ID3D11Device,
        context: &ID3D11DeviceContext,
        output_width: u32,
        output_height: u32,
        hdr: bool,
        fps: u32,
        quality: EncoderQuality,
    ) -> Result<Self, String> {
        if fps == 0 {
            return Err("GPU video converter requires a positive frame rate".to_owned());
        }
        if output_width < 2
            || output_height < 2
            || !output_width.is_multiple_of(2)
            || !output_height.is_multiple_of(2)
        {
            return Err(format!(
                "GPU video converter requires non-zero even output size, got {output_width}x{output_height}"
            ));
        }

        let video_device = device
            .cast::<ID3D11VideoDevice>()
            .map_err(|error| format!("ID3D11VideoDevice: {error}"))?;
        let video_context = context
            .cast::<ID3D11VideoContext>()
            .map_err(|error| format!("ID3D11VideoContext: {error}"))?;
        let video_context1 = context.cast::<ID3D11VideoContext1>().ok();
        if hdr && video_context1.is_none() {
            return Err(
                "ID3D11VideoContext1 is required for HDR10 P010 colour conversion".to_owned(),
            );
        }

        let output_format = if hdr {
            DXGI_FORMAT_P010
        } else {
            DXGI_FORMAT_NV12
        };

        let out_desc = D3D11_TEXTURE2D_DESC {
            Width: output_width,
            Height: output_height,
            MipLevels: 1,
            ArraySize: 1,
            Format: output_format,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: D3D11_BIND_RENDER_TARGET.0 as u32,
            CPUAccessFlags: 0,
            MiscFlags: 0,
        };
        let mut output_textures = Vec::with_capacity(OUTPUT_POOL_SIZE);
        for slot in 0..OUTPUT_POOL_SIZE {
            let mut texture = None;
            unsafe { device.CreateTexture2D(&out_desc, None, Some(&mut texture)) }.map_err(
                |error| format!("CreateTexture2D(output {output_format:?} slot {slot}): {error}"),
            )?;
            output_textures.push(texture.ok_or_else(|| {
                format!("CreateTexture2D(output slot {slot}) returned no texture")
            })?);
        }

        // Probe enumerator + output view creation upfront so unsupported devices fail early.
        let probe_desc = content_desc(
            output_width,
            output_height,
            output_width,
            output_height,
            fps,
        );
        let probe_enum = unsafe { video_device.CreateVideoProcessorEnumerator(&probe_desc) }
            .map_err(|error| format!("CreateVideoProcessorEnumerator(probe): {error}"))?;
        let out_support = unsafe { probe_enum.CheckVideoProcessorFormat(output_format) }
            .map_err(|error| format!("CheckVideoProcessorFormat({output_format:?}): {error}"))?;
        if out_support & (D3D11_VIDEO_PROCESSOR_FORMAT_SUPPORT_OUTPUT.0 as u32) == 0 {
            return Err(format!(
                "D3D11 VideoProcessor does not support output format {output_format:?}"
            ));
        }
        let vpov_desc = output_view_desc();
        let mut probe_view = None;
        unsafe {
            video_device.CreateVideoProcessorOutputView(
                &output_textures[0],
                &probe_enum,
                &vpov_desc,
                Some(&mut probe_view),
            )
        }
        .map_err(|error| format!("CreateVideoProcessorOutputView(probe): {error}"))?;
        drop(probe_view);
        drop(probe_enum);

        Ok(Self {
            context: context.clone(),
            video_device,
            video_context,
            video_context1,
            output_width,
            output_height,
            hdr,
            fps,
            quality,
            output_format,
            output_textures,
            processor: None,
            cached_input: None,
            next_slot: 0,
            frame_index: 0,
        })
    }

    /// Hardware-scales and colour-converts `input` into the next NV12/P010 texture in the
    /// 4-slot ring pool and returns a COM reference to that output texture.
    pub fn convert(&mut self, input: &ID3D11Texture2D) -> Result<ID3D11Texture2D, String> {
        let mut src_desc = D3D11_TEXTURE2D_DESC::default();
        unsafe { input.GetDesc(&mut src_desc) };
        if src_desc.Width == 0 || src_desc.Height == 0 {
            return Err(format!(
                "invalid GPU input texture dimensions {}x{}",
                src_desc.Width, src_desc.Height
            ));
        }

        self.ensure_processor(src_desc.Width, src_desc.Height, src_desc.Format)?;

        let input_view = match &self.cached_input {
            Some((cached_tex, cached_view)) if cached_tex == input => cached_view.clone(),
            _ => {
                let enumerator = &self
                    .processor
                    .as_ref()
                    .expect("processor initialized")
                    .enumerator;
                let vpiv_desc = D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC {
                    FourCC: 0,
                    ViewDimension: D3D11_VPIV_DIMENSION_TEXTURE2D,
                    Anonymous: D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0 {
                        Texture2D: D3D11_TEX2D_VPIV {
                            MipSlice: 0,
                            ArraySlice: 0,
                        },
                    },
                };
                let mut view = None;
                unsafe {
                    self.video_device.CreateVideoProcessorInputView(
                        input,
                        enumerator,
                        &vpiv_desc,
                        Some(&mut view),
                    )
                }
                .map_err(|error| format!("CreateVideoProcessorInputView: {error}"))?;
                let view = view.ok_or("CreateVideoProcessorInputView returned no view")?;
                self.cached_input = Some((input.clone(), view.clone()));
                view
            }
        };

        let slot = self.next_slot;
        let state = self.processor.as_mut().expect("processor initialized");
        let mut stream = D3D11_VIDEO_PROCESSOR_STREAM {
            Enable: true.into(),
            OutputIndex: 0,
            InputFrameOrField: 0,
            PastFrames: 0,
            FutureFrames: 0,
            ppPastSurfaces: null_mut(),
            pInputSurface: ManuallyDrop::new(Some(input_view)),
            ppFutureSurfaces: null_mut(),
            ppPastSurfacesRight: null_mut(),
            pInputSurfaceRight: ManuallyDrop::new(None),
            ppFutureSurfacesRight: null_mut(),
        };
        let blit = || unsafe {
            self.video_context.VideoProcessorBlt(
                &state.processor,
                &state.output_views[slot],
                self.frame_index,
                slice::from_ref(&stream),
            )
        };
        let mut blt_result = blit();
        if blt_result.is_err() && state.edge_enhancement {
            // A driver may expose a filter that fails with a specific format pair.
            // Retry this surface once without it, then keep the normal GPU path.
            unsafe {
                self.video_context.VideoProcessorSetStreamFilter(
                    &state.processor,
                    0,
                    D3D11_VIDEO_PROCESSOR_FILTER_EDGE_ENHANCEMENT,
                    false,
                    0,
                );
            }
            state.edge_enhancement = false;
            eprintln!("lunet-host: D3D11 edge enhancement failed; retrying without the filter");
            blt_result = blit();
        }
        // Always release the COM reference stored inside ManuallyDrop.
        unsafe {
            ManuallyDrop::drop(&mut stream.pInputSurface);
        }
        blt_result.map_err(|error| format!("VideoProcessorBlt: {error}"))?;
        // Flush so the async hardware MF encoder sharing this device observes the completed blit.
        unsafe { self.context.Flush() };

        self.frame_index = self.frame_index.wrapping_add(1);
        self.next_slot = (slot + 1) % OUTPUT_POOL_SIZE;
        Ok(self.output_textures[slot].clone())
    }

    fn ensure_processor(
        &mut self,
        input_width: u32,
        input_height: u32,
        input_format: DXGI_FORMAT,
    ) -> Result<(), String> {
        if let Some(state) = &self.processor
            && state.input_width == input_width
            && state.input_height == input_height
            && state.input_format == input_format
        {
            return Ok(());
        }

        if !matches!(
            input_format,
            DXGI_FORMAT_B8G8R8A8_UNORM
                | DXGI_FORMAT_R10G10B10A2_UNORM
                | DXGI_FORMAT_R16G16B16A16_FLOAT
        ) {
            return Err(format!(
                "unsupported GPU input texture format {input_format:?}"
            ));
        }

        let desc = content_desc(
            input_width,
            input_height,
            self.output_width,
            self.output_height,
            self.fps,
        );
        let enumerator = unsafe { self.video_device.CreateVideoProcessorEnumerator(&desc) }
            .map_err(|error| format!("CreateVideoProcessorEnumerator: {error}"))?;

        let in_support = unsafe { enumerator.CheckVideoProcessorFormat(input_format) }
            .map_err(|error| format!("CheckVideoProcessorFormat({input_format:?}): {error}"))?;
        if in_support & (D3D11_VIDEO_PROCESSOR_FORMAT_SUPPORT_INPUT.0 as u32) == 0 {
            return Err(format!(
                "D3D11 VideoProcessor does not support input format {input_format:?}"
            ));
        }
        let out_support = unsafe { enumerator.CheckVideoProcessorFormat(self.output_format) }
            .map_err(|error| {
                format!(
                    "CheckVideoProcessorFormat({:?}): {error}",
                    self.output_format
                )
            })?;
        if out_support & (D3D11_VIDEO_PROCESSOR_FORMAT_SUPPORT_OUTPUT.0 as u32) == 0 {
            return Err(format!(
                "D3D11 VideoProcessor does not support output format {:?}",
                self.output_format
            ));
        }

        let color_space = self.select_color_space(&enumerator, input_format)?;

        let processor = unsafe { self.video_device.CreateVideoProcessor(&enumerator, 0) }
            .map_err(|error| format!("CreateVideoProcessor: {error}"))?;

        let vpov_desc = output_view_desc();
        let mut output_views = Vec::with_capacity(OUTPUT_POOL_SIZE);
        for (slot, texture) in self.output_textures.iter().enumerate() {
            let mut view = None;
            unsafe {
                self.video_device.CreateVideoProcessorOutputView(
                    texture,
                    &enumerator,
                    &vpov_desc,
                    Some(&mut view),
                )
            }
            .map_err(|error| format!("CreateVideoProcessorOutputView(slot {slot}): {error}"))?;
            output_views.push(view.ok_or_else(|| {
                format!("CreateVideoProcessorOutputView(slot {slot}) returned no view")
            })?);
        }

        let src_rect = RECT {
            left: 0,
            top: 0,
            right: input_width as i32,
            bottom: input_height as i32,
        };
        let dst_rect = RECT {
            left: 0,
            top: 0,
            right: self.output_width as i32,
            bottom: self.output_height as i32,
        };
        unsafe {
            self.video_context.VideoProcessorSetStreamFrameFormat(
                &processor,
                0,
                D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
            );
            self.video_context
                .VideoProcessorSetStreamAutoProcessingMode(&processor, 0, false);
            self.video_context.VideoProcessorSetStreamSourceRect(
                &processor,
                0,
                true,
                Some(&raw const src_rect),
            );
            self.video_context.VideoProcessorSetStreamDestRect(
                &processor,
                0,
                true,
                Some(&raw const dst_rect),
            );
            self.video_context.VideoProcessorSetOutputTargetRect(
                &processor,
                true,
                Some(&raw const dst_rect),
            );
        }

        match color_space {
            ColorSpaceMode::Modern { input, output } => {
                let vc1 = self
                    .video_context1
                    .as_ref()
                    .expect("video_context1 present for modern color space");
                unsafe {
                    vc1.VideoProcessorSetStreamColorSpace1(&processor, 0, input);
                    vc1.VideoProcessorSetOutputColorSpace1(&processor, output);
                }
            }
            ColorSpaceMode::LegacySdrBt709 => {
                // Input: RGB full range (0..255).
                let input_cs = D3D11_VIDEO_PROCESSOR_COLOR_SPACE {
                    _bitfield: (D3D11_VIDEO_PROCESSOR_NOMINAL_RANGE_0_255.0 as u32) << 4,
                };
                // Output: YCbCr BT.709 (bit 2 = 1), studio/limited range 16..235 (bits 4..5 = 1).
                let output_cs = D3D11_VIDEO_PROCESSOR_COLOR_SPACE {
                    _bitfield: (1u32 << 2)
                        | ((D3D11_VIDEO_PROCESSOR_NOMINAL_RANGE_16_235.0 as u32) << 4),
                };
                unsafe {
                    self.video_context
                        .VideoProcessorSetStreamColorSpace(&processor, 0, &input_cs);
                    self.video_context
                        .VideoProcessorSetOutputColorSpace(&processor, &output_cs);
                }
            }
        }

        let edge_enhancement = if self.quality == EncoderQuality::Quality
            && !self.hdr
            && input_format == DXGI_FORMAT_B8G8R8A8_UNORM
            && input_width >= self.output_width
            && input_height >= self.output_height
            && (input_width > self.output_width || input_height > self.output_height)
        {
            enable_edge_enhancement(&self.video_context, &enumerator, &processor)
        } else {
            false
        };
        // Drop any cached VPIV from a previous enumerator before installing the new state.
        self.cached_input = None;
        self.processor = Some(ProcessorState {
            enumerator,
            processor,
            output_views,
            input_width,
            input_height,
            input_format,
            edge_enhancement,
        });
        Ok(())
    }

    fn select_color_space(
        &self,
        enumerator: &ID3D11VideoProcessorEnumerator,
        input_format: DXGI_FORMAT,
    ) -> Result<ColorSpaceMode, String> {
        let input_cs = match (input_format, self.hdr) {
            (DXGI_FORMAT_R16G16B16A16_FLOAT, _) => DXGI_COLOR_SPACE_RGB_FULL_G10_NONE_P709,
            (DXGI_FORMAT_R10G10B10A2_UNORM, true) => DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020,
            (DXGI_FORMAT_B8G8R8A8_UNORM, _) | (DXGI_FORMAT_R10G10B10A2_UNORM, false) => {
                DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709
            }
            _ => {
                return Err(format!(
                    "unsupported GPU input format {input_format:?} for color space selection"
                ));
            }
        };

        let needs_modern = self.hdr || input_format == DXGI_FORMAT_R16G16B16A16_FLOAT;
        if self.video_context1.is_none() {
            if needs_modern {
                return Err(format!(
                    "ID3D11VideoContext1 is required to convert {input_format:?} to {:?}",
                    self.output_format
                ));
            }
            return Ok(ColorSpaceMode::LegacySdrBt709);
        }

        let output_candidates: &[DXGI_COLOR_SPACE_TYPE] = if self.hdr {
            &[
                DXGI_COLOR_SPACE_YCBCR_STUDIO_G2084_LEFT_P2020,
                DXGI_COLOR_SPACE_YCBCR_STUDIO_G2084_TOPLEFT_P2020,
            ]
        } else {
            &[DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P709]
        };

        if let Ok(enum1) = enumerator.cast::<ID3D11VideoProcessorEnumerator1>() {
            for &output_cs in output_candidates {
                let supported = unsafe {
                    enum1.CheckVideoProcessorFormatConversion(
                        input_format,
                        input_cs,
                        self.output_format,
                        output_cs,
                    )
                };
                if supported.is_ok_and(|ok| ok.as_bool()) {
                    return Ok(ColorSpaceMode::Modern {
                        input: input_cs,
                        output: output_cs,
                    });
                }
            }
            if needs_modern {
                return Err(format!(
                    "D3D11 VideoProcessor does not support {input_format:?} ({input_cs:?}) -> {:?} conversion",
                    self.output_format
                ));
            }
            return Ok(ColorSpaceMode::LegacySdrBt709);
        }

        if needs_modern {
            return Err(format!(
                "ID3D11VideoProcessorEnumerator1 unavailable to verify {input_format:?} -> {:?} conversion",
                self.output_format
            ));
        }

        Ok(ColorSpaceMode::Modern {
            input: input_cs,
            output: output_candidates[0],
        })
    }
}

/// Limit the optional filter to a tenth of the driver's positive range. Skip
/// drivers with coarse steps or an ambiguous neutral point to avoid strong halos.
fn mild_edge_level(range: D3D11_VIDEO_PROCESSOR_FILTER_RANGE) -> Option<i32> {
    (range.Default == 0
        && range.Minimum <= 0
        && range.Maximum >= 10
        && range.Multiplier.is_finite()
        && range.Multiplier > 0.0)
        .then_some(range.Maximum / 10)
}

fn enable_edge_enhancement(
    context: &ID3D11VideoContext,
    enumerator: &ID3D11VideoProcessorEnumerator,
    processor: &ID3D11VideoProcessor,
) -> bool {
    let mut caps = D3D11_VIDEO_PROCESSOR_CAPS::default();
    if unsafe { enumerator.GetVideoProcessorCaps(&mut caps) }.is_err()
        || caps.FilterCaps & D3D11_VIDEO_PROCESSOR_FILTER_CAPS_EDGE_ENHANCEMENT.0 as u32 == 0
    {
        return false;
    }
    let filter = D3D11_VIDEO_PROCESSOR_FILTER_EDGE_ENHANCEMENT;
    let Some(level) = (unsafe { enumerator.GetVideoProcessorFilterRange(filter) })
        .ok()
        .and_then(mild_edge_level)
    else {
        return false;
    };
    let mut enabled = BOOL::default();
    let mut applied = 0;
    unsafe {
        context.VideoProcessorSetStreamFilter(processor, 0, filter, true, level);
        context.VideoProcessorGetStreamFilter(processor, 0, filter, &mut enabled, &mut applied);
        if !enabled.as_bool() || applied != level {
            context.VideoProcessorSetStreamFilter(processor, 0, filter, false, 0);
            return false;
        }
    }
    eprintln!("lunet-host: D3D11 downscale edge enhancement enabled at level {level}");
    true
}

fn content_desc(
    input_width: u32,
    input_height: u32,
    output_width: u32,
    output_height: u32,
    fps: u32,
) -> D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
    D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
        InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
        InputFrameRate: DXGI_RATIONAL {
            Numerator: fps,
            Denominator: 1,
        },
        InputWidth: input_width,
        InputHeight: input_height,
        OutputFrameRate: DXGI_RATIONAL {
            Numerator: fps,
            Denominator: 1,
        },
        OutputWidth: output_width,
        OutputHeight: output_height,
        Usage: D3D11_VIDEO_USAGE_PLAYBACK_NORMAL,
    }
}

fn output_view_desc() -> D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC {
    D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC {
        ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2D,
        Anonymous: D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC_0 {
            Texture2D: D3D11_TEX2D_VPOV { MipSlice: 0 },
        },
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use windows::Win32::{
        Foundation::HMODULE,
        Graphics::{
            Direct3D::{D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP},
            Direct3D11::{
                D3D11_CPU_ACCESS_READ, D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                D3D11_CREATE_DEVICE_VIDEO_SUPPORT, D3D11_MAP_READ, D3D11_MAPPED_SUBRESOURCE,
                D3D11_SDK_VERSION, D3D11_SUBRESOURCE_DATA, D3D11_USAGE_STAGING, D3D11CreateDevice,
            },
            Dxgi::IDXGIAdapter,
        },
    };

    fn create_test_d3d11_device() -> (ID3D11Device, ID3D11DeviceContext) {
        let attempts = [
            (
                D3D_DRIVER_TYPE_HARDWARE,
                D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
            ),
            (
                D3D_DRIVER_TYPE_WARP,
                D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
            ),
            (D3D_DRIVER_TYPE_WARP, D3D11_CREATE_DEVICE_BGRA_SUPPORT),
        ];
        for (driver_type, flags) in attempts {
            let mut device = None;
            let mut context = None;
            let created = unsafe {
                D3D11CreateDevice(
                    None::<&IDXGIAdapter>,
                    driver_type,
                    HMODULE::default(),
                    flags,
                    None,
                    D3D11_SDK_VERSION,
                    Some(&mut device),
                    None,
                    Some(&mut context),
                )
            };
            if created.is_ok()
                && let (Some(device), Some(context)) = (device, context)
                && GpuColorConverter::new(
                    &device,
                    &context,
                    16,
                    16,
                    false,
                    60,
                    EncoderQuality::Balanced,
                )
                .is_ok()
            {
                return (device, context);
            }
        }
        panic!("neither hardware nor WARP D3D11 device supports ID3D11VideoDevice");
    }

    fn create_bgra_texture(
        device: &ID3D11Device,
        width: u32,
        height: u32,
        pixels: &[u8],
    ) -> ID3D11Texture2D {
        assert_eq!(pixels.len(), (width * height * 4) as usize);
        let desc = D3D11_TEXTURE2D_DESC {
            Width: width,
            Height: height,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_DEFAULT,
            // CreateVideoProcessorInputView requires RENDER_TARGET/DECODER/UAV or 0 (never SRV-only).
            BindFlags: D3D11_BIND_RENDER_TARGET.0 as u32,
            CPUAccessFlags: 0,
            MiscFlags: 0,
        };
        let init_data = D3D11_SUBRESOURCE_DATA {
            pSysMem: pixels.as_ptr().cast(),
            SysMemPitch: width * 4,
            SysMemSlicePitch: 0,
        };
        let mut texture = None;
        unsafe { device.CreateTexture2D(&desc, Some(&raw const init_data), Some(&mut texture)) }
            .expect("create BGRA test texture");
        texture.expect("BGRA texture present")
    }

    fn solid_bgra_texture(
        device: &ID3D11Device,
        width: u32,
        height: u32,
        bgra: [u8; 4],
    ) -> ID3D11Texture2D {
        let pixels = bgra.repeat((width * height) as usize);
        create_bgra_texture(device, width, height, &pixels)
    }

    pub(in crate::win) fn readback_nv12(
        device: &ID3D11Device,
        context: &ID3D11DeviceContext,
        texture: &ID3D11Texture2D,
    ) -> (Vec<u8>, Vec<u8>, u32, u32) {
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        unsafe { texture.GetDesc(&mut desc) };
        assert_eq!(desc.Format, DXGI_FORMAT_NV12);
        let staging_desc = D3D11_TEXTURE2D_DESC {
            Usage: D3D11_USAGE_STAGING,
            BindFlags: 0,
            CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
            MiscFlags: 0,
            ..desc
        };
        let mut staging = None;
        unsafe { device.CreateTexture2D(&staging_desc, None, Some(&mut staging)) }
            .expect("create NV12 staging texture");
        let staging = staging.expect("staging texture present");
        unsafe { context.CopyResource(&staging, texture) };
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        unsafe { context.Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped)) }
            .expect("map NV12 staging texture");

        let (width, height) = (desc.Width as usize, desc.Height as usize);
        let pitch = mapped.RowPitch as usize;
        let base = mapped.pData as *const u8;
        let mut y_plane = Vec::with_capacity(width * height);
        for row in 0..height {
            let line = unsafe { slice::from_raw_parts(base.add(row * pitch), width) };
            y_plane.extend_from_slice(line);
        }
        let mut uv_plane = Vec::with_capacity(width * (height / 2));
        for row in 0..(height / 2) {
            let line = unsafe { slice::from_raw_parts(base.add((height + row) * pitch), width) };
            uv_plane.extend_from_slice(line);
        }
        unsafe { context.Unmap(&staging, 0) };
        (y_plane, uv_plane, desc.Width, desc.Height)
    }

    #[test]
    fn realtime_conversion_honours_the_session_rate_and_limits_edge_gain() {
        let desc = content_desc(2560, 1440, 1920, 1080, 120);
        assert_eq!(desc.InputFrameRate.Numerator, 120);
        assert_eq!(desc.OutputFrameRate.Numerator, 120);
        assert_eq!(desc.Usage, D3D11_VIDEO_USAGE_PLAYBACK_NORMAL);
        let range = D3D11_VIDEO_PROCESSOR_FILTER_RANGE {
            Minimum: 0,
            Maximum: 100,
            Default: 0,
            Multiplier: 1.0,
        };
        assert_eq!(mild_edge_level(range), Some(10));
        assert_eq!(
            mild_edge_level(D3D11_VIDEO_PROCESSOR_FILTER_RANGE {
                Maximum: 4,
                ..range
            }),
            None
        );
        assert_eq!(
            mild_edge_level(D3D11_VIDEO_PROCESSOR_FILTER_RANGE {
                Default: 50,
                ..range
            }),
            None
        );
        assert_eq!(
            mild_edge_level(D3D11_VIDEO_PROCESSOR_FILTER_RANGE {
                Multiplier: f32::NAN,
                ..range
            }),
            None
        );
    }

    #[test]
    fn rejects_zero_and_odd_output_dimensions() {
        let (device, context) = create_test_d3d11_device();
        for (width, height, fps) in [
            (0, 64, 60),
            (64, 0, 60),
            (63, 64, 60),
            (64, 65, 60),
            (1, 2, 60),
            (64, 64, 0),
        ] {
            assert!(
                GpuColorConverter::new(
                    &device,
                    &context,
                    width,
                    height,
                    false,
                    fps,
                    EncoderQuality::Balanced
                )
                .is_err()
            );
        }
    }

    #[test]
    fn converts_bgra8_to_nv12_bt709_limited_and_rotates_ring_pool() {
        let (device, context) = create_test_d3d11_device();
        let mut converter = GpuColorConverter::new(
            &device,
            &context,
            64,
            64,
            false,
            60,
            EncoderQuality::Balanced,
        )
        .expect("open SDR converter");

        let cases = [
            ("black", [0u8, 0, 0, 255], 12..=20, 124..=132, 124..=132),
            (
                "white",
                [255, 255, 255, 255],
                230..=240,
                124..=132,
                124..=132,
            ),
            ("red", [0, 0, 255, 255], 55..=72, 94..=112, 232..=248),
            ("blue", [255, 0, 0, 255], 24..=42, 232..=248, 110..=126),
        ];

        let mut ring_ptrs = Vec::new();
        for (label, bgra, y_range, u_range, v_range) in cases {
            let input = solid_bgra_texture(&device, 64, 64, bgra);
            let output = converter.convert(&input).expect("convert BGRA8 -> NV12");
            ring_ptrs.push(output.as_raw() as usize);

            let (y_plane, uv_plane, w, h) = readback_nv12(&device, &context, &output);
            assert_eq!((w, h), (64, 64));
            let center_y = y_plane[32 * 64 + 32];
            let center_u = uv_plane[16 * 64 + 32];
            let center_v = uv_plane[16 * 64 + 33];
            assert!(
                y_range.contains(&center_y),
                "{label}: Y={center_y} not in {y_range:?}"
            );
            assert!(
                u_range.contains(&center_u),
                "{label}: U={center_u} not in {u_range:?}"
            );
            assert!(
                v_range.contains(&center_v),
                "{label}: V={center_v} not in {v_range:?}"
            );
        }

        // All 4 slots in the ring pool must be distinct textures.
        let mut unique = ring_ptrs.clone();
        unique.sort_unstable();
        unique.dedup();
        assert_eq!(unique.len(), OUTPUT_POOL_SIZE);

        // The 5th conversion wraps cleanly back to slot 0.
        let fifth_input = solid_bgra_texture(&device, 64, 64, [0, 0, 0, 255]);
        let fifth_output = converter.convert(&fifth_input).expect("5th convert");
        assert_eq!(fifth_output.as_raw() as usize, ring_ptrs[0]);
    }

    #[test]
    fn scales_bgra8_and_handles_dynamic_input_size_changes() {
        let (device, context) = create_test_d3d11_device();
        let mut converter = GpuColorConverter::new(
            &device,
            &context,
            64,
            32,
            false,
            60,
            EncoderQuality::Quality,
        )
        .expect("open SDR converter");

        // 128x64 -> 64x32 downscale with left half black and right half white.
        let mut split_pixels = vec![0u8; 128 * 64 * 4];
        for y in 0..64 {
            for x in 0..128 {
                let offset = (y * 128 + x) * 4;
                let value = if x < 64 { 0u8 } else { 255u8 };
                split_pixels[offset] = value;
                split_pixels[offset + 1] = value;
                split_pixels[offset + 2] = value;
                split_pixels[offset + 3] = 255;
            }
        }
        let downscale_in = create_bgra_texture(&device, 128, 64, &split_pixels);
        let downscale_out = converter
            .convert(&downscale_in)
            .expect("128x64 -> 64x32 downscale");
        let (y_plane, _, w, h) = readback_nv12(&device, &context, &downscale_out);
        assert_eq!((w, h), (64, 32));
        let left_y = y_plane[16 * 64 + 8];
        let right_y = y_plane[16 * 64 + 56];
        assert!((12..=20).contains(&left_y), "left_y={left_y}");
        assert!((230..=240).contains(&right_y), "right_y={right_y}");

        // Dynamic input size change: 32x16 -> 64x32 upscale (rebuilds processor cleanly).
        let upscale_in = solid_bgra_texture(&device, 32, 16, [255, 255, 255, 255]);
        let upscale_out = converter
            .convert(&upscale_in)
            .expect("32x16 -> 64x32 upscale after size change");
        assert!(!converter.processor.as_ref().unwrap().edge_enhancement);
        let (y_plane, _, w, h) = readback_nv12(&device, &context, &upscale_out);
        assert_eq!((w, h), (64, 32));
        assert!((230..=240).contains(&y_plane[16 * 64 + 32]));

        // Dynamic odd input size (65x33 -> 64x32): must either convert cleanly or return Err,
        // never panic or leave the converter unusable for subsequent valid frames.
        let odd_in = solid_bgra_texture(&device, 65, 33, [255, 255, 255, 255]);
        if let Ok(odd_out) = converter.convert(&odd_in) {
            let (y_plane, _, w, h) = readback_nv12(&device, &context, &odd_out);
            assert_eq!((w, h), (64, 32));
            assert!((230..=240).contains(&y_plane[16 * 64 + 32]));
        }

        // Subsequent even-sized frame after odd input still converts cleanly.
        let recovery_in = solid_bgra_texture(&device, 96, 48, [0, 0, 0, 255]);
        let recovery_out = converter
            .convert(&recovery_in)
            .expect("96x48 -> 64x32 after odd size");
        let (y_plane, _, _, _) = readback_nv12(&device, &context, &recovery_out);
        assert!((12..=20).contains(&y_plane[16 * 64 + 32]));
    }
}
