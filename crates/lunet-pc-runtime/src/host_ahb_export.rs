//! Host-allocated complete AHardwareBuffer, exported to a Linux guest WSI.
//!
//! Direction is inverted from createFromHandle of a guest-allocated dma-buf:
//! the Android compositor allocates the AHB (so it already holds a complete
//! vendor native_handle), dups a real plane fd from
//! `AHardwareBuffer_getNativeHandle`, and gives that fd plus layout fields to
//! the guest. Present then calls `ASurfaceTransaction_setBuffer` on the *same*
//! AHB pointer. Vendor ints are never invented or filled in by Lunet.
//!
//! `AHardwareBuffer_describe` yields width, height, AHB format and stride-in
//! pixels. It does **not** yield a DRM modifier or plane offset. Those fields
//! are therefore either "known from a later host query" or explicitly invalid
//! (`modifier_valid = false`). Modifier 0 is not used as a stand-in for
//! "unknown".

use crate::host_export_image::{
    HostExportImage, decode_arm_afbc_modifier, inferred_afbc_body_offset,
    reserved_layout_fits_alloc,
};
use crate::present_transfer::{
    FOURCC_AB24, FOURCC_AR24, FOURCC_XB24, FOURCC_XR24, ImportContract, PresentTransfer,
    bare_fd_handle_is_vendor_complete, is_zero_copy,
};

/// Interface name advertised on wayland-lunet when the guest WSI is ready to bind.
pub const INTERFACE: &str = "lunet_host_dmabuf_v1";
pub const VERSION: u32 = 1;

pub const REQ_DESTROY: u32 = 0;
/// create(width, height, fourcc, flags) — compositor allocates and replies with `EVT_BUFFER` or `EVT_FAILED`.
pub const REQ_CREATE: u32 = 1;
/// destroy_buffer(buffer_id)
pub const REQ_DESTROY_BUFFER: u32 = 2;
/// attach_commit(buffer_id) — guest finished rendering; compositor may setBuffer this AHB.
pub const REQ_COMMIT: u32 = 3;

pub const EVT_BUFFER: u32 = 0;
pub const EVT_FAILED: u32 = 1;
pub const EVT_RELEASE: u32 = 2;

/// Minimum rotating host-export AHB pool (window-sized).
pub const MIN_POOL_BUFFERS: usize = 3;
/// Upper bound advertised in caps.max_buffers and applied to pool_request.
/// Must match guest LUNET_HEXP_HOST_MAX_BUFFERS.
pub const MAX_POOL_BUFFERS: usize = 6;

/// Clamp a guest pool_request count into `[MIN_POOL_BUFFERS, MAX_POOL_BUFFERS]`.
pub fn clamp_pool_count(requested: u32) -> u32 {
    requested.clamp(MIN_POOL_BUFFERS as u32, MAX_POOL_BUFFERS as u32)
}

/// What the present-thread pre-warm may do to the window-sized pool.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PrewarmPlan {
    /// Leave the pool unchanged.
    Keep,
    /// The window size changed: destroy the ring, then allocate [`MIN_POOL_BUFFERS`].
    Rebuild,
    /// Allocate until the pool holds this many buffers. Never shrinks.
    GrowTo(usize),
}

/// Pre-warm only tops the pool up to [`MIN_POOL_BUFFERS`]. It never shrinks a pool that a
/// `pool_request` sized larger, and it never touches the pool while a host-export client
/// holds it: those buffer ids and fds already back the guest swapchain, and the client's
/// own `pool_request` decides size and count.
pub fn prewarm_plan(current: usize, extent_differs: bool, client_holds_pool: bool) -> PrewarmPlan {
    if client_holds_pool {
        return PrewarmPlan::Keep;
    }
    if current > 0 && extent_differs {
        return PrewarmPlan::Rebuild;
    }
    if current < MIN_POOL_BUFFERS {
        PrewarmPlan::GrowTo(MIN_POOL_BUFFERS)
    } else {
        PrewarmPlan::Keep
    }
}

pub const FAIL_ALLOC: u32 = 1;
pub const FAIL_EXPORT: u32 = 2;
pub const FAIL_SIZE: u32 = 3;
pub const FAIL_FORMAT: u32 = 4;

/// Must match `AHARDWAREBUFFER_USAGE_*` used by the Android allocator.
pub const USAGE_GPU_SAMPLED_IMAGE: u64 = 1 << 8;
pub const USAGE_GPU_FRAMEBUFFER: u64 = 1 << 9;
pub const USAGE_COMPOSER_OVERLAY: u64 = 1 << 11;

/// AHARDWAREBUFFER_FORMAT_B8G8R8A8_UNORM. Byte order B,G,R,A = DRM AR24 on LE.
pub const AHB_FORMAT_B8G8R8A8_UNORM: u32 = 5;
pub const AHB_FORMAT_R8G8B8A8_UNORM: u32 = 1;

fn is_rgba_scanout(image: &HostExportImage) -> bool {
    image.ahb_format == AHB_FORMAT_R8G8B8A8_UNORM && image.drm_fourcc == FOURCC_AB24
}

/// Some allocators support overlay usage only for RGBA. Try it once if BGRA
/// allocation fails, preserving the first error if neither format works.
pub fn allocate_scanout<T>(
    mut allocate: impl FnMut(u32) -> Result<T, HostPoolError>,
    image: impl Fn(&T) -> &HostExportImage,
) -> Result<T, HostPoolError> {
    let bgra = allocate(AHB_FORMAT_B8G8R8A8_UNORM);
    let mut probe_rgba = || allocate(AHB_FORMAT_R8G8B8A8_UNORM).ok();
    match bgra {
        Ok(slot) => Ok(select_scanout_allocation(slot, image, probe_rgba)),
        Err(error @ HostPoolError::AllocFailed) => probe_rgba()
            .filter(|slot| is_rgba_scanout(image(slot)))
            .ok_or(error),
        Err(error) => Err(error),
    }
}

/// Some Android allocators describe a BGRA request as BGRA to SurfaceFlinger
/// while reporting AB24 (RGBA) to dma-buf consumers. Prefer standard RGBA in
/// that case only when Gralloc confirms the same guest-visible format/modifier.
pub fn select_scanout_allocation<T>(
    legacy: T,
    image: impl Fn(&T) -> &HostExportImage,
    probe_rgba: impl FnOnce() -> Option<T>,
) -> T {
    let original = image(&legacy);
    if original.ahb_format == AHB_FORMAT_B8G8R8A8_UNORM
        && original.drm_fourcc == FOURCC_AB24
        && let Some(rgba) = probe_rgba()
    {
        let candidate = image(&rgba);
        if is_rgba_scanout(candidate)
            && candidate.modifier == original.modifier
            && candidate.planes.len() == original.planes.len()
        {
            return rgba;
        }
    }
    legacy
}

