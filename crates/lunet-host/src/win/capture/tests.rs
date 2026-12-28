use super::*;
use pointer_gpu::PointerImage;
use windows::Win32::{
    Foundation::POINT,
    Graphics::{
        Direct3D::D3D_DRIVER_TYPE_WARP, Direct3D11::D3D11_SUBRESOURCE_DATA, Dxgi::IDXGIAdapter,
    },
};

fn packed_pixels(frame: MappedDesktop<'_>) -> Vec<u8> {
    let (width, height) = frame.size();
    let stride = width * frame.format().bytes_per_pixel();
    let mut data = Vec::with_capacity(stride * height);
    for y in 0..height {
        let row = frame.row(y);
        assert_eq!(row.len(), stride);
        data.extend_from_slice(row);
    }
    data
}

#[test]
fn clipped_pointer_preserves_transparency_and_composes_mask_and_alpha() {
    let (mut device, mut context) = (None, None);
    unsafe {
        D3D11CreateDevice(
            None::<&IDXGIAdapter>,
            D3D_DRIVER_TYPE_WARP,
            HMODULE::default(),
            D3D11_CREATE_DEVICE_BGRA_SUPPORT,
            None,
            D3D11_SDK_VERSION,
            Some(&mut device),
            None,
            Some(&mut context),
        )
        .unwrap();
    }
    let (device, context) = (device.unwrap(), context.unwrap());
    let mut pixels = [[255; 4]; 10];
    pixels[6..].copy_from_slice(&[
        [0; 4],
        [255, 255, 255, 0],
        [11, 22, 33, 255],
        [0, 0, 0, 128],
    ]);
    let image = PointerImage::upload(&device, 5, &pixels).unwrap();
    let mut staging = Staging::default();
    assert!(staging.map(&context).is_err());
    for format in [
        DXGI_FORMAT_B8G8R8A8_UNORM,
        DXGI_FORMAT_R16G16B16A16_FLOAT,
        DXGI_FORMAT_R10G10B10A2_UNORM,
    ] {
        let desc = D3D11_TEXTURE2D_DESC {
            Width: 4,
            Height: 2,
            MipLevels: 1,
            ArraySize: 1,
            Format: format,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            BindFlags: D3D11_BIND_RENDER_TARGET.0 as u32,
            ..Default::default()
        };
        let stride = 4 * captured_pixel_format(format).unwrap().bytes_per_pixel();
        let background = if format == DXGI_FORMAT_B8G8R8A8_UNORM {
            [20u8, 40, 60, 255].repeat(8)
        } else {
            vec![0; stride * 2]
        };
        let init = D3D11_SUBRESOURCE_DATA {
            pSysMem: background.as_ptr().cast(),
            SysMemPitch: stride as u32,
            SysMemSlicePitch: 0,
        };
        let (mut source, mut target) = (None, None);
        unsafe {
            device
                .CreateTexture2D(&desc, Some(&init), Some(&mut source))
                .unwrap();
            device
                .CreateTexture2D(&desc, None, Some(&mut target))
                .unwrap();
        }
        let (source, target) = (source.unwrap(), target.unwrap());
        let mut renderer = PointerRenderer::new(&device, &target, &desc).unwrap();
        let mut draw = |x, y| {
            unsafe { context.CopyResource(&target, &source) };
            renderer
                .draw(&context, &source, POINT { x, y }, &image)
                .unwrap();
            staging.copy_from(&device, &context, &target).unwrap();
            let frame = staging.map(&context).unwrap();
            assert_eq!(frame.format(), captured_pixel_format(format).unwrap());
            assert_eq!(frame.size(), (4, 2));
            packed_pixels(frame)
        };
        let frame = draw(-1, -1);
        assert_eq!(frame[stride..], background[stride..]);
        match format {
            DXGI_FORMAT_B8G8R8A8_UNORM => assert_eq!(
                frame[..16],
                [
                    20, 40, 60, 255, 235, 215, 195, 255, 11, 22, 33, 255, 10, 20, 30, 255
                ]
            ),
            DXGI_FORMAT_R16G16B16A16_FLOAT => {
                assert_eq!(frame[8..16], [0, 60, 0, 60, 0, 60, 0, 60])
            }
            DXGI_FORMAT_R10G10B10A2_UNORM => {
                let white = u32::from_le_bytes(frame[4..8].try_into().unwrap());
                assert!((495..=498).contains(&(white & 1023)), "80-nit PQ white");
            }
            _ => unreachable!(),
        }
        let corner = draw(3, 1);
        let last = stride * 2 - stride / 4;
        assert_eq!(corner[..last], background[..last]);
        assert_ne!(corner[last..], background[last..]);
        assert_eq!(draw(-5, 0), background);
    }
}

