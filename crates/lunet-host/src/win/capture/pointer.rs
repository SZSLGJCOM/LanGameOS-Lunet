//! The hardware pointer is an independent DXGI plane. Desktop-only frames do not
//! repeat its metadata and position-only updates do not repeat its bitmap.

use super::pointer_gpu::PointerImage;
use windows::{
    Win32::{
        Foundation::{E_INVALIDARG, POINT},
        Graphics::{
            Direct3D11::ID3D11Device,
            Dxgi::{
                DXGI_OUTDUPL_FRAME_INFO, DXGI_OUTDUPL_POINTER_SHAPE_INFO,
                DXGI_OUTDUPL_POINTER_SHAPE_TYPE, DXGI_OUTDUPL_POINTER_SHAPE_TYPE_COLOR,
                DXGI_OUTDUPL_POINTER_SHAPE_TYPE_MASKED_COLOR,
                DXGI_OUTDUPL_POINTER_SHAPE_TYPE_MONOCHROME, IDXGIOutputDuplication,
            },
        },
    },
    core::{Error, Result},
};

#[derive(Default)]
pub(super) struct DesktopPointer {
    position: Option<POINT>,
    image: Option<PointerImage>,
}

impl DesktopPointer {
    pub(super) fn image(&self) -> Option<(POINT, &PointerImage)> {
        Some((self.position?, self.image.as_ref()?))
    }

    pub(super) fn update(
        &mut self,
        device: &ID3D11Device,
        duplication: &IDXGIOutputDuplication,
        frame: &DXGI_OUTDUPL_FRAME_INFO,
    ) -> Result<bool> {
        let size = frame.PointerShapeBufferSize;
        if size != 0 {
            let mut bytes = vec![0u8; size as usize];
            let mut written = 0;
            let mut info = DXGI_OUTDUPL_POINTER_SHAPE_INFO::default();
            unsafe {
                duplication.GetFramePointerShape(
                    size,
                    bytes.as_mut_ptr().cast(),
                    &mut written,
                    &mut info,
                )?;
            }
            bytes.truncate(written as usize);
            let pixels = decode_shape(&info, &bytes)?;
            self.image = Some(PointerImage::upload(device, info.Width, &pixels)?);
        }
        Ok(update_position(&mut self.position, frame) && self.image.is_some())
    }
}

fn update_position(position: &mut Option<POINT>, frame: &DXGI_OUTDUPL_FRAME_INFO) -> bool {
    let previous = *position;
    if frame.LastMouseUpdateTime != 0 {
        // DXGI supplies the top-left corner relative to this output, already adjusted
        // for the hotspot. A hidden plane can also mean the cursor is baked in.
        let pointer = frame.PointerPosition;
        *position = pointer.Visible.as_bool().then_some(pointer.Position);
    }
    previous != *position || (position.is_some() && frame.PointerShapeBufferSize != 0)
}