/// Guest-GPU write + composer scanout. No CPU_* bits: the guest, not the host, writes pixels.
pub fn usage_guest_render_scanout() -> u64 {
    USAGE_GPU_SAMPLED_IMAGE | USAGE_GPU_FRAMEBUFFER | USAGE_COMPOSER_OVERLAY
}

pub fn usage_has_composer_overlay(usage: u64) -> bool {
    usage & USAGE_COMPOSER_OVERLAY != 0
}

/// Name-only fourcc mapping. Do not use this as the protocol fourcc on the
/// K50 Pro: AHB format 5 was queried as AB24, not AR24.
pub fn fourcc_from_ahb_format(ahb_format: u32) -> Option<u32> {
    match ahb_format {
        AHB_FORMAT_B8G8R8A8_UNORM => Some(FOURCC_AR24),
        AHB_FORMAT_R8G8B8A8_UNORM => Some(FOURCC_AB24),
        _ => None,
    }
}

pub fn stride_bytes_from_describe(stride_px: u32, fourcc: u32) -> Option<u32> {
    let bpp = match fourcc {
        FOURCC_AR24 | FOURCC_XR24 | FOURCC_AB24 | FOURCC_XB24 => 4u32,
        _ => return None,
    };
    Some(stride_px.saturating_mul(bpp))
}

/// Plane offset when the allocator did not report one. A single exported
/// dma-buf plane starts at 0; this is not a guess about hidden planes.
pub const DEFAULT_SINGLE_PLANE_OFFSET: u32 = 0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HostExportLayout {
    pub width: u32,
    pub height: u32,
    pub fourcc: u32,
    pub stride_bytes: u32,
    /// 0 for a single-plane dma-buf unless a plane-layout query said otherwise.
    pub offset: u32,
    pub modifier: u64,
    /// When false, `modifier` must be ignored; it is not LINEAR.
    pub modifier_valid: bool,
    pub usage: u64,
    pub ahb_format: u32,
    pub stride_px: u32,
    /// Reserved; `0` means unset. Not a rewrite of `offset`.
    pub header_align: u32,
    pub body_offset: u64,
}

impl HostExportLayout {
    pub fn from_describe(
        width: u32,
        height: u32,
        ahb_format: u32,
        stride_px: u32,
        usage: u64,
        modifier: Option<u64>,
    ) -> Option<Self> {
        let fourcc = fourcc_from_ahb_format(ahb_format)?;
        let stride_bytes = stride_bytes_from_describe(stride_px.max(width), fourcc)?;
        Some(Self {
            width,
            height,
            fourcc,
            stride_bytes,
            offset: DEFAULT_SINGLE_PLANE_OFFSET,
            modifier: modifier.unwrap_or(0),
            modifier_valid: modifier.is_some(),
            usage,
            ahb_format,
            stride_px: stride_px.max(width),
            header_align: 0,
            body_offset: 0,
        })
    }

