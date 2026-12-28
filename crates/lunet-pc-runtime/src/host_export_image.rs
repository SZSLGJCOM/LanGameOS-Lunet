//! Host-export image descriptors exchanged with the guest over LHD1.
//!
//! All layout fields must come from a real query (Gralloc4 / IMapper
//! PlaneLayouts, or `vkGetAndroidHardwareBufferPropertiesANDROID` +
//! `vkGetImageSubresourceLayout`). Nothing is guessed: a missing modifier
//! is a hard error, not `DRM_FORMAT_MOD_LINEAR`. AFBC `stride` is the
//! queried `strideInBytes`, never `width * bpp`.

pub use crate::present_transfer::{FOURCC_AB24, FOURCC_AR24, FOURCC_XB24, FOURCC_XR24};

/// Protocol magic for the Unix-socket / Wayland event payload (`LHD1`).
pub const WIRE_MAGIC: [u8; 4] = *b"LHD1";
pub const WIRE_VERSION: u32 = 1;
/// Negotiated only when caps `wire_meta` contains `lhd1v2`. Never used to
/// silently lengthen a v1 blob.
pub const WIRE_VERSION_V2: u32 = 2;

/// Mali Gralloc aligns the body following untiled AFBC headers to 1 KiB.
/// The plane offset remains the one reported by the allocator.
pub const AFBC_UNTILED_BODY_ALIGN: u32 = 1024;

// Gralloc4 capture from a Mali-G710 with COMPOSER_OVERLAY | GPU_FRAMEBUFFER.
#[cfg(test)]
const OBSERVED_K50_SCANOUT_FOURCC: u32 = FOURCC_AB24;
#[cfg(test)]
const OBSERVED_K50_SCANOUT_MODIFIER: u64 = 0x0800_0000_0000_0072;

pub const AFBC_BLOCK_SIZE_MASK: u64 = 0xf;
pub const AFBC_BLOCK_SIZE_16X16: u64 = 1;
pub const AFBC_BLOCK_SIZE_32X8: u64 = 2;
pub const AFBC_FORMAT_MOD_YTR: u64 = 1 << 4;
pub const AFBC_FORMAT_MOD_SPLIT: u64 = 1 << 5;
pub const AFBC_FORMAT_MOD_SPARSE: u64 = 1 << 6;
pub const AFBC_FORMAT_MOD_CBR: u64 = 1 << 7;
pub const AFBC_FORMAT_MOD_TILED: u64 = 1 << 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AfbcModifierInfo {
    pub is_arm_afbc: bool,
    pub block_32x8: bool,
    pub ytr: bool,
    pub split: bool,
    pub sparse: bool,
    pub cbr: bool,
    pub tiled: bool,
}

/// Interpret the ARM AFBC bits of a modifier reported by the allocator.
pub fn decode_arm_afbc_modifier(modifier: u64) -> AfbcModifierInfo {
    let vendor = (modifier >> 56) & 0xff;
    let ty = (modifier >> 52) & 0xf;
    let val = modifier & 0x000f_ffff_ffff_ffff;
    let is_arm_afbc = vendor == 0x08 && ty == 0;
    AfbcModifierInfo {
        is_arm_afbc,
        block_32x8: is_arm_afbc && (val & AFBC_BLOCK_SIZE_MASK) == AFBC_BLOCK_SIZE_32X8,
        ytr: is_arm_afbc && val & AFBC_FORMAT_MOD_YTR != 0,
        split: is_arm_afbc && val & AFBC_FORMAT_MOD_SPLIT != 0,
        sparse: is_arm_afbc && val & AFBC_FORMAT_MOD_SPARSE != 0,
        cbr: is_arm_afbc && val & AFBC_FORMAT_MOD_CBR != 0,
        tiled: is_arm_afbc && val & AFBC_FORMAT_MOD_TILED != 0,
    }
}

/// Header bytes for non-TILED ARM AFBC (16 bytes per block).
const AFBC_HEADER_BYTES_PER_BLOCK: u64 = 16;

