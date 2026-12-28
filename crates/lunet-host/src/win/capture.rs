//! DXGI desktop duplication into GPU video memory (zero-readback path) or system memory
//! fallback (BGRA8, scRGB RGBA16F, or RGB10A2).
//! Supports target display selection (primary, virtual-preferred, or explicit GDI device name)
//! and `IDXGIOutput5::DuplicateOutput1` for HDR desktops with clean fallback to `DuplicateOutput`.

mod pointer;
mod pointer_gpu;
mod staging;
#[cfg(test)]
mod tests;

use pointer::DesktopPointer;
use pointer_gpu::PointerRenderer;
pub use staging::MappedDesktop;
use staging::Staging;
use windows::{
    Win32::{
        Foundation::HMODULE,
        Graphics::{
            Direct3D::D3D_DRIVER_TYPE_UNKNOWN,
            Direct3D11::{
                D3D11_BIND_RENDER_TARGET, D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                D3D11_CREATE_DEVICE_VIDEO_SUPPORT, D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC,
                D3D11_USAGE_DEFAULT, D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext,
                ID3D11Multithread, ID3D11Texture2D,
            },
            Dxgi::{
                Common::{
                    DXGI_FORMAT, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_R10G10B10A2_UNORM,
                    DXGI_FORMAT_R16G16B16A16_FLOAT, DXGI_SAMPLE_DESC,
                },
                CreateDXGIFactory1, DXGI_ERROR_ACCESS_LOST, DXGI_ERROR_WAIT_TIMEOUT,
                DXGI_OUTDUPL_FRAME_INFO, IDXGIFactory1, IDXGIOutput1, IDXGIOutput5,
                IDXGIOutputDuplication, IDXGIResource,
            },
        },
    },
    core::Interface,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub enum CapturedPixelFormat {
    Bgra8,
    Rgba16F,
    Rgb10A2,
}

impl CapturedPixelFormat {
    pub fn bytes_per_pixel(self) -> usize {
        match self {
            Self::Bgra8 | Self::Rgb10A2 => 4,
            Self::Rgba16F => 8,
        }
    }

    pub fn is_hdr(self) -> bool {
        matches!(self, Self::Rgba16F | Self::Rgb10A2)
    }
}

#[derive(Clone, Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CaptureInfo {
    pub adapter: String,
    pub output: String,
    pub width: u32,
    pub height: u32,
    pub hdr_source: bool,
}

pub struct DesktopCapture {
    output: IDXGIOutput1,
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    duplication: Option<IDXGIOutputDuplication>,
    gpu_frame: Option<ID3D11Texture2D>,
    pointer: DesktopPointer,
    pointer_renderer: Option<PointerRenderer>,
    staging: Staging,
    info: CaptureInfo,
    prefer_hdr: bool,
    has_frame: bool,
    pub frames_captured: u64,
    pub access_lost: u64,
}

pub enum CaptureOutcome {
    /// A new image is ready for `map_frame` or `gpu_texture`, depending on the capture path.
    NewFrame,
    /// Nothing changed since the previous image (it stays valid if `has_frame()`).
    Unchanged,
}

fn wide(name: &[u16]) -> String {
    let end = name
        .iter()
        .position(|&unit| unit == 0)
        .unwrap_or(name.len());
    String::from_utf16_lossy(&name[..end])
}

fn captured_pixel_format(format: DXGI_FORMAT) -> Result<CapturedPixelFormat, String> {
    match format {
        DXGI_FORMAT_B8G8R8A8_UNORM => Ok(CapturedPixelFormat::Bgra8),
        DXGI_FORMAT_R16G16B16A16_FLOAT => Ok(CapturedPixelFormat::Rgba16F),
        DXGI_FORMAT_R10G10B10A2_UNORM => Ok(CapturedPixelFormat::Rgb10A2),
        other => Err(format!("desktop format {other:?} is not supported")),
    }
}

