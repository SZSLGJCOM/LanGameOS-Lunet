//! Pure, host-testable row-band damage tracker for triple-buffered GLES 2.0 `wl_shm` uploads.
//!
//! Core GLES 2.0 supports contiguous row-band `glTexSubImage2D(0, y0, width, y1 - y0, ...)`
//! without requiring `GL_UNPACK_ROW_LENGTH` (GLES 3.0), working identically on all Arm Mali /
//! Immortalis and Qualcomm Adreno GPUs. Because [`crate::android::egl_present::EglGpuPresenter`]
//! rotates across `N = 3` upload textures to avoid Mali/Adreno TBDR stalls, every slot must
//! accumulate the union of dirty row bands committed since *that specific slot* was last
//! uploaded so no partial update is ever lost or ghosted.

#![forbid(unsafe_code)]

/// Half-open vertical row interval `[y0, y1)` in buffer pixels (`y0 < y1`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RowBand {
    pub y0: u32,
    pub y1: u32,
}

impl RowBand {
    /// Construct a normalized non-empty row band clamped to `0..height`.
    #[inline]
    pub fn clamped(y0: u32, y1: u32, height: u32) -> Option<Self> {
        let lo = y0.min(height);
        let hi = y1.min(height);
        (lo < hi).then_some(Self { y0: lo, y1: hi })
    }

    /// Full frame band `0..height`.
    #[inline]
    pub fn full(height: u32) -> Option<Self> {
        (height > 0).then_some(Self { y0: 0, y1: height })
    }

    /// Number of rows covered by this band.
    #[inline]
    pub const fn height(self) -> u32 {
        self.y1.saturating_sub(self.y0)
    }

    /// Bounding union covering both `self` and `other`.
    #[inline]
    pub const fn union(self, other: Self) -> Self {
        Self {
            y0: if self.y0 < other.y0 { self.y0 } else { other.y0 },
            y1: if self.y1 > other.y1 { self.y1 } else { other.y1 },
        }
    }
}

/// Action the GLES uploader should execute for the active texture slot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SlotUpload {
    /// First use of this slot or dimensions changed: allocate with full `glTexImage2D`.
    FullAlloc,
    /// Existing texture of matching dimensions: upload only `band` via `glTexSubImage2D`.
    SubRows(RowBand),
    /// No rows changed for this slot since its last upload: skip texture upload entirely.
    Skip,
}

/// Collapse an iterator of buffer-space damage rectangles `(x, y, w, h)` into a single
/// clamped vertical [`RowBand`] covering all rectangles that intersect `[0..width) x [0..height)`.
///
/// Returns `None` when no non-empty rectangle intersects the buffer (callers should treat `None`
/// conservatively as a full-frame upload in case a client attached a new buffer without damage).
pub fn bounding_row_band<I>(rects: I, width: u32, height: u32) -> Option<RowBand>
where
    I: IntoIterator<Item = (i32, i32, i32, i32)>,
{
    if width == 0 || height == 0 {
        return None;
    }
    let w_i64 = i64::from(width);
    let h_i64 = i64::from(height);
    let mut min_y = u32::MAX;
    let mut max_y = 0u32;
    let mut any = false;

    for (x, y, w, h) in rects {
        if w <= 0 || h <= 0 {
            continue;
        }
        let x0 = i64::from(x).clamp(0, w_i64);
        let x1 = i64::from(x).saturating_add(i64::from(w)).clamp(0, w_i64);
        if x0 >= x1 {
            continue;
        }
        let y0 = i64::from(y).clamp(0, h_i64);
        let y1 = i64::from(y).saturating_add(i64::from(h)).clamp(0, h_i64);
        if y0 >= y1 {
            continue;
        }
        let y0_u = y0 as u32;
        let y1_u = y1 as u32;
        if y0_u < min_y {
            min_y = y0_u;
        }
        if y1_u > max_y {
            max_y = y1_u;
        }
        any = true;
    }

    if any && min_y < max_y {
        Some(RowBand { y0: min_y, y1: max_y })
    } else {
        None
    }
}

/// Per-slot dirty row-band ring for an `N`-buffered texture upload ring.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DirtyBandRing<const N: usize> {
    dims: [(u32, u32); N],
    pending: [Option<RowBand>; N],
}

impl<const N: usize> Default for DirtyBandRing<N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const N: usize> DirtyBandRing<N> {
    pub const fn new() -> Self {
        Self {
            dims: [(0, 0); N],
            pending: [None; N],
        }
    }

