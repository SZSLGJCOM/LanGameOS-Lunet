//! Stride-aware RGBA composition for guest windows, arcade video and the frame-time graph.

use lunet_pc_runtime::compositor::DstRect;
pub use lunet_pc_runtime::present_transfer::PixelSwizzle as SrcSwizzle;

/// One overlay pixel: window coordinates and a packed `0xRRGGBBAA` colour.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OverlayPixel {
    pub x: u32,
    pub y: u32,
    pub rgba: u32,
}

/// Layout of the frame-time bar graph in the top-right corner.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GraphLayout {
    pub margin: u32,
    pub bar_width: u32,
    pub bar_gap: u32,
    pub height: u32,
}

impl Default for GraphLayout {
    fn default() -> Self {
        Self {
            margin: 16,
            bar_width: 4,
            bar_gap: 2,
            height: 64,
        }
    }
}

fn bar_colour(normalised: f32) -> u32 {
    if normalised >= 0.999 {
        0xFF4040FF
    } else if normalised >= 0.75 {
        0xFFC000FF
    } else {
        0x40E060FF
    }
}

/// Pixels for a frame-time graph (`graph` values 0.0..=1.0, oldest first), anchored top-right.
pub fn graph_pixels(
    graph: &[f32],
    win_w: u32,
    win_h: u32,
    layout: GraphLayout,
) -> Vec<OverlayPixel> {
    let mut out = Vec::new();
    if graph.is_empty() || win_w == 0 || win_h == 0 {
        return out;
    }
    let slot = layout.bar_width + layout.bar_gap;
    if slot == 0 {
        return out;
    }
    let usable = win_w.saturating_sub(layout.margin * 2);
    let max_bars = (usable / slot).max(1) as usize;
    let shown = graph.len().min(max_bars);
    let total_w = shown as u32 * slot;
    let block_left = win_w.saturating_sub(layout.margin + total_w);
    let top = layout.margin;
    let height = layout.height.min(win_h.saturating_sub(layout.margin * 2));
    if height == 0 {
        return out;
    }
    let start = graph.len() - shown;
    for (i, &value) in graph[start..].iter().enumerate() {
        let v = value.clamp(0.0, 1.0);
        let bar_h = ((v * height as f32).round() as u32).max(1).min(height);
        let colour = bar_colour(v);
        let bar_left = block_left + i as u32 * slot;
        for dx in 0..layout.bar_width {
            let x = bar_left + dx;
            if x >= win_w {
                continue;
            }
            for dy in 0..bar_h {
                let y = top + (height - bar_h) + dy;
                if y < win_h {
                    out.push(OverlayPixel { x, y, rgba: colour });
                }
            }
        }
    }
    out
}

/// Snapshot the comparison switches before presenting the first frame.
#[cfg(feature = "android-jni")]
pub(crate) fn enabled_by_default(key: &str) -> bool {
    enabled_unless_disabled(std::env::var(key).ok().as_deref())
}

fn enabled_unless_disabled(value: Option<&str>) -> bool {
    !value.is_some_and(|v| {
        let v = v.trim();
        ["0", "false", "no", "off"]
            .iter()
            .any(|off| v.eq_ignore_ascii_case(off))
    })
}

/// Tightly packed guest pixels, borrowed for the duration of one composition.
#[derive(Clone, Copy)]
pub(crate) struct FrameView<'a> {
    pub(crate) rgba: &'a [u8],
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) swizzle: SrcSwizzle,
}

impl<'a> FrameView<'a> {
    pub(crate) fn new(rgba: &'a [u8], width: u32, height: u32, swizzle: SrcSwizzle) -> Self {
        Self {
            rgba,
            width,
            height,
            swizzle,
        }
    }
}

/// Outcome of the skip-visible-clear decision. `used` is true only when the
/// engineering switch is on *and* the blit has already been validated as a
/// full opaque 1:1 cover of the visible window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VisibleClearDecision {
    pub requested: bool,
    pub eligible: bool,
    pub used: bool,
}