impl DesktopCapture {
    /// Opens the matching desktop output (`target_device_name` e.g. `\\.\DISPLAY2`, or `(0, 0)`
    /// primary when `None`), requesting scRGB/10-bit capture when `prefer_hdr` is true.
    pub fn open(target_device_name: Option<&str>, prefer_hdr: bool) -> Result<Self, String> {
        let factory: IDXGIFactory1 = unsafe { CreateDXGIFactory1() }
            .map_err(|error| format!("CreateDXGIFactory1: {error}"))?;
        let mut adapter_index = 0;
        while let Ok(adapter) = unsafe { factory.EnumAdapters1(adapter_index) } {
            adapter_index += 1;
            let mut output_index = 0;
            while let Ok(output) = unsafe { adapter.EnumOutputs(output_index) } {
                output_index += 1;
                let Ok(desc) = (unsafe { output.GetDesc() }) else {
                    continue;
                };
                if !desc.AttachedToDesktop.as_bool() {
                    continue;
                }
                let output_name = wide(&desc.DeviceName);
                let rect = desc.DesktopCoordinates;
                if let Some(target) = target_device_name {
                    if !output_name.eq_ignore_ascii_case(target) {
                        continue;
                    }
                } else if rect.left != 0 || rect.top != 0 || rect.right <= 0 || rect.bottom <= 0 {
                    continue;
                }
                let adapter_desc =
                    unsafe { adapter.GetDesc1() }.map_err(|error| format!("GetDesc1: {error}"))?;
                let output1 = output
                    .cast::<IDXGIOutput1>()
                    .map_err(|error| format!("IDXGIOutput1: {error}"))?;
                let mut device = None;
                let mut context = None;
                let video_created = unsafe {
                    D3D11CreateDevice(
                        &adapter,
                        D3D_DRIVER_TYPE_UNKNOWN,
                        HMODULE::default(),
                        D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
                        None,
                        D3D11_SDK_VERSION,
                        Some(&mut device),
                        None,
                        Some(&mut context),
                    )
                };
                if video_created.is_err() {
                    device = None;
                    context = None;
                    unsafe {
                        D3D11CreateDevice(
                            &adapter,
                            D3D_DRIVER_TYPE_UNKNOWN,
                            HMODULE::default(),
                            D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                            None,
                            D3D11_SDK_VERSION,
                            Some(&mut device),
                            None,
                            Some(&mut context),
                        )
                    }
                    .map_err(|error| format!("D3D11CreateDevice: {error}"))?;
                }
                let device = device.ok_or("D3D11CreateDevice returned no device")?;
                let context = context.ok_or("D3D11CreateDevice returned no context")?;
                if let Ok(multithread) = device
                    .cast::<ID3D11Multithread>()
                    .or_else(|_| context.cast::<ID3D11Multithread>())
                {
                    let _ = unsafe { multithread.SetMultithreadProtected(true) };
                }
                let mut capture = Self {
                    output: output1,
                    device,
                    context,
                    duplication: None,
                    gpu_frame: None,
                    pointer: DesktopPointer::default(),
                    pointer_renderer: None,
                    staging: Staging::default(),
                    info: CaptureInfo {
                        adapter: wide(&adapter_desc.Description),
                        output: output_name,
                        width: (rect.right - rect.left).max(2) as u32,
                        height: (rect.bottom - rect.top).max(2) as u32,
                        hdr_source: false,
                    },
                    prefer_hdr,
                    has_frame: false,
                    frames_captured: 0,
                    access_lost: 0,
                };
                capture.duplicate()?;
                return Ok(capture);
            }
        }
        Err(match target_device_name {
            Some(name) => format!("no desktop-attached output named {name:?} was found"),
            None => "no desktop-attached output at (0, 0) was found".to_owned(),
        })
    }

