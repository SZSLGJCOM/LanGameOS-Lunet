//! Lightweight, zero-allocation frame-content black/white-screen & frozen-frame probe.
//!
//! Samples a 9×9 interior grid plus 4 center-ring points (at most 85 pixels per sampled frame)
//! on the Wayland `wl_shm` present path to detect continuous all-black or all-white outputs despite
//! active swapchain commits, giving users & logs an immediate actionable diagnostic instead of silent black screens.

#![forbid(unsafe_code)]

/// Semantic classification of a sampled frame buffer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameContentKind {
    Normal,
    AllBlack,
    AllWhite,
}

impl FrameContentKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Normal => "Normal",
            Self::AllBlack => "AllBlack",
            Self::AllWhite => "AllWhite",
        }
    }
}

/// Summary metrics for one sampled 32-bpp frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FrameContentSample {
    pub avg_luma: u8,
    pub min_luma: u8,
    pub max_luma: u8,
    pub sample_hash: u64,
    pub kind: FrameContentKind,
}

/// Alert emitted when consecutive sampled frames stay all-black or all-white.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FrameProbeAlert {
    pub kind: FrameContentKind,
    pub consecutive: u32,
    pub sample: FrameContentSample,
}

/// Sample a 9×9 interior grid (including exact screen center) plus 4 center-ring points from a
/// top-down 32-bpp pixel buffer (`RGBA`/`RGBX` or `BGRA`/`BGRX`).
pub fn sample_32bpp_grid(
    pixels: &[u8],
    width: u32,
    height: u32,
    bgr_order: bool,
) -> Option<FrameContentSample> {
    let w = usize::try_from(width).ok().filter(|&v| v > 0)?;
    let h = usize::try_from(height).ok().filter(|&v| v > 0)?;
    let row_bytes = w.checked_mul(4)?;
    let needed = row_bytes.checked_mul(h)?;
    if pixels.len() < needed {
        return None;
    }

    let cols = w.min(9);
    let rows = h.min(9);
    let mut sum_luma: u64 = 0;
    let mut min_luma: u8 = u8::MAX;
    let mut max_luma: u8 = 0;
    let mut count: u64 = 0;
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;

    let mut sample_at = |x: usize, y: usize| {
        let off = y * row_bytes + x * 4;
        let (r, g, b) = if bgr_order {
            (pixels[off + 2], pixels[off + 1], pixels[off])
        } else {
            (pixels[off], pixels[off + 1], pixels[off + 2])
        };
        let luma = (((77u32 * u32::from(r)) + (150u32 * u32::from(g)) + (29u32 * u32::from(b))) >> 8) as u8;
        sum_luma += u64::from(luma);
        if luma < min_luma {
            min_luma = luma;
        }
        if luma > max_luma {
            max_luma = luma;
        }
        count += 1;

        for byte in [r, g, b] {
            hash ^= u64::from(byte);
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
    };

    for gy in 0..rows {
        let y = ((gy * h) / rows + h / (rows * 2)).min(h - 1);
        for gx in 0..cols {
            let x = ((gx * w) / cols + w / (cols * 2)).min(w - 1);
            sample_at(x, y);
        }
    }

    if w >= 4 && h >= 4 {
        let cx = w / 2;
        let cy = h / 2;
        let dx = (w / 20).max(1);
        let dy = (h / 20).max(1);
        sample_at(cx.saturating_sub(dx), cy);
        sample_at((cx + dx).min(w - 1), cy);
        sample_at(cx, cy.saturating_sub(dy));
        sample_at(cx, (cy + dy).min(h - 1));
    }

    let avg_luma = (sum_luma / count.max(1)) as u8;
    let kind = if max_luma <= 4 {
        FrameContentKind::AllBlack
    } else if min_luma >= 251 {
        FrameContentKind::AllWhite
    } else {
        FrameContentKind::Normal
    };

    Some(FrameContentSample {
        avg_luma,
        min_luma,
        max_luma,
        sample_hash: hash,
        kind,
    })
}

/// Tracks consecutive degenerate (`AllBlack` / `AllWhite`) frame samples with rate-limited alerts.
#[derive(Debug, Default, Clone)]
pub struct FrameProbeTracker {
    degenerate_kind: Option<FrameContentKind>,
    consecutive: u32,
}

impl FrameProbeTracker {
    pub const ALERT_THRESHOLD: u32 = 3;

    pub fn observe(&mut self, sample: FrameContentSample) -> Option<FrameProbeAlert> {
        match sample.kind {
            FrameContentKind::Normal => {
                self.degenerate_kind = None;
                self.consecutive = 0;
                None
            }
            kind => {
                if self.degenerate_kind == Some(kind) {
                    self.consecutive = self.consecutive.saturating_add(1);
                } else {
                    self.degenerate_kind = Some(kind);
                    self.consecutive = 1;
                }
                if self.consecutive == Self::ALERT_THRESHOLD
                    || (self.consecutive > Self::ALERT_THRESHOLD
                        && (self.consecutive - Self::ALERT_THRESHOLD).is_multiple_of(10))
                {
                    Some(FrameProbeAlert {
                        kind,
                        consecutive: self.consecutive,
                        sample,
                    })
                } else {
                    None
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_black_white_and_normal_frames_in_rgba_and_bgra() {
        let black = vec![0u8; 16 * 16 * 4];
        let bs = sample_32bpp_grid(&black, 16, 16, false).unwrap();
        assert_eq!(bs.kind, FrameContentKind::AllBlack);
        assert_eq!(bs.max_luma, 0);

        let white = vec![255u8; 16 * 16 * 4];
        let ws = sample_32bpp_grid(&white, 16, 16, true).unwrap();
        assert_eq!(ws.kind, FrameContentKind::AllWhite);
        assert_eq!(ws.min_luma, 255);

        let mut grad = vec![0u8; 16 * 16 * 4];
        for y in 0..16 {
            for x in 0..16 {
                let off = (y * 16 + x) * 4;
                grad[off] = (x * 16) as u8;
                grad[off + 1] = (y * 16) as u8;
                grad[off + 2] = 128;
                grad[off + 3] = 255;
            }
        }
        let ns = sample_32bpp_grid(&grad, 16, 16, false).unwrap();
        assert_eq!(ns.kind, FrameContentKind::Normal);
        assert!(ns.min_luma < ns.max_luma);
        assert_ne!(ns.sample_hash, bs.sample_hash);
    }

    #[test]
    fn rejects_empty_or_truncated_buffers() {
        assert_eq!(sample_32bpp_grid(&[], 0, 16, false), None);
        assert_eq!(sample_32bpp_grid(&[0u8; 12], 4, 4, false), None);
    }

    #[test]
    fn tracker_alerts_after_threshold_and_resets_on_normal_frame() {
        let mut tracker = FrameProbeTracker::default();
        let black = FrameContentSample {
            avg_luma: 0,
            min_luma: 0,
            max_luma: 0,
            sample_hash: 1,
            kind: FrameContentKind::AllBlack,
        };
        let normal = FrameContentSample {
            avg_luma: 96,
            min_luma: 12,
            max_luma: 210,
            sample_hash: 2,
            kind: FrameContentKind::Normal,
        };

        assert!(tracker.observe(black).is_none());
        assert!(tracker.observe(black).is_none());
        let alert = tracker.observe(black).expect("3rd black sample alerts");
        assert_eq!(alert.kind, FrameContentKind::AllBlack);
        assert_eq!(alert.consecutive, 3);
        assert!(tracker.observe(black).is_none());

        assert!(tracker.observe(normal).is_none());
        assert!(tracker.observe(black).is_none());
        assert!(tracker.observe(black).is_none());
        assert!(tracker.observe(black).is_some());
    }

    #[test]
    fn centered_small_logo_on_black_is_normal() {
        let w = 1280usize;
        let h = 800usize;
        let mut buf = vec![0u8; w * h * 4];
        for y in (h / 2 - 50)..(h / 2 + 50) {
            for x in (w / 2 - 50)..(w / 2 + 50) {
                let off = (y * w + x) * 4;
                buf[off] = 220;
                buf[off + 1] = 220;
                buf[off + 2] = 220;
                buf[off + 3] = 255;
            }
        }
        let sample = sample_32bpp_grid(&buf, w as u32, h as u32, false).unwrap();
        assert_eq!(sample.kind, FrameContentKind::Normal);
        assert!(sample.max_luma >= 200);
    }
}