#[test]
#[ignore = "requires a visible hardware pointer on the primary desktop and a 1440p video processor"]
fn live_desktop_includes_separate_pointer() {
    use crate::win::{
        encoder::EncoderQuality,
        gpu_convert::{GpuColorConverter, tests::readback_nv12},
    };
    let mut capture = DesktopCapture::open(None, false).unwrap();
    let mut converter = GpuColorConverter::new(
        capture.device(),
        capture.context(),
        2560,
        1440,
        false,
        60,
        EncoderQuality::Balanced,
    )
    .unwrap();
    let mut video_luma = |capture: &DesktopCapture| {
        let nv12 = converter.convert(capture.gpu_texture().unwrap()).unwrap();
        readback_nv12(capture.device(), capture.context(), &nv12).0
    };
    let (duplication, info, resource) = capture.acquire_duplication_frame(2000).unwrap().unwrap();
    assert!(
        info.PointerPosition.Visible.as_bool() && info.PointerShapeBufferSize > 0,
        "no separate pointer on the primary output"
    );
    let raw = resource
        .as_ref()
        .unwrap()
        .cast::<ID3D11Texture2D>()
        .unwrap();
    let mut desc = D3D11_TEXTURE2D_DESC::default();
    unsafe { raw.GetDesc(&mut desc) };
    capture
        .staging
        .copy_from(&capture.device, &capture.context, &raw)
        .unwrap();
    let desktop = packed_pixels(capture.map_frame().unwrap());
    let mut shape = windows::Win32::Graphics::Dxgi::DXGI_OUTDUPL_POINTER_SHAPE_INFO::default();
    let mut bytes = vec![0u8; info.PointerShapeBufferSize as usize];
    let mut written = 0;
    unsafe {
        duplication.GetFramePointerShape(
            info.PointerShapeBufferSize,
            bytes.as_mut_ptr().cast(),
            &mut written,
            &mut shape,
        )
    }
    .unwrap();
    let decoded = pointer::decode_shape(&shape, &bytes).unwrap();
    let width = shape.Width as usize;
    let height = decoded.len() / width;
    let check_pointer = |position: POINT, frame: &[u8]| {
        let mut changed = 0;
        assert_eq!(frame.len(), desktop.len());
        let (before, _) = desktop.as_chunks::<4>();
        let (after, _) = frame.as_chunks::<4>();
        for (index, (before, after)) in before.iter().zip(after).enumerate() {
            if before[..3] == after[..3] {
                continue;
            }
            let x = ((index % desc.Width as usize) as i32 - position.x) as usize;
            let y = ((index / desc.Width as usize) as i32 - position.y) as usize;
            assert!(
                x < width && y < height,
                "changed pixels outside the current pointer"
            );
            assert_ne!(
                decoded[y * width + x],
                [0; 4],
                "transparent pointer pixel changed"
            );
            changed += 1;
        }
        eprintln!(
            "DXGI pointer type={}, changed RGB pixels={changed}",
            shape.Type
        );
        assert!(
            changed > 0,
            "hardware pointer missing from the video texture"
        );
    };
    let result = capture.copy_frame(&duplication, &info, resource.clone(), true);
    assert!(matches!(result.unwrap(), CaptureOutcome::NewFrame));
    let visible = video_luma(&capture);
    capture.stage_gpu_frame().unwrap();
    check_pointer(
        info.PointerPosition.Position,
        &packed_pixels(capture.map_frame().unwrap()),
    );
    // Replay position-only and hide events over the same surface without injecting
    // input or storing any desktop pixels outside the test process.
    let mut moved = DXGI_OUTDUPL_FRAME_INFO {
        LastMouseUpdateTime: info.LastMouseUpdateTime + 1,
        PointerPosition: info.PointerPosition,
        ..Default::default()
    };
    moved.PointerPosition.Position.x = if moved.PointerPosition.Position.x < (desc.Width / 2) as i32
    {
        (desc.Width / 2) as i32
    } else {
        0
    };
    moved.PointerPosition.Position.y = (desc.Height / 2) as i32;
    assert!(matches!(
        capture
            .copy_frame(&duplication, &moved, resource.clone(), false)
            .unwrap(),
        CaptureOutcome::NewFrame
    ));
    check_pointer(
        moved.PointerPosition.Position,
        &packed_pixels(capture.map_frame().unwrap()),
    );
    moved.PointerPosition.Visible = false.into();
    assert!(matches!(
        capture
            .copy_frame(&duplication, &moved, resource, true)
            .unwrap(),
        CaptureOutcome::NewFrame
    ));
    unsafe { duplication.ReleaseFrame() }.unwrap();
    capture.stage_gpu_frame().unwrap();
    assert!(
        packed_pixels(capture.map_frame().unwrap()) == desktop,
        "pointer remained on a hidden frame"
    );
    let hidden = video_luma(&capture);
    let changed = visible.iter().zip(&hidden).filter(|(a, b)| a != b).count();
    eprintln!("1440p NV12 changed luma pixels={changed}");
    assert!(changed > 0, "pointer missing after video conversion");
}
