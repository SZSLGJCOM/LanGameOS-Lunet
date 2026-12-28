//! `zwp_linux_dmabuf_v1`: formats, import validation, and the synchronized read of a committed
//! dma-buf. The global is created with default feedback (smithay version 5) so clients that
//! speak `zwp_linux_dmabuf_feedback_v1` (Chromium Ozone/Wayland) can bind v4+.
//! v3 clients still receive the LINEAR format list from the main tranche.
//!
//! Every CPU read of a guest dma-buf is bracketed by `DMA_BUF_IOCTL_SYNC` START and END; the
//! memory type's HOST_COHERENT flag is never trusted.

use smithay::backend::allocator::dmabuf::{Dmabuf, DmabufMappingMode, DmabufSyncFlags};
use smithay::backend::allocator::{Buffer as _, Format, Fourcc, Modifier};

use super::{PixelSwizzle, ShmFrame, pack_pixel_rows};
use crate::present_cpu_stats::CpuStageSample;
use std::time::Instant;

/// DRM fourcc used by the import contract; unknown codes stay unset (`None`).
pub fn fourcc_raw(code: Fourcc) -> Option<u32> {
    FORMATS.contains(&code).then_some(code as u32)
}

fn modifier_raw(modifier: Modifier) -> u64 {
    if modifier == Modifier::Linear {
        lunet_pc_runtime::present_transfer::DRM_FORMAT_MOD_LINEAR
    } else {
        u64::from(modifier)
    }
}

/// Describe a guest dma-buf for routing. The handle stays borrowed; presenters
/// must dup if a driver consumes an fd (Vulkan dma-buf import already does).
pub fn import_contract(dmabuf: &Dmabuf) -> lunet_pc_runtime::present_transfer::ImportContract {
    use lunet_pc_runtime::present_transfer::ImportContract;
    let format = dmabuf.format();
    ImportContract {
        width: dmabuf.width(),
        height: dmabuf.height(),
        fourcc: fourcc_raw(format.code).unwrap_or(0),
        stride_bytes: dmabuf.strides().next().unwrap_or(0),
        modifier: modifier_raw(format.modifier),
        explicit_in_fence: false,
    }
}

/// Stable identifier in the guest namespace. The guest has no host DRM node.
pub(super) const GUEST_MAIN_DEVICE: u64 = 0x1ff0_0001;

/// Single-plane 32-bit formats the presenter copy understands, linear layout only.
/// Prefer RGBA8/RGBX8 (`Abgr8888`/`Xbgr8888`, `AB24`/`XB24`) first to match Android Gralloc4
/// zero-copy scanout formats before BGRA8/BGRX8 (`AR24`/`XR24`).
const FORMATS: [Fourcc; 4] = [
    Fourcc::Abgr8888,
    Fourcc::Xbgr8888,
    Fourcc::Argb8888,
    Fourcc::Xrgb8888,
];

/// Formats advertised in the feedback main (no-flags) tranche. LINEAR only so
/// v3 clients and the CPU copy path keep a working fallback.
pub(super) fn formats() -> Vec<Format> {
    FORMATS
        .iter()
        .map(|&code| Format {
            code,
            modifier: Modifier::Linear,
        })
        .collect()
}

/// Whether a (fourcc, modifier) pair was advertised on the linux-dmabuf global.
///
/// Compressed host allocations are negotiated separately over Host Export.
pub(super) fn format_is_advertised(code: Fourcc, modifier: Modifier) -> bool {
    modifier == Modifier::Linear && FORMATS.contains(&code)
}

/// Why a linux-dmabuf import should be refused, if at all.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ImportReject {
    /// fourcc or modifier was never advertised; report `invalid_format` (code 4).
    InvalidFormat,
    /// Advertised pair that the CPU/scanout importer still cannot use.
    Unsupported,
}

/// Admission for [`super::LunetCompositor`]'s `dmabuf_imported`.
pub(super) fn import_reject(dmabuf: &Dmabuf) -> Option<ImportReject> {
    import_reject_from(
        dmabuf.format().code,
        dmabuf.format().modifier,
        accepts_import(dmabuf),
    )
}

pub(super) fn import_reject_from(
    code: Fourcc,
    modifier: Modifier,
    accepted: bool,
) -> Option<ImportReject> {
    if accepted {
        None
    } else if !format_is_advertised(code, modifier) {
        Some(ImportReject::InvalidFormat)
    } else {
        Some(ImportReject::Unsupported)
    }
}

