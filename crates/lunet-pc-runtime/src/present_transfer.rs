//! How a guest frame reaches the Android Surface.
//!
//! SHM upload, a CPU `mmap`+memcpy of a dma-buf plane, and a GPU blit of an
//! imported AHB/dma-buf are all copies. Only [`PresentTransfer::SharedNoCopy`]
//! is reserved for a path that neither CPU-reads the payload nor GPU-blits it
//! into a second buffer. Only the two scanout paths provide this guarantee.

/// How pixels actually move. Names are transfer mechanics, not vendor brands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PresentTransfer {
    /// `wl_shm` (or equivalent) CPU buffer uploaded into the window.
    ShmCpuUpload,
    /// [`dmabuf_frame`]-style map of a plane and memcpy. Not zero-copy.
    DmabufCpuMapCopy,
    /// Import a guest dma-buf/AHB then GPU-blit/scale into the Surface.
    /// Not zero-copy: the compositor still copies on the GPU.
    GpuBlitImport,
    /// Shared buffer presented without a CPU read and without a GPU blit.
    SharedNoCopy,
    /// Host CPU-written AHB scanned out via SurfaceControl (engineering fixture).
    /// Not a guest GPU frame and not SharedNoCopy.
    HostKnownPixelTest,
}

/// Guest buffer kind observed at consume time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameSource {
    Shm,
    Dmabuf,
}

/// drm-style import fields the compositor must honor before claiming a path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ImportContract {
    pub width: u32,
    pub height: u32,
    /// FourCC (e.g. DRM `AR24`).
    pub fourcc: u32,
    pub stride_bytes: u32,
    /// `DRM_FORMAT_MOD_LINEAR` is 0. Unknown/invalid must not be invented.
    pub modifier: u64,
    pub explicit_in_fence: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImportReject {
    EmptySize,
    StrideTooSmall,
    UnknownFourcc,
    ModifierUnsupportedForPath,
}

/// Linear modifier. A non-zero value is a real vendor modifier, not "unknown".
pub const DRM_FORMAT_MOD_LINEAR: u64 = 0;

/// Common 32-bit packed fourccs the CPU and GLES blit paths already talk about.
pub const FOURCC_AR24: u32 = u32::from_le_bytes(*b"AR24");
pub const FOURCC_XR24: u32 = u32::from_le_bytes(*b"XR24");
pub const FOURCC_AB24: u32 = u32::from_le_bytes(*b"AB24");
pub const FOURCC_XB24: u32 = u32::from_le_bytes(*b"XB24");

/// Byte order in a packed guest frame. Values match the GLES `uSwizzle`
/// uniform and Surface replay diagnostics. X is unused padding, always drawn opaque.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum PixelSwizzle {
    Rgba = 0,
    Bgra = 1,
    Rgbx = 2,
    Bgrx = 3,
}

impl PixelSwizzle {
    /// DRM fourcc describes the channels of a little-endian 32-bit word.
    pub fn from_fourcc(fourcc: u32) -> Option<Self> {
        match fourcc {
            FOURCC_AB24 => Some(Self::Rgba),
            FOURCC_AR24 => Some(Self::Bgra),
            FOURCC_XB24 => Some(Self::Rgbx),
            FOURCC_XR24 => Some(Self::Bgrx),
            _ => None,
        }
    }

    #[inline]
    pub fn to_rgba(self, px: [u8; 4]) -> [u8; 4] {
        match self {
            Self::Rgba => px,
            Self::Bgra => [px[2], px[1], px[0], px[3]],
            Self::Rgbx => [px[0], px[1], px[2], 0xFF],
            Self::Bgrx => [px[2], px[1], px[0], 0xFF],
        }
    }
}

pub fn bytes_per_pixel(fourcc: u32) -> Option<u32> {
    PixelSwizzle::from_fourcc(fourcc).map(|_| 4)
}