/// Normalize all three DXGI shapes to BGRA. Alpha zero encodes XOR with the RGB
/// mask, so transparent pixels are zero and a white mask inverts the background.
pub(super) fn decode_shape(
    info: &DXGI_OUTDUPL_POINTER_SHAPE_INFO,
    bytes: &[u8],
) -> Result<Vec<[u8; 4]>> {
    let kind = DXGI_OUTDUPL_POINTER_SHAPE_TYPE(info.Type as i32);
    let mono = kind == DXGI_OUTDUPL_POINTER_SHAPE_TYPE_MONOCHROME;
    let (width, rows, pitch) = (
        info.Width as usize,
        info.Height as usize,
        info.Pitch as usize,
    );
    let height = if mono { rows / 2 } else { rows };
    let row_bytes = if mono { width.div_ceil(8) } else { width * 4 };
    if width == 0
        || height == 0
        || (mono && rows % 2 != 0)
        || pitch < row_bytes
        || rows > bytes.len() / pitch
    {
        return Err(Error::new(
            E_INVALIDARG,
            "invalid DXGI pointer dimensions or pitch",
        ));
    }
    let mut pixels = Vec::with_capacity(width * height);
    for y in 0..height {
        let row = &bytes[y * pitch..][..row_bytes];
        match kind {
            DXGI_OUTDUPL_POINTER_SHAPE_TYPE_MONOCHROME => {
                let xor = &bytes[(y + height) * pitch..];
                for x in 0..width {
                    let bit = 0x80 >> (x % 8);
                    let color = if xor[x / 8] & bit != 0 { 255 } else { 0 };
                    let alpha = if row[x / 8] & bit != 0 { 0 } else { 255 };
                    pixels.push([color, color, color, alpha]);
                }
            }
            DXGI_OUTDUPL_POINTER_SHAPE_TYPE_COLOR
            | DXGI_OUTDUPL_POINTER_SHAPE_TYPE_MASKED_COLOR => {
                for &[b, g, r, a] in row.as_chunks::<4>().0 {
                    pixels.push(if kind == DXGI_OUTDUPL_POINTER_SHAPE_TYPE_MASKED_COLOR {
                        [b, g, r, 255 - a]
                    } else if a == 0 {
                        [0; 4]
                    } else {
                        [b, g, r, a]
                    });
                }
            }
            _ => return Err(Error::new(E_INVALIDARG, "unknown DXGI pointer shape type")),
        }
    }
    Ok(pixels)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pointer_only_frames_refresh_on_move_reshape_and_hide() {
        let mut position = None;
        let mut update = DXGI_OUTDUPL_FRAME_INFO {
            LastMouseUpdateTime: 1,
            ..Default::default()
        };
        update.PointerPosition.Visible = true.into();
        update.PointerPosition.Position = POINT { x: -3, y: 8 };
        assert!(update_position(&mut position, &update));
        assert!(!update_position(
            &mut position,
            &DXGI_OUTDUPL_FRAME_INFO::default()
        ));
        assert_eq!(position, Some(POINT { x: -3, y: 8 }));
        assert!(!update_position(&mut position, &update));
        update.PointerPosition.Position.x = 15;
        assert!(update_position(&mut position, &update));
        update.PointerShapeBufferSize = 64;
        assert!(update_position(&mut position, &update));
        update.PointerShapeBufferSize = 0;
        update.PointerPosition.Visible = false.into();
        assert!(update_position(&mut position, &update));
        assert_eq!(position, None);
        assert!(!update_position(&mut position, &update));
    }

    #[test]
    fn mono_and_xor_planes_have_separate_padded_scanlines() {
        let mut info = DXGI_OUTDUPL_POINTER_SHAPE_INFO {
            Type: DXGI_OUTDUPL_POINTER_SHAPE_TYPE_MONOCHROME.0 as u32,
            Width: 4,
            Height: 2,
            Pitch: 2,
            ..Default::default()
        };
        let data = [0b00110000, 255, 0b01010000, 0];
        assert_eq!(
            decode_shape(&info, &data).unwrap(),
            [[0, 0, 0, 255], [255; 4], [0; 4], [255, 255, 255, 0]]
        );
        assert!(decode_shape(&info, &data[..3]).is_err());
        info.Height = 1;
        assert!(decode_shape(&info, &data).is_err());
    }

    #[test]
    fn masked_color_uses_xor_but_regular_transparency_ignores_rgb() {
        let mut info = DXGI_OUTDUPL_POINTER_SHAPE_INFO {
            Type: DXGI_OUTDUPL_POINTER_SHAPE_TYPE_MASKED_COLOR.0 as u32,
            Width: 1,
            Height: 2,
            Pitch: 5,
            ..Default::default()
        };
        let mut bytes = [1, 2, 3, 0, 90, 4, 5, 6, 255, 91];
        assert_eq!(
            decode_shape(&info, &bytes).unwrap(),
            [[1, 2, 3, 255], [4, 5, 6, 0]]
        );
        info.Type = DXGI_OUTDUPL_POINTER_SHAPE_TYPE_COLOR.0 as u32;
        bytes[8] = 110;
        assert_eq!(
            decode_shape(&info, &bytes).unwrap(),
            [[0; 4], [4, 5, 6, 110]]
        );
        info.Pitch = 3;
        assert!(decode_shape(&info, &bytes).is_err());
    }
}
