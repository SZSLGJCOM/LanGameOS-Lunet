//! Presentation: how a Wine/DXVK frame reaches the Android `Surface`.
//!
//! Primary *import* path: a guest layer may export a swapchain image as a dma-buf / AHB that the
//! host compositor imports and GPU-blits (and scales) onto the `Surface`. That blit is a GPU copy,
//! not shared-buffer zero-copy. See [`crate::present_transfer`]. Fallback: CPU readback or a
//! dma-buf plane map+memcpy ([`dmabuf_frame`]-style), then upload. SHM upload is also a CPU copy.
//! This module owns the platform-independent decision and timing logic; Vulkan/AHB calls live in
//! `lunet-core` / `lunet-wl-compositor`.

/// What the guest layer and the app-side blitter negotiated.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PresentCaps {
    /// The guest can export swapchain images as dma-buf / AHardwareBuffer.
    pub dmabuf_export: bool,
    /// The app-side PanVK blitter can import that AHB as a sampled image.
    pub ahb_import: bool,
    /// The negotiated pixel format matches on both sides (no conversion needed).
    pub format_compatible: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PresentPath {
    /// Guest export + host import + format match: host may GPU-blit the imported
    /// image. This is not [`crate::present_transfer::PresentTransfer::SharedNoCopy`].
    GpuImportBlit,
    /// Read the frame back to a CPU staging buffer, then upload. Always works.
    CpuReadback,
    /// Guest dma-buf imported as a complete AHB and queued to SurfaceControl
    /// without a CPU read or GPU blit. Only admitted by scanout-aware routing.
    SharedNoCopy,
}

/// Pick GPU-import-blit when every import link is present; otherwise CPU readback.
/// A successful import chain is necessary for a blit, not proof of zero-copy.
pub fn select_present_path(caps: &PresentCaps) -> PresentPath {
    if caps.dmabuf_export && caps.ahb_import && caps.format_compatible {
        PresentPath::GpuImportBlit
    } else {
        PresentPath::CpuReadback
    }
}

// ----------------------------------------------------------------------------------------------
// Frame queue (mailbox vs fifo)
// ----------------------------------------------------------------------------------------------

