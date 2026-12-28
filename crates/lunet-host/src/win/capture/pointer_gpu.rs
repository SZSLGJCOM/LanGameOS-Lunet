//! Composite only the hardware pointer rectangle on the capture device. The source
//! desktop need not support shader views and never crosses back to the CPU.

use windows::{
    Win32::{
        Foundation::{E_UNEXPECTED, POINT},
        Graphics::{
            Direct3D::{D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST, Fxc::D3DCompile, ID3DBlob},
            Direct3D11::{
                D3D11_BIND_SHADER_RESOURCE, D3D11_BOX, D3D11_SUBRESOURCE_DATA,
                D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT, D3D11_USAGE_IMMUTABLE, D3D11_VIEWPORT,
                ID3D11Device, ID3D11DeviceContext, ID3D11PixelShader, ID3D11RenderTargetView,
                ID3D11ShaderResourceView, ID3D11Texture2D, ID3D11VertexShader,
            },
            Dxgi::Common::{
                DXGI_FORMAT, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_R10G10B10A2_UNORM,
                DXGI_FORMAT_R16G16B16A16_FLOAT, DXGI_SAMPLE_DESC,
            },
        },
    },
    core::{Error, PCSTR, Result, s},
};

fn create<T>(call: impl FnOnce(*mut Option<T>) -> Result<()>) -> Result<T> {
    let mut object = None;
    call(&mut object)?;
    object.ok_or_else(|| Error::from_hresult(E_UNEXPECTED))
}

fn bytecode(blob: &ID3DBlob) -> &[u8] {
    unsafe { std::slice::from_raw_parts(blob.GetBufferPointer().cast(), blob.GetBufferSize()) }
}

fn compile(source: &str, entry: PCSTR, target: PCSTR) -> Result<ID3DBlob> {
    let mut messages = None;
    create(|code| unsafe {
        D3DCompile(
            source.as_ptr().cast(),
            source.len(),
            s!("pointer.hlsl"),
            None,
            None,
            entry,
            target,
            0,
            0,
            code,
            Some(&mut messages),
        )
    })
    .map_err(|error| match messages {
        Some(blob) => Error::new(error.code(), String::from_utf8_lossy(bytecode(&blob))),
        None => error,
    })
}

fn shader_texture(
    device: &ID3D11Device,
    width: u32,
    height: u32,
    format: DXGI_FORMAT,
    data: Option<&D3D11_SUBRESOURCE_DATA>,
) -> Result<(ID3D11Texture2D, ID3D11ShaderResourceView)> {
    let desc = D3D11_TEXTURE2D_DESC {
        Width: width,
        Height: height,
        MipLevels: 1,
        ArraySize: 1,
        Format: format,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Usage: if data.is_some() {
            D3D11_USAGE_IMMUTABLE
        } else {
            D3D11_USAGE_DEFAULT
        },
        BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
        ..Default::default()
    };
    unsafe {
        let texture =
            create(|out| device.CreateTexture2D(&desc, data.map(std::ptr::from_ref), Some(out)))?;
        let view = create(|out| device.CreateShaderResourceView(&texture, None, Some(out)))?;
        Ok((texture, view))
    }
}

pub(super) struct PointerImage {
    width: u32,
    height: u32,
    view: ID3D11ShaderResourceView,
}

impl PointerImage {
    pub(super) fn upload(device: &ID3D11Device, width: u32, pixels: &[[u8; 4]]) -> Result<Self> {
        let height = (pixels.len() / width as usize) as u32;
        let data = D3D11_SUBRESOURCE_DATA {
            pSysMem: pixels.as_ptr().cast(),
            SysMemPitch: width * 4,
            SysMemSlicePitch: 0,
        };
        let (_, view) = shader_texture(
            device,
            width,
            height,
            DXGI_FORMAT_B8G8R8A8_UNORM,
            Some(&data),
        )?;
        Ok(Self {
            width,
            height,
            view,
        })
    }
}