    /// Record a newly arrived frame's dirty row band (`None` = full frame) across all `N` slots.
    pub fn record_frame(&mut self, width: u32, height: u32, band: Option<RowBand>) {
        let Some(frame_band) = band
            .and_then(|b| RowBand::clamped(b.y0, b.y1, height))
            .or_else(|| RowBand::full(height))
        else {
            return;
        };
        for i in 0..N {
            if self.dims[i] == (width, height) {
                self.pending[i] = Some(match self.pending[i] {
                    Some(prev) => prev.union(frame_band),
                    None => frame_band,
                });
            }
        }
    }

    /// Resolve and consume the upload action for `slot` at `(width, height)`.
    pub fn prepare_slot(&mut self, slot: usize, width: u32, height: u32) -> SlotUpload {
        if self.dims[slot] != (width, height) {
            self.dims[slot] = (width, height);
            self.pending[slot] = None;
            return SlotUpload::FullAlloc;
        }
        match self.pending[slot].take() {
            Some(band) => match RowBand::clamped(band.y0, band.y1, height) {
                Some(clamped) => SlotUpload::SubRows(clamped),
                None => SlotUpload::Skip,
            },
            None => SlotUpload::Skip,
        }
    }

    /// Invalidate all slots (e.g. EGL surface recreate).
    pub fn reset(&mut self) {
        self.dims = [(0, 0); N];
        self.pending = [None; N];
    }
}

/// Focus and occlusion checks share one alpha scan per surface commit.
/// Only the result is retained, never a reference to the client's mapping.
#[cfg(any(target_os = "linux", target_os = "android", test))]
#[derive(Default)]
pub(crate) struct ShmTransparency(std::cell::Cell<Option<bool>>);

#[cfg(any(target_os = "linux", target_os = "android", test))]
impl ShmTransparency {
    pub(crate) fn invalidate(&self) {
        self.0.set(None);
    }

    pub(crate) fn get_or_scan(&self, scan: impl FnOnce() -> bool) -> bool {
        if let Some(transparent) = self.0.get() {
            return transparent;
        }
        let transparent = scan();
        self.0.set(Some(transparent));
        transparent
    }
}