/// Pack a mapped SHM or linear dma-buf plane without changing channel order.
/// The final row may end at its last pixel, without trailing stride padding.
pub fn pack_pixel_rows(
    src: &[u8],
    width: usize,
    height: usize,
    stride: usize,
    y_inverted: bool,
    mut out: Vec<u8>,
) -> Option<Vec<u8>> {
    let row_bytes = width.checked_mul(4)?;
    if row_bytes == 0 || stride < row_bytes {
        return None;
    }
    let end = stride.checked_mul(height.checked_sub(1)?)?.checked_add(row_bytes)?;
    let rows = src.get(..end)?;
    // The packed length is at most `end`. Reuse existing storage without
    // zero-filling the bytes the copy will immediately overwrite.
    out.clear();
    out.reserve_exact(row_bytes * height);
    if y_inverted {
        for row in rows.chunks(stride).rev() {
            out.extend_from_slice(&row[..row_bytes]);
        }
    } else if stride == row_bytes {
        out.extend_from_slice(rows);
    } else {
        for row in rows.chunks(stride) {
            out.extend_from_slice(&row[..row_bytes]);
        }
    }
    Some(out)
}

pub fn validate_import_contract(contract: &ImportContract) -> Result<(), ImportReject> {
    if contract.width == 0 || contract.height == 0 {
        return Err(ImportReject::EmptySize);
    }
    let Some(bpp) = bytes_per_pixel(contract.fourcc) else {
        return Err(ImportReject::UnknownFourcc);
    };
    let min_stride = contract.width.checked_mul(bpp).ok_or(ImportReject::StrideTooSmall)?;
    if contract.stride_bytes < min_stride {
        return Err(ImportReject::StrideTooSmall);
    }
    Ok(())
}

/// Map a production presenter `why` tag plus frame source to a transfer.
/// Unknown tags fall back to a CPU copy so we never invent SharedNoCopy.
pub fn transfer_from_why(why: &str, source: FrameSource) -> PresentTransfer {
    match why {
        "dmabuf-egl" | "dmabuf-vk" | "ahb-alloc-gpu" | "ahb-import-cfh" | "ahb-vk" => {
            PresentTransfer::GpuBlitImport
        }
        "ahb-pool-share-fd" => PresentTransfer::GpuBlitImport,
        "ahb-direct-host-test" => PresentTransfer::HostKnownPixelTest,
        // Successful guest dma-buf -> AHB createFromHandle + SurfaceControl
        // setBuffer, no blit. Distinct from historical "ahb-import-cfh" (EGL blit).
        "ahb-dmabuf-scanout" => PresentTransfer::SharedNoCopy,
        // Host-allocated complete AHB, guest renders into the exported dma-buf,
        // compositor setBuffers the same AHB (no createFromHandle).
        "ahb-host-export-scanout" => PresentTransfer::SharedNoCopy,
        _ => fallback_cpu(source),
    }
}

pub fn is_zero_copy(transfer: PresentTransfer) -> bool {
    matches!(transfer, PresentTransfer::SharedNoCopy)
}

/// Shared no-copy needs an extra capability the current AHB/EGL/VK blit probes
/// do not report. Import+format alone only unlocks a GPU blit.
pub fn admit_shared_no_copy(shared_surface_without_blit: bool, contract_ok: bool) -> bool {
    shared_surface_without_blit && contract_ok
}

/// GPU blit import still requires a valid contract (stride/fourcc/size).
/// A non-linear modifier is allowed only when the GPU import path claimed it.
pub fn admit_gpu_blit_import(
    contract: &ImportContract,
    gpu_imports_modifier: bool,
) -> Result<PresentTransfer, ImportReject> {
    validate_import_contract(contract)?;
    if contract.modifier != DRM_FORMAT_MOD_LINEAR && !gpu_imports_modifier {
        return Err(ImportReject::ModifierUnsupportedForPath);
    }
    Ok(PresentTransfer::GpuBlitImport)
}

pub fn fallback_cpu(source: FrameSource) -> PresentTransfer {
    match source {
        FrameSource::Shm => PresentTransfer::ShmCpuUpload,
        FrameSource::Dmabuf => PresentTransfer::DmabufCpuMapCopy,
    }
}