/// A frame produced by the guest, waiting to be presented.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Frame {
    /// Index of the swapchain buffer / AHB slot the content lives in.
    pub buffer_id: u32,
    /// Monotonic present sequence from the guest.
    pub sequence: u64,
    /// When the guest finished rendering it, in nanoseconds (guest clock).
    pub render_done_ns: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QueueMode {
    /// Present every frame in order; never drop (tear-free, can add latency).
    Fifo,
    /// Keep only the newest frame; drop stale ones (lowest latency). Recycles dropped buffers.
    Mailbox,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FrameQueue {
    mode: QueueMode,
    capacity: usize,
    pending: std::collections::VecDeque<Frame>,
    /// Buffer ids freed by a drop/recycle, for the guest to reuse.
    recycled: Vec<u32>,
    dropped: u64,
}

impl FrameQueue {
    pub fn new(mode: QueueMode, capacity: usize) -> Self {
        Self {
            mode,
            capacity: capacity.max(1),
            pending: std::collections::VecDeque::new(),
            recycled: Vec::new(),
            dropped: 0,
        }
    }

    /// Submit a freshly rendered frame. In mailbox mode this evicts any older pending frames.
    pub fn submit(&mut self, frame: Frame) {
        if self.mode == QueueMode::Mailbox {
            while let Some(stale) = self.pending.pop_front() {
                self.recycled.push(stale.buffer_id);
                self.dropped += 1;
            }
            self.pending.push_back(frame);
            return;
        }
        // Fifo: bounded; if full, drop the oldest to make room (back-pressure is upstream).
        if self.pending.len() >= self.capacity
            && let Some(stale) = self.pending.pop_front()
        {
            self.recycled.push(stale.buffer_id);
            self.dropped += 1;
        }
        self.pending.push_back(frame);
    }

    /// Take the frame that should be shown next, if any.
    pub fn acquire_for_present(&mut self) -> Option<Frame> {
        self.pending.pop_front()
    }

    /// Buffer ids the guest may reuse (drains the list).
    pub fn take_recycled(&mut self) -> Vec<u32> {
        std::mem::take(&mut self.recycled)
    }

    pub fn dropped_count(&self) -> u64 {
        self.dropped
    }

    pub fn pending_len(&self) -> usize {
        self.pending.len()
    }
}

// ----------------------------------------------------------------------------------------------
// Frame pacing
// ----------------------------------------------------------------------------------------------

/// Decides, per vsync tick, whether to present the next frame, repeat the last one, or wait.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FramePacer {
    /// Target display interval in nanoseconds (e.g. 16_666_667 for 60 Hz).
    interval_ns: u64,
    last_present_ns: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PaceDecision {
    /// Present now; the frame is on cadence.
    Present,
    /// Too early for the next interval; wait until this timestamp.
    WaitUntil(u64),
    /// No new frame available; repeat the previous scanned-out image.
    Repeat,
}

impl FramePacer {
    pub fn new(refresh_hz: u32) -> Self {
        let hz = refresh_hz.max(1) as u64;
        Self {
            interval_ns: 1_000_000_000 / hz,
            last_present_ns: None,
        }
    }

    pub fn interval_ns(&self) -> u64 {
        self.interval_ns
    }

    /// `has_frame`: a frame is queued. `now_ns`: current display clock.
    pub fn decide(&mut self, now_ns: u64, has_frame: bool) -> PaceDecision {
        if !has_frame {
            return PaceDecision::Repeat;
        }
        match self.last_present_ns {
            None => {
                self.last_present_ns = Some(now_ns);
                PaceDecision::Present
            }
            Some(last) => {
                let due = last.wrapping_add(self.interval_ns);
                if now_ns.wrapping_add(self.interval_ns / 2) >= due {
                    // Within half an interval of the deadline (or past it): present and snap the
                    // cadence forward so we do not accumulate drift on a late frame.
                    self.last_present_ns = Some(if now_ns > due { now_ns } else { due });
                    PaceDecision::Present
                } else {
                    PaceDecision::WaitUntil(due)
                }
            }
        }
    }
}

// ----------------------------------------------------------------------------------------------
// Scaling and aspect ratio
// ----------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScaleMode {
    /// Fill the surface, ignoring aspect ratio.
    Stretch,
    /// Preserve aspect, letterbox/pillarbox to fit inside the surface.
    FitLetterbox,
    /// Preserve aspect, crop the overflow to fill the surface.
    FillCrop,
    /// Largest integer multiple of the source that fits (pixel-perfect), centered.
    IntegerScale,
}

/// Destination rectangle on the surface, in pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DstRect {
    pub x: i32,
    pub y: i32,
    pub w: u32,
    pub h: u32,
}

/// Compute where a `src` frame lands inside a `dst` surface for a given scale mode.
pub fn compute_dst_rect(src: (u32, u32), dst: (u32, u32), mode: ScaleMode) -> DstRect {
    let (sw, sh) = src;
    let (dw, dh) = dst;
    if sw == 0 || sh == 0 || dw == 0 || dh == 0 {
        return DstRect {
            x: 0,
            y: 0,
            w: 0,
            h: 0,
        };
    }
    let center = |w: u32, h: u32| DstRect {
        x: (dw as i32 - w as i32) / 2,
        y: (dh as i32 - h as i32) / 2,
        w,
        h,
    };
    match mode {
        ScaleMode::Stretch => DstRect {
            x: 0,
            y: 0,
            w: dw,
            h: dh,
        },
        ScaleMode::FitLetterbox => {
            // scale = min(dw/sw, dh/sh)
            let (w, h) = if dw as u64 * sh as u64 <= dh as u64 * sw as u64 {
                // width-bound
                (dw, ((dw as u64 * sh as u64) / sw as u64) as u32)
            } else {
                (((dh as u64 * sw as u64) / sh as u64) as u32, dh)
            };
            center(w, h)
        }
        ScaleMode::FillCrop => {
            // scale = max(dw/sw, dh/sh); the larger dimension overflows and is cropped.
            let (w, h) = if dw as u64 * sh as u64 >= dh as u64 * sw as u64 {
                (dw, ((dw as u64 * sh as u64) / sw as u64) as u32)
            } else {
                (((dh as u64 * sw as u64) / sh as u64) as u32, dh)
            };
            center(w, h)
        }
        ScaleMode::IntegerScale => {
            let factor = (dw / sw).min(dh / sh).max(1);
            center(sw * factor, sh * factor)
        }
    }
}

