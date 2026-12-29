//! Android hardware buffers used by EGL, Vulkan and SurfaceControl.
//! The CPU fallback fills a system-allocated BGRA buffer from a linear
//! dma-buf. Direct imports and host-exported buffers have separate ownership.

use std::ffi::{CStr, c_char, c_int, c_void};
use std::os::fd::{AsRawFd, BorrowedFd, IntoRawFd, OwnedFd};
use std::ptr;
use std::sync::OnceLock;

use smithay::backend::allocator::dmabuf::Dmabuf;
use smithay::backend::allocator::{Buffer as _, Fourcc, Modifier};

pub use crate::ahb_blit::AHARDWAREBUFFER_USAGE_CPU_WRITE_OFTEN;
use crate::ahb_blit::{LockFn, RefFn, RetainedAhb, UnlockFn, blit_bgra, write_locked_pixels};
use crate::present_cpu_stats::CpuStageSample;
use lunet_pc_runtime::present_transfer::PixelSwizzle;

pub type AHardwareBuffer = c_void;

pub(super) const AHARDWAREBUFFER_FORMAT_R8G8B8A8_UNORM: u32 = 1;
const AHARDWAREBUFFER_FORMAT_R8G8B8X8_UNORM: u32 = 2;
const AHARDWAREBUFFER_FORMAT_B8G8R8A8_UNORM: u32 = 5;
pub const AHARDWAREBUFFER_USAGE_GPU_SAMPLED_IMAGE: u64 = 1 << 8;
pub const AHARDWAREBUFFER_USAGE_GPU_FRAMEBUFFER: u64 = 1 << 9;
pub const AHARDWAREBUFFER_USAGE_COMPOSER_OVERLAY: u64 = 1 << 11;
pub(super) const AHARDWAREBUFFER_USAGE_GPU_DATA_BUFFER: u64 = 1 << 24;
const AHARDWAREBUFFER_CREATE_FROM_HANDLE_METHOD_CLONE: i32 = 3;

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct AHardwareBufferDesc {
    pub width: u32,
    pub height: u32,
    pub layers: u32,
    pub format: u32,
    pub usage: u64,
    pub stride: u32,
    pub rfu0: u32,
    /// Reserved by the NDK. Keep the full 64-bit field zeroed.
    pub rfu1: u64,
}

const _: () = assert!(std::mem::size_of::<AHardwareBufferDesc>() == 40);
const _: () = assert!(std::mem::align_of::<AHardwareBufferDesc>() == 8);

#[repr(C)]
struct NativeHandle {
    version: c_int,
    num_fds: c_int,
    num_ints: c_int,
}

type CreateFromHandleFn = unsafe extern "C" fn(
    *const AHardwareBufferDesc,
    *const NativeHandle,
    i32,
    *mut *mut AHardwareBuffer,
) -> c_int;
type AllocateFn =
    unsafe extern "C" fn(*const AHardwareBufferDesc, *mut *mut AHardwareBuffer) -> c_int;
type DescribeFn = unsafe extern "C" fn(*const AHardwareBuffer, *mut AHardwareBufferDesc);
type GetNativeHandleFn = unsafe extern "C" fn(*const AHardwareBuffer) -> *const NativeHandle;

// native_handle_t has a flexible array of ints after its three-word header.
#[repr(C)]
struct PlaneHandle {
    header: NativeHandle,
    fd: c_int,
}

pub(super) struct ImportPlane<'a> {
    pub(super) fd: BorrowedFd<'a>,
    desc: AHardwareBufferDesc,
}

