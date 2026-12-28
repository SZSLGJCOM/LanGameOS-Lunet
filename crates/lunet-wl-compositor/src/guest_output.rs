//! Guest logical output size, presentation and pointer mapping (no Wayland).
//!
//! `LUNET_GUEST_OUTPUT_WIDTH` / `HEIGHT` override the size advertised on `wl_output`
//! and xdg configure. `LUNET_GUEST_RENDER_SCALE` is a fraction of that logical size.

use lunet_pc_runtime::compositor::{DstRect, ScaleMode, compute_dst_rect};
use std::sync::atomic::{AtomicU8, Ordering};

// The Android session owns the single compositor, its present worker and the
// host-export thread. Publish one immutable mode before starting those workers.
static PRESENT_MODE: AtomicU8 = AtomicU8::new(ScaleMode::FitLetterbox as u8);

#[must_use]
pub struct SessionDisplayGuard(());

impl SessionDisplayGuard {
    pub fn activate(mode: ScaleMode) -> Self {
        PRESENT_MODE.store(mode as u8, Ordering::Relaxed);
        Self(())
    }
}

impl Drop for SessionDisplayGuard {
    fn drop(&mut self) {
        PRESENT_MODE.store(ScaleMode::FitLetterbox as u8, Ordering::Relaxed);
    }
}

/// Unclipped destination for CPU sampling, GL viewports and inverse input mapping.
pub fn present_rect(source: (u32, u32), window: (u32, u32)) -> DstRect {
    let mode = match PRESENT_MODE.load(Ordering::Relaxed) {
        m if m == ScaleMode::FillCrop as u8 => ScaleMode::FillCrop,
        m if m == ScaleMode::Stretch as u8 => ScaleMode::Stretch,
        _ => ScaleMode::FitLetterbox,
    };
    let mut rect = compute_dst_rect(source, window, mode);
    if source.0 > 0 && source.1 > 0 && window.0 > 0 && window.1 > 0 {
        rect.w = rect.w.max(1);
        rect.h = rect.h.max(1);
    }
    rect
}

/// Vulkan blits and SurfaceControl require both rectangles inside their buffers.
/// For crop, fit the window inside the source to obtain the visible texels.
pub fn present_blit_rects(source: (u32, u32), window: (u32, u32)) -> (DstRect, DstRect) {
    let full = |(w, h)| DstRect { x: 0, y: 0, w, h };
    let dst = present_rect(source, window);
    if dst.w <= window.0 && dst.h <= window.1 {
        return (full(source), dst);
    }
    let mut src = compute_dst_rect(window, source, ScaleMode::FitLetterbox);
    src.w = src.w.max(1);
    src.h = src.h.max(1);
    (src, full(window))
}

/// Both paths ultimately deliver a window position. Only a direct placement may
/// start a new pointer contact when a client is consuming relative motion.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PointerMotion {
    Absolute,
    Relative,
}

/// The seat and its Android overlay must stop at the very same edges that are
/// inverted by `map_host_to_guest`. Keep the result in Android window pixels.
pub fn pointer_rect((ow, oh): (i32, i32), guest: Option<(i32, i32)>) -> DstRect {
    let window = (ow.max(0) as u32, oh.max(0) as u32);
    let source = guest
        .filter(|&(w, h)| w > 0 && h > 0)
        .map(|(w, h)| (w as u32, h as u32))
        .unwrap_or(window);
    present_blit_rects(source, window).1
}

/// Guest render size as a fraction of the logical output (1.0 = native).
pub const GUEST_RENDER_SCALE_ENV: &str = "LUNET_GUEST_RENDER_SCALE";
/// Guest logical width in pixels (paired with [`GUEST_OUTPUT_HEIGHT_ENV`]).
pub const GUEST_OUTPUT_WIDTH_ENV: &str = "LUNET_GUEST_OUTPUT_WIDTH";
/// Guest logical height in pixels (paired with [`GUEST_OUTPUT_WIDTH_ENV`]).
pub const GUEST_OUTPUT_HEIGHT_ENV: &str = "LUNET_GUEST_OUTPUT_HEIGHT";

pub fn parse_render_scale(raw: Option<&str>) -> f64 {
    raw.and_then(|v| v.trim().parse::<f64>().ok())
        .filter(|s| s.is_finite() && (0.25..=1.0).contains(s))
        .unwrap_or(1.0)
}

pub fn scaled_size((w, h): (i32, i32), scale: f64) -> (i32, i32) {
    let dim = |v: i32| ((f64::from(v) * scale).round() as i32).max(1);
    (dim(w), dim(h))
}

/// Output-pixel point to surface-local guest pixels for a toplevel at `scaled_size(output)`.
pub fn guest_point(output: Option<(i32, i32)>, scale: f64, x: f64, y: f64) -> (f64, f64) {
    match output {
        Some((ow, oh)) if ow > 0 && oh > 0 => {
            let (gw, gh) = scaled_size((ow, oh), scale);
            map_host_to_guest(output, Some((gw, gh)), x, y)
        }
        _ => (x, y),
    }
}