/// Who may close a guest dma-buf / AHB file descriptor.
/// Closing a borrowed fd while the guest still owns it is a use-after-close.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FdOwnership {
    /// Presenter must not close; guest retains the original fd.
    BorrowedMustNotClose,
    /// Presenter took ownership and must close after the GPU signals completion.
    OwnedMustCloseAfterSignal,
    /// Presenter `dup`'d the fd; the dup is independent and must be closed by us.
    DupedIndependent,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FdLease {
    pub ownership: FdOwnership,
    pub in_fence_attached: bool,
}

/// Whether the presenter should close the fd it holds.
/// `gpu_still_using_fd` is true while an unsignaled GPU submission still
/// references it. A never-submitted import passes false so an owned fd is not leaked.
pub fn presenter_must_close(lease: FdLease, gpu_still_using_fd: bool) -> bool {
    match lease.ownership {
        FdOwnership::BorrowedMustNotClose => false,
        FdOwnership::OwnedMustCloseAfterSignal | FdOwnership::DupedIndependent => {
            !gpu_still_using_fd
        }
    }
}

/// Combined production route.
///
/// `used_cpu_fallback` means "do not call the GPU presenter; use the A-cpu
/// lock/map path". A live presenter plus a valid import contract still attempts
/// that presenter even when its `why` is an honest CPU-inside-AHB tag such as
/// `ahb-alloc-cpu`. `transfer` stays honest and is never upgraded to SharedNoCopy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PresentRoute {
    pub path: crate::compositor::PresentPath,
    pub transfer: PresentTransfer,
    pub used_cpu_fallback: bool,
}

pub fn route_present(
    caps: &crate::compositor::PresentCaps,
    why: &str,
    source: FrameSource,
    contract: &ImportContract,
    gpu_imports_modifier: bool,
) -> PresentRoute {
    use crate::compositor::{PresentPath, select_present_path};
    let from_why = transfer_from_why(why, source);
    let presenter_available = caps.dmabuf_export && caps.ahb_import;
    let contract_ok = admit_gpu_blit_import(contract, gpu_imports_modifier).is_ok();
    if presenter_available && contract_ok {
        return PresentRoute {
            path: select_present_path(caps),
            transfer: from_why,
            used_cpu_fallback: false,
        };
    }
    PresentRoute {
        path: PresentPath::CpuReadback,
        transfer: fallback_cpu(source),
        used_cpu_fallback: true,
    }
}


/// Observed host-Vulkan import layouts for a guest LINEAR (modifier 0) dma-buf.
/// The 2026-11-10 vkcube run on K50 Pro recorded both of these queries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VkDmaBufImportKind {
    /// `VkImageTiling::LINEAR` + `DMA_BUF_EXT`. Host Mali returned
    /// `ERROR_FORMAT_NOT_SUPPORTED` (importable=0).
    LinearTilingExternal,
    /// `VK_IMAGE_TILING_DRM_FORMAT_MODIFIER_EXT` + modifier 0. Import succeeded
    /// as `TRANSFER_SRC` only; the image is a blit source, not a scanout AHB.
    DrmModifierExplicitLinear,
}

/// Neither observed import kind is a zero-copy scanout target.
pub fn vk_import_kind_is_scanout(kind: VkDmaBufImportKind) -> bool {
    match kind {
        VkDmaBufImportKind::LinearTilingExternal => false,
        VkDmaBufImportKind::DrmModifierExplicitLinear => false,
    }
}

/// Modifier-explicit LINEAR can feed GpuBlitImport when the query was importable.
pub fn vk_import_kind_allows_blit(kind: VkDmaBufImportKind, importable: bool) -> bool {
    importable && matches!(kind, VkDmaBufImportKind::DrmModifierExplicitLinear)
}

/// A raw `{numFds=1,numInts=0}` homemade handle is not the vendor GraphicBuffer
/// shape observed on this SoC (`{3,74}`). createFromHandle may still be attempted;
/// success is only the NDK return code, never assumed from the fd count.
pub fn bare_fd_handle_is_vendor_complete(num_fds: u32, num_ints: u32) -> bool {
    !(num_fds == 1 && num_ints == 0)
}