impl<'a> ImportPlane<'a> {
    pub(super) fn from_dmabuf(dmabuf: &'a Dmabuf) -> Option<Self> {
        // A single fd carries no private gralloc metadata. The descriptor
        // cannot express a byte offset, tiling or a vertical flip.
        let format = dmabuf.format();
        if dmabuf.num_planes() != 1
            || format.modifier != Modifier::Linear
            || dmabuf.offsets().next()? != 0
            || dmabuf.y_inverted()
        {
            return None;
        }
        let format = match format.code {
            Fourcc::Abgr8888 => AHARDWAREBUFFER_FORMAT_R8G8B8A8_UNORM,
            Fourcc::Xbgr8888 => AHARDWAREBUFFER_FORMAT_R8G8B8X8_UNORM,
            Fourcc::Argb8888 => AHARDWAREBUFFER_FORMAT_B8G8R8A8_UNORM,
            // Android has no BGRX format. The X byte cannot be used as alpha.
            _ => return None,
        };
        let width = dmabuf.width();
        let height = dmabuf.height();
        let bytes = dmabuf.strides().next()?;
        if width == 0 || height == 0 || bytes % 4 != 0 || bytes / 4 < width {
            return None;
        }
        Some(Self {
            fd: dmabuf.handles().next()?,
            desc: AHardwareBufferDesc {
                width,
                height,
                layers: 1,
                format,
                usage: AHARDWAREBUFFER_USAGE_GPU_SAMPLED_IMAGE
                    | AHARDWAREBUFFER_USAGE_GPU_FRAMEBUFFER,
                stride: bytes / 4,
                ..Default::default()
            },
        })
    }
}

#[derive(Clone, Copy)]
pub struct AhbFns {
    create_from_handle: Option<CreateFromHandleFn>,
    allocate: AllocateFn,
    describe: DescribeFn,
    get_native_handle: Option<GetNativeHandleFn>,
    lock: LockFn,
    unlock: UnlockFn,
    release: RefFn,
    acquire: RefFn,
}

impl AhbFns {
    pub fn load() -> Option<Self> {
        static API: OnceLock<Option<AhbFns>> = OnceLock::new();
        *API.get_or_init(|| unsafe {
            let lib = dlopen(c"libandroid.so");
            if lib.is_null() {
                return None;
            }
            let create = dlsym(lib, c"AHardwareBuffer_createFromHandle");
            let release = dlsym(lib, c"AHardwareBuffer_release")?;
            let acquire = dlsym(lib, c"AHardwareBuffer_acquire")?;
            let allocate = dlsym(lib, c"AHardwareBuffer_allocate")?;
            let describe = dlsym(lib, c"AHardwareBuffer_describe")?;
            let lock = dlsym(lib, c"AHardwareBuffer_lock")?;
            let unlock = dlsym(lib, c"AHardwareBuffer_unlock")?;
            let get_nh = dlsym(lib, c"AHardwareBuffer_getNativeHandle");

            Some(Self {
                create_from_handle: create.map(|p| std::mem::transmute(p)),
                allocate: std::mem::transmute(allocate),
                describe: std::mem::transmute(describe),
                get_native_handle: get_nh.map(|p| std::mem::transmute(p)),
                lock: std::mem::transmute(lock),
                unlock: std::mem::transmute(unlock),
                release: std::mem::transmute(release),
                acquire: std::mem::transmute(acquire),
            })
        })
    }

    /// The CPU blitter writes BGRA regardless of the guest color order.
    pub(super) unsafe fn allocate_frame(
        &self,
        width: u32,
        height: u32,
    ) -> Result<(*mut AHardwareBuffer, AHardwareBufferDesc), String> {
        unsafe {
            self.allocate_buffer(
                width,
                height,
                AHARDWAREBUFFER_FORMAT_B8G8R8A8_UNORM,
                AHARDWAREBUFFER_USAGE_CPU_WRITE_OFTEN,
            )
        }
    }

    /// Allocate a complete AHB eligible for SurfaceControl scanout. The guest
    /// (not the host CPU) is expected to write pixels, so CPU_WRITE is omitted.
    /// Usage is GPU_SAMPLED | GPU_FRAMEBUFFER | COMPOSER_OVERLAY.
    ///
    /// # Safety
    /// Caller owns the returned buffer and must `release` it.
    pub unsafe fn allocate_guest_scanout(
        &self,
        width: u32,
        height: u32,
    ) -> Result<(*mut AHardwareBuffer, AHardwareBufferDesc), String> {
        unsafe {
            self.allocate_guest_scanout_format(width, height, AHARDWAREBUFFER_FORMAT_B8G8R8A8_UNORM)
        }
    }

    /// Allocate the exact Android format requested by the host-export pool.
    /// The returned reference is owned by the caller.
    pub(super) unsafe fn allocate_guest_scanout_format(
        &self,
        width: u32,
        height: u32,
        format: u32,
    ) -> Result<(*mut AHardwareBuffer, AHardwareBufferDesc), String> {
        unsafe {
            self.allocate_buffer(
                width,
                height,
                format,
                AHARDWAREBUFFER_USAGE_COMPOSER_OVERLAY,
            )
        }
    }