fn fourcc_label(code: Fourcc) -> String {
    // drm-fourcc documents this as a #[repr(u32)] enum; it has no From<Fourcc> for u32.
    let raw = code as u32;
    let chars: String = raw
        .to_le_bytes()
        .into_iter()
        .map(|byte| {
            if byte.is_ascii_graphic() {
                char::from(byte)
            } else {
                '.'
            }
        })
        .collect();
    format!("{chars} (0x{raw:08x})")
}

/// One-line reject log: fourcc, modifier, plane count, size, and each plane's offset/stride.
pub(super) fn describe_reject(
    code: Fourcc,
    modifier: Modifier,
    width: u32,
    height: u32,
    planes: &[(u32, u32)],
) -> String {
    let modifier_raw = u64::from(modifier);
    let plane_parts: Vec<String> = planes
        .iter()
        .enumerate()
        .map(|(index, (offset, stride))| {
            format!("plane{index}=offset:{offset},stride:{stride}")
        })
        .collect();
    let plane_detail = if plane_parts.is_empty() {
        "none".to_owned()
    } else {
        plane_parts.join(" ")
    };
    format!(
        "lunet-wl: linux-dmabuf rejected fourcc={} modifier=0x{modifier_raw:016x} planes={} size={width}x{height} {plane_detail}",
        fourcc_label(code),
        planes.len(),
    )
}

pub(super) fn describe_dmabuf_reject(dmabuf: &Dmabuf) -> String {
    let format = dmabuf.format();
    let planes: Vec<(u32, u32)> = dmabuf.offsets().zip(dmabuf.strides()).collect();
    describe_reject(
        format.code,
        format.modifier,
        dmabuf.width(),
        dmabuf.height(),
        &planes,
    )
}

/// Wait for the producer's exclusive fence before the first local read.
/// A missed deadline drops this frame, without changing backend capabilities.
pub fn wait_for_writer(dmabuf: &Dmabuf, budget: std::time::Duration) -> std::io::Result<bool> {
    let fd = dmabuf
        .handles()
        .next()
        .ok_or_else(|| std::io::Error::other("missing dma-buf plane"))?;
    wait_readable(fd, budget)
}

fn wait_readable(
    fd: std::os::fd::BorrowedFd<'_>,
    budget: std::time::Duration,
) -> std::io::Result<bool> {
    use smithay::reexports::rustix::{
        event::{PollFd, PollFlags, Timespec, poll},
        io::Errno,
    };
    let start = std::time::Instant::now();
    let mut fds = [PollFd::new(&fd, PollFlags::IN)];
    loop {
        let remaining = budget.saturating_sub(start.elapsed());
        let timeout = Timespec {
            tv_sec: remaining.as_secs().try_into().unwrap_or(i64::MAX as _),
            tv_nsec: remaining.subsec_nanos().into(),
        };
        match poll(&mut fds, Some(&timeout)) {
            Ok(0) => return Ok(false),
            Ok(_) if fds[0].revents() == PollFlags::IN => return Ok(true),
            Ok(_) => {
                return Err(std::io::Error::other(format!(
                    "dma-buf poll returned {:?}",
                    fds[0].revents()
                )));
            }
            Err(Errno::INTR) if start.elapsed() < budget => continue,
            Err(Errno::INTR) => return Ok(false),
            Err(error) => return Err(error.into()),
        }
    }
}

/// Whether an imported dma-buf can be read by [`dmabuf_frame`] (CPU copy).
pub fn accepts(dmabuf: &Dmabuf) -> bool {
    let format = dmabuf.format();
    FORMATS.contains(&format.code)
        && format.modifier == Modifier::Linear
        && dmabuf.num_planes() == 1
        && dmabuf.width() > 0
        && dmabuf.height() > 0
}

/// Foreign clients get linear buffers. A non-linear layout is usable only
/// when we retain the original hardware buffer with matching plane metadata.
pub fn accepts_import(dmabuf: &Dmabuf) -> bool {
    if accepts(dmabuf) {
        return true;
    }
    #[cfg(target_os = "android")]
    return crate::android::host_ahb_pool::owns_scanout(dmabuf);
    #[cfg(not(target_os = "android"))]
    false
}

/// Map a fourcc to the swizzle present applies while blitting into the window.
pub(super) fn swizzle_of(code: Fourcc) -> Option<PixelSwizzle> {
    PixelSwizzle::from_fourcc(code as u32)
}