    fn duplicate(&mut self) -> Result<(), String> {
        self.duplication = None;
        let duplication = if self.prefer_hdr {
            if let Ok(output5) = self.output.cast::<IDXGIOutput5>() {
                let formats = [
                    DXGI_FORMAT_R16G16B16A16_FLOAT,
                    DXGI_FORMAT_R10G10B10A2_UNORM,
                    DXGI_FORMAT_B8G8R8A8_UNORM,
                ];
                match unsafe { output5.DuplicateOutput1(&self.device, 0, &formats) } {
                    Ok(dupl) => dupl,
                    Err(_) => unsafe { self.output.DuplicateOutput(&self.device) }
                        .map_err(|error| format!("DuplicateOutput: {error}"))?,
                }
            } else {
                unsafe { self.output.DuplicateOutput(&self.device) }
                    .map_err(|error| format!("DuplicateOutput: {error}"))?
            }
        } else {
            unsafe { self.output.DuplicateOutput(&self.device) }
                .map_err(|error| format!("DuplicateOutput: {error}"))?
        };
        let desc = unsafe { duplication.GetDesc() };
        self.info.width = desc.ModeDesc.Width;
        self.info.height = desc.ModeDesc.Height;
        // Admission runs before AcquireNextFrame. A requested HDR mode may
        // have fallen back to an SDR duplication surface on this output.
        self.info.hdr_source = matches!(
            desc.ModeDesc.Format,
            DXGI_FORMAT_R16G16B16A16_FLOAT | DXGI_FORMAT_R10G10B10A2_UNORM
        );
        self.duplication = Some(duplication);
        self.pointer = DesktopPointer::default();
        self.pointer_renderer = None;
        self.gpu_frame = None;
        self.has_frame = false;
        self.staging = Staging::default();
        Ok(())
    }

    pub fn info(&self) -> &CaptureInfo {
        &self.info
    }

    pub fn device(&self) -> &ID3D11Device {
        &self.device
    }

    pub fn context(&self) -> &ID3D11DeviceContext {
        &self.context
    }

    pub fn gpu_texture(&self) -> Option<&ID3D11Texture2D> {
        self.gpu_frame.as_ref()
    }

    pub fn has_frame(&self) -> bool {
        self.has_frame
    }

