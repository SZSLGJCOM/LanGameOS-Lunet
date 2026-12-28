//! System-memory input keeps the staged texture for mode changes and only maps
//! visible rows when a new conversion is needed.

use super::{
    CapturedPixelFormat, D3D11_TEXTURE2D_DESC, DXGI_SAMPLE_DESC, ID3D11Device, ID3D11DeviceContext,
    ID3D11Texture2D, captured_pixel_format,
};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_CPU_ACCESS_READ, D3D11_MAP_READ, D3D11_MAPPED_SUBRESOURCE, D3D11_USAGE_STAGING,
};

#[derive(Default)]
pub(super) struct Staging(Option<DesktopTexture>);

struct DesktopTexture {
    texture: ID3D11Texture2D,
    size: (usize, usize),
    format: CapturedPixelFormat,
}

impl Staging {
    pub(super) fn copy_from(
        &mut self,
        device: &ID3D11Device,
        context: &ID3D11DeviceContext,
        source: &ID3D11Texture2D,
    ) -> Result<(), String> {
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        unsafe { source.GetDesc(&mut desc) };
        let size = (desc.Width as usize, desc.Height as usize);
        let format = captured_pixel_format(desc.Format)?;
        if self
            .0
            .as_ref()
            .is_none_or(|t| t.size != size || t.format != format)
        {
            let staging_desc = D3D11_TEXTURE2D_DESC {
                Width: desc.Width,
                Height: desc.Height,
                MipLevels: 1,
                ArraySize: 1,
                Format: desc.Format,
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                Usage: D3D11_USAGE_STAGING,
                CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
                ..Default::default()
            };
            let mut texture = None;
            unsafe { device.CreateTexture2D(&staging_desc, None, Some(&mut texture)) }
                .map_err(|error| format!("CreateTexture2D(staging): {error}"))?;
            self.0 = Some(DesktopTexture {
                texture: texture.ok_or("CreateTexture2D returned no texture")?,
                size,
                format,
            });
        }
        let target = &self.0.as_ref().expect("staging texture created").texture;
        unsafe { context.CopyResource(target, source) };
        Ok(())
    }

    pub(super) fn map<'a>(
        &'a mut self,
        context: &'a ID3D11DeviceContext,
    ) -> Result<MappedDesktop<'a>, String> {
        let desktop = self.0.as_ref().ok_or("no staged desktop frame")?;
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        unsafe { context.Map(&desktop.texture, 0, D3D11_MAP_READ, 0, Some(&mut mapped)) }
            .map_err(|error| format!("Map(staging): {error}"))?;
        let row_bytes = desktop.size.0 * desktop.format.bytes_per_pixel();
        let frame = MappedDesktop {
            context,
            desktop,
            mapped,
            row_bytes,
        };
        if mapped.pData.is_null() || (mapped.RowPitch as usize) < row_bytes {
            return Err("invalid mapped desktop row layout".into());
        }
        Ok(frame)
    }
}

pub struct MappedDesktop<'a> {
    context: &'a ID3D11DeviceContext,
    desktop: &'a DesktopTexture,
    mapped: D3D11_MAPPED_SUBRESOURCE,
    row_bytes: usize,
}

impl MappedDesktop<'_> {
    pub fn size(&self) -> (usize, usize) {
        self.desktop.size
    }

    pub fn format(&self) -> CapturedPixelFormat {
        self.desktop.format
    }

    #[inline]
    pub fn row(&self, y: usize) -> &[u8] {
        assert!(y < self.desktop.size.1);
        // SAFETY: Map keeps the texture readable until Drop. Only the initialized
        // pixels in this row are exposed. Driver padding can be uninitialized.
        unsafe {
            let base = self.mapped.pData.cast::<u8>();
            std::slice::from_raw_parts(base.add(y * self.mapped.RowPitch as usize), self.row_bytes)
        }
    }
}

impl Drop for MappedDesktop<'_> {
    fn drop(&mut self) {
        unsafe { self.context.Unmap(&self.desktop.texture, 0) };
    }
}