    pub(super) unsafe fn allocate_buffer(
        &self,
        width: u32,
        height: u32,
        format: u32,
        extra_usage: u64,
    ) -> Result<(*mut AHardwareBuffer, AHardwareBufferDesc), String> {
        let request = AHardwareBufferDesc {
            width,
            height,
            layers: 1,
            format,
            usage: AHARDWAREBUFFER_USAGE_GPU_SAMPLED_IMAGE
                | AHARDWAREBUFFER_USAGE_GPU_FRAMEBUFFER
                | extra_usage,
            ..Default::default()
        };
        let mut buf = ptr::null_mut();
        let rc = unsafe { (self.allocate)(&request, &mut buf) };
        if rc != 0 || buf.is_null() {
            return Err(format!(
                "AHardwareBuffer_allocate failed rc={rc} format={format} {width}x{height} usage=0x{:x}",
                request.usage
            ));
        }
        Ok((buf, unsafe { self.description(buf) }))
    }

    /// The caller must keep this hardware buffer alive during the query.
    pub(super) unsafe fn description(&self, buf: *const AHardwareBuffer) -> AHardwareBufferDesc {
        let mut desc = AHardwareBufferDesc::default();
        unsafe { (self.describe)(buf, &mut desc) };
        desc
    }

    /// Fill a BGRA hardware buffer from a linear dma-buf, downscaling if needed.
    ///
    /// # Safety
    /// `buf` must be from `allocate_frame` with CPU_WRITE usage.
    pub unsafe fn blit_dmabuf_cpu(
        &self,
        buf: *mut AHardwareBuffer,
        dmabuf: &Dmabuf,
        read_fence: Option<OwnedFd>,
    ) -> Result<CpuStageSample, String> {
        let mut desc = AHardwareBufferDesc::default();
        unsafe { (self.describe)(buf, &mut desc) };
        if desc.width == 0 || desc.height == 0 || desc.stride < desc.width {
            return Err("invalid AHB geometry".into());
        }
        let stride = desc.stride as usize * 4;
        let len = stride
            .checked_mul(desc.height as usize)
            .filter(|&len| len <= isize::MAX as usize)
            .ok_or("AHB size overflow")?;

        let target = (desc.width as usize, desc.height as usize, stride);
        // Android passes the fd to GraphicBuffer::lockAsync, which takes ownership.
        // Keep it owned here until geometry checks have succeeded.
        let fence = read_fence.map_or(-1, IntoRawFd::into_raw_fd);
        // SAFETY: allocate_frame creates a single BGRA layer with CPU_WRITE.
        unsafe {
            write_locked_pixels(buf, len, self.lock, self.unlock, fence, |dst| {
                Self::copy_dmabuf_bgra(dmabuf, dst, target)
            })
        }
    }

    fn copy_dmabuf_bgra(
        dmabuf: &Dmabuf,
        dst: &mut [u8],
        target: (usize, usize, usize),
    ) -> Result<CpuStageSample, String> {
        let (swizzle, sample) =
            crate::server::read_linear_plane(dmabuf, |src, layout, swizzle| {
                blit_bgra(src, layout, dst, target, swizzle, copy_reduce_enabled())?;
                Ok(swizzle)
            })?;
        Ok(CpuStageSample {
            path: match swizzle {
                PixelSwizzle::Bgrx => "ahb-cpu-Xrgb8888",
                PixelSwizzle::Bgra => "ahb-cpu-Argb8888",
                PixelSwizzle::Rgbx => "ahb-cpu-Xbgr8888",
                PixelSwizzle::Rgba => "ahb-cpu-Abgr8888",
            },
            dst_bytes: dst.len() as u64,
            ..sample
        })
    }

    /// GLES staging upload when EGL_EXT_image_dma_buf_import is unavailable.
    pub(super) fn pack_dmabuf_bgra(
        dmabuf: &Dmabuf,
        out: &mut Vec<u8>,
    ) -> Result<CpuStageSample, String> {
        let width = dmabuf.width() as usize;
        let height = dmabuf.height() as usize;
        let stride = width * 4;
        let bytes = stride.checked_mul(height).ok_or("dma-buf size overflow")?;
        out.resize(bytes, 0);
        Self::copy_dmabuf_bgra(dmabuf, out, (width, height, stride))
    }