/// Decide whether the visible pre-clear is redundant.
///
/// Validation runs first and does not depend on a later blit call: a missing
/// frame, short source, keep-alpha swizzle, letterbox, crop, scale, or
/// undersized destination keeps [`clear_strided`] of the visible width.
/// Destination stride padding is not part of that visible width and is left
/// untouched, matching current `clear_strided`. Overlay/transparency is not
/// consulted — it is not a license to skip.
pub fn decide_skip_visible_clear(
    requested: bool,
    dst_len: usize,
    win_w: u32,
    win_h: u32,
    stride_px: u32,
    frame: Option<(FrameView<'_>, DstRect)>,
) -> VisibleClearDecision {
    let eligible = frame.is_some_and(|(src, rect)| {
        visible_clear_is_redundant(dst_len, (win_w, win_h, stride_px), src, rect)
    });
    VisibleClearDecision {
        requested,
        eligible,
        used: requested && eligible,
    }
}

fn visible_clear_is_redundant(
    dst_len: usize,
    (win_w, win_h, stride_px): (u32, u32, u32),
    FrameView {
        rgba: src,
        width: src_w,
        height: src_h,
        swizzle,
    }: FrameView<'_>,
    rect: DstRect,
) -> bool {
    if win_w == 0 || win_h == 0 || src_w == 0 || src_h == 0 || stride_px < win_w {
        return false;
    }
    match swizzle {
        SrcSwizzle::Rgbx | SrcSwizzle::Bgrx => {}
        SrcSwizzle::Rgba | SrcSwizzle::Bgra => return false,
    }
    if src_w != rect.w || src_h != rect.h {
        return false;
    }
    if rect.x != 0 || rect.y != 0 || rect.w != win_w || rect.h != win_h {
        return false;
    }
    let Some(src_bytes) = (src_w as usize)
        .checked_mul(src_h as usize)
        .and_then(|n| n.checked_mul(4))
    else {
        return false;
    };
    if src.len() < src_bytes {
        return false;
    }
    let Some(dst_need) = (stride_px as usize)
        .checked_mul(win_h as usize)
        .and_then(|n| n.checked_mul(4))
    else {
        return false;
    };
    dst_len >= dst_need
}

/// Apply the historical visible-width clear, or skip it when `decision.used`.
/// Padding columns beyond `win_w` are never written, matching [`clear_strided`].
pub fn apply_visible_clear(
    dst: &mut [u8],
    win_w: u32,
    win_h: u32,
    stride_px: u32,
    rgba: u32,
    decision: VisibleClearDecision,
) {
    if decision.used {
        return;
    }
    clear_strided(dst, win_w, win_h, stride_px, rgba);
}

#[cfg(target_os = "android")]
pub(crate) fn sample_skip_visible_clear(
    decision: VisibleClearDecision,
    clear_us: u64,
    (win_w, win_h, stride_px): (u32, u32, u32),
    (src_w, src_h): (u32, u32),
    rect: Option<DstRect>,
    swizzle: Option<SrcSwizzle>,
) {
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(0);
    let n = N.fetch_add(1, Ordering::Relaxed).saturating_add(1);
    if n != 1 && !n.is_multiple_of(64) {
        return;
    }
    let rect_s = match rect {
        Some(r) => format!("{}x{}+{}+{}", r.w, r.h, r.x, r.y),
        None => "none".into(),
    };
    let sw_s = match swizzle {
        Some(s) => format!("{s:?}"),
        None => "none".into(),
    };
    let msg = format!(
        "lunet-present: cpu-skip-visible-clear sample n={n} requested={} eligible={} used={} win_clear_us={clear_us} win={win_w}x{win_h} stride={stride_px} src={src_w}x{src_h} rect={rect_s} swizzle={sw_s}",
        u8::from(decision.requested),
        u8::from(decision.eligible),
        u8::from(decision.used),
    );
    lunet_wl_compositor::android::log::info(&msg);
}

#[cfg(target_os = "android")]
fn sample_swizzle_path(swizzle: SrcSwizzle, requested: bool) {
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(0);
    let n = N.fetch_add(1, Ordering::Relaxed).saturating_add(1);
    if n == 1 || n.is_multiple_of(64) {
        let arch = if cfg!(target_arch = "aarch64") {
            "aarch64"
        } else {
            "other"
        };
        let msg = format!(
            "lunet-present: cpu-swizzle sample n={n} swizzle={swizzle:?} neon_requested={} neon_used={} arch={arch}",
            u8::from(requested),
            u8::from(requested && cfg!(target_arch = "aarch64")),
        );
        lunet_wl_compositor::android::log::info(&msg);
    }
}

/// Scalar reference used on every non-aarch64 target and when the engineering switch is off.
fn swizzle_pixels_scalar(dst: &mut [[u8; 4]], src: &[[u8; 4]], swizzle: SrcSwizzle) {
    let n = dst.len().min(src.len());
    for i in 0..n {
        dst[i] = swizzle.to_rgba(src[i]);
    }
}

#[cfg(target_arch = "aarch64")]
fn swizzle_pixels_neon(dst: &mut [[u8; 4]], src: &[[u8; 4]], swizzle: SrcSwizzle) {
    let n = dst.len().min(src.len());
    use std::arch::aarch64::{uint8x16x4_t, vdupq_n_u8, vld4q_u8, vst4q_u8};
    let swap = matches!(swizzle, SrcSwizzle::Bgra | SrcSwizzle::Bgrx);
    let force_alpha = matches!(swizzle, SrcSwizzle::Rgbx | SrcSwizzle::Bgrx);
    let (input, tail) = src[..n].as_chunks::<16>();
    let (output, rest) = dst[..n].as_chunks_mut::<16>();
    // Advanced SIMD is part of the Android arm64 ABI. Each chunk holds exactly
    // the 16 interleaved RGBA pixels read by LD4 and written by ST4.
    let opaque = unsafe { vdupq_n_u8(0xff) };
    for (source, target) in input.iter().zip(output) {
        let v = unsafe { vld4q_u8(source.as_ptr().cast()) };
        let alpha = if force_alpha { opaque } else { v.3 };
        let converted = if swap {
            uint8x16x4_t(v.2, v.1, v.0, alpha)
        } else {
            uint8x16x4_t(v.0, v.1, v.2, alpha)
        };
        unsafe { vst4q_u8(target.as_mut_ptr().cast(), converted) };
    }
    swizzle_pixels_scalar(rest, tail, swizzle);
}

/// Fill a strided RGBA window buffer with one colour (`stride_px` ≥ `win_w`).
pub fn clear_strided(dst: &mut [u8], win_w: u32, win_h: u32, stride_px: u32, rgba: u32) {
    if win_w == 0 || win_h == 0 || stride_px < win_w {
        return;
    }
    let px = rgba.to_be_bytes();
    let row_bytes = win_w as usize * 4;
    let stride_bytes = stride_px as usize * 4;
    for row in dst.chunks_mut(stride_bytes).take(win_h as usize) {
        let Some(row) = row.get_mut(..row_bytes) else {
            break;
        };
        row[..4].copy_from_slice(&px);
        let mut filled = 4;
        while filled < row_bytes {
            let len = filled.min(row_bytes - filled);
            row.copy_within(..len, filled);
            filled += len;
        }
    }
}

/// One cache per window. Only horizontal geometry affects nearest-neighbour column
/// selection. Vertical clipping, source bytes and colour order can change independently.
#[derive(Default)]
struct ScaleColumns {
    geometry: (u32, u32, u32),
    indices: Vec<usize>,
}

impl ScaleColumns {
    fn get(&mut self, source: u32, target: u32, offset: u32, count: usize) -> &[usize] {
        let geometry = (source, target, offset);
        if self.geometry != geometry || self.indices.len() != count {
            self.geometry = geometry;
            self.indices.clear();
            self.indices.extend((0..count).map(|x| {
                ((u64::from(offset) + x as u64) * u64::from(source) / u64::from(target)) as usize
            }));
        }
        &self.indices
    }
}

#[derive(Default)]
pub(crate) struct CpuBlitter {
    #[cfg(target_os = "android")]
    pub(crate) skip_clear: bool,
    #[cfg(any(target_os = "android", target_arch = "aarch64"))]
    neon: bool,
    columns: ScaleColumns,
}

impl CpuBlitter {
    #[cfg(target_os = "android")]
    pub(crate) fn for_surface() -> Self {
        Self {
            skip_clear: enabled_by_default("LUNET_CPU_SKIP_VISIBLE_CLEAR"),
            neon: enabled_by_default("LUNET_CPU_NEON_SWIZZLE"),
            columns: ScaleColumns::default(),
        }
    }

    #[cfg(target_os = "android")]
    pub(crate) fn without_scratch(&self) -> Self {
        Self {
            skip_clear: self.skip_clear,
            neon: self.neon,
            columns: ScaleColumns::default(),
        }
    }

    fn try_identity(
        &self,
        dst: &mut [u8],
        (win_w, win_h, stride_px): (u32, u32, u32),
        FrameView {
            rgba: src,
            width: src_w,
            height: src_h,
            swizzle,
        }: FrameView<'_>,
        rect: DstRect,
    ) -> bool {
        if src_w == 0 || src_h == 0 || rect.w == 0 || rect.h == 0 || stride_px < win_w {
            return false;
        }
        if src_w != rect.w || src_h != rect.h {
            return false;
        }
        let x0 = i64::from(rect.x).max(0);
        let x1 = (i64::from(rect.x) + i64::from(rect.w)).min(i64::from(win_w));
        if x0 >= x1 {
            return true;
        }
        let n = (x1 - x0) as usize;
        let stride = stride_px as usize;
        let sx0 = (x0 - i64::from(rect.x)) as usize;
        let src_px = src.as_chunks::<4>().0;
        let dst_px = dst.as_chunks_mut::<4>().0;
        let y0 = i64::from(rect.y).max(0);
        let y1 = (i64::from(rect.y) + i64::from(rect.h)).min(i64::from(win_h));
        #[cfg(any(target_os = "android", target_arch = "aarch64"))]
        let neon = swizzle != SrcSwizzle::Rgba && self.neon;
        #[cfg(target_os = "android")]
        if swizzle != SrcSwizzle::Rgba && y0 < y1 {
            sample_swizzle_path(swizzle, neon);
        }
        for y in y0..y1 {
            let start = y as usize * stride + x0 as usize;
            let Some(out) = dst_px.get_mut(start..start + n) else {
                break;
            };
            let src_row = (y - i64::from(rect.y)) as usize * src_w as usize + sx0;
            let Some(remaining) = src_px.get(src_row..) else {
                break;
            };
            let row = &remaining[..n.min(remaining.len())];
            if swizzle == SrcSwizzle::Rgba {
                out[..row.len()].copy_from_slice(row);
                continue;
            }
            #[cfg(target_arch = "aarch64")]
            if neon {
                swizzle_pixels_neon(out, row, swizzle);
                continue;
            }
            swizzle_pixels_scalar(out, row, swizzle);
        }
        true
    }

    pub(crate) fn draw(
        &mut self,
        dst: &mut [u8],
        window: (u32, u32, u32),
        frame: FrameView<'_>,
        rect: DstRect,
    ) {
        if self.try_identity(dst, window, frame, rect) {
            return;
        }
        let (win_w, win_h, stride_px) = window;
        let FrameView {
            rgba: src,
            width: src_w,
            height: src_h,
            swizzle,
        } = frame;
        if src_w == 0 || src_h == 0 || rect.w == 0 || rect.h == 0 || stride_px < win_w {
            return;
        }
        let x0 = i64::from(rect.x).max(0);
        let x1 = (i64::from(rect.x) + i64::from(rect.w)).min(i64::from(win_w));
        if x0 >= x1 {
            return;
        }
        let y0 = i64::from(rect.y).max(0);
        let y1 = (i64::from(rect.y) + i64::from(rect.h)).min(i64::from(win_h));
        let n = (x1 - x0) as usize;
        if y0 >= y1 || n > dst.len() / 4 {
            return;
        }
        let offset = (x0 - i64::from(rect.x)) as u32;
        let cols = self.columns.get(src_w, rect.w, offset, n);
        let src_px = src.as_chunks::<4>().0;
        let stride = stride_px as usize;
        let mut prev: Option<(u32, usize)> = None;
        for y in y0..y1 {
            let ry = (y - i64::from(rect.y)) as u32;
            let sy = (u64::from(ry) * u64::from(src_h) / u64::from(rect.h))
                .min(u64::from(src_h) - 1) as u32;
            let start = y as usize * stride + x0 as usize;
            let end = start + n;
            // Destination addressed in pixels (stride_px wide).
            let dst_bytes = dst.len() / 4;
            if end > dst_bytes {
                break;
            }
            if let Some((prev_sy, prev_start)) = prev
                && prev_sy == sy
            {
                let prev_off = prev_start * 4;
                let cur_off = start * 4;
                let bytes = n * 4;
                dst.copy_within(prev_off..prev_off + bytes, cur_off);
                continue;
            }
            let row = sy as usize * src_w as usize;
            let out = dst[start * 4..end * 4].as_chunks_mut::<4>().0;
            if let Some(src_row) = src_px.get(row..row + src_w as usize) {
                for (o, &c) in out.iter_mut().zip(cols) {
                    *o = swizzle.to_rgba(src_row[c]);
                }
            } else {
                for (o, &c) in out.iter_mut().zip(cols) {
                    if let Some(&px) = src_px.get(row + c) {
                        *o = swizzle.to_rgba(px);
                    }
                }
            }
            prev = Some((sy, start));
        }
    }
}

/// Paint overlay pixels onto a strided window buffer.
pub fn paint_pixels_strided(
    dst: &mut [u8],
    win_w: u32,
    win_h: u32,
    stride_px: u32,
    pixels: &[OverlayPixel],
) {
    if stride_px < win_w {
        return;
    }
    let stride = stride_px as usize;
    for p in pixels {
        if p.x < win_w && p.y < win_h {
            let idx = (p.y as usize * stride + p.x as usize) * 4;
            if idx + 4 <= dst.len() {
                dst[idx] = (p.rgba >> 24) as u8;
                dst[idx + 1] = (p.rgba >> 16) as u8;
                dst[idx + 2] = (p.rgba >> 8) as u8;
                dst[idx + 3] = p.rgba as u8;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_graph_or_zero_window_draws_nothing() {
        assert!(graph_pixels(&[], 1920, 1080, GraphLayout::default()).is_empty());
        assert!(graph_pixels(&[0.5], 0, 1080, GraphLayout::default()).is_empty());
    }

    #[test]
    fn bars_stay_inside_the_window() {
        let g = vec![0.1, 0.5, 1.0, 0.8];
        let px = graph_pixels(&g, 1280, 720, GraphLayout::default());
        assert!(!px.is_empty());
        for p in &px {
            assert!(p.x < 1280 && p.y < 720, "pixel out of bounds: {p:?}");
        }
    }

    #[test]
    fn colour_reflects_budget_pressure() {
        assert_eq!(bar_colour(0.1), 0x40E060FF);
        assert_eq!(bar_colour(0.8), 0xFFC000FF);
        assert_eq!(bar_colour(1.0), 0xFF4040FF);
    }

    #[test]
    fn graph_is_right_aligned_and_recent_biased() {
        let g: Vec<f32> = (0..500).map(|i| (i % 2) as f32).collect();
        let layout = GraphLayout::default();
        let px = graph_pixels(&g, 400, 300, layout);
        let max_x = px.iter().map(|p| p.x).max().unwrap();
        assert!(max_x <= 400 - layout.margin, "max_x={max_x}");
        assert!(max_x >= 400 - layout.margin - layout.bar_width - layout.bar_gap);
    }

    #[test]
    fn a_full_bar_is_taller_than_a_small_one() {
        let layout = GraphLayout::default();
        let small = graph_pixels(&[0.1], 400, 300, layout).len();
        let full = graph_pixels(&[1.0], 400, 300, layout).len();
        assert!(full > small, "full={full} small={small}");
    }

    #[test]
    fn clear_fills_every_pixel() {
        let mut d = vec![0u8; 2 * 2 * 4];
        clear_strided(&mut d, 2, 2, 2, 0x11223344);
        assert_eq!(&d[0..4], &[0x11, 0x22, 0x33, 0x44]);
        assert_eq!(&d[12..16], &[0x11, 0x22, 0x33, 0x44]);
    }

    #[test]
    fn blit_scaled_fills_rect_and_upscales() {
        // 1x1 red source scaled into a 2x2 rect at origin of a 4x4 window
        let mut d = vec![0u8; 4 * 4 * 4];
        let src = vec![200u8, 10, 20, 255];
        CpuBlitter::default().draw(
            &mut d,
            (4, 4, 4),
            FrameView::new(&src, 1, 1, SrcSwizzle::Rgbx),
            DstRect {
                x: 0,
                y: 0,
                w: 2,
                h: 2,
            },
        );
        // (0,0) and (1,1) painted, (3,3) untouched
        assert_eq!(&d[0..3], &[200, 10, 20]);
        let p11 = (4 + 1) * 4;
        assert_eq!(&d[p11..p11 + 3], &[200, 10, 20]);
        let p33 = (3 * 4 + 3) * 4;
        assert_eq!(&d[p33..p33 + 4], &[0, 0, 0, 0]);
    }

    #[test]
    fn blit_scaled_clips_negative_origin() {
        let mut d = vec![0u8; 4 * 4 * 4];
        let src = vec![9u8, 9, 9, 255];
        // rect starts off the top-left; only the in-window part is written, no panic
        CpuBlitter::default().draw(
            &mut d,
            (4, 4, 4),
            FrameView::new(&src, 1, 1, SrcSwizzle::Rgbx),
            DstRect {
                x: -2,
                y: -2,
                w: 4,
                h: 4,
            },
        );
        assert_eq!(&d[0..3], &[9, 9, 9]);
    }

    /// The pre-optimisation per-pixel implementation, kept as the reference.
    fn blit_reference(
        dst: &mut [u8],
        win_w: u32,
        win_h: u32,
        src: &[u8],
        src_w: u32,
        src_h: u32,
        rect: DstRect,
    ) {
        for ry in 0..rect.h {
            let y = rect.y + ry as i32;
            if y < 0 || y as u32 >= win_h {
                continue;
            }
            let sy = (ry as u64 * src_h as u64 / rect.h as u64).min(src_h as u64 - 1) as u32;
            for rx in 0..rect.w {
                let x = rect.x + rx as i32;
                if x < 0 || x as u32 >= win_w {
                    continue;
                }
                let sx = (rx as u64 * src_w as u64 / rect.w as u64).min(src_w as u64 - 1) as u32;
                let s = (sy as usize * src_w as usize + sx as usize) * 4;
                let idx = (y as usize * win_w as usize + x as usize) * 4;
                if s + 4 <= src.len() && idx + 4 <= dst.len() {
                    dst[idx..idx + 3].copy_from_slice(&src[s..s + 3]);
                    dst[idx + 3] = 0xFF;
                }
            }
        }
    }

    #[test]
    fn blit_scaled_matches_the_per_pixel_reference() {
        let (sw, sh) = (7u32, 5u32);
        let src: Vec<u8> = (0..sw * sh * 4).map(|i| (i * 37 % 251) as u8).collect();
        let rects = [
            DstRect {
                x: 0,
                y: 0,
                w: 16,
                h: 12,
            },
            DstRect {
                x: -3,
                y: -2,
                w: 21,
                h: 9,
            },
            DstRect {
                x: 5,
                y: 4,
                w: 3,
                h: 2,
            },
            DstRect {
                x: 10,
                y: 7,
                w: 30,
                h: 30,
            },
        ];
        for rect in rects {
            let mut fast = vec![1u8; 16 * 12 * 4];
            let mut slow = fast.clone();
            CpuBlitter::default().draw(
                &mut fast,
                (16, 12, 16),
                FrameView::new(&src, sw, sh, SrcSwizzle::Rgbx),
                rect,
            );
            blit_reference(&mut slow, 16, 12, &src, sw, sh, rect);
            assert_eq!(fast, slow, "{rect:?}");
            let short = &src[..src.len() - 9];
            let mut fast = vec![1u8; 16 * 12 * 4];
            let mut slow = fast.clone();
            CpuBlitter::default().draw(
                &mut fast,
                (16, 12, 16),
                FrameView::new(short, sw, sh, SrcSwizzle::Rgbx),
                rect,
            );
            blit_reference(&mut slow, 16, 12, short, sw, sh, rect);
            assert_eq!(fast, slow, "short {rect:?}");
        }
    }

    #[test]
    fn clear_fills_odd_lengths_without_touching_the_tail() {
        let mut d = vec![0u8; 7 * 4 + 2];
        clear_strided(&mut d, 7, 1, 7, 0x01020304);
        assert!(
            d[..28]
                .as_chunks::<4>()
                .0
                .iter()
                .all(|p| *p == [1, 2, 3, 4])
        );
        assert_eq!(&d[28..], &[0, 0]);
    }

    #[test]
    fn paint_pixels_writes_only_in_bounds() {
        let mut d = vec![0u8; 2 * 2 * 4];
        let px = vec![
            OverlayPixel {
                x: 0,
                y: 0,
                rgba: 0xAABBCCDD,
            },
            OverlayPixel {
                x: 9,
                y: 9,
                rgba: 0xFFFFFFFF,
            }, // out of bounds, ignored
        ];
        paint_pixels_strided(&mut d, 2, 2, 2, &px);
        assert_eq!(&d[0..4], &[0xAA, 0xBB, 0xCC, 0xDD]);
    }

    #[test]
    fn swizzle_bgra_and_bgrx_swap_channels() {
        assert_eq!(SrcSwizzle::Bgra.to_rgba([1, 2, 3, 4]), [3, 2, 1, 4]);
        assert_eq!(SrcSwizzle::Bgrx.to_rgba([1, 2, 3, 0]), [3, 2, 1, 0xFF]);
        assert_eq!(SrcSwizzle::Rgba.to_rgba([1, 2, 3, 4]), [1, 2, 3, 4]);
    }

    #[test]
    fn blit_strided_honours_stride_and_swizzle() {
        // 2x1 BGRA source into stride-4 window of height 1, rect 2x1 at x=0
        let src = [10u8, 20, 30, 40, 11, 21, 31, 41]; // BGRA pixels
        let mut d = [0u8; 16]; // Two pixels followed by two padding columns.
        CpuBlitter::default().draw(
            &mut d,
            (2, 1, 4),
            FrameView::new(&src, 2, 1, SrcSwizzle::Bgra),
            DstRect {
                x: 0,
                y: 0,
                w: 2,
                h: 1,
            },
        );
        assert_eq!(&d[0..4], &[30, 20, 10, 40]);
        assert_eq!(&d[4..8], &[31, 21, 11, 41]);
        assert_eq!(&d[8..16], &[0, 0, 0, 0, 0, 0, 0, 0]); // padding columns untouched
    }

    #[test]
    fn clear_strided_fills_visible_width_only() {
        let mut d = vec![0u8; 4 * 2 * 4]; // stride 4, h=2
        clear_strided(&mut d, 2, 2, 4, 0xAABBCCDD);
        assert_eq!(&d[0..4], &[0xAA, 0xBB, 0xCC, 0xDD]);
        assert_eq!(&d[4..8], &[0xAA, 0xBB, 0xCC, 0xDD]);
        assert_eq!(&d[8..16], &[0, 0, 0, 0, 0, 0, 0, 0]);
        assert_eq!(&d[16..20], &[0xAA, 0xBB, 0xCC, 0xDD]);
    }

    /// Scalar reference for the optimized identity and cached-column paths.
    fn blit_mapped_reference(
        dst: &mut [u8],
        (win_w, win_h, stride_px): (u32, u32, u32),
        FrameView {
            rgba: src,
            width: src_w,
            height: src_h,
            swizzle,
        }: FrameView<'_>,
        rect: DstRect,
    ) {
        if src_w == 0 || src_h == 0 || rect.w == 0 || rect.h == 0 || stride_px < win_w {
            return;
        }
        let x0 = i64::from(rect.x).max(0);
        let x1 = (i64::from(rect.x) + i64::from(rect.w)).min(i64::from(win_w));
        if x0 >= x1 {
            return;
        }
        let cols: Vec<usize> = (x0..x1)
            .map(|x| {
                let rx = (x - i64::from(rect.x)) as u64;
                (rx * u64::from(src_w) / u64::from(rect.w)).min(u64::from(src_w) - 1) as usize
            })
            .collect();
        let src_px = src.as_chunks::<4>().0;
        let n = cols.len();
        let stride = stride_px as usize;
        let mut prev: Option<(u32, usize)> = None;
        for ry in 0..rect.h {
            let y = i64::from(rect.y) + i64::from(ry);
            if y < 0 || y >= i64::from(win_h) {
                continue;
            }
            let sy = (u64::from(ry) * u64::from(src_h) / u64::from(rect.h))
                .min(u64::from(src_h) - 1) as u32;
            let start = y as usize * stride + x0 as usize;
            let end = start + n;
            if end > dst.len() / 4 {
                continue;
            }
            if let Some((prev_sy, prev_start)) = prev
                && prev_sy == sy
            {
                let prev_off = prev_start * 4;
                let cur_off = start * 4;
                let bytes = n * 4;
                if prev_off + bytes <= dst.len() && cur_off + bytes <= dst.len() {
                    dst.copy_within(prev_off..prev_off + bytes, cur_off);
                }
                continue;
            }
            let row = sy as usize * src_w as usize;
            let out = dst[start * 4..end * 4].as_chunks_mut::<4>().0;
            if let Some(src_row) = src_px.get(row..row + src_w as usize) {
                for (o, &c) in out.iter_mut().zip(&cols) {
                    *o = swizzle.to_rgba(src_row[c]);
                }
            } else {
                for (o, &c) in out.iter_mut().zip(&cols) {
                    if let Some(&px) = src_px.get(row + c) {
                        *o = swizzle.to_rgba(px);
                    }
                }
            }
            prev = Some((sy, start));
        }
    }

    fn fill_src(w: u32, h: u32) -> Vec<u8> {
        (0..w * h * 4).map(|i| (i * 37 % 251) as u8).collect()
    }

    #[test]
    fn identity_matches_mapped_one_to_one_and_edges() {
        let swizzles = [
            SrcSwizzle::Rgba,
            SrcSwizzle::Rgbx,
            SrcSwizzle::Bgra,
            SrcSwizzle::Bgrx,
        ];
        let cases = [
            // tight 1:1
            (
                7u32,
                5u32,
                7u32,
                5u32,
                7u32,
                DstRect {
                    x: 0,
                    y: 0,
                    w: 7,
                    h: 5,
                },
            ),
            // odd width, non-tight stride
            (
                5,
                3,
                5,
                3,
                8,
                DstRect {
                    x: 0,
                    y: 0,
                    w: 5,
                    h: 3,
                },
            ),
            // 1x1
            (
                1,
                1,
                4,
                3,
                4,
                DstRect {
                    x: 1,
                    y: 1,
                    w: 1,
                    h: 1,
                },
            ),
            // offset dest, identity size
            (
                4,
                2,
                10,
                6,
                12,
                DstRect {
                    x: 2,
                    y: 3,
                    w: 4,
                    h: 2,
                },
            ),
            // clipped negative origin (src size == rect size)
            (
                4,
                2,
                3,
                2,
                3,
                DstRect {
                    x: -1,
                    y: 0,
                    w: 4,
                    h: 2,
                },
            ),
            // small + clip bottom
            (
                3,
                2,
                3,
                2,
                3,
                DstRect {
                    x: 0,
                    y: -1,
                    w: 3,
                    h: 2,
                },
            ),
        ];
        for swizzle in swizzles {
            for (sw, sh, ww, wh, stride, rect) in cases {
                let src = fill_src(sw, sh);
                let mut ident = vec![7u8; (stride * wh * 4) as usize];
                let mut mapped = ident.clone();
                assert!(
                    CpuBlitter::default().try_identity(
                        &mut ident,
                        (ww, wh, stride),
                        FrameView::new(&src, sw, sh, swizzle),
                        rect
                    ),
                    "{swizzle:?} {rect:?}"
                );
                blit_mapped_reference(
                    &mut mapped,
                    (ww, wh, stride),
                    FrameView::new(&src, sw, sh, swizzle),
                    rect,
                );
                assert_eq!(ident, mapped, "{swizzle:?} {rect:?}");
                // Public entry must take the identity path and match too.
                let mut via_pub = vec![7u8; (stride * wh * 4) as usize];
                CpuBlitter::default().draw(
                    &mut via_pub,
                    (ww, wh, stride),
                    FrameView::new(&src, sw, sh, swizzle),
                    rect,
                );
                assert_eq!(via_pub, mapped, "pub {swizzle:?} {rect:?}");
            }
        }
    }

    #[test]
    fn identity_rgbx_and_bgrx_force_opaque_alpha() {
        let src = [10u8, 20, 30, 0, 11, 21, 31, 1];
        let rect = DstRect {
            x: 0,
            y: 0,
            w: 2,
            h: 1,
        };
        for (swizzle, expected) in [
            (SrcSwizzle::Rgbx, [10, 20, 30, 0xFF, 11, 21, 31, 0xFF]),
            (SrcSwizzle::Bgrx, [30, 20, 10, 0xFF, 31, 21, 11, 0xFF]),
        ] {
            let mut dst = [0xCD; 16];
            assert!(CpuBlitter::default().try_identity(
                &mut dst,
                (2, 1, 4),
                FrameView::new(&src, 2, 1, swizzle),
                rect
            ));
            assert_eq!(dst[..8], expected, "{swizzle:?}");
            assert_eq!(dst[8..], [0xCD; 8], "{swizzle:?} overwrote stride padding");
        }
    }

    #[test]
    fn identity_leaves_stride_padding_and_skips_non_identity() {
        let src = fill_src(2, 1);
        let mut d = vec![9u8; 8 * 4];
        assert!(!CpuBlitter::default().try_identity(
            &mut d,
            (2, 1, 4),
            FrameView::new(&src, 2, 1, SrcSwizzle::Rgba),
            DstRect {
                x: 0,
                y: 0,
                w: 4,
                h: 1
            }
        ));
        assert!(d.iter().all(|&b| b == 9));
    }

    #[test]
    fn identity_short_src_matches_mapped() {
        let full = fill_src(4, 2);
        let short = full[..full.len() - 6].to_vec();
        let rect = DstRect {
            x: 0,
            y: 0,
            w: 4,
            h: 2,
        };
        let mut ident = vec![3u8; 4 * 2 * 4];
        let mut mapped = ident.clone();
        assert!(CpuBlitter::default().try_identity(
            &mut ident,
            (4, 2, 4),
            FrameView::new(&short, 4, 2, SrcSwizzle::Bgrx),
            rect
        ));
        blit_mapped_reference(
            &mut mapped,
            (4, 2, 4),
            FrameView::new(&short, 4, 2, SrcSwizzle::Bgrx),
            rect,
        );
        assert_eq!(ident, mapped);
    }

    #[test]
    fn identity_preserves_rgba_and_bgra_alpha_and_forces_x_formats() {
        let src = [
            10u8, 20, 30, 0x40, // translucent
            1, 2, 3, 0,
        ];
        let rect = DstRect {
            x: 0,
            y: 0,
            w: 2,
            h: 1,
        };
        for (swizzle, expect) in [
            (SrcSwizzle::Rgba, [10u8, 20, 30, 0x40, 1, 2, 3, 0]),
            (SrcSwizzle::Bgra, [30, 20, 10, 0x40, 3, 2, 1, 0]),
            (SrcSwizzle::Rgbx, [10, 20, 30, 0xFF, 1, 2, 3, 0xFF]),
            (SrcSwizzle::Bgrx, [30, 20, 10, 0xFF, 3, 2, 1, 0xFF]),
        ] {
            let mut d = vec![9u8; 8];
            assert!(CpuBlitter::default().try_identity(
                &mut d,
                (2, 1, 2),
                FrameView::new(&src, 2, 1, swizzle),
                rect
            ));
            assert_eq!(&d[..], &expect, "{swizzle:?}");
        }
    }

    #[test]
    fn identity_odd_widths_and_nontight_stride_match_mapped() {
        let widths = [1u32, 3, 7, 15, 17, 63];
        for src_w in widths {
            let src = fill_src(src_w, 2);
            let stride = src_w + 3;
            let rect = DstRect {
                x: 1,
                y: 0,
                w: src_w,
                h: 2,
            };
            let bytes = (stride * 2 * 4) as usize;
            for swizzle in [
                SrcSwizzle::Rgba,
                SrcSwizzle::Bgra,
                SrcSwizzle::Rgbx,
                SrcSwizzle::Bgrx,
            ] {
                let mut ident = vec![0xAAu8; bytes];
                let mut mapped = ident.clone();
                assert!(CpuBlitter::default().try_identity(
                    &mut ident,
                    (src_w + 2, 2, stride),
                    FrameView::new(&src, src_w, 2, swizzle),
                    rect
                ));
                blit_mapped_reference(
                    &mut mapped,
                    (src_w + 2, 2, stride),
                    FrameView::new(&src, src_w, 2, swizzle),
                    rect,
                );
                assert_eq!(ident, mapped, "w={src_w} {swizzle:?}");
            }
        }
    }

    #[test]
    fn clipped_identity_and_non_one_to_one_stay_on_mapped_path() {
        let src = fill_src(4, 2);
        let mut d = vec![1u8; 8 * 4];
        let mut mapped = d.clone();
        let clipped = DstRect {
            x: -1,
            y: -1,
            w: 4,
            h: 2,
        };
        assert!(CpuBlitter::default().try_identity(
            &mut d,
            (4, 2, 4),
            FrameView::new(&src, 4, 2, SrcSwizzle::Bgrx),
            clipped
        ));
        blit_mapped_reference(
            &mut mapped,
            (4, 2, 4),
            FrameView::new(&src, 4, 2, SrcSwizzle::Bgrx),
            clipped,
        );
        assert_eq!(d, mapped);

        let scaled = DstRect {
            x: 0,
            y: 0,
            w: 8,
            h: 4,
        };
        let mut scaled_dst = vec![2u8; 8 * 4 * 4];
        assert!(!CpuBlitter::default().try_identity(
            &mut scaled_dst,
            (8, 4, 8),
            FrameView::new(&src, 4, 2, SrcSwizzle::Bgrx),
            scaled
        ));
        CpuBlitter::default().draw(
            &mut scaled_dst,
            (8, 4, 8),
            FrameView::new(&src, 4, 2, SrcSwizzle::Bgrx),
            scaled,
        );
        let mut expect = vec![2u8; 8 * 4 * 4];
        blit_mapped_reference(
            &mut expect,
            (8, 4, 8),
            FrameView::new(&src, 4, 2, SrcSwizzle::Bgrx),
            scaled,
        );
        assert_eq!(scaled_dst, expect);
    }

    #[test]
    fn dst_too_short_and_empty_inputs_do_not_write_past_end() {
        let src = fill_src(4, 1);
        let mut tiny = vec![7u8; 6];
        assert!(CpuBlitter::default().try_identity(
            &mut tiny,
            (4, 1, 4),
            FrameView::new(&src, 4, 1, SrcSwizzle::Bgrx),
            DstRect {
                x: 0,
                y: 0,
                w: 4,
                h: 1
            }
        ));
        assert!(tiny.iter().all(|&b| b == 7));
        let mut empty: [u8; 0] = [];
        // Zero window: identity reports handled and writes nothing (x0 >= x1).
        assert!(CpuBlitter::default().try_identity(
            &mut empty,
            (0, 0, 0),
            FrameView::new(&src, 4, 1, SrcSwizzle::Bgrx),
            DstRect {
                x: 0,
                y: 0,
                w: 4,
                h: 1
            }
        ));
        assert!(!CpuBlitter::default().try_identity(
            &mut empty,
            (4, 1, 4),
            FrameView::new(&src, 0, 1, SrcSwizzle::Bgrx),
            DstRect {
                x: 0,
                y: 0,
                w: 4,
                h: 1
            }
        ));
    }

    #[test]
    fn scalar_reference_matches_to_rgba_for_all_kinds() {
        let src: Vec<[u8; 4]> = (0..17)
            .map(|i: u8| [i, i.wrapping_add(3), i.wrapping_add(9), i.wrapping_add(40)])
            .collect();
        for swizzle in [
            SrcSwizzle::Rgba,
            SrcSwizzle::Bgra,
            SrcSwizzle::Rgbx,
            SrcSwizzle::Bgrx,
        ] {
            let mut got = vec![[0u8; 4]; src.len()];
            swizzle_pixels_scalar(&mut got, &src, swizzle);
            for (g, s) in got.iter().zip(&src) {
                assert_eq!(*g, swizzle.to_rgba(*s), "{swizzle:?}");
            }
        }
    }

    #[cfg(target_arch = "aarch64")]
    #[test]
    fn neon_single_pass_matches_scalar_odd_widths() {
        let mut src = vec![[0u8; 4]; 65];
        for (i, px) in src.iter_mut().enumerate() {
            *px = [i as u8, (i * 3) as u8, (i * 7) as u8, (i * 11) as u8];
        }
        for n in [1usize, 2, 3, 7, 15, 16, 17, 31, 32, 33, 63, 64, 65] {
            for swizzle in [
                SrcSwizzle::Rgba,
                SrcSwizzle::Bgra,
                SrcSwizzle::Rgbx,
                SrcSwizzle::Bgrx,
            ] {
                let mut scalar = vec![[0u8; 4]; n];
                let mut neon = vec![[0u8; 4]; n];
                swizzle_pixels_scalar(&mut scalar, &src[..n], swizzle);
                swizzle_pixels_neon(&mut neon, &src[..n], swizzle);
                assert_eq!(neon, scalar, "n={n} {swizzle:?}");
            }
        }
    }

    const CLEAR_RGBA: u32 = 0x101014FF;

    fn poison(dst: &mut [u8]) {
        for (i, b) in dst.iter_mut().enumerate() {
            *b = 0x5Au8.wrapping_add(i as u8);
        }
    }

    fn fill_marked_src(w: u32, h: u32) -> Vec<u8> {
        let mut src = vec![0u8; (w * h * 4) as usize];
        for i in 0..(w * h) as usize {
            let v = i as u8;
            src[i * 4] = v;
            src[i * 4 + 1] = v.wrapping_add(3);
            src[i * 4 + 2] = v.wrapping_add(9);
            src[i * 4 + 3] = 0x00;
        }
        src
    }

    fn compose_like(
        requested: bool,
        dst: &mut [u8],
        window: (u32, u32, u32),
        frame: FrameView<'_>,
        rect: DstRect,
    ) -> VisibleClearDecision {
        let (width, height, stride) = window;
        let decision = decide_skip_visible_clear(
            requested,
            dst.len(),
            width,
            height,
            stride,
            Some((frame, rect)),
        );
        apply_visible_clear(dst, width, height, stride, CLEAR_RGBA, decision);
        CpuBlitter::default().draw(dst, window, frame, rect);
        decision
    }

    fn visible_eq(a: &[u8], b: &[u8], win_w: u32, win_h: u32, stride_px: u32) -> bool {
        let sb = stride_px as usize * 4;
        let vb = win_w as usize * 4;
        (0..win_h as usize).all(|y| a[y * sb..y * sb + vb] == b[y * sb..y * sb + vb])
    }

    fn padding_eq(a: &[u8], b: &[u8], win_w: u32, win_h: u32, stride_px: u32) -> bool {
        if stride_px <= win_w {
            return true;
        }
        let sb = stride_px as usize * 4;
        let off = win_w as usize * 4;
        (0..win_h as usize).all(|y| a[y * sb + off..(y + 1) * sb] == b[y * sb + off..(y + 1) * sb])
    }

    #[test]
    fn scaled_frames_reuse_columns_and_recompute_after_crop_or_resize() {
        let src = fill_marked_src(7, 3);
        let frame = FrameView::new(&src, 7, 3, SrcSwizzle::Bgrx);
        let mut blit = CpuBlitter::default();
        let mut first = None;
        for (x, w) in [(0, 9), (0, 9), (-1, 9), (-1, 10), (2, 6)] {
            let rect = DstRect { x, y: -1, w, h: 6 };
            let mut dst = vec![31; 9 * 4 * 4];
            let mut expected = dst.clone();
            blit.draw(&mut dst, (8, 4, 9), frame, rect);
            blit_mapped_reference(
                &mut expected,
                (8, 4, 9),
                FrameView::new(&src, 7, 3, SrcSwizzle::Bgrx),
                rect,
            );
            assert_eq!(dst, expected);
            assert_eq!(blit.columns.indices.len(), 8 - x.max(0) as usize);
            let address = blit.columns.indices.as_ptr();
            assert_eq!(*first.get_or_insert(address), address);
        }
    }

    #[test]
    fn only_explicit_negative_values_disable_default_present_options() {
        for value in [
            None,
            Some(""),
            Some("1"),
            Some("true"),
            Some("TRUE"),
            Some("unknown"),
        ] {
            assert!(enabled_unless_disabled(value));
        }
        for value in ["0", "false", "no", " No ", "OFF"] {
            assert!(!enabled_unless_disabled(Some(value)));
        }
    }

    #[test]
    fn explicit_disable_keeps_clear_even_when_full_cover_is_eligible() {
        let src = fill_marked_src(4, 2);
        let rect = DstRect {
            x: 0,
            y: 0,
            w: 4,
            h: 2,
        };
        let mut dst = vec![0u8; 4 * 2 * 4];
        poison(&mut dst);
        let d = decide_skip_visible_clear(
            false,
            dst.len(),
            4,
            2,
            4,
            Some((FrameView::new(&src, 4, 2, SrcSwizzle::Bgrx), rect)),
        );
        assert_eq!(
            d,
            VisibleClearDecision {
                requested: false,
                eligible: true,
                used: false
            }
        );
    }

    #[test]
    fn skip_full_cover_opaque_matches_cleared_path_and_kills_poison() {
        let src = fill_marked_src(5, 3);
        let rect = DstRect {
            x: 0,
            y: 0,
            w: 5,
            h: 3,
        };
        let stride = 8u32;
        let bytes = (stride * 3 * 4) as usize;
        let mut skipped = vec![0u8; bytes];
        let mut cleared = vec![0u8; bytes];
        poison(&mut skipped);
        poison(&mut cleared);
        let pad_before = cleared.clone();
        let d_skip = compose_like(
            true,
            &mut skipped,
            (5, 3, stride),
            FrameView::new(&src, 5, 3, SrcSwizzle::Bgrx),
            rect,
        );
        let d_keep = compose_like(
            false,
            &mut cleared,
            (5, 3, stride),
            FrameView::new(&src, 5, 3, SrcSwizzle::Bgrx),
            rect,
        );
        assert!(d_skip.requested && d_skip.eligible && d_skip.used);
        assert!(d_keep.eligible && !d_keep.used);
        assert!(visible_eq(&skipped, &cleared, 5, 3, stride));
        assert!(padding_eq(&skipped, &pad_before, 5, 3, stride));
        assert!(padding_eq(&cleared, &pad_before, 5, 3, stride));
        let sb = stride as usize * 4;
        for y in 0..3 {
            for x in 0..5 {
                let i = y * sb + x * 4;
                assert_eq!(skipped[i + 3], 0xFF, "forced alpha y={y} x={x}");
            }
        }
    }

    #[test]
    fn skip_honours_nontight_src_tail_and_odd_width() {
        let mut src = fill_marked_src(7, 2);
        src.extend_from_slice(&[9, 9, 9, 9, 8, 8, 8, 8]);
        let rect = DstRect {
            x: 0,
            y: 0,
            w: 7,
            h: 2,
        };
        let stride = 9u32;
        let bytes = (stride * 2 * 4) as usize;
        let mut skipped = vec![0u8; bytes];
        let mut cleared = vec![0u8; bytes];
        poison(&mut skipped);
        poison(&mut cleared);
        let d = compose_like(
            true,
            &mut skipped,
            (7, 2, stride),
            FrameView::new(&src, 7, 2, SrcSwizzle::Rgbx),
            rect,
        );
        compose_like(
            false,
            &mut cleared,
            (7, 2, stride),
            FrameView::new(&src, 7, 2, SrcSwizzle::Rgbx),
            rect,
        );
        assert!(d.used);
        assert!(visible_eq(&skipped, &cleared, 7, 2, stride));
        assert_eq!(skipped[3], 0xFF);
    }

    #[test]
    fn skip_rejects_short_src_and_keeps_original_clear() {
        let src = fill_marked_src(4, 1);
        let short = &src[..12];
        let rect = DstRect {
            x: 0,
            y: 0,
            w: 4,
            h: 1,
        };
        let mut dst = vec![0u8; 16];
        poison(&mut dst);
        let d = decide_skip_visible_clear(
            true,
            dst.len(),
            4,
            1,
            4,
            Some((FrameView::new(short, 4, 1, SrcSwizzle::Bgrx), rect)),
        );
        assert!(!d.eligible && !d.used);
        apply_visible_clear(&mut dst, 4, 1, 4, CLEAR_RGBA, d);
        CpuBlitter::default().draw(
            &mut dst,
            (4, 1, 4),
            FrameView::new(short, 4, 1, SrcSwizzle::Bgrx),
            rect,
        );
        assert_eq!(&dst[12..16], &[0x10, 0x10, 0x14, 0xFF]);
    }

    #[test]
    fn skip_rejects_keep_alpha_and_letterbox_crop_resize() {
        let src = fill_marked_src(4, 2);
        let full = DstRect {
            x: 0,
            y: 0,
            w: 4,
            h: 2,
        };
        let letterbox = DstRect {
            x: 1,
            y: 0,
            w: 2,
            h: 2,
        };
        let crop = DstRect {
            x: -1,
            y: -1,
            w: 6,
            h: 4,
        };
        let resize = DstRect {
            x: 0,
            y: 0,
            w: 8,
            h: 4,
        };
        let dst_len = 4 * 2 * 4;
        assert!(
            !decide_skip_visible_clear(
                true,
                dst_len,
                4,
                2,
                4,
                Some((FrameView::new(&src, 4, 2, SrcSwizzle::Rgba), full))
            )
            .eligible
        );
        assert!(
            !decide_skip_visible_clear(
                true,
                dst_len,
                4,
                2,
                4,
                Some((FrameView::new(&src, 4, 2, SrcSwizzle::Bgra), full))
            )
            .eligible
        );
        assert!(
            !decide_skip_visible_clear(
                true,
                dst_len,
                4,
                2,
                4,
                Some((FrameView::new(&src, 4, 2, SrcSwizzle::Bgrx), letterbox))
            )
            .eligible
        );
        assert!(
            !decide_skip_visible_clear(
                true,
                dst_len,
                4,
                2,
                4,
                Some((FrameView::new(&src, 4, 2, SrcSwizzle::Bgrx), crop))
            )
            .eligible
        );
        assert!(
            !decide_skip_visible_clear(
                true,
                8 * 4 * 4,
                8,
                4,
                8,
                Some((FrameView::new(&src, 4, 2, SrcSwizzle::Bgrx), resize))
            )
            .eligible
        );
        assert!(!decide_skip_visible_clear(true, dst_len, 4, 2, 4, None).eligible);
    }

    #[test]
    fn skip_ineligible_letterbox_clears_bars_not_poison() {
        let src = fill_marked_src(2, 2);
        let rect = DstRect {
            x: 1,
            y: 0,
            w: 2,
            h: 2,
        };
        let mut dst = vec![0u8; 4 * 2 * 4];
        poison(&mut dst);
        let d = compose_like(
            true,
            &mut dst,
            (4, 2, 4),
            FrameView::new(&src, 2, 2, SrcSwizzle::Bgrx),
            rect,
        );
        assert!(!d.used);
        assert_eq!(&dst[0..4], &[0x10, 0x10, 0x14, 0xFF]);
        assert_eq!(&dst[16..20], &[0x10, 0x10, 0x14, 0xFF]);
    }

    #[test]
    fn skip_surface_restore_full_cover_then_window_rebuild_letterbox() {
        let src = fill_marked_src(4, 2);
        let full = DstRect {
            x: 0,
            y: 0,
            w: 4,
            h: 2,
        };
        let mut cached = vec![0u8; 4 * 2 * 4];
        poison(&mut cached);
        let restored = compose_like(
            true,
            &mut cached,
            (4, 2, 4),
            FrameView::new(&src, 4, 2, SrcSwizzle::Bgrx),
            full,
        );
        assert!(restored.used);
        let rebuild = DstRect {
            x: 2,
            y: 1,
            w: 4,
            h: 2,
        };
        let mut bigger = vec![0u8; 8 * 4 * 4];
        poison(&mut bigger);
        let d = compose_like(
            true,
            &mut bigger,
            (8, 4, 8),
            FrameView::new(&src, 4, 2, SrcSwizzle::Bgrx),
            rebuild,
        );
        assert!(!d.used);
        assert_eq!(&bigger[0..4], &[0x10, 0x10, 0x14, 0xFF]);
    }

    #[test]
    fn overlay_transparency_does_not_grant_skip() {
        let src = fill_marked_src(2, 2);
        let letterbox = DstRect {
            x: 1,
            y: 0,
            w: 2,
            h: 2,
        };
        let d = decide_skip_visible_clear(
            true,
            4 * 2 * 4,
            4,
            2,
            4,
            Some((FrameView::new(&src, 2, 2, SrcSwizzle::Bgrx), letterbox)),
        );
        assert!(!d.used);
        let mut dst = vec![0u8; 4 * 2 * 4];
        poison(&mut dst);
        apply_visible_clear(&mut dst, 4, 2, 4, CLEAR_RGBA, d);
        CpuBlitter::default().draw(
            &mut dst,
            (4, 2, 4),
            FrameView::new(&src, 2, 2, SrcSwizzle::Bgrx),
            letterbox,
        );
        paint_pixels_strided(
            &mut dst,
            4,
            2,
            4,
            &[OverlayPixel {
                x: 0,
                y: 0,
                rgba: 0x11223380,
            }],
        );
        assert_eq!(&dst[0..4], &[0x11, 0x22, 0x33, 0x80]);
        assert_eq!(&dst[16..20], &[0x10, 0x10, 0x14, 0xFF]);
    }
}