/// Infer the AFBC body offset from extent and a header alignment.
///
/// Fills reserved `header_align` / `body_offset` so `alloc_size` can be
/// checked. Plane `offset` stays the Gralloc value (0 on this SoC).
/// Returns `None` for unknown or TILED modifiers (do not invent 4096).
pub fn inferred_afbc_body_offset(
    width: u32,
    height: u32,
    modifier: u64,
    header_align: u32,
) -> Option<u64> {
    if width == 0 || height == 0 || header_align == 0 {
        return None;
    }
    let info = decode_arm_afbc_modifier(modifier);
    if !info.is_arm_afbc || info.tiled {
        return None;
    }
    let (bw, bh) = match modifier & AFBC_BLOCK_SIZE_MASK {
        AFBC_BLOCK_SIZE_16X16 => (16, 16),
        AFBC_BLOCK_SIZE_32X8 => (32, 8),
        _ => return None,
    };
    let blocks_x = u64::from(width).div_ceil(bw);
    let blocks_y = u64::from(height).div_ceil(bh);
    let header = blocks_x.checked_mul(blocks_y)?.checked_mul(AFBC_HEADER_BYTES_PER_BLOCK)?;
    let align = u64::from(header_align);
    Some(header.div_ceil(align) * align)
}

pub fn reserved_layout_fits_alloc(header_align: u32, body_offset: u64, alloc_size: u64) -> bool {
    if header_align == 0 && body_offset == 0 {
        return true;
    }
    if header_align == 0 || alloc_size == 0 || body_offset >= alloc_size {
        return false;
    }
    body_offset.is_multiple_of(u64::from(header_align))
}

pub const VK_FORMAT_R8G8B8A8_UNORM: u32 = 37;
pub const VK_FORMAT_B8G8R8A8_UNORM: u32 = 44;