    /// Return one owned AHB reference. CLONE borrows the handle for this
    /// call, including on failure. Neither the fd nor its storage is handed off.
    unsafe fn clone_handle(
        &self,
        desc: &AHardwareBufferDesc,
        handle: *const NativeHandle,
    ) -> Result<*mut AHardwareBuffer, AhbImportError> {
        let create = self.create_from_handle.ok_or(AhbImportError::Unavailable)?;
        let mut out = ptr::null_mut();
        let rc = unsafe {
            create(
                desc,
                handle,
                AHARDWAREBUFFER_CREATE_FROM_HANDLE_METHOD_CLONE,
                &mut out,
            )
        };
        if rc != 0 || out.is_null() {
            return Err(AhbImportError::from_cfh_rc(rc));
        }
        Ok(out)
    }

    pub(super) unsafe fn import_plane(
        &self,
        plane: &ImportPlane<'_>,
        extra_usage: u64,
    ) -> Result<*mut AHardwareBuffer, AhbImportError> {
        let handle = PlaneHandle {
            header: NativeHandle {
                version: size_of::<NativeHandle>() as c_int,
                num_fds: 1,
                num_ints: 0,
            },
            fd: plane.fd.as_raw_fd(),
        };
        let mut desc = plane.desc;
        desc.usage |= extra_usage;
        unsafe { self.clone_handle(&desc, (&raw const handle).cast()) }
    }

    pub(super) unsafe fn import_from_handle_probe(
        &self,
        dmabuf: &Dmabuf,
    ) -> Result<*mut AHardwareBuffer, AhbImportError> {
        let plane = ImportPlane::from_dmabuf(dmabuf).ok_or(AhbImportError::ShapeMismatch)?;
        unsafe { self.import_plane(&plane, 0) }
    }

    /// Read the allocator's descriptors without interpreting private handle
    /// integers. A metadata or ashmem fd cannot serve as the image plane.
    ///
    /// # Safety
    /// The buffer must remain live while the borrowed descriptor is used.
    pub(super) unsafe fn export_plane(
        &self,
        buf: *mut AHardwareBuffer,
    ) -> Result<AhbExportMeta, AhbPoolError> {
        if ahb_pool_force_fail() {
            return Err(AhbPoolError::ForceFail);
        }
        if buf.is_null() {
            return Err(AhbPoolError::AllocFail);
        }
        let get_handle = self.get_native_handle.ok_or(AhbPoolError::NoShareFd)?;
        let handle = unsafe { get_handle(buf) };
        let header = unsafe { handle.as_ref() }.ok_or(AhbPoolError::NoShareFd)?;
        let count = usize::try_from(header.num_fds).map_err(|_| AhbPoolError::NoShareFd)?;
        let fds = unsafe { std::slice::from_raw_parts(handle.add(1).cast::<c_int>(), count) };
        let mut selected = None;
        for (index, &fd) in fds.iter().enumerate() {
            let Ok(link) = std::fs::read_link(format!("/proc/self/fd/{fd}")) else {
                continue;
            };
            let name = link.to_string_lossy();
            if !name.contains("dmabuf") || name.contains("gralloc_extra") || name.contains("ashmem")
            {
                continue;
            }
            if name.contains("dmabuf:Gralloc") {
                selected = Some((index, fd));
                break;
            }
            selected.get_or_insert((index, fd));
        }
        let (index, fd) = selected.ok_or(AhbPoolError::NoShareFd)?;
        Ok(AhbExportMeta {
            plane_idx: index as u32,
            fd,
            num_fds: header.num_fds as u32,
            num_ints: header.num_ints as u32,
        })
    }

    /// Transfer an allocation or import's existing owned reference.
    pub(super) unsafe fn take_owned(&self, buf: *mut AHardwareBuffer) -> RetainedAhb {
        unsafe { RetainedAhb::from_owned(buf, self.release) }
    }

    /// Hold a borrowed pool slot across an unlocked presentation.
    pub(super) unsafe fn retain(&self, buf: *mut AHardwareBuffer) -> RetainedAhb {
        unsafe { RetainedAhb::acquire(buf, self.acquire, self.release) }
    }

    pub unsafe fn release(&self, buf: *mut AHardwareBuffer) {
        if !buf.is_null() {
            unsafe { (self.release)(buf) };
        }
    }