struct Background {
    width: u32,
    height: u32,
    texture: ID3D11Texture2D,
    view: ID3D11ShaderResourceView,
}

pub(super) struct PointerRenderer {
    desktop: D3D11_TEXTURE2D_DESC,
    target: ID3D11RenderTargetView,
    vertex: ID3D11VertexShader,
    pixel: ID3D11PixelShader,
    background: Option<Background>,
}

impl PointerRenderer {
    pub(super) fn new(
        device: &ID3D11Device,
        frame: &ID3D11Texture2D,
        desc: &D3D11_TEXTURE2D_DESC,
    ) -> Result<Self> {
        let mode = match desc.Format {
            DXGI_FORMAT_R16G16B16A16_FLOAT => "#define SCRGB 1\n",
            DXGI_FORMAT_R10G10B10A2_UNORM => "#define HDR10 1\n",
            _ => "",
        };
        let source = format!("{mode}{}", include_str!("pointer.hlsl"));
        let vs = compile(&source, s!("vertex"), s!("vs_4_0"))?;
        let ps = compile(&source, s!("pixel"), s!("ps_4_0"))?;
        unsafe {
            Ok(Self {
                desktop: *desc,
                target: create(|out| device.CreateRenderTargetView(frame, None, Some(out)))?,
                vertex: create(|out| device.CreateVertexShader(bytecode(&vs), None, Some(out)))?,
                pixel: create(|out| device.CreatePixelShader(bytecode(&ps), None, Some(out)))?,
                background: None,
            })
        }
    }

    pub(super) fn draw(
        &mut self,
        context: &ID3D11DeviceContext,
        source: &ID3D11Texture2D,
        position: POINT,
        image: &PointerImage,
    ) -> Result<()> {
        let POINT { x, y } = position;
        let (width, height) = (image.width, image.height);
        let area = D3D11_BOX {
            left: x.max(0) as u32,
            top: y.max(0) as u32,
            front: 0,
            right: x
                .saturating_add_unsigned(width)
                .clamp(0, self.desktop.Width as i32) as u32,
            bottom: y
                .saturating_add_unsigned(height)
                .clamp(0, self.desktop.Height as i32) as u32,
            back: 1,
        };
        if area.left >= area.right || area.top >= area.bottom {
            return Ok(());
        }
        if self
            .background
            .as_ref()
            .is_none_or(|b| (b.width, b.height) != (width, height))
        {
            let device = unsafe { context.GetDevice()? };
            let (texture, view) =
                shader_texture(&device, width, height, self.desktop.Format, None)?;
            self.background = Some(Background {
                width,
                height,
                texture,
                view,
            });
        }
        let background = self
            .background
            .as_ref()
            .expect("pointer background present");
        let viewport = D3D11_VIEWPORT {
            TopLeftX: x as f32,
            TopLeftY: y as f32,
            Width: width as f32,
            Height: height as f32,
            MinDepth: 0.0,
            MaxDepth: 1.0,
        };
        unsafe {
            context.CopySubresourceRegion(
                &background.texture,
                0,
                (area.left as i32 - x) as u32,
                (area.top as i32 - y) as u32,
                0,
                source,
                0,
                Some(&area),
            );
            context.RSSetViewports(Some(&[viewport]));
            context.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            context.VSSetShader(&self.vertex, None);
            context.PSSetShader(&self.pixel, None);
            context.PSSetShaderResources(
                0,
                Some(&[Some(image.view.clone()), Some(background.view.clone())]),
            );
            context.OMSetRenderTargets(Some(&[Some(self.target.clone())]), None);
            context.Draw(3, 0);
            // Release all texture bindings before video processing or the next desktop copy.
            context.OMSetRenderTargets(None, None);
            context.PSSetShaderResources(0, Some(&[None, None]));
        }
        Ok(())
    }
}
