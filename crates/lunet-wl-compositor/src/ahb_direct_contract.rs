//! Host-side AHB direct-present contract (no Android FFI).
//!
//! A raw single dma-buf fd is not a complete `AHardwareBuffer`. Public NDK
//! transport is `AHardwareBuffer_sendHandleToUnixSocket` /
//! `recvHandleFromUnixSocket`. Slot reuse requires a signalled release fence
//! from `ASurfaceTransaction` onComplete, not just a queued present.

use std::borrow::{Borrow, BorrowMut};

pub const GPU_SAMPLED_IMAGE: u64 = 1 << 8;
pub const GPU_FRAMEBUFFER: u64 = 1 << 9;
pub const COMPOSER_OVERLAY: u64 = 1 << 11;
pub const CPU_WRITE_OFTEN: u64 = 3 << 4;
/// AHARDWAREBUFFER_USAGE_CPU_WRITE_MASK (bits 4..7).
pub const CPU_WRITE_MASK: u64 = 0xF << 4;

/// Triple-buffer bound used by the host engineering path.
pub const SLOT_BOUND: usize = 3;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DirectSlot {
    pub id: u32,
    pub width: u32,
    pub height: u32,
    pub stride_px: u32,
    pub format: u32,
    pub usage: u64,
    /// Number of native_handle file descriptors, if known.
    pub fd_count: u32,
    /// Number of native_handle vendor ints, if known. Never invented.
    pub int_count: u32,
    /// True only when a complete AHB handle (not a lone plane fd) is held.
    pub complete_handle: bool,
    pub busy: bool,
    pub release_signaled: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PickError {
    NoneReady,
    IncompleteHandle,
}

/// Usage required to allocate an AHB that `ASurfaceTransaction_setBuffer` can
/// scan out, plus CPU write for the host known-pixel fixture.
pub fn usage_host_direct_cpu_write() -> u64 {
    GPU_SAMPLED_IMAGE | GPU_FRAMEBUFFER | COMPOSER_OVERLAY | CPU_WRITE_OFTEN
}

/// GPU-written host fixture: composer + GPU color, no CPU_* bits so a lock()
/// paint cannot silently substitute for a GPU clear.
pub fn usage_host_direct_gpu_write() -> u64 {
    GPU_SAMPLED_IMAGE | GPU_FRAMEBUFFER | COMPOSER_OVERLAY
}

/// A lone exported plane fd is not a complete AHB (multi-fd handles exist).
pub fn raw_single_fd_is_complete_ahb() -> bool {
    false
}

/// Pick a reusable slot that is not the one currently on screen and whose
/// release/present fence has completed (or was never pending).
pub fn pick_reusable(
    slots: &[impl Borrow<DirectSlot>],
    current_id: Option<u32>,
) -> Result<usize, PickError> {
    for (i, slot) in slots.iter().enumerate() {
        let s = slot.borrow();
        if !s.complete_handle {
            return Err(PickError::IncompleteHandle);
        }
        if Some(s.id) == current_id {
            continue;
        }
        if !s.busy || s.release_signaled {
            return Ok(i);
        }
    }
    Err(PickError::NoneReady)
}

/// Mark the newly presented slot busy; the previous on-screen slot stays busy
/// until `note_release` (onComplete previous-release fence).
pub fn note_presented(slots: &mut [DirectSlot], idx: usize) {
    slots[idx].busy = true;
    slots[idx].release_signaled = false;
}

pub fn note_release(slots: &mut [DirectSlot], id: u32) {
    if let Some(s) = slots.iter_mut().find(|s| s.id == id) {
        s.busy = false;
        s.release_signaled = true;
    }
}

/// Resize invalidates every slot; they must not be reused without reallocating.
pub fn invalidate_on_resize(
    slots: &mut [impl BorrowMut<DirectSlot>],
    width: u32,
    height: u32,
) -> bool {
    let changed = slots.iter().any(|slot| {
        let s = slot.borrow();
        s.width != width || s.height != height
    });
    if changed {
        for slot in slots {
            let s = slot.borrow_mut();
            s.busy = true;
            s.release_signaled = false;
            s.complete_handle = false;
        }
    }
    changed
}


/// Engineering color-bar fixture is allowed only for these session kinds.
/// `vkcube` / `steam` must keep rendering the real guest even if
/// `LUNET_AHB_DIRECT_PRESENT=1` leaked onto the Intent.
pub fn is_dedicated_host_test_kind(kind: Option<&str>) -> bool {
    kind.map(str::trim).is_some_and(|name| {
        name.eq_ignore_ascii_case("ximecho")
            || name.eq_ignore_ascii_case("ahb-direct-test")
            || is_gpu_host_test_kind(Some(name))
    })
}

/// GPU-clear SurfaceControl fixture. Does not enable CPU color bars by itself;
/// `ximecho` / `ahb-direct-test` stay on the CPU known-pixel path.
pub fn is_gpu_host_test_kind(kind: Option<&str>) -> bool {
    kind.is_some_and(|name| name.trim().eq_ignore_ascii_case("ahb-gpu-host-test"))
}

/// Cumulative present counters. These are totals for the layer lifetime,
/// not the 32-sample present_pipe window.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct PresentTotals {
    pub attempt: u64,
    pub apply_ok: u64,
    pub complete: u64,
    pub drop: u64,
    pub stale_callback: u64,
}