/// Return `true` iff a little-endian `Argb8888` (`B, G, R, A`) buffer has non-zero dimensions,
/// fits inside `bytes`, and every visible pixel has alpha `0` (completely transparent).
///
/// Used to keep hidden/backing transparent `xdg_toplevel` surfaces (for example Chromium/Steam
/// overlay windows before content is drawn) from presenting solid black frames or stealing
/// focus from visible windows underneath.
#[cfg(any(target_os = "linux", target_os = "android", test))]
pub(crate) fn argb8888_is_all_transparent(
    bytes: &[u8],
    width: usize,
    height: usize,
    stride: usize,
) -> bool {
    let Some(row_bytes) = width.checked_mul(4) else {
        return false;
    };
    if width == 0 || height == 0 || stride < row_bytes {
        return false;
    }
    let Some(required) = height
        .checked_sub(1)
        .and_then(|rows| rows.checked_mul(stride))
        .and_then(|offset| offset.checked_add(row_bytes))
    else {
        return false;
    };
    if bytes.len() < required {
        return false;
    }
    for y in 0..height {
        let start = y * stride;
        let row = &bytes[start..start + row_bytes];
        if row.as_chunks::<4>().0.iter().any(|px| px[3] != 0) {
            return false;
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bounding_row_band_clips_and_unions_damage_rects() {
        let band = bounding_row_band(
            [
                (-10, -20, 40, 50),    // clips to y=0..30
                (100, 200, 300, 120),  // y=200..320
                (2000, 100, 50, 50),   // completely outside width=1280 -> ignored
                (50, 50, 0, 100),      // empty width -> ignored
            ],
            1280,
            800,
        );
        assert_eq!(band, Some(RowBand { y0: 0, y1: 320 }));

        // Completely out-of-bounds or empty damage falls back to None (caller uploads full frame).
        assert_eq!(bounding_row_band([(0, 900, 100, 50)], 1280, 800), None);
        assert_eq!(bounding_row_band([], 1280, 800), None);
    }

    #[test]
    fn triple_buffered_ring_unions_pending_bands_without_ghosting() {
        let mut ring = DirtyBandRing::<3>::new();

        // First 3 frames allocate each slot once via FullAlloc.
        ring.record_frame(1280, 800, Some(RowBand { y0: 0, y1: 100 }));
        assert_eq!(ring.prepare_slot(0, 1280, 800), SlotUpload::FullAlloc);

        ring.record_frame(1280, 800, Some(RowBand { y0: 100, y1: 200 }));
        assert_eq!(ring.prepare_slot(1, 1280, 800), SlotUpload::FullAlloc);

        ring.record_frame(1280, 800, Some(RowBand { y0: 400, y1: 450 }));
        assert_eq!(ring.prepare_slot(2, 1280, 800), SlotUpload::FullAlloc);

        // Frame 4 wraps back to slot 0: slot 0 missed frames 2 (100..200) and 3 (400..450),
        // plus frame 4 (220..260). Its upload MUST cover the full union 100..450!
        ring.record_frame(1280, 800, Some(RowBand { y0: 220, y1: 260 }));
        assert_eq!(
            ring.prepare_slot(0, 1280, 800),
            SlotUpload::SubRows(RowBand { y0: 100, y1: 450 })
        );

        // Frame 5 wraps to slot 1: slot 1 missed frame 3 (400..450), frame 4 (220..260),
        // plus frame 5 (230..250) -> union is 220..450.
        ring.record_frame(1280, 800, Some(RowBand { y0: 230, y1: 250 }));
        assert_eq!(
            ring.prepare_slot(1, 1280, 800),
            SlotUpload::SubRows(RowBand { y0: 220, y1: 450 })
        );

        // Steady localized animation (e.g. spinner in rows 700..740) across 3+ frames
        // settles to uploading only 40 rows (5% of 800) per frame!
        for i in 0..4 {
            let slot = (i + 2) % 3;
            ring.record_frame(1280, 800, Some(RowBand { y0: 700, y1: 740 }));
            let upload = ring.prepare_slot(slot, 1280, 800);
            if i == 3 {
                assert_eq!(upload, SlotUpload::SubRows(RowBand { y0: 700, y1: 740 }));
            }
        }
    }

    #[test]
    fn dimension_change_forces_full_alloc_and_none_band_marks_full_frame() {
        let mut ring = DirtyBandRing::<3>::new();
        ring.record_frame(1280, 800, None);
        assert_eq!(ring.prepare_slot(0, 1280, 800), SlotUpload::FullAlloc);

        // Same slot re-prepared with no new record_frame skips redundant upload.
        assert_eq!(ring.prepare_slot(0, 1280, 800), SlotUpload::Skip);

        // None band marks full 0..800 dirty.
        ring.record_frame(1280, 800, None);
        assert_eq!(
            ring.prepare_slot(0, 1280, 800),
            SlotUpload::SubRows(RowBand { y0: 0, y1: 800 })
        );

        // A recreated EGL context has no pixels, even when its dimensions match.
        ring.reset();
        ring.record_frame(1280, 800, Some(RowBand { y0: 42, y1: 43 }));
        assert_eq!(ring.prepare_slot(0, 1280, 800), SlotUpload::FullAlloc);

        // Resize forces FullAlloc.
        ring.record_frame(1920, 1080, Some(RowBand { y0: 10, y1: 20 }));
        assert_eq!(ring.prepare_slot(0, 1920, 1080), SlotUpload::FullAlloc);
    }

    #[test]
    fn focus_checks_reuse_both_alpha_results_until_the_next_commit() {
        let surface = ShmTransparency::default();
        for transparent in [true, false, true] {
            let alpha = if transparent { 0 } else { 255 };
            let pixel = [0, 0, 0, alpha];
            assert_eq!(
                surface.get_or_scan(|| argb8888_is_all_transparent(&pixel, 1, 1, 4)),
                transparent
            );
            assert_eq!(surface.get_or_scan(|| panic!("duplicate scan")), transparent);
            surface.invalidate();
        }
    }

    #[test]
    fn argb8888_all_transparent_ignores_padding_and_detects_visible_pixels() {
        // 2x2 Argb8888 with stride=12 (4 padding bytes per row with non-zero bytes).
        let mut buf = vec![0u8; 12 + 8];
        buf[8..12].copy_from_slice(&[0xff, 0xff, 0xff, 0xff]);
        assert!(argb8888_is_all_transparent(&buf, 2, 2, 12));

        // Any visible pixel with non-zero alpha makes the buffer non-transparent.
        buf[12 + 7] = 1;
        assert!(!argb8888_is_all_transparent(&buf, 2, 2, 12));

        // Invalid dimensions, stride, or truncated buffers fail closed (false).
        assert!(!argb8888_is_all_transparent(&[], 0, 2, 0));
        assert!(!argb8888_is_all_transparent(&buf, 2, 2, 4));
        assert!(!argb8888_is_all_transparent(&buf[..19], 2, 2, 12));
    }
}