    pub fn to_import_contract(&self) -> ImportContract {
        ImportContract {
            width: self.width,
            height: self.height,
            fourcc: self.fourcc,
            stride_bytes: self.stride_bytes,
            // Unknown modifier must not be advertised as LINEAR (0).
            modifier: if self.modifier_valid { self.modifier } else { u64::MAX },
            explicit_in_fence: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportedHandleShape {
    pub num_fds: u32,
    pub num_ints: u32,
    /// True only when this shape came from a live `getNativeHandle` of an
    /// allocated AHB, never from a homemade {1,0} constructor.
    pub from_allocator: bool,
}

impl ExportedHandleShape {
    pub fn from_allocator(num_fds: u32, num_ints: u32) -> Self {
        Self {
            num_fds,
            num_ints,
            from_allocator: true,
        }
    }

    pub fn is_complete_vendor_handle(&self) -> bool {
        self.from_allocator && bare_fd_handle_is_vendor_complete(self.num_fds, self.num_ints)
    }
}

/// Identity of an exported plane, used to match a guest wl_buffer dma-buf
/// back to the AHB the compositor still owns. Compared after `fstat`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct DmaBufIdentity {
    pub dev: u64,
    pub ino: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostPoolError {
    BadSize,
    UnknownFormat,
    AllocFailed,
    ExportFailed,
    IncompleteHandle,
    UnknownBuffer,
    StickyFailed,
    ModifierUnknown,
}

/// Turnip's fdl6_layout reserves a complete four-row GPU tile at the end
/// of the last mip, even for linear images. Gralloc may already provide
/// those bytes. Only grow a short *linear* allocation, never AFBC geometry.
pub fn scanout_storage_height(image: &HostExportImage) -> Result<u32, HostPoolError> {
    if image.modifier != crate::present_transfer::DRM_FORMAT_MOD_LINEAR {
        return Ok(image.height);
    }
    let [plane] = image.planes.as_slice() else {
        return Err(HostPoolError::ExportFailed);
    };
    if image.width == 0 || image.height == 0 || image.layers != 1 || plane.offset != 0
        || plane.stride < u64::from(image.width) * 4
    {
        return Err(HostPoolError::BadSize);
    }
    let rows = image.height.checked_next_multiple_of(4).ok_or(HostPoolError::BadSize)?;
    let bytes = plane.stride.checked_mul(u64::from(rows)).ok_or(HostPoolError::BadSize)?;
    if image.alloc_size >= bytes {
        Ok(image.height)
    } else if rows > image.height {
        Ok(rows)
    } else {
        Err(HostPoolError::BadSize)
    }
}

/// The guest WSI imports one plane at offset zero. Only AFBC uses the
/// separate header alignment and body offset fields.
pub(crate) fn scanout_layout_ok(
    extent: (u32, u32),
    modifier: u64,
    stride: u64,
    alloc_size: u64,
    header_align: u32,
    body_offset: u64,
) -> bool {
    const DRM_FORMAT_MOD_INVALID: u64 = 0x00ff_ffff_ffff_ffff;
    if modifier == DRM_FORMAT_MOD_INVALID || alloc_size == 0 {
        return false;
    }
    if decode_arm_afbc_modifier(modifier).is_arm_afbc {
        body_offset != 0
            && reserved_layout_fits_alloc(header_align, body_offset, alloc_size)
            && inferred_afbc_body_offset(extent.0, extent.1, modifier, header_align)
                .is_none_or(|expected| expected == body_offset)
    } else {
        stride != 0 && header_align == 0 && body_offset == 0
    }
}

/// Validate the measured layout before advertising it or registering a pool slot.
pub fn prepare_scanout_layout(image: &mut HostExportImage) -> Result<(), HostPoolError> {
    if image.planes.len() != 1 || image.planes[0].offset != 0 {
        return Err(HostPoolError::ExportFailed);
    }
    if image.header_align == 0 && image.body_offset == 0 {
        image.infer_untiled_afbc_layout();
    }
    if !scanout_layout_ok(
        (image.width, image.height),
        image.modifier,
        image.planes[0].stride,
        image.alloc_size,
        image.header_align,
        image.body_offset,
    ) {
        return Err(HostPoolError::ExportFailed);
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostPoolSlot {
    pub buffer_id: u32,
    pub image: HostExportImage,
    pub layout: HostExportLayout,
    pub shape: ExportedHandleShape,
    pub identity: Option<DmaBufIdentity>,
    pub complete_ahb: bool,
    pub busy: bool,
    /// Released by SurfaceFlinger (or its present failed) and not yet handed back to
    /// the guest as an `acquire`.
    pub guest_owed: bool,
}

#[derive(Debug, Default)]
pub struct HostAhbPool {
    next_id: u32,
    slots: Vec<HostPoolSlot>,
}

impl HostAhbPool {
    pub fn new() -> Self {
        Self {
            next_id: 1,
            slots: Vec::new(),
        }
    }

    /// A pool whose first buffer id is `first_id` (0 is never an id). Starting a rebuilt
    /// pool where the dropped one stopped keeps ids unique, so a SurfaceFlinger release
    /// still in flight for an old buffer cannot match a new buffer with the same number.
    pub fn starting_at(first_id: u32) -> Self {
        Self {
            next_id: first_id.max(1),
            slots: Vec::new(),
        }
    }

    /// The id the next registered buffer gets.
    pub fn next_id(&self) -> u32 {
        self.next_id
    }

    pub fn register(
        &mut self,
        image: HostExportImage,
        shape: ExportedHandleShape,
        identity: DmaBufIdentity,
    ) -> Result<u32, HostPoolError> {
        if image.width == 0 || image.height == 0 {
            return Err(HostPoolError::BadSize);
        }
        if !usage_has_composer_overlay(image.usage) {
            return Err(HostPoolError::AllocFailed);
        }
        if !shape.from_allocator {
            return Err(HostPoolError::IncompleteHandle);
        }
        let mut image = image;
        prepare_scanout_layout(&mut image)?;
        // HostExportImage already rejected a missing modifier/fourcc/planes.
        let layout = HostExportLayout {
            width: image.width,
            height: image.height,
            fourcc: image.drm_fourcc,
            stride_bytes: image.planes[0].stride as u32,
            offset: image.planes[0].offset as u32,
            modifier: image.modifier,
            modifier_valid: true,
            usage: image.usage,
            ahb_format: image.ahb_format,
            stride_px: 0,
            header_align: image.header_align,
            body_offset: image.body_offset,
        };
        let id = self.next_id;
        self.next_id = self.next_id.saturating_add(1);
        self.slots.push(HostPoolSlot {
            buffer_id: id,
            image,
            layout,
            shape,
            identity: Some(identity),
            complete_ahb: true,
            busy: false,
            guest_owed: false,
        });
        Ok(id)
    }

    pub fn lookup_by_identity(&self, id: DmaBufIdentity) -> Option<&HostPoolSlot> {
        self.slots.iter().find(|s| s.identity == Some(id) && s.complete_ahb)
    }

    pub fn lookup_by_buffer_id(&self, buffer_id: u32) -> Option<&HostPoolSlot> {
        self.slots.iter().find(|s| s.buffer_id == buffer_id)
    }

    pub fn note_commit(&mut self, buffer_id: u32) -> Result<&HostPoolSlot, HostPoolError> {
        let slot = self
            .slots
            .iter_mut()
            .find(|s| s.buffer_id == buffer_id)
            .ok_or(HostPoolError::UnknownBuffer)?;
        if !slot.complete_ahb {
            return Err(HostPoolError::IncompleteHandle);
        }
        slot.busy = true;
        Ok(slot)
    }

    pub fn note_release(&mut self, buffer_id: u32) {
        if let Some(s) = self.slots.iter_mut().find(|s| s.buffer_id == buffer_id) {
            s.busy = false;
        }
    }

    fn mark_guest_owed(&mut self, buffer_id: u32) -> bool {
        match self.slots.iter_mut().find(|s| s.buffer_id == buffer_id) {
            Some(s) => {
                s.busy = false;
                s.guest_owed = true;
                true
            }
            None => false,
        }
    }

    /// SurfaceFlinger released `buffer_id`: it is free and owed back to the guest.
    /// Repeated releases of the same buffer still owe the guest one `acquire`.
    /// False for an id this pool does not have (e.g. from a pool already dropped).
    pub fn note_sf_release(&mut self, buffer_id: u32) -> bool {
        self.mark_guest_owed(buffer_id)
    }

    /// A guest `present` of `buffer_id` never reached SurfaceFlinger. Hand the buffer
    /// back instead of losing it from the guest's ring.
    pub fn note_present_failed(&mut self, buffer_id: u32) -> bool {
        self.mark_guest_owed(buffer_id)
    }

    /// True once per owed buffer that is not on screen; clears the debt.
    pub fn take_guest_owed(&mut self, buffer_id: u32) -> bool {
        match self.slots.iter_mut().find(|s| s.buffer_id == buffer_id) {
            Some(s) if s.guest_owed && !s.busy => {
                s.guest_owed = false;
                true
            }
            _ => false,
        }
    }

    pub fn remove(&mut self, buffer_id: u32) {
        self.slots.retain(|s| s.buffer_id != buffer_id);
    }

    pub fn is_empty(&self) -> bool {
        self.slots.is_empty()
    }

    pub fn len(&self) -> usize {
        self.slots.len()
    }

    pub fn below_min_pool(&self) -> bool {
        self.slots.len() < MIN_POOL_BUFFERS
    }

    /// True when the pool is empty, under-sized, or the window size changed.
    pub fn needs_rebuild(&self, width: u32, height: u32) -> bool {
        if self.below_min_pool() {
            return true;
        }
        self.slots.iter().any(|s| s.image.width != width || s.image.height != height)
    }

    /// True when any slot was allocated for a different extent (window resize).
    pub fn extent_differs(&self, width: u32, height: u32) -> bool {
        self.slots.iter().any(|s| s.image.width != width || s.image.height != height)
    }

    pub fn free_slots(&self) -> usize {
        self.slots.iter().filter(|s| !s.busy).count()
    }

    pub fn buffer_ids(&self) -> Vec<u32> {
        self.slots.iter().map(|s| s.buffer_id).collect()
    }
}

/// Where an acquire sync_file goes when a present hands it back without reaching
/// `setBuffer`: `keep` becomes the slot's pending acquire, `close` must be closed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AcquireReclaim {
    pub keep: i32,
    pub close: Option<i32>,
}

/// The unsent fence (the guest's own render fence) goes back to the slot, so the
/// acquire later handed to the guest still waits for that rendering. If the slot holds
/// a fence again by then, it arrived later and wins; the unsent one is closed. Every
/// fd >= 0 ends with exactly one owner; -1 is never closed.
pub fn reclaim_unsent_acquire(pending: i32, unsent: i32) -> AcquireReclaim {
    if unsent < 0 || unsent == pending {
        return AcquireReclaim { keep: pending, close: None };
    }
    if pending < 0 {
        return AcquireReclaim { keep: unsent, close: None };
    }
    AcquireReclaim {
        keep: pending,
        close: Some(unsent),
    }
}

/// Admit SharedNoCopy for a host-origin buffer the compositor still owns.
pub fn admit_host_export_scanout(
    import_flag: bool,
    complete_ahb_held: bool,
    composer_overlay: bool,
    scanout_api: bool,
    host_origin: bool,
) -> bool {
    import_flag && complete_ahb_held && composer_overlay && scanout_api && host_origin
}

pub fn host_export_transfer() -> PresentTransfer {
    PresentTransfer::SharedNoCopy
}

pub fn host_export_is_zero_copy() -> bool {
    is_zero_copy(host_export_transfer())
}

/// Wire body of `create` (no fds in the payload).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CreateArgs {
    pub width: u32,
    pub height: u32,
    pub fourcc: u32,
    pub flags: u32,
}

pub fn decode_create_args(words: &[u32]) -> Result<CreateArgs, HostPoolError> {
    if words.len() < 4 {
        return Err(HostPoolError::BadSize);
    }
    let args = CreateArgs {
        width: words[0],
        height: words[1],
        fourcc: words[2],
        flags: words[3],
    };
    if args.width == 0 || args.height == 0 {
        return Err(HostPoolError::BadSize);
    }
    if fourcc_from_ahb_format(AHB_FORMAT_B8G8R8A8_UNORM) != Some(args.fourcc)
        && args.fourcc != FOURCC_AB24
        && args.fourcc != FOURCC_AR24
        && args.fourcc != FOURCC_XR24
        && args.fourcc != FOURCC_XB24
    {
        return Err(HostPoolError::UnknownFormat);
    }
    Ok(args)
}

/// `EVT_BUFFER` body. The dma-buf fd travels as a Unix ancillary fd, never as
/// a word in this payload and never as invented native_handle ints.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BufferEvent {
    pub buffer_id: u32,
    pub width: u32,
    pub height: u32,
    pub fourcc: u32,
    pub stride_bytes: u32,
    pub offset: u32,
    pub modifier_hi: u32,
    pub modifier_lo: u32,
    pub modifier_valid: u32,
    pub num_planes: u32,
    pub usage_lo: u32,
    pub usage_hi: u32,
    // Preserve the twelve-word prefix. Zero marks absent layout metadata.
    pub alloc_size_lo: u32,
    pub alloc_size_hi: u32,
    pub header_align: u32,
    pub body_offset_lo: u32,
    pub body_offset_hi: u32,
}

/// Word count of the frozen `EVT_BUFFER` body (pre-reservation).
pub const BUFFER_EVENT_WORDS_V1: usize = 12;
/// Word index of reserved `alloc_size` (low).
pub const BUFFER_EVENT_WORD_ALLOC_SIZE_LO: usize = 12;
pub const BUFFER_EVENT_WORD_ALLOC_SIZE_HI: usize = 13;
pub const BUFFER_EVENT_WORD_HEADER_ALIGN: usize = 14;
pub const BUFFER_EVENT_WORD_BODY_OFFSET_LO: usize = 15;
pub const BUFFER_EVENT_WORD_BODY_OFFSET_HI: usize = 16;
pub const BUFFER_EVENT_WORDS_RESERVED: usize = 17;

impl BufferEvent {
    pub fn from_layout(buffer_id: u32, layout: &HostExportLayout, num_planes: u32) -> Self {
        Self {
            buffer_id,
            width: layout.width,
            height: layout.height,
            fourcc: layout.fourcc,
            stride_bytes: layout.stride_bytes,
            offset: layout.offset,
            modifier_hi: (layout.modifier >> 32) as u32,
            modifier_lo: layout.modifier as u32,
            modifier_valid: u32::from(layout.modifier_valid),
            num_planes,
            usage_lo: layout.usage as u32,
            usage_hi: (layout.usage >> 32) as u32,
            alloc_size_lo: 0,
            alloc_size_hi: 0,
            header_align: layout.header_align,
            body_offset_lo: layout.body_offset as u32,
            body_offset_hi: (layout.body_offset >> 32) as u32,
        }
    }

    pub fn from_image(buffer_id: u32, image: &crate::host_export_image::HostExportImage) -> Self {
        let layout = HostExportLayout {
            width: image.width,
            height: image.height,
            fourcc: image.drm_fourcc,
            stride_bytes: image.planes.first().map(|p| p.stride as u32).unwrap_or(0),
            offset: image.planes.first().map(|p| p.offset as u32).unwrap_or(0),
            modifier: image.modifier,
            modifier_valid: true,
            usage: image.usage,
            ahb_format: image.ahb_format,
            stride_px: 0,
            header_align: image.header_align,
            body_offset: image.body_offset,
        };
        let mut ev = Self::from_layout(buffer_id, &layout, image.num_planes());
        ev.alloc_size_lo = image.alloc_size as u32;
        ev.alloc_size_hi = (image.alloc_size >> 32) as u32;
        ev
    }

    pub fn alloc_size(&self) -> u64 {
        (u64::from(self.alloc_size_hi) << 32) | u64::from(self.alloc_size_lo)
    }

    pub fn body_offset(&self) -> u64 {
        (u64::from(self.body_offset_hi) << 32) | u64::from(self.body_offset_lo)
    }

    /// Frozen 12-word body. Use [`Self::encode_reserved`] to also send
    /// `alloc_size`, `header_align`, and `body_offset`.
    pub fn encode(self) -> [u32; 12] {
        [
            self.buffer_id,
            self.width,
            self.height,
            self.fourcc,
            self.stride_bytes,
            self.offset,
            self.modifier_hi,
            self.modifier_lo,
            self.modifier_valid,
            self.num_planes,
            self.usage_lo,
            self.usage_hi,
        ]
    }

    pub fn encode_reserved(self) -> [u32; BUFFER_EVENT_WORDS_RESERVED] {
        let mut w = [0u32; BUFFER_EVENT_WORDS_RESERVED];
        w[..12].copy_from_slice(&self.encode());
        w[BUFFER_EVENT_WORD_ALLOC_SIZE_LO] = self.alloc_size_lo;
        w[BUFFER_EVENT_WORD_ALLOC_SIZE_HI] = self.alloc_size_hi;
        w[BUFFER_EVENT_WORD_HEADER_ALIGN] = self.header_align;
        w[BUFFER_EVENT_WORD_BODY_OFFSET_LO] = self.body_offset_lo;
        w[BUFFER_EVENT_WORD_BODY_OFFSET_HI] = self.body_offset_hi;
        w
    }

    pub fn decode(words: &[u32]) -> Result<Self, HostPoolError> {
        if words.len() < BUFFER_EVENT_WORDS_V1 {
            return Err(HostPoolError::BadSize);
        }
        let mut ev = Self {
            buffer_id: words[0],
            width: words[1],
            height: words[2],
            fourcc: words[3],
            stride_bytes: words[4],
            offset: words[5],
            modifier_hi: words[6],
            modifier_lo: words[7],
            modifier_valid: words[8],
            num_planes: words[9],
            usage_lo: words[10],
            usage_hi: words[11],
            alloc_size_lo: 0,
            alloc_size_hi: 0,
            header_align: 0,
            body_offset_lo: 0,
            body_offset_hi: 0,
        };
        if words.len() > BUFFER_EVENT_WORD_ALLOC_SIZE_LO {
            ev.alloc_size_lo = words[BUFFER_EVENT_WORD_ALLOC_SIZE_LO];
        }
        if words.len() > BUFFER_EVENT_WORD_ALLOC_SIZE_HI {
            ev.alloc_size_hi = words[BUFFER_EVENT_WORD_ALLOC_SIZE_HI];
        }
        if words.len() > BUFFER_EVENT_WORD_HEADER_ALIGN {
            ev.header_align = words[BUFFER_EVENT_WORD_HEADER_ALIGN];
        }
        if words.len() > BUFFER_EVENT_WORD_BODY_OFFSET_LO {
            ev.body_offset_lo = words[BUFFER_EVENT_WORD_BODY_OFFSET_LO];
        }
        if words.len() > BUFFER_EVENT_WORD_BODY_OFFSET_HI {
            ev.body_offset_hi = words[BUFFER_EVENT_WORD_BODY_OFFSET_HI];
        }
        Ok(ev)
    }

    pub fn modifier(&self) -> Option<u64> {
        if self.modifier_valid == 0 {
            None
        } else {
            Some(((self.modifier_hi as u64) << 32) | u64::from(self.modifier_lo))
        }
    }

    pub fn usage(&self) -> u64 {
        (u64::from(self.usage_hi) << 32) | u64::from(self.usage_lo)
    }
}


/// One-shot sticky for a host-export pool that cannot be offered.
/// After the first failure the session keeps presenting on the pre-existing
/// path; it must not keep allocating, and it must not tear the guest down.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct HostExportPoolSticky {
    failed: bool,
    reason: Option<String>,
}

impl HostExportPoolSticky {
    pub const fn new() -> Self {
        Self {
            failed: false,
            reason: None,
        }
    }