impl PresentTotals {
    pub fn note_attempt(&mut self) {
        self.attempt = self.attempt.saturating_add(1);
    }
    pub fn note_apply_ok(&mut self) {
        self.apply_ok = self.apply_ok.saturating_add(1);
    }
    pub fn note_complete(&mut self) {
        self.complete = self.complete.saturating_add(1);
    }
    pub fn note_drop(&mut self) {
        self.drop = self.drop.saturating_add(1);
    }
    pub fn note_stale_callback(&mut self) {
        self.stale_callback = self.stale_callback.saturating_add(1);
    }
}

/// Late onComplete after resize/stop must not touch the new generation's slots.
pub fn callback_is_current(ctx_generation: u64, layer_generation: u64) -> bool {
    ctx_generation == layer_generation
}

#[cfg(test)]
mod tests {
    use super::*;

    fn slot(id: u32, busy: bool, signaled: bool) -> DirectSlot {
        DirectSlot {
            id,
            width: 64,
            height: 32,
            stride_px: 64,
            format: 1,
            usage: usage_host_direct_cpu_write(),
            fd_count: 2,
            int_count: 7,
            complete_handle: true,
            busy,
            release_signaled: signaled,
        }
    }

    #[test]
    fn usage_includes_composer_overlay() {
        let u = usage_host_direct_cpu_write();
        assert_ne!(u & COMPOSER_OVERLAY, 0);
        assert_ne!(u & GPU_FRAMEBUFFER, 0);
        assert_ne!(u & CPU_WRITE_OFTEN, 0);
    }

    #[test]
    fn raw_fd_is_not_a_complete_ahb() {
        assert!(!raw_single_fd_is_complete_ahb());
    }

    #[test]
    fn rejects_incomplete_handle() {
        let slots = [DirectSlot {
            complete_handle: false,
            fd_count: 1,
            int_count: 0,
            ..slot(1, false, false)
        }];
        assert_eq!(pick_reusable(&slots, None), Err(PickError::IncompleteHandle));
    }

    #[test]
    fn skips_current_and_busy_unreleased() {
        let slots = [slot(1, true, false), slot(2, true, false), slot(3, false, false)];
        assert_eq!(pick_reusable(&slots, Some(3)), Err(PickError::NoneReady));
        let slots = [slot(1, true, false), slot(2, true, true), slot(3, true, false)];
        assert_eq!(pick_reusable(&slots, Some(3)), Ok(1));
    }

    #[test]
    fn release_then_reuse_bounded_triple() {
        let mut slots = [slot(1, false, false), slot(2, false, false), slot(3, false, false)];
        let i0 = pick_reusable(&slots, None).unwrap();
        note_presented(&mut slots, i0);
        let i1 = pick_reusable(&slots, Some(slots[i0].id)).unwrap();
        note_presented(&mut slots, i1);
        let i2 = pick_reusable(&slots, Some(slots[i1].id)).unwrap();
        note_presented(&mut slots, i2);
        assert_eq!(pick_reusable(&slots, Some(slots[i2].id)), Err(PickError::NoneReady));
        let released = slots[i0].id;
        note_release(&mut slots, released);
        assert_eq!(pick_reusable(&slots, Some(slots[i2].id)).unwrap(), i0);
    }

    #[test]
    fn resize_forbids_stale_reuse() {
        let mut slots = [slot(1, false, false), slot(2, true, false)];
        assert!(!invalidate_on_resize(&mut slots, 64, 32));
        assert_eq!(pick_reusable(&slots, None), Ok(0));
        assert!(invalidate_on_resize(&mut slots, 128, 64));
        assert!(slots.iter().all(|s| !s.complete_handle && s.busy && !s.release_signaled));
        assert_eq!(pick_reusable(&slots, None), Err(PickError::IncompleteHandle));
    }

    #[test]
    fn dedicated_kind_excludes_vkcube_and_steam() {
        assert!(!is_dedicated_host_test_kind(None));
        assert!(!is_dedicated_host_test_kind(Some("vkcube")));
        assert!(!is_dedicated_host_test_kind(Some("steam")));
        assert!(is_dedicated_host_test_kind(Some("ximecho")));
        assert!(is_dedicated_host_test_kind(Some("AHB-direct-test")));
        assert!(is_dedicated_host_test_kind(Some("ahb-gpu-host-test")));
        assert!(is_gpu_host_test_kind(Some("AHB-gpu-host-test")));
        assert!(!is_gpu_host_test_kind(Some("ximecho")));
        assert!(!is_gpu_host_test_kind(Some("vkcube")));
        assert!(!is_gpu_host_test_kind(Some("steam")));
    }

    #[test]
    fn gpu_write_usage_has_no_cpu_write() {
        let u = usage_host_direct_gpu_write();
        assert_eq!(u & CPU_WRITE_MASK, 0);
        assert_eq!(u & CPU_WRITE_OFTEN, 0);
        assert_ne!(u & COMPOSER_OVERLAY, 0);
        assert_ne!(u & GPU_FRAMEBUFFER, 0);
        assert_ne!(u & GPU_SAMPLED_IMAGE, 0);
        assert_ne!(usage_host_direct_cpu_write() & CPU_WRITE_OFTEN, 0);
    }

    #[test]
    fn late_callback_after_generation_bump_is_ignored() {
        assert!(callback_is_current(3, 3));
        assert!(!callback_is_current(3, 4));
    }

    #[test]
    fn totals_are_cumulative_not_a_window() {
        let mut t = PresentTotals::default();
        t.note_attempt();
        t.note_attempt();
        t.note_apply_ok();
        t.note_drop();
        t.note_complete();
        assert_eq!(t.attempt, 2);
        assert_eq!(t.apply_ok, 1);
        assert_eq!(t.drop, 1);
        assert_eq!(t.complete, 1);
        assert_ne!(t.attempt, t.apply_ok);
    }
}