    pub unsafe fn acquire(&self, buf: *mut AHardwareBuffer) {
        if !buf.is_null() {
            unsafe { (self.acquire)(buf) };
        }
    }
}

fn opt_in(name: &str) -> bool {
    std::env::var(name).is_ok_and(|value| {
        let value = value.trim();
        value == "1"
            || value.eq_ignore_ascii_case("true")
            || value.eq_ignore_ascii_case("yes")
            || value.eq_ignore_ascii_case("on")
    })
}

pub(super) fn ahb_pool_enabled() -> bool {
    opt_in("LUNET_AHB_POOL")
}

pub(super) fn ahb_pool_force_fail() -> bool {
    opt_in("LUNET_AHB_POOL_FORCE_FAIL")
}

pub(super) fn ahb_import_enabled() -> bool {
    opt_in("LUNET_AHB_IMPORT")
}

#[derive(Clone, Debug)]
pub(super) struct AhbExportMeta {
    pub plane_idx: u32,
    pub fd: i32,
    pub num_fds: u32,
    pub num_ints: u32,
}

#[derive(Clone, Debug)]
pub enum AhbPoolError {
    ForceFail,
    AllocFail,
    NoShareFd,
}

impl AhbPoolError {
    pub fn probe_tag(&self) -> &'static str {
        match self {
            Self::ForceFail => "ahb-pool-force-fail",
            Self::AllocFail => "ahb-pool-alloc-fail",
            Self::NoShareFd => "ahb-export-no-share-fd",
        }
    }
}

#[derive(Clone, Debug)]
pub enum AhbImportError {
    ShapeMismatch,
    Unavailable,
    BadBuffer { rc: i32 },
    Einval { rc: i32 },
    Other { rc: i32 },
}

impl AhbImportError {
    pub fn probe_tag(&self) -> &'static str {
        match self {
            Self::ShapeMismatch => "ahb-import-shape-mismatch",
            Self::BadBuffer { .. } => "ahb-import-bad-buffer",
            Self::Einval { .. } => "ahb-import-einval",
            Self::Other { .. } => "ahb-import-other",
            Self::Unavailable => "ahb-import-unavailable",
        }
    }

    pub fn from_cfh_rc(rc: i32) -> Self {
        match rc {
            2 => Self::BadBuffer { rc },
            22 | -22 => Self::Einval { rc },
            _ => Self::Other { rc },
        }
    }
}

/// Explicit opt-out for comparisons with the scalar pixel conversion.
pub(crate) fn copy_reduce_enabled() -> bool {
    !std::env::var("LUNET_COPY_REDUCE").is_ok_and(|v| {
        let t = v.trim();
        t == "0"
            || t.eq_ignore_ascii_case("false")
            || t.eq_ignore_ascii_case("no")
            || t.eq_ignore_ascii_case("off")
    })
}

unsafe fn dlopen(name: &CStr) -> *mut c_void {
    unsafe extern "C" {
        fn dlopen(filename: *const c_char, flags: c_int) -> *mut c_void;
    }
    unsafe { dlopen(name.as_ptr(), 1) }
}