// ----------------------------------------------------------------------------------------------
// Window / surface state machine
// ----------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowState {
    /// No Android Surface yet.
    NoSurface,
    /// Surface present and visible; presentation allowed.
    Visible,
    /// App backgrounded; keep the guest running but stop presenting.
    Background,
    /// Device lost (e.g. VK_ERROR_DEVICE_LOST); needs swapchain/device recreation.
    Lost,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowEvent {
    SurfaceCreated,
    SurfaceChanged { width: u32, height: u32 },
    SurfaceDestroyed,
    Foregrounded,
    Backgrounded,
    DeviceLost,
    Recovered,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InvalidWindowEvent {
    pub state: WindowState,
    pub event: WindowEvent,
}

pub fn window_transition(
    state: WindowState,
    event: WindowEvent,
) -> Result<WindowState, InvalidWindowEvent> {
    use WindowEvent as E;
    use WindowState as S;
    let next = match (state, event) {
        (S::NoSurface, E::SurfaceCreated) => S::Visible,
        (S::Visible | S::Background | S::Lost, E::SurfaceDestroyed) => S::NoSurface,
        (S::Visible, E::SurfaceChanged { .. }) => S::Visible,
        (S::Visible, E::Backgrounded) => S::Background,
        (S::Background, E::Foregrounded) => S::Visible,
        (S::Visible | S::Background, E::DeviceLost) => S::Lost,
        (S::Lost, E::Recovered) => S::Visible,
        _ => return Err(InvalidWindowEvent { state, event }),
    };
    Ok(next)
}

impl WindowState {
    /// Presentation is only safe when a surface is visible and the device is healthy.
    pub fn can_present(self) -> bool {
        matches!(self, WindowState::Visible)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gpu_import_blit_requires_the_whole_import_chain() {
        let full = PresentCaps {
            dmabuf_export: true,
            ahb_import: true,
            format_compatible: true,
        };
        assert_eq!(select_present_path(&full), PresentPath::GpuImportBlit);
        let no_fmt = PresentCaps {
            format_compatible: false,
            ..full
        };
        assert_eq!(select_present_path(&no_fmt), PresentPath::CpuReadback);
        let no_import = PresentCaps {
            ahb_import: false,
            ..full
        };
        assert_eq!(select_present_path(&no_import), PresentPath::CpuReadback);
    }

    fn frame(id: u32, seq: u64) -> Frame {
        Frame {
            buffer_id: id,
            sequence: seq,
            render_done_ns: seq * 1000,
        }
    }

    #[test]
    fn mailbox_keeps_only_the_newest_and_recycles_the_rest() {
        let mut q = FrameQueue::new(QueueMode::Mailbox, 4);
        q.submit(frame(0, 1));
        q.submit(frame(1, 2));
        q.submit(frame(2, 3));
        assert_eq!(q.pending_len(), 1);
        assert_eq!(q.acquire_for_present(), Some(frame(2, 3)));
        assert_eq!(q.dropped_count(), 2);
        assert_eq!(q.take_recycled(), vec![0, 1]);
    }

    #[test]
    fn fifo_presents_in_order_and_drops_oldest_when_full() {
        let mut q = FrameQueue::new(QueueMode::Fifo, 2);
        q.submit(frame(0, 1));
        q.submit(frame(1, 2));
        q.submit(frame(2, 3)); // full -> drop id 0
        assert_eq!(q.pending_len(), 2);
        assert_eq!(q.take_recycled(), vec![0]);
        assert_eq!(q.acquire_for_present(), Some(frame(1, 2)));
        assert_eq!(q.acquire_for_present(), Some(frame(2, 3)));
        assert_eq!(q.acquire_for_present(), None);
    }

    #[test]
    fn pacer_waits_then_presents_on_cadence() {
        let mut p = FramePacer::new(60);
        assert_eq!(p.interval_ns(), 16_666_666);
        assert_eq!(p.decide(0, true), PaceDecision::Present);
        // only 5 ms later: too early
        match p.decide(5_000_000, true) {
            PaceDecision::WaitUntil(t) => assert_eq!(t, 16_666_666),
            other => panic!("expected wait, got {other:?}"),
        }
        // near the deadline: present
        assert_eq!(p.decide(16_000_000, true), PaceDecision::Present);
    }

    #[test]
    fn pacer_repeats_when_no_frame_is_ready() {
        let mut p = FramePacer::new(60);
        assert_eq!(p.decide(0, false), PaceDecision::Repeat);
    }

    #[test]
    fn letterbox_adds_bars_on_the_long_axis() {
        // 16:9 source into a 4:3 surface -> pillar/letterbox top-bottom
        let r = compute_dst_rect((1920, 1080), (1440, 1080), ScaleMode::FitLetterbox);
        assert_eq!(r.w, 1440);
        assert_eq!(r.h, 810);
        assert_eq!(r.y, (1080 - 810) / 2);
        assert_eq!(r.x, 0);
    }

    #[test]
    fn fill_crop_covers_the_surface() {
        let r = compute_dst_rect((1920, 1080), (1440, 1080), ScaleMode::FillCrop);
        assert_eq!(r.h, 1080);
        assert!(r.w >= 1440);
    }

    #[test]
    fn integer_scale_is_pixel_perfect_and_centered() {
        let r = compute_dst_rect((640, 480), (1920, 1080), ScaleMode::IntegerScale);
        // min(1920/640, 1080/480) = min(3, 2) = 2
        assert_eq!((r.w, r.h), (1280, 960));
        assert_eq!(r.x, (1920 - 1280) / 2);
        assert_eq!(r.y, (1080 - 960) / 2);
    }

    #[test]
    fn stretch_and_degenerate_sizes() {
        assert_eq!(
            compute_dst_rect((800, 600), (1920, 1080), ScaleMode::Stretch),
            DstRect {
                x: 0,
                y: 0,
                w: 1920,
                h: 1080
            }
        );
        assert_eq!(
            compute_dst_rect((0, 600), (1920, 1080), ScaleMode::FitLetterbox),
            DstRect {
                x: 0,
                y: 0,
                w: 0,
                h: 0
            }
        );
    }

    #[test]
    fn window_lifecycle_gates_presentation() {
        let s = window_transition(WindowState::NoSurface, WindowEvent::SurfaceCreated).unwrap();
        assert_eq!(s, WindowState::Visible);
        assert!(s.can_present());
        let bg = window_transition(s, WindowEvent::Backgrounded).unwrap();
        assert!(!bg.can_present());
        let lost = window_transition(WindowState::Visible, WindowEvent::DeviceLost).unwrap();
        assert!(!lost.can_present());
        assert_eq!(
            window_transition(lost, WindowEvent::Recovered).unwrap(),
            WindowState::Visible
        );
        assert!(window_transition(WindowState::NoSurface, WindowEvent::Backgrounded).is_err());
    }
}