/// Keep the mapped bytes inside a single CPU read interval. In particular, a
/// row-copy error still needs END before the producer can reuse the plane.
pub(crate) fn read_linear_plane<T>(
    dmabuf: &Dmabuf,
    copy: impl FnOnce(&[u8], (usize, usize, usize), PixelSwizzle) -> Result<T, String>,
) -> Result<(T, CpuStageSample), String> {
    if !accepts(dmabuf) {
        return Err(format!("unsupported dma-buf {:?}", dmabuf.format()));
    }
    let swizzle = swizzle_of(dmabuf.format().code).ok_or("unsupported fourcc")?;
    let width = dmabuf.width() as usize;
    let height = dmabuf.height() as usize;
    let stride = dmabuf.strides().next().ok_or("dma-buf without a plane")? as usize;
    let start = Instant::now();
    let mapping = dmabuf
        .map_plane(0, DmabufMappingMode::READ)
        .map_err(|e| format!("dma-buf mmap: {e}"))?;
    let mapped = Instant::now();
    dmabuf
        .sync_plane(0, DmabufSyncFlags::START | DmabufSyncFlags::READ)
        .map_err(|e| format!("DMA_BUF_IOCTL_SYNC START: {e}"))?;
    let ready = Instant::now();
    // SAFETY: Smithay maps from the plane offset. The read-only slice cannot
    // escape the callback or outlive the DMA_BUF_IOCTL_SYNC interval.
    let bytes = unsafe { std::slice::from_raw_parts(mapping.ptr().cast::<u8>(), mapping.length()) };
    let result = copy(bytes, (width, height, stride), swizzle);
    let copied = Instant::now();
    dmabuf
        .sync_plane(0, DmabufSyncFlags::END | DmabufSyncFlags::READ)
        .map_err(|e| format!("DMA_BUF_IOCTL_SYNC END: {e}"))?;
    let sample = CpuStageSample {
        width: dmabuf.width(),
        height: dmabuf.height(),
        src_bytes: (stride * height) as u64,
        dmabuf_map_us: (mapped - start).as_micros() as u64,
        sync_us: ((ready - mapped) + copied.elapsed()).as_micros() as u64,
        pixel_copy_us: (copied - ready).as_micros() as u64,
        ..Default::default()
    };
    Ok((result?, sample))
}

pub fn dmabuf_frame(dmabuf: &Dmabuf, out: Vec<u8>) -> Result<ShmFrame, String> {
    let (frame, _) = read_linear_plane(dmabuf, |bytes, (width, height, stride), swizzle| {
        let rgba = pack_pixel_rows(bytes, width, height, stride, dmabuf.y_inverted(), out)
            .ok_or("dma-buf plane is smaller than its row layout")?;
        Ok(ShmFrame {
            width: width as u32,
            height: height as u32,
            rgba,
            swizzle,
            dirty_y: None,
        })
    })?;
    Ok(frame)
}

#[cfg(test)]
mod tests {
    use super::*;

    // Host-origin AFBC buffers can be accepted without advertising them to guest allocators.
    fn observed_scanout() -> Format {
        // AFBC captured on Mali-G710. The host socket negotiates this layout.
        Format {
            code: Fourcc::Abgr8888,
            modifier: Modifier::from(0x0800_0000_0000_0072_u64),
        }
    }

    #[test]
    fn a_timeout_or_closed_writer_does_not_permit_a_read() {
        use std::io::Write;
        use std::os::fd::AsFd;
        use std::os::unix::net::UnixStream;
        use std::time::Duration;
        let (reader, mut writer) = UnixStream::pair().unwrap();
        assert!(!wait_readable(reader.as_fd(), Duration::ZERO).unwrap());
        writer.write_all(&[1]).unwrap();
        assert!(wait_readable(reader.as_fd(), Duration::ZERO).unwrap());
        drop(writer);
        assert!(wait_readable(reader.as_fd(), Duration::ZERO).is_err());
    }

    #[test]
    fn advertises_linear_32bit_formats_only() {
        let formats = formats();
        assert_eq!(formats.len(), 4);
        assert!(formats.iter().all(|f| f.modifier == Modifier::Linear));
    }