unsafe fn dlsym(lib: *mut c_void, name: &CStr) -> Option<*mut c_void> {
    unsafe extern "C" {
        fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
    }
    let p = unsafe { dlsym(lib, name.as_ptr()) };
    if p.is_null() { None } else { Some(p) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use smithay::backend::allocator::dmabuf::DmabufFlags;
    use std::fs::File;

    fn buffer(
        code: Fourcc,
        modifier: Modifier,
        flags: DmabufFlags,
        planes: &[(u32, u32)],
    ) -> Dmabuf {
        let mut builder = Dmabuf::builder((64, 32), code, modifier, flags);
        for (index, &(offset, stride)) in planes.iter().enumerate() {
            let fd = File::open("/dev/null").unwrap().into();
            assert!(builder.add_plane(fd, index as u32, offset, stride));
        }
        builder.build().unwrap()
    }

    #[test]
    fn import_matches_android_component_order_and_keeps_row_padding() {
        for (code, expected) in [
            (Fourcc::Abgr8888, 1),
            (Fourcc::Xbgr8888, 2),
            (Fourcc::Argb8888, 5),
        ] {
            let dmabuf = buffer(code, Modifier::Linear, DmabufFlags::empty(), &[(0, 320)]);
            let plane = ImportPlane::from_dmabuf(&dmabuf).unwrap();
            assert_eq!(plane.desc.format, expected);
            assert_eq!(plane.desc.width, 64);
            assert_eq!(plane.desc.stride, 80);
        }
    }

    #[test]
    fn unrepresentable_layout_never_reaches_the_android_importer() {
        let code = Fourcc::Abgr8888;
        let linear = Modifier::Linear;
        let flags = DmabufFlags::empty();
        for dmabuf in [
            buffer(code, linear, flags, &[(0, 128)]),
            buffer(code, linear, flags, &[(0, 257)]),
            buffer(code, linear, flags, &[(64, 256)]),
            buffer(code, linear, flags, &[(0, 256), (0, 256)]),
            buffer(code, Modifier::Invalid, flags, &[(0, 256)]),
            buffer(code, linear, DmabufFlags::Y_INVERT, &[(0, 256)]),
            buffer(Fourcc::Xrgb8888, linear, flags, &[(0, 256)]),
        ] {
            assert!(ImportPlane::from_dmabuf(&dmabuf).is_none());
        }
    }

    #[test]
    #[ignore = "requires a Vulkan driver with Android hardware buffer and foreign queue support"]
    fn vulkan_writes_are_visible_after_return_to_android() {
        use super::super::ahb_gpu_host;

        // Request a CPU-readable allocation for this test only. Read it after
        // both the Vulkan import and producer fence have been retired.
        const CPU_READ_RARELY: u64 = 2;
        let api = AhbFns::load().unwrap();
        let (buffer, desc) = unsafe {
            api.allocate_buffer(
                65,
                33,
                AHARDWAREBUFFER_FORMAT_R8G8B8A8_UNORM,
                CPU_READ_RARELY,
            )
        }
        .unwrap();
        let image = unsafe { api.take_owned(buffer) };
        for frame in 0..3 {
            let ptr = image.as_ptr();
            let result = unsafe { ahb_gpu_host::clear_ahb(ptr, 65, 33, desc.usage, frame) };
            assert_eq!(result.unwrap(), -1);
            let mut pixels = ptr::null_mut();
            let rc = unsafe { (api.lock)(ptr, CPU_READ_RARELY, -1, ptr::null(), &mut pixels) };
            assert_eq!(rc, 0);
            assert!(!pixels.is_null());
            let pixels = pixels.cast::<[u8; 4]>();
            let first = unsafe { pixels.read() };
            let last = unsafe { pixels.add(32 * desc.stride as usize + 64).read() };
            assert_eq!(unsafe { (api.unlock)(ptr, ptr::null_mut()) }, 0);
            assert_eq!(first, last);
            let colors = [[10_u8, 41, 219, 255], [219, 20, 158, 255]];
            assert!(
                colors
                    .iter()
                    .any(|rgba| rgba.iter().zip(first).all(|(a, b)| a.abs_diff(b) <= 1)),
                "unexpected RGBA {first:?}"
            );
        }
        ahb_gpu_host::shutdown();
    }

    #[test]
    fn cloning_an_android_handle_preserves_the_original_on_success_and_error() {
        let api = AhbFns::load().unwrap();
        let (buffer, desc) =
            unsafe { api.allocate_buffer(64, 32, AHARDWAREBUFFER_FORMAT_R8G8B8A8_UNORM, 0) }
                .unwrap();
        let original = unsafe { api.take_owned(buffer) };
        let get_handle = api.get_native_handle.unwrap();
        let handle = unsafe { get_handle(original.as_ptr()) };
        assert!(!handle.is_null());
        let invalid = AHardwareBufferDesc { rfu0: 1, ..desc };
        assert!(unsafe { api.clone_handle(&invalid, handle) }.is_err());
        // The same handle can be re-imported after the prior clone is freed.
        for _ in 0..2 {
            let cloned = unsafe { api.clone_handle(&desc, handle) }.unwrap();
            let cloned = unsafe { api.take_owned(cloned) };
            let mut actual = AHardwareBufferDesc::default();
            unsafe { (api.describe)(cloned.as_ptr(), &mut actual) };
            assert_eq!((actual.width, actual.height, actual.format), (64, 32, 1));
        }
    }
}
