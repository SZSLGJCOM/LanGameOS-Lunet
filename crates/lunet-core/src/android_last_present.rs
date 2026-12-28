//! Last presented CPU frame reuse after an Android Surface detach/reattach.
//!
//! Keep the last successfully submitted packed frame for a static guest. On
//! reattach the window may have lost its contents even though the guest has
//! no new damage. SHM and mapped linear dma-buf both supply owned CPU pixels.
//! Replacing the cache returns the previous buffer directly to its producer.
//!
//! Only the present thread owns the cache. Surface changes wake it to replay
//! the existing allocation through the same presentation path as a live frame.
//!
//! Reconnect status tokens (`surface_generation=` / `surface_present=` / `content_present=`,
//! [`surface_tokens`]) say whether the Surface given by the latest `set_surface` already showed a
//! client frame, and whether that frame was not black ([`sample_nonblack`]).

use lunet_pc_runtime::present_transfer::PixelSwizzle;
use std::sync::atomic::{AtomicU64, Ordering};

/// One framebuffer, capped so a bad size cannot pin unbounded memory.
pub const MAX_CACHED_BYTES: usize = 16 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CachedCpuFrame {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
    pub swizzle: PixelSwizzle,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CacheWrite {
    Swapped,
    Copied,
}

pub fn expected_rgba_len(width: u32, height: u32) -> Option<usize> {
    (width as usize)
        .checked_mul(height as usize)?
        .checked_mul(4)
}

/// Four-corner plus center samples for restore identity logs. Not a full frame dump.
pub fn sample_corners(rgba: &[u8], width: u32, height: u32) -> Option<[[u8; 4]; 5]> {
    let expected = expected_rgba_len(width, height)?;
    if expected == 0 || rgba.len() != expected {
        return None;
    }
    let get = |x: u32, y: u32| {
        let i = (y as usize * width as usize + x as usize) * 4;
        [rgba[i], rgba[i + 1], rgba[i + 2], rgba[i + 3]]
    };
    Some([
        get(0, 0),
        get(width - 1, 0),
        get(0, height - 1),
        get(width - 1, height - 1),
        get(width / 2, height / 2),
    ])
}

pub fn format_corner_samples(samples: [[u8; 4]; 5]) -> String {
    let hex = |px: [u8; 4]| format!("{:02x}{:02x}{:02x}{:02x}", px[0], px[1], px[2], px[3]);
    format!(
        "tl={} tr={} bl={} br={} mid={}",
        hex(samples[0]),
        hex(samples[1]),
        hex(samples[2]),
        hex(samples[3]),
        hex(samples[4])
    )
}

/// Update the replay cache only after successful presentation. On a swap,
/// `pixels` becomes the previous frame's storage (empty on the first frame).
/// Invalid geometry leaves both the cache and the producer's buffer untouched.
pub fn store_last_cpu(
    cache: &mut Option<CachedCpuFrame>,
    width: u32,
    height: u32,
    swizzle: PixelSwizzle,
    pixels: &mut Vec<u8>,
    allow_swap: bool,
) -> Option<CacheWrite> {
    let expected = expected_rgba_len(width, height)?;
    if expected == 0 || expected > MAX_CACHED_BYTES || pixels.len() != expected {
        return None;
    }
    let held = cache.get_or_insert_with(|| CachedCpuFrame {
        width,
        height,
        rgba: Vec::new(),
        swizzle,
    });
    held.width = width;
    held.height = height;
    held.swizzle = swizzle;
    // A smaller frame may still use a large allocation from before a resize.
    if allow_swap && pixels.capacity() <= MAX_CACHED_BYTES {
        std::mem::swap(&mut held.rgba, pixels);
        Some(CacheWrite::Swapped)
    } else {
        held.rgba.clear();
        held.rgba.reserve_exact(expected);
        held.rgba.extend_from_slice(pixels);
        Some(CacheWrite::Copied)
    }
}

pub fn clear_last_cpu(cache: &mut Option<CachedCpuFrame>) {
    *cache = None;
}

/// Detach retains the pixels. The presenter borrows their allocation for the
/// next Surface, then puts the frame back until a newer frame replaces it.
pub fn take_replay(cache: &mut Option<CachedCpuFrame>, attached: bool) -> Option<CachedCpuFrame> {
    if attached { cache.take() } else { None }
}

/// A probe sample is content when one of its colour bytes is above this. Limited-range video
/// black is 16, so letterboxed or video-black frames still read as black.
pub const NONBLACK_MIN: u8 = 16;

/// The probe reads `NONBLACK_GRID` x `NONBLACK_GRID` cell-centre pixels (64 reads per frame).
pub const NONBLACK_GRID: usize = 8;

/// Cheap "not a black frame" probe on a tightly packed 4-byte frame, run on the existing CPU
/// present and replay paths. Bytes 0..3 are colour in every swizzle a CPU frame uses (RGBA, BGRA,
/// RGBX, BGRX) and byte 3 (alpha / padding) is ignored, so no swizzle is needed. `None` on a size
/// mismatch. Trade-off: content that misses all 64 samples (a small logo on black) reads as black;
/// the reconnect cover then waits for a later frame or its timeout, it never hangs.
pub fn sample_nonblack(rgba: &[u8], width: u32, height: u32) -> Option<bool> {
    let expected = expected_rgba_len(width, height)?;
    if expected == 0 || rgba.len() != expected {
        return None;
    }
    let (w, h) = (width as usize, height as usize);
    for gy in 0..NONBLACK_GRID {
        let y = ((2 * gy + 1) * h / (2 * NONBLACK_GRID)).min(h - 1);
        for gx in 0..NONBLACK_GRID {
            let x = ((2 * gx + 1) * w / (2 * NONBLACK_GRID)).min(w - 1);
            let i = (y * w + x) * 4;
            if rgba[i] > NONBLACK_MIN || rgba[i + 1] > NONBLACK_MIN || rgba[i + 2] > NONBLACK_MIN {
                return Some(true);
            }
        }
    }
    Some(false)
}

/// Which Surface generation last showed a client frame, and whether a non-black one.
///
/// One atomic word, `0` before any frame, else `((generation + 1) << 1) | content`. Generations
/// only move forward: a late record for an older Surface is dropped. `content` is sticky within a
/// generation (a later black frame on the same Surface does not clear it) and starts over when a
/// newer generation records its first frame.
#[derive(Debug, Default)]
pub struct SurfacePresent(AtomicU64);

impl SurfacePresent {
    pub const fn new() -> Self {
        Self(AtomicU64::new(0))
    }

    fn key(generation: u64) -> u64 {
        generation.saturating_add(1).min(u64::MAX >> 1)
    }

    /// A client frame was shown on Surface `generation`. `content` is the [`sample_nonblack`]
    /// result; paths without CPU pixels (GPU import, host-export JSON) pass `true`.
    pub fn record(&self, generation: u64, content: bool) {
        let key = Self::key(generation);
        let bit = u64::from(content);
        let mut old = self.0.load(Ordering::Acquire);
        loop {
            let next = match key.cmp(&(old >> 1)) {
                std::cmp::Ordering::Greater => (key << 1) | bit,
                std::cmp::Ordering::Equal => old | bit,
                std::cmp::Ordering::Less => return,
            };
            if next == old {
                return;
            }
            match self
                .0
                .compare_exchange_weak(old, next, Ordering::AcqRel, Ordering::Acquire)
            {
                Ok(_) => return,
                Err(current) => old = current,
            }
        }
    }

    /// False once a non-black frame was recorded for `generation`: the present path then skips
    /// the probe (one atomic load per frame).
    pub fn needs_content_probe(&self, generation: u64) -> bool {
        self.0.load(Ordering::Acquire) != (Self::key(generation) << 1) | 1
    }

    /// `(generation, content)` of the newest record; `None` before any frame.
    pub fn snapshot(&self) -> Option<(u64, bool)> {
        let value = self.0.load(Ordering::Acquire);
        (value >> 1 != 0).then(|| ((value >> 1) - 1, value & 1 == 1))
    }
}

/// `surface_generation=<n> surface_present=<m> content_present=0|1` for the status line.
///
/// - `n`: number of `set_surface` calls so far (attach or detach); 0 = still the start Surface.
/// - `m`: generation of the Surface that most recently showed a client frame (compositor present,
///   host-export JSON present, or the last-frame replay on attach); 0 also when none yet. The app
///   only compares after a re-attach, where `n >= 1`, so 0 never reads as "the new Surface".
/// - `content_present`: 1 when a frame shown on Surface `m` passed [`sample_nonblack`].
///
/// The app's reconnect gate is `m >= n && content_present == 1` (or its cover timeout).
pub fn surface_tokens(generation: u64, present: &SurfacePresent) -> String {
    let (shown, content) = present.snapshot().unwrap_or((0, false));
    format!(
        "surface_generation={generation} surface_present={shown} content_present={}",
        u8::from(content)
    )
}

#[cfg(test)]
#[path = "android_last_present_tests.rs"]
mod tests;