    #[test]
    fn packs_rows_without_swizzle_and_maps_fourcc() {
        // One 2x1 row with 4 bytes of stride padding.
        let abgr = [1, 2, 3, 4, 5, 6, 7, 8, 0, 0, 0, 0];
        assert_eq!(
            pack_pixel_rows(&abgr, 2, 1, 12, false, Vec::new()).unwrap(),
            [1, 2, 3, 4, 5, 6, 7, 8]
        );
        assert_eq!(
            swizzle_of(Fourcc::Abgr8888),
            Some(crate::server::PixelSwizzle::Rgba)
        );
        assert_eq!(
            swizzle_of(Fourcc::Xrgb8888),
            Some(crate::server::PixelSwizzle::Bgrx)
        );
        assert_eq!(
            crate::server::PixelSwizzle::Bgrx.to_rgba([1, 2, 3, 0]),
            [3, 2, 1, 0xFF]
        );
        assert!(pack_pixel_rows(&abgr, 4, 1, 12, false, Vec::new()).is_none());
    }

    #[test]
    fn tight_stride_packs_with_one_slice_copy() {
        let src = [9u8, 8, 7, 6, 5, 4, 3, 2];
        assert_eq!(
            pack_pixel_rows(&src, 2, 1, 8, false, Vec::new()).unwrap(),
            src
        );
    }

    #[test]
    fn fourcc_and_linear_modifier_match_the_import_contract() {
        assert_eq!(
            fourcc_raw(Fourcc::Argb8888),
            Some(lunet_pc_runtime::present_transfer::FOURCC_AR24)
        );
        assert_eq!(
            modifier_raw(Modifier::Linear),
            lunet_pc_runtime::present_transfer::DRM_FORMAT_MOD_LINEAR
        );
        assert_eq!(fourcc_raw(Fourcc::Argb8888).is_some(), true);
    }

    #[test]
    fn advertised_pairs_are_linear_cpu_formats_only() {
        assert!(format_is_advertised(Fourcc::Argb8888, Modifier::Linear));
        assert!(format_is_advertised(Fourcc::Abgr8888, Modifier::Linear));
        assert!(format_is_advertised(Fourcc::Xrgb8888, Modifier::Linear));
        assert!(format_is_advertised(Fourcc::Xbgr8888, Modifier::Linear));
        let scanout = observed_scanout();
        assert!(!format_is_advertised(scanout.code, scanout.modifier));
        assert!(!format_is_advertised(
            Fourcc::Xbgr8888,
            Modifier::from(0x0800_0000_0000_0072)
        ));
        assert!(!format_is_advertised(Fourcc::Argb8888, Modifier::Invalid));
        assert!(!format_is_advertised(
            Fourcc::Argb8888,
            Modifier::from(0x0800_0000_0000_0072)
        ));
        assert!(!format_is_advertised(Fourcc::Abgr8888, Modifier::Invalid));
    }

    #[test]
    fn unadvertised_modifier_or_format_is_invalid_format() {
        assert_eq!(
            import_reject_from(Fourcc::Argb8888, Modifier::Invalid, false),
            Some(ImportReject::InvalidFormat)
        );
        assert_eq!(
            import_reject_from(Fourcc::Argb8888, Modifier::from(0x0800_0000_0000_0072), false),
            Some(ImportReject::InvalidFormat)
        );
        // Known LINEAR pair that still failed admission (wrong plane count, etc.).
        assert_eq!(
            import_reject_from(Fourcc::Argb8888, Modifier::Linear, false),
            Some(ImportReject::Unsupported)
        );
        assert_eq!(
            import_reject_from(Fourcc::Argb8888, Modifier::Linear, true),
            None
        );
        assert_eq!(
            import_reject_from(observed_scanout().code, observed_scanout().modifier, true),
            None
        );
    }

    #[test]
    fn reject_log_includes_fourcc_modifier_and_each_plane() {
        let line = describe_reject(
            Fourcc::Abgr8888,
            Modifier::Invalid,
            2322,
            1038,
            &[(0, 9344), (256, 1024)],
        );
        assert!(line.contains("fourcc=AB24 (0x34324241)"), "{line}");
        assert!(line.contains("modifier=0x00ffffffffffffff"), "{line}");
        assert!(line.contains("planes=2"), "{line}");
        assert!(line.contains("size=2322x1038"), "{line}");
        assert!(line.contains("plane0=offset:0,stride:9344"), "{line}");
        assert!(line.contains("plane1=offset:256,stride:1024"), "{line}");
    }
}