/// Accepted guest logical size for [`GUEST_OUTPUT_WIDTH_ENV`] / [`GUEST_OUTPUT_HEIGHT_ENV`].
/// Both must parse as integers in 64..=7680 / 64..=4320; otherwise the override is ignored
/// and the Android window size is used.
pub fn parse_guest_output(width: Option<&str>, height: Option<&str>) -> Option<(i32, i32)> {
    let w = width?.trim().parse::<i32>().ok()?;
    let h = height?.trim().parse::<i32>().ok()?;
    ((64..=7680).contains(&w) && (64..=4320).contains(&h)).then_some((w, h))
}

pub fn guest_output_from_env() -> Option<(i32, i32)> {
    parse_guest_output(
        std::env::var(GUEST_OUTPUT_WIDTH_ENV).ok().as_deref(),
        std::env::var(GUEST_OUTPUT_HEIGHT_ENV).ok().as_deref(),
    )
}

/// Host-window pixel to guest-surface pixel. `guest` is the xdg-configured size;
/// `window` is the Android surface that produced the pointer event.
///
/// The seat stays inside the visible picture, but the inverse transform must
/// include the off-screen part of a cropped image.
pub fn map_host_to_guest(window: Option<(i32, i32)>, guest: Option<(i32, i32)>, x: f64, y: f64) -> (f64, f64) {
    match (window, guest) {
        (Some((ow, oh)), Some((gw, gh))) if ow > 0 && oh > 0 && gw > 0 && gh > 0 => {
            let dst = present_rect((gw as u32, gh as u32), (ow as u32, oh as u32));
            let gx = ((x - f64::from(dst.x)) * f64::from(gw) / f64::from(dst.w))
                .clamp(0.0, f64::from(gw));
            let gy = ((y - f64::from(dst.y)) * f64::from(gh) / f64::from(dst.h))
                .clamp(0.0, f64::from(gh));
            (gx, gy)
        }
        _ => (x, y),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seat_bounds_match_presentation_and_pointer_coordinates() {
        let window = (2608, 1200);
        let guest = (960, 600);
        let rect = pointer_rect(window, Some(guest));
        assert_eq!(rect, DstRect { x: 344, y: 0, w: 1920, h: 1200 });
        assert_eq!(map_host_to_guest(Some(window), Some(guest), 1304.0, 600.0), (480.0, 300.0));
        assert_eq!(map_host_to_guest(Some(window), Some(guest), 2182.0, 184.0), (919.0, 92.0));
        assert_eq!(pointer_rect((1440, 1080), Some((1920, 1080))),
            DstRect { x: 0, y: 135, w: 1440, h: 810 });
        assert_eq!(pointer_rect(window, None), DstRect { x: 0, y: 0, w: 2608, h: 1200 });
    }

    #[test]
    fn render_scale_parses_clamps_and_maps_pointer() {
        assert_eq!(parse_render_scale(None), 1.0);
        assert_eq!(parse_render_scale(Some(" 0.5 ")), 0.5);
        for bad in ["", "x", "0", "0.1", "1.5", "NaN", "inf"] {
            assert_eq!(parse_render_scale(Some(bad)), 1.0, "{bad}");
        }
        assert_eq!(scaled_size((2322, 1038), 1.0), (2322, 1038));
        assert_eq!(scaled_size((2322, 1038), 0.5), (1161, 519));
        assert_eq!(guest_point(Some((2322, 1038)), 0.5, 2322.0, 1038.0), (1161.0, 519.0));
        assert_eq!(guest_point(Some((2322, 1038)), 1.0, 10.0, 20.0), (10.0, 20.0));
        assert_eq!(guest_point(None, 0.5, 10.0, 20.0), (10.0, 20.0));
        assert_eq!(parse_guest_output(None, Some("800")), None);
        assert_eq!(parse_guest_output(Some("1280"), Some("800")), Some((1280, 800)));
        assert_eq!(parse_guest_output(Some(" 1280 "), Some("800")), Some((1280, 800)));
        assert_eq!(parse_guest_output(Some("32"), Some("800")), None);
        assert_eq!(parse_guest_output(Some("1280"), Some("x")), None);
        // 1280x800 letterboxed inside 2322x1038 lands at x=331..1991, y=0..1038 (w=1660, h=1038).
        assert_eq!(
            map_host_to_guest(Some((2322, 1038)), Some((1280, 800)), 331.0, 0.0),
            (0.0, 0.0)
        );
        assert_eq!(
            map_host_to_guest(Some((2322, 1038)), Some((1280, 800)), 1161.0, 519.0),
            (640.0, 400.0)
        );
        assert_eq!(
            map_host_to_guest(Some((2322, 1038)), Some((1280, 800)), 1991.0, 1038.0),
            (1280.0, 800.0)
        );
        // Pillarboxed black bars clamp cleanly to guest bounds.
        assert_eq!(
            map_host_to_guest(Some((2322, 1038)), Some((1280, 800)), 0.0, 519.0),
            (0.0, 400.0)
        );
        assert_eq!(
            map_host_to_guest(Some((2322, 1038)), Some((1280, 800)), 2322.0, 1038.0),
            (1280.0, 800.0)
        );
        // Top/bottom letterbox (wide guest inside tall/narrower window): 1920x1080 in 1440x1080 -> y=135..945.
        assert_eq!(
            map_host_to_guest(Some((1440, 1080)), Some((1920, 1080)), 720.0, 135.0),
            (960.0, 0.0)
        );
        assert_eq!(
            map_host_to_guest(Some((1440, 1080)), Some((1920, 1080)), 720.0, 540.0),
            (960.0, 540.0)
        );
    }
}