pub fn vk_format_from_fourcc(fourcc: u32) -> Option<u32> {
    match fourcc {
        FOURCC_AB24 | FOURCC_XB24 => Some(VK_FORMAT_R8G8B8A8_UNORM),
        FOURCC_AR24 | FOURCC_XR24 => Some(VK_FORMAT_B8G8R8A8_UNORM),
        _ => None,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HostExportPlane {
    /// Index into the ancillary dma-buf fd list. Later planes may reuse 0
    /// (imapper4: `offset==0 && i>0` means a new fd; otherwise same fd).
    pub fd_index: u32,
    /// `PlaneLayout.offsetInBytes` / `VkSubresourceLayout.offset`.
    pub offset: u64,
    /// `PlaneLayout.strideInBytes` / `rowPitch`. Never rewritten to width×bpp.
    pub stride: u64,
    /// `PlaneLayout.sizeInBytes` when the query provided it; 0 if absent.
    pub size: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostExportImage {
    pub width: u32,
    pub height: u32,
    pub layers: u32,
    pub drm_fourcc: u32,
    /// Raw 64-bit DRM modifier from gralloc / Vulkan. Always valid on this
    /// struct: construction fails if the query did not return one.
    pub modifier: u64,
    pub vk_format: u32,
    pub ahb_format: u32,
    pub usage: u64,
    pub alloc_size: u64,
    pub planes: Vec<HostExportPlane>,
    /// Number of distinct dma-buf fds (ancillary). Usually 1.
    pub num_fds: u32,
    /// Acquire sync_file is in the ancillary fd list after the plane fds
    /// when true. When false, the buffer is already ready (`-1`).
    pub has_acquire_sync: bool,
    /// Optional LHD1 extension fields. Zero indicates no layout information.
    /// Do not copy `body_offset` into `planes[0].offset`.
    pub header_align: u32,
    pub body_offset: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostExportBuildError {
    BadSize,
    MissingModifier,
    MissingFourcc,
    MissingPlanes,
    MissingAllocSize,
    MissingOverlayUsage,
}

/// Constructor input for [`HostExportImage::try_new`].
/// Fields stay a flat Gralloc/AHB metadata record so the wire layout is not regrouped.
#[derive(Debug, Clone)]
pub struct HostExportImageSpec {
    pub width: u32,
    pub height: u32,
    pub layers: u32,
    pub drm_fourcc: u32,
    pub modifier: Option<u64>,
    pub vk_format: u32,
    pub ahb_format: u32,
    pub usage: u64,
    pub alloc_size: u64,
    pub planes: Vec<HostExportPlane>,
    pub num_fds: u32,
    pub has_acquire_sync: bool,
}

impl HostExportImage {
    pub fn try_new(spec: HostExportImageSpec) -> Result<Self, HostExportBuildError> {
        if spec.width == 0 || spec.height == 0 || spec.layers == 0 {
            return Err(HostExportBuildError::BadSize);
        }
        let Some(modifier) = spec.modifier else {
            return Err(HostExportBuildError::MissingModifier);
        };
        if spec.drm_fourcc == 0 {
            return Err(HostExportBuildError::MissingFourcc);
        }
        if spec.planes.is_empty() {
            return Err(HostExportBuildError::MissingPlanes);
        }
        if spec.alloc_size == 0 {
            return Err(HostExportBuildError::MissingAllocSize);
        }
        if spec.usage & crate::host_ahb_export::USAGE_COMPOSER_OVERLAY == 0
            || spec.usage & crate::host_ahb_export::USAGE_GPU_FRAMEBUFFER == 0
        {
            return Err(HostExportBuildError::MissingOverlayUsage);
        }
        Ok(Self {
            width: spec.width,
            height: spec.height,
            layers: spec.layers,
            drm_fourcc: spec.drm_fourcc,
            modifier,
            vk_format: spec.vk_format,
            ahb_format: spec.ahb_format,
            usage: spec.usage,
            alloc_size: spec.alloc_size,
            planes: spec.planes,
            num_fds: spec.num_fds.max(1),
            has_acquire_sync: spec.has_acquire_sync,
            header_align: 0,
            body_offset: 0,
        })
    }

    /// Fill reserved AFBC layout fields. Plane offsets are left untouched.
    pub fn with_reserved_afbc_layout(mut self, header_align: u32, body_offset: u64) -> Self {
        self.header_align = header_align;
        self.body_offset = body_offset;
        self
    }

    pub(crate) fn infer_untiled_afbc_layout(&mut self) {
        if let Some(off) = inferred_afbc_body_offset(
            self.width,
            self.height,
            self.modifier,
            AFBC_UNTILED_BODY_ALIGN,
        ) {
            self.header_align = AFBC_UNTILED_BODY_ALIGN;
            self.body_offset = off;
        }
    }

    pub fn reserved_layout_ok(&self) -> bool {
        reserved_layout_fits_alloc(self.header_align, self.body_offset, self.alloc_size)
    }

    pub fn num_planes(&self) -> u32 {
        self.planes.len() as u32
    }

    /// Encode the metadata body (fds travel as SCM_RIGHTS, not in this blob).
    pub fn encode_wire(&self) -> Vec<u8> {
        let mut b = Vec::new();
        b.extend_from_slice(&WIRE_MAGIC);
        put_u32(&mut b, WIRE_VERSION);
        put_u32(&mut b, self.width);
        put_u32(&mut b, self.height);
        put_u32(&mut b, self.layers);
        put_u32(&mut b, self.drm_fourcc);
        put_u64(&mut b, self.modifier);
        put_u32(&mut b, self.vk_format);
        put_u32(&mut b, self.ahb_format);
        put_u64(&mut b, self.usage);
        put_u64(&mut b, self.alloc_size);
        put_u32(&mut b, self.num_planes());
        put_u32(&mut b, self.num_fds);
        put_u32(&mut b, u32::from(self.has_acquire_sync));
        for p in &self.planes {
            put_u32(&mut b, p.fd_index);
            put_u64(&mut b, p.offset);
            put_u64(&mut b, p.stride);
            put_u64(&mut b, p.size);
        }
        b
    }

    /// LHD1 v2: v1 body (with `WIRE_VERSION_V2` in the version word) plus
    /// `buffer_id:u32`, `header_align:u32`, `body_offset:u64`.
    pub fn encode_wire_v2(&self, buffer_id: u32) -> Vec<u8> {
        let mut b = self.encode_wire();
        b[4..8].copy_from_slice(&WIRE_VERSION_V2.to_le_bytes());
        put_u32(&mut b, buffer_id);
        put_u32(&mut b, self.header_align);
        put_u64(&mut b, self.body_offset);
        b
    }

    pub fn decode_wire(bytes: &[u8]) -> Result<Self, HostExportBuildError> {
        if bytes.len() < 4 + 4 * 10 + 8 * 3 || bytes.get(0..4) != Some(&WIRE_MAGIC) {
            return Err(HostExportBuildError::BadSize);
        }
        let mut o = 4;
        let ver = take_u32(bytes, &mut o)?;
        if ver != WIRE_VERSION && ver != WIRE_VERSION_V2 {
            return Err(HostExportBuildError::BadSize);
        }
        let width = take_u32(bytes, &mut o)?;
        let height = take_u32(bytes, &mut o)?;
        let layers = take_u32(bytes, &mut o)?;
        let drm_fourcc = take_u32(bytes, &mut o)?;
        let modifier = take_u64(bytes, &mut o)?;
        let vk_format = take_u32(bytes, &mut o)?;
        let ahb_format = take_u32(bytes, &mut o)?;
        let usage = take_u64(bytes, &mut o)?;
        let alloc_size = take_u64(bytes, &mut o)?;
        let num_planes = take_u32(bytes, &mut o)? as usize;
        let num_fds = take_u32(bytes, &mut o)?;
        let has_acquire_sync = take_u32(bytes, &mut o)? != 0;
        let mut planes = Vec::with_capacity(num_planes);
        for _ in 0..num_planes {
            planes.push(HostExportPlane {
                fd_index: take_u32(bytes, &mut o)?,
                offset: take_u64(bytes, &mut o)?,
                stride: take_u64(bytes, &mut o)?,
                size: take_u64(bytes, &mut o)?,
            });
        }
        let img = Self::try_new(HostExportImageSpec {
            width,
            height,
            layers,
            drm_fourcc,
            modifier: Some(modifier),
            vk_format,
            ahb_format,
            usage,
            alloc_size,
            planes,
            num_fds,
            has_acquire_sync,
        })?;
        if ver == WIRE_VERSION {
            // v1 must not grow. Trailing bytes, if any, are ignored so a
            // mistaken extra trailer cannot change plane offsets, but the
            // reserved fields stay unset unless the caller uses v2.
            return Ok(img);
        }
        let buffer_id = take_u32(bytes, &mut o)?;
        let header_align = take_u32(bytes, &mut o)?;
        let body_offset = take_u64(bytes, &mut o)?;
        let _ = buffer_id; // session-level; returned via decode_wire_v2
        Ok(img.with_reserved_afbc_layout(header_align, body_offset))
    }

    /// Like [`Self::decode_wire`], but also returns the v2 `buffer_id`.
    /// A v1 blob yields `buffer_id = 0`.
    pub fn decode_wire_v2(bytes: &[u8]) -> Result<(Self, u32), HostExportBuildError> {
        if bytes.len() < 8 || bytes.get(0..4) != Some(&WIRE_MAGIC) {
            return Err(HostExportBuildError::BadSize);
        }
        let ver = u32::from_le_bytes(bytes[4..8].try_into().unwrap());
        let img = Self::decode_wire(bytes)?;
        if ver != WIRE_VERSION_V2 {
            return Ok((img, 0));
        }
        // Skip the v1 prefix by decoding once more from the trailer.
        // Re-parse just the tail: after decode_wire consumed the v1 fields,
        // compute the v1 size from a re-encode.
        let v1_len = img.encode_wire().len();
        if bytes.len() < v1_len + 16 {
            return Err(HostExportBuildError::BadSize);
        }
        let mut o = v1_len;
        // encode_wire writes version=1, so v1_len matches the prefix of v2
        // (same size, different version word).
        let buffer_id = take_u32(bytes, &mut o)?;
        Ok((img, buffer_id))
    }
}

fn put_u32(b: &mut Vec<u8>, v: u32) {
    b.extend_from_slice(&v.to_le_bytes());
}
fn put_u64(b: &mut Vec<u8>, v: u64) {
    b.extend_from_slice(&v.to_le_bytes());
}
fn take_u32(b: &[u8], o: &mut usize) -> Result<u32, HostExportBuildError> {
    let s = *o;
    let e = s.checked_add(4).ok_or(HostExportBuildError::BadSize)?;
    if e > b.len() {
        return Err(HostExportBuildError::BadSize);
    }
    *o = e;
    Ok(u32::from_le_bytes(b[s..e].try_into().unwrap()))
}
fn take_u64(b: &[u8], o: &mut usize) -> Result<u64, HostExportBuildError> {
    let s = *o;
    let e = s.checked_add(8).ok_or(HostExportBuildError::BadSize)?;
    if e > b.len() {
        return Err(HostExportBuildError::BadSize);
    }
    *o = e;
    Ok(u64::from_le_bytes(b[s..e].try_into().unwrap()))
}

#[cfg(test)]
pub(crate) fn k50_scanout_sample() -> HostExportImage {
    HostExportImage::try_new(HostExportImageSpec {
        width: 2322,
        height: 1038,
        layers: 1,
        drm_fourcc: OBSERVED_K50_SCANOUT_FOURCC,
        modifier: Some(OBSERVED_K50_SCANOUT_MODIFIER),
        vk_format: VK_FORMAT_R8G8B8A8_UNORM,
        ahb_format: crate::host_ahb_export::AHB_FORMAT_B8G8R8A8_UNORM,
        usage: crate::host_ahb_export::usage_guest_render_scanout(),
        alloc_size: 9_870_336,
        planes: vec![HostExportPlane {
            fd_index: 0,
            offset: 0,
            stride: 9344,
            size: 9_870_336,
        }],
        num_fds: 1,
        has_acquire_sync: false,
    })
    .unwrap()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host_ahb_export::usage_guest_render_scanout;

    #[test]
    fn refuses_to_guess_a_missing_modifier() {
        let err = HostExportImage::try_new(HostExportImageSpec {
width: 64,
height: 64,
layers: 1,
drm_fourcc: FOURCC_AR24,
modifier: None,
vk_format: VK_FORMAT_B8G8R8A8_UNORM,
ahb_format: 5,
usage: usage_guest_render_scanout(),
alloc_size: 4096,
planes: vec![HostExportPlane {
                fd_index: 0,
                offset: 0,
                stride: 256,
                size: 4096,
            }],
num_fds: 1,
has_acquire_sync: false,
})
        .unwrap_err();
        assert_eq!(err, HostExportBuildError::MissingModifier);
    }

    #[test]
    fn does_not_rewrite_afbc_stride_or_invent_tiled_align() {
        let img = k50_scanout_sample();
        // 9344 == describe.stride_px 2336 * 4, which is what Gralloc4 wrote;
        // do not replace it with tight 2322*4 or a TILED 4096 header guess.
        assert_eq!(img.planes[0].stride, 9344);
        assert_ne!(img.planes[0].stride, 2322 * 4);
        assert_eq!(img.modifier, OBSERVED_K50_SCANOUT_MODIFIER);
        assert_eq!(img.drm_fourcc, FOURCC_AB24);
        assert_eq!(img.vk_format, VK_FORMAT_R8G8B8A8_UNORM);
        assert_eq!(img.alloc_size, 9_870_336);
        let info = decode_arm_afbc_modifier(img.modifier);
        assert!(info.is_arm_afbc && info.block_32x8 && info.ytr && info.split && info.sparse);
        assert!(!info.cbr && !info.tiled);
    }

    #[test]
    fn wire_roundtrip_preserves_gralloc_fields() {
        let img = k50_scanout_sample();
        let bytes = img.encode_wire();
        assert_eq!(&bytes[..4], &WIRE_MAGIC);
        let back = HostExportImage::decode_wire(&bytes).unwrap();
        assert_eq!(back, img);
    }

    #[test]
    fn afbc_inference_requires_a_known_non_tiled_block_size() {
        let base = OBSERVED_K50_SCANOUT_MODIFIER & !AFBC_BLOCK_SIZE_MASK;
        let offset = |flags| inferred_afbc_body_offset(17, 8, base | flags, 16);
        assert_eq!(offset(AFBC_BLOCK_SIZE_16X16), Some(32));
        assert_eq!(offset(AFBC_BLOCK_SIZE_32X8), Some(16));
        for flags in [0, 3, AFBC_BLOCK_SIZE_32X8 | AFBC_FORMAT_MOD_TILED] {
            assert_eq!(offset(flags), None);
        }
    }

    #[test]
    fn reserved_header_align_and_body_offset_match_k50_and_fit_alloc() {
        assert_eq!(
            inferred_afbc_body_offset(64, 64, OBSERVED_K50_SCANOUT_MODIFIER, 1024),
            Some(1024)
        );
        assert_eq!(
            inferred_afbc_body_offset(2322, 1038, OBSERVED_K50_SCANOUT_MODIFIER, 1024),
            Some(152_576)
        );
        // Default Mesa 128-align would place the body early (joint NOTES).
        assert_eq!(
            inferred_afbc_body_offset(64, 64, OBSERVED_K50_SCANOUT_MODIFIER, 128),
            Some(256)
        );
        assert!(reserved_layout_fits_alloc(1024, 1024, 17_408));
        assert!(reserved_layout_fits_alloc(1024, 152_576, 9_870_336));
        assert!(!reserved_layout_fits_alloc(1024, 152_576, 152_576));
        assert!(reserved_layout_fits_alloc(0, 0, 17_408));
        let img = k50_scanout_sample().with_reserved_afbc_layout(AFBC_UNTILED_BODY_ALIGN, 152_576);
        assert_eq!(img.header_align, 1024);
        assert_eq!(img.body_offset, 152_576);
        assert_eq!(img.planes[0].offset, 0);
        assert!(img.reserved_layout_ok());
        // v1 wire must not carry the reserved fields (INTERFACE §12.2).
        let v1 = img.encode_wire();
        assert_eq!(u32::from_le_bytes(v1[4..8].try_into().unwrap()), WIRE_VERSION);
        let v1_back = HostExportImage::decode_wire(&v1).unwrap();
        assert_eq!(v1_back.header_align, 0);
        assert_eq!(v1_back.body_offset, 0);
        assert_eq!(v1_back.planes[0].offset, 0);
        let v2 = img.encode_wire_v2(7);
        assert_eq!(u32::from_le_bytes(v2[4..8].try_into().unwrap()), WIRE_VERSION_V2);
        assert_eq!(&v2[..4], &v1[..4]);
        assert_eq!(&v2[8..v1.len()], &v1[8..]);
        let (back, bid) = HostExportImage::decode_wire_v2(&v2).unwrap();
        assert_eq!(bid, 7);
        assert_eq!(back.header_align, 1024);
        assert_eq!(back.body_offset, 152_576);
        assert_eq!(back.planes[0].offset, 0);
        assert_eq!(back.planes[0].stride, 9344);
    }

    #[test]
    fn measured_modifier_is_afbc_32x8_ytr_split_sparse_not_cbr_or_tiled() {
        let info = decode_arm_afbc_modifier(OBSERVED_K50_SCANOUT_MODIFIER);
        assert_eq!(OBSERVED_K50_SCANOUT_MODIFIER, 0x0800_0000_0000_0072);
        assert_eq!(OBSERVED_K50_SCANOUT_FOURCC, FOURCC_AB24);
        assert!(info.is_arm_afbc);
        assert!(info.block_32x8);
        assert!(info.ytr && info.split && info.sparse);
        assert!(!info.cbr);
        assert!(!info.tiled);
        assert_eq!(
            vk_format_from_fourcc(FOURCC_AB24),
            Some(VK_FORMAT_R8G8B8A8_UNORM)
        );
    }

    #[test]
    fn lhd1_wire_matches_hexp_import_layout() {
        let img = k50_scanout_sample();
        let b = img.encode_wire();
        assert_eq!(&b[..4], b"LHD1");
        assert_eq!(u32::from_le_bytes(b[4..8].try_into().unwrap()), WIRE_VERSION);
        assert_eq!(u32::from_le_bytes(b[8..12].try_into().unwrap()), 2322);
        assert_eq!(u32::from_le_bytes(b[12..16].try_into().unwrap()), 1038);
        assert_eq!(u32::from_le_bytes(b[16..20].try_into().unwrap()), 1);
        assert_eq!(
            u32::from_le_bytes(b[20..24].try_into().unwrap()),
            FOURCC_AB24
        );
        assert_eq!(
            u64::from_le_bytes(b[24..32].try_into().unwrap()),
            OBSERVED_K50_SCANOUT_MODIFIER
        );
        let back = HostExportImage::decode_wire(&b).unwrap();
        assert_eq!(back, img);
        assert!(!back.has_acquire_sync);
    }
}