    pub fn should_try(&self) -> bool {
        !self.failed
    }

    pub fn failed(&self) -> bool {
        self.failed
    }

    pub fn reason(&self) -> Option<&str> {
        self.reason.as_deref()
    }

    /// Returns true only on the first failure so the caller logs once.
    pub fn record_failure(&mut self, reason: impl Into<String>) -> bool {
        if self.failed {
            return false;
        }
        self.failed = true;
        self.reason = Some(reason.into());
        true
    }

    pub fn reset(&mut self) {
        *self = Self::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host_export_image::{HostExportImageSpec, k50_scanout_sample as k50_image};

    #[test]
    fn prewarm_never_shrinks_a_requested_pool() {
        assert_eq!(prewarm_plan(6, false, false), PrewarmPlan::Keep);
        assert_eq!(prewarm_plan(4, false, false), PrewarmPlan::Keep);
        assert_eq!(prewarm_plan(MIN_POOL_BUFFERS, false, false), PrewarmPlan::Keep);
    }

    #[test]
    fn prewarm_tops_up_to_min_and_rebuilds_on_resize() {
        assert_eq!(prewarm_plan(0, false, false), PrewarmPlan::GrowTo(MIN_POOL_BUFFERS));
        assert_eq!(prewarm_plan(1, false, false), PrewarmPlan::GrowTo(MIN_POOL_BUFFERS));
        // An empty pool has no extent to differ from: plain allocation, not a rebuild.
        assert_eq!(prewarm_plan(0, true, false), PrewarmPlan::GrowTo(MIN_POOL_BUFFERS));
        assert_eq!(prewarm_plan(4, true, false), PrewarmPlan::Rebuild);
    }

    #[test]
    fn prewarm_leaves_a_client_held_pool_alone() {
        assert_eq!(prewarm_plan(0, false, true), PrewarmPlan::Keep);
        assert_eq!(prewarm_plan(4, true, true), PrewarmPlan::Keep);
        assert_eq!(prewarm_plan(6, false, true), PrewarmPlan::Keep);
    }

    fn linear_layout() -> HostExportLayout {
        HostExportLayout::from_describe(
            2322,
            1038,
            AHB_FORMAT_B8G8R8A8_UNORM,
            2336,
            usage_guest_render_scanout(),
            Some(0),
        )
        .unwrap()
    }

    #[test]
    fn usage_includes_overlay_and_gpu_fb_without_cpu_write() {
        let u = usage_guest_render_scanout();
        assert_ne!(u & USAGE_COMPOSER_OVERLAY, 0);
        assert_ne!(u & USAGE_GPU_FRAMEBUFFER, 0);
        assert_ne!(u & USAGE_GPU_SAMPLED_IMAGE, 0);
        assert_eq!(u & (0xF << 4), 0);
    }

    #[test]
    fn b8g8r8a8_maps_to_ar24_and_stride_is_bytes() {
        assert_eq!(fourcc_from_ahb_format(5), Some(FOURCC_AR24));
        assert_eq!(fourcc_from_ahb_format(99), None);
        let l = linear_layout();
        assert_eq!(l.fourcc, FOURCC_AR24);
        assert_eq!(l.stride_bytes, 2336 * 4);
        assert_eq!(l.offset, 0);
        assert!(l.modifier_valid);
        assert_eq!(l.modifier, 0);
    }

    #[test]
    fn unknown_modifier_is_not_advertised_as_linear() {
        let l = HostExportLayout::from_describe(
            64,
            64,
            AHB_FORMAT_B8G8R8A8_UNORM,
            64,
            usage_guest_render_scanout(),
            None,
        )
        .unwrap();
        assert!(!l.modifier_valid);
        assert_ne!(l.to_import_contract().modifier, 0); // must not look like LINEAR
        let ev = BufferEvent::from_layout(1, &l, 1);
        assert_eq!(ev.modifier(), None);
        assert_eq!(ev.modifier_valid, 0);
    }

    #[test]
    fn homemade_bare_fd_shape_is_not_a_complete_export() {
        let homemade = ExportedHandleShape {
            num_fds: 1,
            num_ints: 0,
            from_allocator: false,
        };
        assert!(!homemade.is_complete_vendor_handle());
        let live = ExportedHandleShape::from_allocator(3, 74);
        assert!(live.is_complete_vendor_handle());
        // A live 1/0 handle can exist; we still do not treat it as the vendor
        // GraphicBuffer shape, but it is allocator-origin and may be exported
        // as a plane fd (the AHB itself stays complete on the host).
        let live_sparse = ExportedHandleShape::from_allocator(1, 0);
        assert!(live_sparse.from_allocator);
        assert!(!live_sparse.is_complete_vendor_handle());
    }

    #[test]
    fn scanout_prefers_matching_rgba_and_retains_its_queried_layout() {
        let legacy = k50_image();
        let mut rgba = legacy.clone();
        rgba.ahb_format = AHB_FORMAT_R8G8B8A8_UNORM;
        rgba.planes[0].stride += 256;
        let chosen = select_scanout_allocation(legacy, |image| image, || Some(rgba.clone()));
        assert_eq!(chosen, rgba);
    }

    #[test]
    fn scanout_preserves_bgra_when_the_standard_format_is_unavailable_or_incompatible() {
        let legacy = k50_image();
        let mut wrong_order = legacy.clone();
        wrong_order.ahb_format = AHB_FORMAT_R8G8B8A8_UNORM;
        wrong_order.drm_fourcc = FOURCC_AR24;
        let mut different_modifier = legacy.clone();
        different_modifier.ahb_format = AHB_FORMAT_R8G8B8A8_UNORM;
        different_modifier.modifier = 0;
        for candidate in [None, Some(wrong_order), Some(different_modifier), Some(legacy.clone())] {
            let chosen = select_scanout_allocation(legacy.clone(), |image| image, || candidate);
            assert_eq!(chosen, legacy);
        }
    }

    #[test]
    fn scanout_keeps_consistent_bgra_without_a_second_allocation() {
        let mut bgra = k50_image();
        bgra.drm_fourcc = FOURCC_AR24;
        let mut requests = Vec::new();
        let chosen = allocate_scanout(
            |format| {
                requests.push(format);
                Ok(bgra.clone())
            },
            |image| image,
        );
        assert_eq!(requests, [AHB_FORMAT_B8G8R8A8_UNORM]);
        assert_eq!(chosen, Ok(bgra));
    }

    #[test]
    fn linear_storage_uses_measured_pitch_and_capacity() {
        let mut image = k50_image();
        image.height = 698;
        assert_eq!(scanout_storage_height(&image), Ok(698)); // AFBC
        image.modifier = crate::present_transfer::DRM_FORMAT_MOD_LINEAR;
        image.width = 1280;
        image.planes[0].stride = 5120;
        image.alloc_size = 3_575_808;
        assert_eq!(scanout_storage_height(&image), Ok(700));
        image.alloc_size = 3_584_000;
        assert_eq!(scanout_storage_height(&image), Ok(698));
        image.planes[0].stride = 5376;
        assert_eq!(scanout_storage_height(&image), Ok(700));
        image.height = 700;
        assert_eq!(scanout_storage_height(&image), Err(HostPoolError::BadSize));
        image.planes[0].stride = u64::MAX;
        assert_eq!(scanout_storage_height(&image), Err(HostPoolError::BadSize));
        image.height = u32::MAX;
        image.planes[0].stride = 5120;
        assert_eq!(scanout_storage_height(&image), Err(HostPoolError::BadSize));
    }

    #[test]
    fn scanout_uses_measured_linear_rgba_if_bgra_allocation_fails() {
        let mut rgba = k50_image();
        rgba.ahb_format = AHB_FORMAT_R8G8B8A8_UNORM;
        rgba.modifier = crate::present_transfer::DRM_FORMAT_MOD_LINEAR;
        let mut requests = Vec::new();
        let chosen = allocate_scanout(
            |format| {
                requests.push(format);
                if format == AHB_FORMAT_B8G8R8A8_UNORM {
                    return Err(HostPoolError::AllocFailed);
                }
                let mut image = rgba.clone();
                prepare_scanout_layout(&mut image)?;
                Ok(image)
            },
            |image| image,
        );
        assert_eq!(
            requests,
            [AHB_FORMAT_B8G8R8A8_UNORM, AHB_FORMAT_R8G8B8A8_UNORM]
        );
        assert_eq!(chosen, Ok(rgba));
    }

    #[test]
    fn scanout_preserves_the_first_error_and_only_retries_allocation_failure() {
        for (first, attempts) in [
            (HostPoolError::AllocFailed, 2),
            (HostPoolError::ModifierUnknown, 1),
            (HostPoolError::ExportFailed, 1),
        ] {
            let mut calls = 0;
            let chosen = allocate_scanout::<HostExportImage>(
                |_| {
                    calls += 1;
                    Err(if calls == 1 {
                        first
                    } else {
                        HostPoolError::UnknownFormat
                    })
                },
                |image| image,
            );
            assert_eq!(calls, attempts);
            assert_eq!(chosen, Err(first));
        }
    }

    #[test]
    fn scanout_rejects_wrong_channel_order_without_a_bgra_candidate() {
        let chosen = allocate_scanout(
            |format| {
                if format == AHB_FORMAT_B8G8R8A8_UNORM {
                    return Err(HostPoolError::AllocFailed);
                }
                let mut image = k50_image();
                image.ahb_format = format;
                image.drm_fourcc = FOURCC_AR24;
                Ok(image)
            },
            |image| image,
        );
        assert_eq!(chosen, Err(HostPoolError::AllocFailed));
    }

    #[test]
    fn pool_matches_identity_and_admits_shared_no_copy() {
        let mut pool = HostAhbPool::new();
        let id = DmaBufIdentity { dev: 8, ino: 99 };
        let buf = pool
            .register(
                k50_image(),
                ExportedHandleShape::from_allocator(3, 74),
                id,
            )
            .unwrap();
        assert_eq!(pool.lookup_by_identity(id).unwrap().buffer_id, buf);
        assert!(pool
            .lookup_by_identity(DmaBufIdentity { dev: 8, ino: 1 })
            .is_none());
        assert!(admit_host_export_scanout(true, true, true, true, true));
        assert!(!admit_host_export_scanout(true, false, true, true, true));
        assert!(!admit_host_export_scanout(false, true, true, true, true));
        assert!(!admit_host_export_scanout(true, true, true, true, false));
        assert!(host_export_is_zero_copy());
        pool.note_commit(buf).unwrap();
        assert!(pool.lookup_by_buffer_id(buf).unwrap().busy);
        pool.note_release(buf);
        assert!(!pool.lookup_by_buffer_id(buf).unwrap().busy);
    }

    #[test]
    fn released_buffer_goes_back_to_the_guest_exactly_once() {
        let mut pool = HostAhbPool::new();
        let shape = ExportedHandleShape::from_allocator(3, 74);
        let buf = pool
            .register(k50_image(), shape, DmaBufIdentity { dev: 2, ino: 1 })
            .unwrap();
        assert!(!pool.take_guest_owed(buf), "never presented: nothing owed");
        pool.note_commit(buf).unwrap();
        assert!(!pool.take_guest_owed(buf), "on screen: not owed yet");
        // SurfaceFlinger can report one buffer released twice; the guest gets one acquire.
        assert!(pool.note_sf_release(buf));
        assert!(pool.note_sf_release(buf));
        assert!(!pool.lookup_by_buffer_id(buf).unwrap().busy);
        assert!(pool.take_guest_owed(buf));
        assert!(!pool.take_guest_owed(buf));
        assert!(!pool.note_sf_release(buf + 100));
        assert!(!pool.take_guest_owed(buf + 100));
    }

    #[test]
    fn unsent_acquire_goes_back_to_the_slot() {
        assert_eq!(
            reclaim_unsent_acquire(-1, 7),
            AcquireReclaim { keep: 7, close: None }
        );
    }

    #[test]
    fn no_unsent_fence_leaves_the_slot_as_it_was() {
        assert_eq!(
            reclaim_unsent_acquire(5, -1),
            AcquireReclaim { keep: 5, close: None }
        );
        assert_eq!(
            reclaim_unsent_acquire(-1, -1),
            AcquireReclaim { keep: -1, close: None }
        );
    }

    #[test]
    fn a_newer_pending_fence_wins_and_the_unsent_one_is_closed() {
        assert_eq!(
            reclaim_unsent_acquire(5, 7),
            AcquireReclaim { keep: 5, close: Some(7) }
        );
    }

    #[test]
    fn every_reclaimed_fd_has_exactly_one_owner() {
        for pending in [-1, 3, 4] {
            for unsent in [-1, 3, 4] {
                let r = reclaim_unsent_acquire(pending, unsent);
                let mut inputs: Vec<i32> = [pending, unsent].into_iter().filter(|&fd| fd >= 0).collect();
                inputs.sort();
                inputs.dedup();
                let mut owners: Vec<i32> = [r.keep].into_iter().filter(|&fd| fd >= 0).collect();
                owners.extend(r.close);
                owners.sort();
                assert_eq!(owners, inputs, "pending={pending} unsent={unsent}");
                assert_ne!(r.close, Some(r.keep), "pending={pending} unsent={unsent}");
                assert_ne!(r.close, Some(-1));
            }
        }
    }

    #[test]
    fn failed_present_returns_the_buffer_instead_of_losing_it() {
        let mut pool = HostAhbPool::new();
        let shape = ExportedHandleShape::from_allocator(3, 74);
        let shown = pool
            .register(k50_image(), shape.clone(), DmaBufIdentity { dev: 2, ino: 1 })
            .unwrap();
        let no_window = pool
            .register(k50_image(), shape, DmaBufIdentity { dev: 2, ino: 2 })
            .unwrap();
        // setBuffer failed after the commit was recorded.
        pool.note_commit(shown).unwrap();
        assert!(pool.note_present_failed(shown));
        assert!(pool.take_guest_owed(shown));
        // Failed before setBuffer (no window yet): never committed, still returned.
        assert!(pool.note_present_failed(no_window));
        assert!(pool.take_guest_owed(no_window));
        assert!(!pool.take_guest_owed(no_window));
    }

    #[test]
    fn buffer_ids_stay_unique_across_pool_rebuilds() {
        let shape = ExportedHandleShape::from_allocator(3, 74);
        let mut old = HostAhbPool::new();
        let a = old
            .register(k50_image(), shape.clone(), DmaBufIdentity { dev: 3, ino: 1 })
            .unwrap();
        let b = old
            .register(k50_image(), shape.clone(), DmaBufIdentity { dev: 3, ino: 2 })
            .unwrap();
        assert_eq!((a, b), (1, 2));
        let mut next = HostAhbPool::starting_at(old.next_id());
        let c = next
            .register(k50_image(), shape, DmaBufIdentity { dev: 3, ino: 3 })
            .unwrap();
        assert_eq!(c, 3);
        // A release still in flight for the dropped pool does not match the new one.
        assert!(!next.note_sf_release(a));
        assert!(!next.take_guest_owed(a));
        assert_eq!(HostAhbPool::starting_at(0).next_id(), 1, "0 is never a buffer id");
    }

    #[test]
    fn register_rejects_missing_overlay_or_invented_handle() {
        let mut pool = HostAhbPool::new();
        // Overlay usage is required at HostExportImage construction.
        use crate::host_export_image::{HostExportBuildError, HostExportPlane, FOURCC_AB24};
        let missing_overlay = HostExportImage::try_new(HostExportImageSpec {
width: 64,
height: 64,
layers: 1,
drm_fourcc: FOURCC_AB24,
modifier: Some(0x0800_0000_0000_0072),
vk_format: 37,
ahb_format: 5,
usage: USAGE_GPU_FRAMEBUFFER,
alloc_size: 17408,
planes: vec![HostExportPlane {
                fd_index: 0,
                offset: 0,
                stride: 256,
                size: 17408,
            }],
num_fds: 1,
has_acquire_sync: false,
})
        .unwrap_err();
        assert_eq!(missing_overlay, HostExportBuildError::MissingOverlayUsage);
        let invented = ExportedHandleShape {
            num_fds: 3,
            num_ints: 74,
            from_allocator: false,
        };
        assert_eq!(
            pool.register(
                k50_image(),
                invented,
                DmaBufIdentity { dev: 1, ino: 2 }
            ),
            Err(HostPoolError::IncompleteHandle)
        );
    }

    #[test]
    fn protocol_create_and_buffer_event_roundtrip() {
        assert_eq!(INTERFACE, "lunet_host_dmabuf_v1");
        assert_eq!(VERSION, 1);
        let args = decode_create_args(&[2322, 1038, FOURCC_AR24, 0]).unwrap();
        assert_eq!(args.width, 2322);
        assert!(decode_create_args(&[0, 1038, FOURCC_AR24, 0]).is_err());
        assert!(decode_create_args(&[64, 64, 0, 0]).is_err());
        let ev = BufferEvent::from_layout(7, &linear_layout(), 1);
        let words = ev.encode();
        let back = BufferEvent::decode(&words).unwrap();
        assert_eq!(back, ev);
        assert_eq!(back.modifier(), Some(0));
        assert_eq!(back.usage(), usage_guest_render_scanout());
        assert_eq!(back.offset, 0);
        assert_eq!(back.num_planes, 1);
    }


    #[test]
    fn reserved_evt_buffer_trailer_keeps_v1_offsets() {
        let img = k50_image();
        let ev = BufferEvent::from_image(3, &img);
        let v1 = ev.encode();
        assert_eq!(v1.len(), BUFFER_EVENT_WORDS_V1);
        assert_eq!(v1[0], 3);
        assert_eq!(v1[1], 2322);
        assert_eq!(v1[5], 0); // plane offset stays 0
        let words = ev.encode_reserved();
        assert_eq!(words.len(), BUFFER_EVENT_WORDS_RESERVED);
        assert_eq!(&words[..12], &v1);
        let back = BufferEvent::decode(&words).unwrap();
        assert_eq!(back.header_align, 0); // image not reserved until register/fill
        // After fill, trailer carries header_align / body_offset / alloc_size.
        let filled = img.clone().with_reserved_afbc_layout(1024, 152_576);
        let ev2 = BufferEvent::from_image(3, &filled);
        let words2 = ev2.encode_reserved();
        assert_eq!(words2[BUFFER_EVENT_WORD_HEADER_ALIGN], 1024);
        assert_eq!(
            (u64::from(words2[BUFFER_EVENT_WORD_BODY_OFFSET_HI]) << 32)
                | u64::from(words2[BUFFER_EVENT_WORD_BODY_OFFSET_LO]),
            152_576
        );
        assert_eq!(
            (u64::from(words2[BUFFER_EVENT_WORD_ALLOC_SIZE_HI]) << 32)
                | u64::from(words2[BUFFER_EVENT_WORD_ALLOC_SIZE_LO]),
            9_870_336
        );
        let old = BufferEvent::decode(&words2[..12]).unwrap();
        assert_eq!(old.header_align, 0);
        assert_eq!(old.body_offset(), 0);
        assert_eq!(old.offset, 0);
    }

    #[test]
    fn host_pool_rebuilds_when_below_min_or_size_changes() {
        let mut pool = HostAhbPool::new();
        assert!(pool.needs_rebuild(64, 64));
        assert_eq!(MIN_POOL_BUFFERS, 3);
        assert_eq!(MAX_POOL_BUFFERS, 6);
        assert_eq!(clamp_pool_count(0), 3);
        assert_eq!(clamp_pool_count(2), 3);
        assert_eq!(clamp_pool_count(4), 4);
        assert_eq!(clamp_pool_count(6), 6);
        assert_eq!(clamp_pool_count(8), 6);
        assert_eq!(clamp_pool_count(u32::MAX), 6);
        let shape = ExportedHandleShape::from_allocator(3, 74);
        let ident = |n| DmaBufIdentity { dev: 1, ino: n };
        for _ in 0..3 {
            pool.register(k50_image(), shape.clone(), ident(pool.len() as u64 + 1))
                .unwrap();
        }
        assert!(!pool.below_min_pool());
        assert!(pool.needs_rebuild(64, 64)); // size changed from 2322x1038
        assert!(!pool.needs_rebuild(2322, 1038));
        let slot = pool.lookup_by_buffer_id(1).unwrap();
        assert_eq!(slot.image.header_align, 1024);
        assert_eq!(slot.image.body_offset, 152_576);
        assert_eq!(slot.image.planes[0].offset, 0);
        assert_eq!(slot.layout.header_align, 1024);
    }

    #[test]
    fn pool_query_failure_sticks_after_the_first_attempt() {
        let mut sticky = HostExportPoolSticky::new();
        assert!(sticky.should_try());
        assert!(sticky.record_failure("Gralloc4 query missing modifier/fourcc/planes"));
        assert!(!sticky.should_try());
        assert_eq!(
            sticky.reason(),
            Some("Gralloc4 query missing modifier/fourcc/planes")
        );
        assert!(!sticky.record_failure("same failure again"));
        assert_eq!(
            sticky.reason(),
            Some("Gralloc4 query missing modifier/fourcc/planes")
        );
        sticky.reset();
        assert!(sticky.should_try());
        assert!(sticky.reason().is_none());
    }

    #[test]
    fn pool_refuse_is_not_a_session_stop() {
        // A refused pool leaves the guest session running; only the host-export
        // offer path is abandoned (sticky). Session stop is a separate action.
        let mut sticky = HostExportPoolSticky::new();
        let _ = sticky.record_failure("ModifierUnknown");
        assert!(sticky.failed());
        assert!(!sticky.should_try());
    }
}