/// Capabilities required to admit SharedNoCopy for a guest dma-buf.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SharedNoCopyAdmit {
    /// Gated by `LUNET_VK_DMABUF_GPU_IMPORT` first.
    pub import_flag: bool,
    pub contract_ok: bool,
    pub create_from_handle_ok: bool,
    pub composer_overlay_usage: bool,
    pub scanout_api: bool,
    /// Implicit dma-buf sync and/or an acquire `sync_file` is acceptable.
    pub fence_sync: bool,
}

pub fn admit_shared_no_copy_scanout(admit: SharedNoCopyAdmit) -> bool {
    admit.import_flag
        && admit.contract_ok
        && admit.create_from_handle_ok
        && admit.composer_overlay_usage
        && admit.scanout_api
        && admit.fence_sync
}

/// How we wait for the producer before latching a SharedNoCopy buffer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AcquireFencePolicy {
    /// Pass acquire_fd = -1; SurfaceFlinger / gralloc use implicit dma-buf sync.
    ImplicitDmaBuf,
    /// `DMA_BUF_IOCTL_EXPORT_SYNC_FILE` (or an explicit protocol fence) produced an fd.
    ExplicitSyncFile,
}

/// Prefer an exported sync_file when the ioctl (or a protocol in-fence) works.
/// Missing EXPORT_SYNC_FILE is not a reason to refuse SharedNoCopy.
pub fn choose_acquire_fence(export_sync_file_ok: bool, explicit_in_fence: bool) -> AcquireFencePolicy {
    if export_sync_file_ok || explicit_in_fence {
        AcquireFencePolicy::ExplicitSyncFile
    } else {
        AcquireFencePolicy::ImplicitDmaBuf
    }
}

pub fn fence_sync_ready(policy: AcquireFencePolicy) -> bool {
    matches!(
        policy,
        AcquireFencePolicy::ImplicitDmaBuf | AcquireFencePolicy::ExplicitSyncFile
    )
}

/// Scanout-aware route. When SharedNoCopy is not admitted, identical to [`route_present`].
pub fn route_guest_dmabuf(
    caps: &crate::compositor::PresentCaps,
    why: &str,
    source: FrameSource,
    contract: &ImportContract,
    gpu_imports_modifier: bool,
    scanout: Option<SharedNoCopyAdmit>,
) -> PresentRoute {
    use crate::compositor::PresentPath;
    if let Some(admit) = scanout
        && admit_shared_no_copy_scanout(admit)
    {
        return PresentRoute {
            path: PresentPath::SharedNoCopy,
            transfer: PresentTransfer::SharedNoCopy,
            used_cpu_fallback: false,
        };
    }
    route_present(caps, why, source, contract, gpu_imports_modifier)
}



/// After a guest buffer import fails, keep the first reason until the
/// presenter detaches or the export session changes.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SharedNoCopySticky {
    reason: Option<String>,
}

impl SharedNoCopySticky {
    pub const fn new() -> Self {
        Self { reason: None }
    }

    /// Whether the caller may invoke createFromHandle / guest-fd scanout.
    pub fn should_try(&self) -> bool {
        self.reason.is_none()
    }

    pub fn failed(&self) -> bool {
        self.reason.is_some()
    }

    pub fn reason(&self) -> Option<&str> {
        self.reason.as_deref()
    }

    /// Record a scanout / CFH failure.
    /// Returns true only on the first failure (the caller should log then).
    pub fn record_failure(&mut self, reason: impl Into<String>) -> bool {
        if self.failed() {
            return false;
        }
        self.reason = Some(reason.into());
        true
    }

    /// Session detach / process presenter shutdown. A new session may try again.
    pub fn reset(&mut self) {
        *self = Self::default();
    }
}


#[cfg(test)]
#[path = "present_transfer_tests.rs"]
mod tests;