    /// Map only for the duration of CPU colour conversion, after releasing the DXGI frame.
    pub fn map_frame(&mut self) -> Result<MappedDesktop<'_>, String> {
        self.staging.map(&self.context)
    }

    /// Queue a copy into the reusable CPU-readable texture.
    pub fn acquire(&mut self, timeout_ms: u32) -> Result<CaptureOutcome, String> {
        self.acquire_frame(timeout_ms, false)
    }

    /// Acquires the next desktop frame into a GPU-resident `D3D11_USAGE_DEFAULT` texture
    /// (`gpu_texture()`), releasing the DXGI duplication frame immediately with zero staging
    /// texture or desktop readback.
    pub fn acquire_gpu(&mut self, timeout_ms: u32) -> Result<CaptureOutcome, String> {
        self.acquire_frame(timeout_ms, true)
    }

    fn acquire_frame(&mut self, timeout_ms: u32, gpu: bool) -> Result<CaptureOutcome, String> {
        let Some((duplication, frame_info, resource)) =
            self.acquire_duplication_frame(timeout_ms)?
        else {
            return Ok(CaptureOutcome::Unchanged);
        };
        // Fetch the shape while we own the frame. Release even on a failed shape read or draw.
        let result = self.copy_frame(&duplication, &frame_info, resource, gpu);
        let _ = unsafe { duplication.ReleaseFrame() };
        result
    }

    /// Preserve the latest composited desktop when switching to a system-memory encoder.
    pub fn stage_gpu_frame(&mut self) -> Result<(), String> {
        let gpu_frame = self
            .gpu_frame
            .as_ref()
            .ok_or("no GPU frame available to read back")?;
        self.staging
            .copy_from(&self.device, &self.context, gpu_frame)
    }

    fn acquire_duplication_frame(
        &mut self,
        timeout_ms: u32,
    ) -> Result<
        Option<(
            IDXGIOutputDuplication,
            DXGI_OUTDUPL_FRAME_INFO,
            Option<IDXGIResource>,
        )>,
        String,
    > {
        if self.duplication.is_none() {
            self.duplicate()?;
        }
        let duplication = self.duplication.clone().expect("duplication present");
        let mut frame_info = DXGI_OUTDUPL_FRAME_INFO::default();
        let mut resource: Option<IDXGIResource> = None;
        match unsafe { duplication.AcquireNextFrame(timeout_ms, &mut frame_info, &mut resource) } {
            Ok(()) => Ok(Some((duplication, frame_info, resource))),
            Err(error) if error.code() == DXGI_ERROR_WAIT_TIMEOUT => Ok(None),
            Err(error) if error.code() == DXGI_ERROR_ACCESS_LOST => {
                self.access_lost += 1;
                self.duplication = None;
                Ok(None)
            }
            Err(error) => Err(format!("AcquireNextFrame: {error}")),
        }
    }

    fn copy_frame(
        &mut self,
        duplication: &IDXGIOutputDuplication,
        info: &DXGI_OUTDUPL_FRAME_INFO,
        resource: Option<IDXGIResource>,
        gpu: bool,
    ) -> Result<CaptureOutcome, String> {
        let pointer_changed = match self.pointer.update(&self.device, duplication, info) {
            Ok(changed) => changed,
            Err(error) if error.code() == DXGI_ERROR_ACCESS_LOST => {
                self.access_lost += 1;
                self.duplication = None;
                return Ok(CaptureOutcome::Unchanged);
            }
            Err(error) => return Err(format!("DXGI pointer: {error}")),
        };
        if info.LastPresentTime == 0
            && !pointer_changed
            && self.has_frame
            && (!gpu || self.gpu_frame.is_some())
        {
            return Ok(CaptureOutcome::Unchanged);
        }
        let texture = resource
            .ok_or("AcquireNextFrame returned no resource")?
            .cast::<ID3D11Texture2D>()
            .map_err(|error| format!("desktop texture: {error}"))?;
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        unsafe { texture.GetDesc(&mut desc) };
        let pixel_format = captured_pixel_format(desc.Format)?;
        // Even a pointer-only update supplies a clean desktop. Never draw over the previous
        // pointer, and let both encoder paths see exactly the same composed pixels.
        if gpu || self.pointer.image().is_some() {
            self.copy_gpu_frame(&texture, &desc)?;
            if !gpu {
                self.stage_gpu_frame()?;
            }
        } else {
            self.staging
                .copy_from(&self.device, &self.context, &texture)?;
        }
        self.info.hdr_source = pixel_format.is_hdr();
        self.info.width = desc.Width;
        self.info.height = desc.Height;
        self.has_frame = true;
        self.frames_captured += 1;
        Ok(CaptureOutcome::NewFrame)
    }

    fn copy_gpu_frame(
        &mut self,
        texture: &ID3D11Texture2D,
        desc: &D3D11_TEXTURE2D_DESC,
    ) -> Result<(), String> {
        let recreate_gpu_frame = match &self.gpu_frame {
            None => true,
            Some(existing) => {
                let mut gdesc = D3D11_TEXTURE2D_DESC::default();
                unsafe { existing.GetDesc(&mut gdesc) };
                gdesc.Width != desc.Width
                    || gdesc.Height != desc.Height
                    || gdesc.Format != desc.Format
            }
        };
        if recreate_gpu_frame {
            let gpu_desc = D3D11_TEXTURE2D_DESC {
                Width: desc.Width,
                Height: desc.Height,
                MipLevels: 1,
                ArraySize: 1,
                Format: desc.Format,
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                Usage: D3D11_USAGE_DEFAULT,
                // D3D11 CreateVideoProcessorInputView rejects textures created solely with
                // D3D11_BIND_SHADER_RESOURCE; RENDER_TARGET is accepted across HW & WARP.
                BindFlags: D3D11_BIND_RENDER_TARGET.0 as u32,
                CPUAccessFlags: 0,
                MiscFlags: 0,
            };
            let mut gpu_tex = None;
            unsafe {
                self.device
                    .CreateTexture2D(&gpu_desc, None, Some(&mut gpu_tex))
            }
            .map_err(|error| format!("CreateTexture2D(gpu_frame): {error}"))?;
            self.gpu_frame = Some(gpu_tex.ok_or("CreateTexture2D(gpu_frame) returned no texture")?);
            self.pointer_renderer = None;
        }
        let gpu_frame = self.gpu_frame.as_ref().expect("gpu_frame present");
        unsafe { self.context.CopyResource(gpu_frame, texture) };
        if let Some((position, shape)) = self.pointer.image() {
            if self.pointer_renderer.is_none() {
                self.pointer_renderer = Some(
                    PointerRenderer::new(&self.device, gpu_frame, desc)
                        .map_err(|error| format!("create desktop pointer renderer: {error}"))?,
                );
            }
            self.pointer_renderer
                .as_mut()
                .expect("pointer renderer present")
                .draw(&self.context, texture, position, shape)
                .map_err(|error| format!("draw desktop pointer: {error}"))?;
        }
        Ok(())
    }
}
