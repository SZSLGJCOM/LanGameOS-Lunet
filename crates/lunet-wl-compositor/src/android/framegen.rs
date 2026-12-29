//! Submit guest frames to the Vulkan worker and coordinate SurfaceFlinger
//! release fences. Read GPU timing samples from completed sync files.

use std::collections::VecDeque;
use std::ptr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

use crate::adaptive_scanout::{self, Sample, Work};
use crate::framegen_policy::{self, FrameGenPacer, display_max_hz};
use crate::session_effects::current_generation;
use crate::sync_file::{FenceStatus, fence_status, read_sync_file_signal_timestamp_ns};

use super::ahb::{AHardwareBuffer, AhbFns};
use super::framegen_vk::VulkanPipeline;
use super::guest_ahb_scanout::{self, SlotOwner};
use super::host_ahb_pool::{RetainedWindow, WindowTarget};
use super::log as present_log;

pub(super) const HISTORY_SLOTS: usize = 3;
pub(super) const SYNTH_SLOTS: usize = 4;
const TARGET_IDLE_TIMEOUT: Duration = Duration::from_secs(2);

fn dup_fence_fd(fd: i32) -> i32 {
    if fd < 0 {
        -1
    } else {
        unsafe { libc::fcntl(fd, libc::F_DUPFD_CLOEXEC, 3) }
    }
}

struct PendingGpuTiming {
    start_fd: i32,
    end_fd: i32,
    enqueued_at: Instant,
}

impl Drop for PendingGpuTiming {
    fn drop(&mut self) {
        if self.start_fd >= 0 {
            unsafe { libc::close(self.start_fd) };
            self.start_fd = -1;
        }
        if self.end_fd >= 0 {
            unsafe { libc::close(self.end_fd) };
            self.end_fd = -1;
        }
    }
}

fn harvest_gpu_timings(queue: &mut VecDeque<PendingGpuTiming>) {
    while let Some(front) = queue.front() {
        if let (Some(t0), Some(t1)) = (
            read_sync_file_signal_timestamp_ns(front.start_fd),
            read_sync_file_signal_timestamp_ns(front.end_fd),
        ) {
            let gpu_us = t1.saturating_sub(t0) / 1_000;
            if (1..=250_000).contains(&gpu_us) {
                framegen_policy::record_gpu_synth_us(gpu_us as u32);
            }
            let _ = queue.pop_front();
        } else if front.enqueued_at.elapsed() > Duration::from_millis(250) {
            let _ = queue.pop_front();
        } else {
            break;
        }
    }
}

#[inline]
fn encode_slot_tag(generation: u32, is_synth: bool, idx: usize) -> u64 {
    ((u64::from(generation.max(1))) << 32) | ((u64::from(is_synth)) << 8) | ((idx as u64) & 0xff)
}

#[inline]
fn decode_slot_tag(tag: u64) -> (u32, bool, usize) {
    let generation = (tag >> 32) as u32;
    let is_synth = ((tag >> 8) & 1) != 0;
    let idx = (tag & 0xff) as usize;
    (generation, is_synth, idx)
}

#[derive(Clone, Copy)]
struct HostSlotSync {
    in_flight: bool,
    release_fd: i32,
}

impl Default for HostSlotSync {
    fn default() -> Self {
        Self {
            in_flight: false,
            release_fd: -1,
        }
    }
}

struct SlotReleaseState {
    generation: u32,
    history: [HostSlotSync; HISTORY_SLOTS],
    synth: [HostSlotSync; SYNTH_SLOTS],
}

impl Default for SlotReleaseState {
    fn default() -> Self {
        Self {
            generation: 0,
            history: [HostSlotSync::default(); HISTORY_SLOTS],
            synth: [HostSlotSync::default(); SYNTH_SLOTS],
        }
    }
}

pub(super) struct HostSlotReleases {
    state: Mutex<SlotReleaseState>,
}

static HOST_SLOT_RELEASES: OnceLock<HostSlotReleases> = OnceLock::new();

pub(super) fn slot_releases() -> &'static HostSlotReleases {
    HOST_SLOT_RELEASES.get_or_init(|| HostSlotReleases {
        state: Mutex::new(SlotReleaseState::default()),
    })
}

impl HostSlotReleases {
    pub(super) fn reset_generation(&self, new_gen: u32) {
        let mut g = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let state = &mut *g;
        for s in state.history.iter_mut().chain(state.synth.iter_mut()) {
            if s.release_fd >= 0 {
                unsafe { libc::close(s.release_fd) };
                s.release_fd = -1;
            }
            s.in_flight = false;
        }
        g.generation = new_gen;
    }

    fn mark_in_flight(&self, generation: u32, is_synth: bool, idx: usize) {
        let mut g = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if g.generation != generation {
            return;
        }
        let slot = if is_synth { g.synth.get_mut(idx) } else { g.history.get_mut(idx) };
        if let Some(s) = slot {
            s.in_flight = true;
        }
    }

    pub(super) fn acquire_for_write(
        &self,
        generation: u32,
        is_synth: bool,
        preferred_idx: usize,
        excluded_idx: Option<usize>,
    ) -> Option<(usize, i32)> {
        let mut g = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if g.generation != generation {
            return None;
        }
        let slots: &mut [HostSlotSync] = if is_synth { &mut g.synth } else { &mut g.history };
        let index = framegen_policy::writable_slot(slots.len(), preferred_idx, excluded_idx, |i| {
            let slot = slots[i];
            !slot.in_flight
                && (slot.release_fd < 0 || fence_status(slot.release_fd) != FenceStatus::Pending)
        })?;
        Some((index, std::mem::replace(&mut slots[index].release_fd, -1)))
    }

    /// A posted buffer waits for SurfaceFlinger, an unsent buffer for its GPU writer.
    pub(super) fn release(&self, tag: u64, release_fd: i32) {
        let (generation, is_synth, idx) = decode_slot_tag(tag);
        let mut g = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let slot = if g.generation != generation {
            None
        } else if is_synth {
            g.synth.get_mut(idx)
        } else {
            g.history.get_mut(idx)
        };
        let obsolete = if let Some(slot) = slot {
            slot.in_flight = false;
            std::mem::replace(&mut slot.release_fd, release_fd)
        } else {
            release_fd
        };
        if obsolete >= 0 {
            unsafe { libc::close(obsolete) };
        }
    }
}

struct IncomingFrame {
    work: Work,
    window: RetainedWindow,
    ahb_fns: AhbFns,
    ahb: *mut AHardwareBuffer,
    width: u32,
    height: u32,
    acquire_fd: i32,
    buffer_id: u32,
    producer_copy: lunet_pc_runtime::host_export_swapchain::FrameCopy,
    transfers: crate::frame_transfer::TransferTracker,
    arrived_at: Instant,
}

unsafe impl Send for IncomingFrame {}

impl IncomingFrame {
    fn record_post(
        &self,
        source: Option<lunet_pc_runtime::host_export_swapchain::FrameCopy>,
        us: u64,
    ) {
        self.transfers.record_host_post(
            source,
            self.window.target.generation,
            (self.width, self.height),
            us,
            crate::server::monotonic_now(),
        );
    }

    fn release_unsubmitted(&mut self) {
        let fd = std::mem::replace(&mut self.acquire_fd, -1);
        guest_ahb_scanout::push_composer_release(self.buffer_id, fd);
    }

    fn present_direct(&mut self) {
        self.present_passthrough(None);
    }

    fn present_passthrough(&mut self, sample: Option<Sample>) {
        let fd = std::mem::replace(&mut self.acquire_fd, -1);
        match unsafe {
            guest_ahb_scanout::present_owned_ahb(
                self.window.target,
                self.ahb,
                self.width,
                self.height,
                fd,
                SlotOwner::Guest(self.buffer_id),
                sample,
            )
        } {
            Ok(_) => {
                self.record_post(Some(self.producer_copy), 0);
            }
            Err(unsent) => guest_ahb_scanout::push_composer_release(self.buffer_id, unsent.acquire_fd),
        }
    }

    fn copy_fallback(&mut self, sample: Sample, reason: &'static str) {
        if let Some(direct) = sample.failed(reason) {
            self.present_passthrough(Some(direct));
        } else {
            self.release_unsubmitted();
        }
    }

    fn copy_for_scanout(&mut self, pipe: &mut VulkanPipeline, sample: Sample) {
        if !sample.current() {
            self.release_unsubmitted();
            return;
        }
        let Some(slot) = pipe.next_history_slot() else {
            self.copy_fallback(sample, "copy_ring_busy");
            return;
        };
        let acquire = dup_fence_fd(self.acquire_fd);
        if self.acquire_fd >= 0 && acquire < 0 {
            if slot.1 >= 0 {
                unsafe { libc::close(slot.1) };
            }
            self.copy_fallback(sample, "acquire_dup");
            return;
        }
        let (idx, fence) = match pipe.ingest_guest_frame(self.ahb, self.buffer_id, acquire, slot) {
            Ok(submission) => submission,
            Err(error) => {
                present_log::warn(&format!("lunet-scanout: copy failed ({error})"));
                self.copy_fallback(sample, "copy_submit");
                return;
            }
        };
        let result = adaptive_scanout::finish_copy(
            fence,
            |copy| {
                let us = self
                    .arrived_at
                    .elapsed()
                    .as_micros()
                    .min(u128::from(u64::MAX)) as u64;
                self.record_post(Some(copy), us);
            },
            dup_fence_fd,
            |fd| guest_ahb_scanout::push_composer_release(self.buffer_id, fd),
            |fd| {
                present_host_ahb(
                    self.window.target,
                    pipe.history_ahb(idx),
                    self.width,
                    self.height,
                    fd,
                    pipe.slot_generation,
                    false,
                    idx,
                    Some(sample),
                )
            },
        );
        if let Err(reason) = result {
            // The game already owns the source again. Never resubmit it here.
            if reason == "copy_fence_dup" {
                // No fd was available to track when this destination is safe
                // again. Retire the slot until the next ring generation.
                slot_releases().mark_in_flight(pipe.slot_generation, false, idx);
            }
            let _ = sample.failed(reason);
        }
    }

    fn post_history(
        &self,
        ahb: *mut AHardwareBuffer,
        fence: i32,
        generation: u32,
        history_idx: usize,
    ) {
        if present_host_ahb(
            self.window.target,
            ahb,
            self.width,
            self.height,
            fence,
            generation,
            false,
            history_idx,
            None,
        ) {
            self.record_post(
                Some(crate::frame_transfer::after_history_blit(
                    self.producer_copy,
                )),
                0,
            );
        }
    }
}

impl Drop for IncomingFrame {
    fn drop(&mut self) {
        if self.acquire_fd >= 0 {
            unsafe { libc::close(self.acquire_fd) };
            self.acquire_fd = -1;
        }
        if !self.ahb.is_null() {
            unsafe { self.ahb_fns.release(self.ahb) };
            self.ahb = ptr::null_mut();
        }
    }
}

struct SharedQueue {
    next: Option<IncomingFrame>,
    prepare_copy: Option<(u32, u32, Sample)>,
    ready_copy: Option<(u32, u32)>,
    reset_requested: bool,
}

struct WorkerHandle {
    queue: Mutex<SharedQueue>,
    cv: Condvar,
}

static WORKER: OnceLock<WorkerHandle> = OnceLock::new();
static WORKER_STARTED: AtomicBool = AtomicBool::new(false);
static STICKY_DISABLED: AtomicBool = AtomicBool::new(false);

fn ensure_worker() -> Option<&'static WorkerHandle> {
    if STICKY_DISABLED.load(Ordering::Acquire) {
        return None;
    }
    let handle = WORKER.get_or_init(|| WorkerHandle {
        queue: Mutex::new(SharedQueue {
            next: None,
            prepare_copy: None,
            ready_copy: None,
            reset_requested: false,
        }),
        cv: Condvar::new(),
    });
    if WORKER_STARTED
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_ok()
    {
        let res = std::thread::Builder::new()
            .name("lunet-fg-vk".into())
            .spawn(move || worker_loop(handle));
        if let Err(e) = res {
            present_log::warn(&format!("lunet-fg: failed to spawn worker thread: {e}"));
            STICKY_DISABLED.store(true, Ordering::Release);
            return None;
        }
    }
    (!STICKY_DISABLED.load(Ordering::Acquire)).then_some(handle)
}

fn present_host_ahb(
    window: WindowTarget,
    ahb: *mut AHardwareBuffer,
    w: u32,
    h: u32,
    fence: i32,
    generation: u32,
    is_synth: bool,
    slot_idx: usize,
    sample: Option<Sample>,
) -> bool {
    let tag = encode_slot_tag(generation, is_synth, slot_idx);
    slot_releases().mark_in_flight(generation, is_synth, slot_idx);
    match unsafe {
        guest_ahb_scanout::present_owned_ahb(
            window, ahb, w, h, fence, SlotOwner::Host { tag, is_synth }, sample,
        )
    } {
        Ok(_) => true,
        Err(unsent) => {
            // SF never took the slot. The GPU must still finish writing before reuse.
            slot_releases().release(tag, unsent.acquire_fd);
            false
        }
    }
}

fn wait_until_or_preempt(handle: &WorkerHandle, deadline: Instant) -> bool {
    let mut g = handle.queue.lock().unwrap_or_else(|e| e.into_inner());
    loop {
        if g.next.is_some() || g.reset_requested {
            return false;
        }
        let now = Instant::now();
        if now >= deadline {
            return true;
        }
        let rem = deadline.saturating_duration_since(now);
        let (ng, res) = handle.cv.wait_timeout(g, rem).unwrap_or_else(|e| e.into_inner());
        g = ng;
        if res.timed_out() {
            return g.next.is_none() && !g.reset_requested;
        }
    }
}

fn disable_worker(handle: &WorkerHandle, error: &str) {
    present_log::warn(&format!("lunet-scanout: Vulkan unavailable ({error}), using direct"));
    STICKY_DISABLED.store(true, Ordering::Release);
    let mut g = handle.queue.lock().unwrap_or_else(|e| e.into_inner());
    let pending = g.prepare_copy.take();
    let next = g.next.take();
    drop(g);
    if let Some((_, _, sample)) = pending {
        let _ = sample.failed("vulkan_unavailable");
    }
    if let Some(mut frame) = next {
        frame.release_unsubmitted();
    }
}

fn worker_loop(handle: &'static WorkerHandle) {
    let mut pipe = match VulkanPipeline::new() {
        Ok(p) => p,
        Err(e) => return disable_worker(handle, &e),
    };

    let epoch = Instant::now();
    let mut pacer = FrameGenPacer::new();
    let mut history_target = None;
    let mut retire_at: Option<Instant> = None;
    let mut ema_submit_us: u32 = 800;
    let mut pending_gpu_timings: VecDeque<PendingGpuTiming> = VecDeque::with_capacity(4);
    let mut last_stats_log_ms: u64 = 0;

    loop {
        harvest_gpu_timings(&mut pending_gpu_timings);
        let mut frame = {
            let mut g = handle.queue.lock().unwrap_or_else(|e| e.into_inner());
            loop {
                // Direct frames can arrive continuously without using any GPU
                // targets. Never retire a prepared copy ring under a queued job.
                let idle = retire_at.is_some_and(|at| at <= Instant::now())
                    && (g.ready_copy.is_none() || g.next.is_none());
                if g.reset_requested || idle {
                    if g.reset_requested {
                        pacer.reset();
                        history_target = None;
                    }
                    g.reset_requested = false;
                    g.ready_copy = None;
                    retire_at = None;
                    drop(g);
                    pipe.reset_temporal_state();
                    pending_gpu_timings.clear();
                    g = handle.queue.lock().unwrap_or_else(|e| e.into_inner());
                    continue;
                }
                if let Some(f) = g.next.take() {
                    break f;
                }
                if let Some((width, height, sample)) = g.prepare_copy {
                    // Keep the socket on the normal direct path while creating
                    // Vulkan resources. Never retain an input frame for warmup.
                    drop(g);
                    pacer.reset();
                    pending_gpu_timings.clear();
                    let ready = sample.current() && match pipe.prepare_copy(width, height) {
                        Ok(()) => true,
                        Err(error) => {
                            present_log::warn(&format!("lunet-scanout: copy ring unavailable ({error})"));
                            let _ = sample.failed("copy_ring_alloc");
                            false
                        }
                    };
                    if ready {
                        retire_at = Some(Instant::now() + TARGET_IDLE_TIMEOUT);
                    }
                    g = handle.queue.lock().unwrap_or_else(|e| e.into_inner());
                    if g.prepare_copy == Some((width, height, sample)) {
                        g.prepare_copy = None;
                        g.ready_copy = ready.then_some((width, height));
                    }
                    continue;
                }
                if let Some(at) = retire_at {
                    g = handle.cv.wait_timeout(g, at.saturating_duration_since(Instant::now()))
                        .unwrap_or_else(|e| e.into_inner()).0;
                } else {
                    g = handle.cv.wait(g).unwrap_or_else(|e| e.into_inner());
                }
            }
        };

        if let Work::Copy(sample) = frame.work {
            frame.copy_for_scanout(&mut pipe, sample);
            retire_at = Some(Instant::now() + TARGET_IDLE_TIMEOUT);
            continue;
        }
        let target = (frame.window.target, frame.width, frame.height);
        if history_target
            .replace(target)
            .is_some_and(|old| old != target)
        {
            // The same image extent can survive a Surface replacement.
            pipe.invalidate_history();
            pacer.reset();
            pending_gpu_timings.clear();
        }
        let mode = current_generation();
        if !mode.is_enabled() {
            frame.release_unsubmitted();
            continue;
        }
        let now_us = frame
            .arrived_at
            .saturating_duration_since(epoch)
            .as_micros() as u64;
        let now_ms = now_us / 1_000;
        let panel = display_max_hz();
        let prev_gpu_cut = pipe.poll_completed_scene_cut();
        let last_gpu_us = framegen_policy::snapshot_stats().gpu_synth_us;
        let plan = pacer.on_real_frame(now_us, mode, panel, prev_gpu_cut, last_gpu_us);
        let base_fps = pacer.ema_base_fps();

        // Decide before allocating or copying full-screen images. On returning
        // to synthesis, the first ingested image seeds a new pair.
        if !pacer.needs_history(panel) {
            pipe.invalidate_history();
            frame.present_direct();
            framegen_policy::publish_stats(mode, base_fps, base_fps, 0, 0, prev_gpu_cut, now_ms);
            continue;
        }
        if let Err(error) = pipe.prepare_interpolation() {
            frame.present_direct();
            return disable_worker(handle, &error);
        }
        retire_at = Some(Instant::now() + TARGET_IDLE_TIMEOUT);
        if let Err(error) = pipe.ensure_targets(frame.width, frame.height) {
            present_log::warn(&format!(
                "lunet-fg: target alloc failed ({error}); passthrough"
            ));
            pipe.invalidate_history();
            pacer.reset();
            frame.present_direct();
            continue;
        }

        let Some(slot) = pipe.next_history_slot() else {
            // A slow compositor still owns the buffers. Keep the guest acquire fence intact
            // and present directly instead of overwriting the previous scanout or stalling.
            pipe.invalidate_history();
            pacer.reset();
            frame.present_direct();
            framegen_policy::publish_stats(mode, 0.0, 0.0, ema_submit_us, 0, false, now_ms);
            continue;
        };
        // Retain the producer's acquire fence for a direct present if Vulkan import fails.
        let acquire_fd = dup_fence_fd(frame.acquire_fd);
        if frame.acquire_fd >= 0 && acquire_fd < 0 {
            if slot.1 >= 0 {
                unsafe { libc::close(slot.1) };
            }
            pipe.invalidate_history();
            pacer.reset();
            frame.present_direct();
            continue;
        }
        let (curr_idx, copy_fence) =
            match pipe.ingest_guest_frame(frame.ahb, frame.buffer_id, acquire_fd, slot) {
                Ok(v) => v,
                Err(e) => {
                    present_log::warn(&format!("lunet-fg: ingest failed ({e})"));
                    pipe.invalidate_history();
                    pacer.reset();
                    frame.present_direct();
                    continue;
                }
            };

        let copy_fence_for_present = dup_fence_fd(copy_fence);
        if copy_fence >= 0 && copy_fence_for_present < 0 {
            // Return the original copy completion to the guest. No ready fence is available
            // for SurfaceFlinger, so do not display the in-progress history slot.
            guest_ahb_scanout::push_composer_release(frame.buffer_id, copy_fence);
            slot_releases().mark_in_flight(pipe.slot_generation, false, curr_idx);
            pipe.invalidate_history();
            pacer.reset();
            continue;
        }
        let copy_fence_for_compute = if plan.active && pipe.prev_history_idx.is_some() {
            dup_fence_fd(copy_fence)
        } else {
            -1
        };
        let copy_fence_for_timing = if copy_fence_for_compute >= 0 {
            dup_fence_fd(copy_fence)
        } else {
            -1
        };
        guest_ahb_scanout::push_composer_release(frame.buffer_id, copy_fence);

        let prev_idx = pipe.prev_history_idx;

        if !plan.active || prev_idx.is_none() || !current_generation().is_enabled() {
            if copy_fence_for_compute >= 0 {
                unsafe { libc::close(copy_fence_for_compute) };
            }
            if copy_fence_for_timing >= 0 {
                unsafe { libc::close(copy_fence_for_timing) };
            }
            let curr_ahb = pipe.history_ahb(curr_idx);
            frame.post_history(curr_ahb, copy_fence_for_present, pipe.slot_generation, curr_idx);
            pipe.prev_history_idx = Some(curr_idx);
            framegen_policy::publish_stats(
                mode,
                base_fps,
                base_fps,
                ema_submit_us,
                0,
                prev_gpu_cut,
                now_ms,
            );
            continue;
        }

        let prev_idx = prev_idx.unwrap();
        let t_submit_start = Instant::now();
        let mut synth_emitted = 0u64;
        let mut flow_ready_fd = -1i32;

        let deadline0 = frame.arrived_at + Duration::from_micros(plan.synth_deadlines_us[0]);
        if Instant::now() > deadline0 || !wait_until_or_preempt(handle, Instant::now()) {
            if copy_fence_for_compute >= 0 {
                unsafe { libc::close(copy_fence_for_compute) };
            }
            if copy_fence_for_timing >= 0 {
                unsafe { libc::close(copy_fence_for_timing) };
            }
            framegen_policy::record_dropped_late_synth(plan.synth_count as u64);
        } else {
            match pipe.compute_flow_and_first_synth(
                prev_idx,
                curr_idx,
                plan.synth_alphas[0],
                copy_fence_for_compute,
            ) {
                Ok((synth_slot, synth_ahb, synth_fence)) => {
                    let submit_us = t_submit_start.elapsed().as_micros().min(u32::MAX as u128) as u32;
                    ema_submit_us = (ema_submit_us * 3 + submit_us) / 4;
                    if copy_fence_for_timing >= 0 && synth_fence >= 0 {
                        let end_fd = dup_fence_fd(synth_fence);
                        if end_fd >= 0 {
                            if pending_gpu_timings.len() >= 4 {
                                let _ = pending_gpu_timings.pop_front();
                            }
                            pending_gpu_timings.push_back(PendingGpuTiming {
                                start_fd: copy_fence_for_timing,
                                end_fd,
                                enqueued_at: Instant::now(),
                            });
                        } else {
                            unsafe { libc::close(copy_fence_for_timing) };
                        }
                    } else if copy_fence_for_timing >= 0 {
                        unsafe { libc::close(copy_fence_for_timing) };
                    }
                    if plan.synth_count > 1 && synth_fence >= 0 {
                        flow_ready_fd = dup_fence_fd(synth_fence);
                    }
                    if Instant::now() > deadline0 || !wait_until_or_preempt(handle, Instant::now()) {
                        slot_releases().release(encode_slot_tag(pipe.slot_generation, true, synth_slot), synth_fence);
                        framegen_policy::record_dropped_late_synth(plan.synth_count as u64);
                    } else if present_host_ahb(
                        frame.window.target,
                        synth_ahb,
                        frame.width,
                        frame.height,
                        synth_fence,
                        pipe.slot_generation,
                        true,
                        synth_slot,
                        None,
                    ) {
                        frame.record_post(None, u64::from(ema_submit_us));
                        synth_emitted += 1;
                    }
                }
                Err(e) => {
                    if copy_fence_for_timing >= 0 {
                        unsafe { libc::close(copy_fence_for_timing) };
                    }
                    present_log::warn(&format!("lunet-fg: compute_flow_and_first_synth failed: {e}"));
                }
            }
        }

        for s in 1..plan.synth_count {
            // No extra slot may sample flow left over from an earlier, failed or skipped pass.
            if synth_emitted != s as u64 {
                break;
            }
            let target_at = frame.arrived_at + Duration::from_micros(plan.synth_delays_us[s]);
            if !wait_until_or_preempt(handle, target_at) {
                framegen_policy::record_dropped_late_synth((plan.synth_count - s) as u64);
                break;
            }
            let deadline = frame.arrived_at + Duration::from_micros(plan.synth_deadlines_us[s]);
            if Instant::now() > deadline {
                framegen_policy::record_dropped_late_synth((plan.synth_count - s) as u64);
                break;
            }
            let wait_fd = dup_fence_fd(flow_ready_fd);
            match pipe.synthesize_extra_frame(prev_idx, curr_idx, plan.synth_alphas[s], wait_fd) {
                Ok((synth_slot, synth_ahb, synth_fence)) => {
                    if Instant::now() > deadline || !wait_until_or_preempt(handle, Instant::now()) {
                        slot_releases().release(encode_slot_tag(pipe.slot_generation, true, synth_slot), synth_fence);
                        framegen_policy::record_dropped_late_synth((plan.synth_count - s) as u64);
                        break;
                    }
                    if present_host_ahb(
                        frame.window.target,
                        synth_ahb,
                        frame.width,
                        frame.height,
                        synth_fence,
                        pipe.slot_generation,
                        true,
                        synth_slot,
                        None,
                    ) {
                        frame.record_post(None, u64::from(ema_submit_us));
                        synth_emitted += 1;
                    }
                }
                Err(e) => {
                    present_log::warn(&format!("lunet-fg: synthesize_extra_frame failed: {e}"));
                    break;
                }
            }
        }
        if flow_ready_fd >= 0 {
            unsafe { libc::close(flow_ready_fd) };
        }

        let real_at = frame.arrived_at + Duration::from_micros(plan.real_delay_after(synth_emitted as usize));
        if !wait_until_or_preempt(handle, real_at)
            && handle.queue.lock().unwrap_or_else(|e| e.into_inner()).reset_requested
        {
            slot_releases().release(encode_slot_tag(pipe.slot_generation, false, curr_idx), copy_fence_for_present);
            continue;
        }
        let curr_ahb = pipe.history_ahb(curr_idx);
        frame.post_history(curr_ahb, copy_fence_for_present, pipe.slot_generation, curr_idx);
        pipe.prev_history_idx = Some(curr_idx);

        let eff_mult = 1.0 + (synth_emitted as f32);
        let pub_ms = Instant::now().saturating_duration_since(epoch).as_millis() as u64;
        framegen_policy::publish_stats(
            mode,
            base_fps,
            (base_fps * eff_mult).min(display_max_hz() as f32),
            ema_submit_us,
            synth_emitted,
            prev_gpu_cut,
            pub_ms,
        );
        if pub_ms.saturating_sub(last_stats_log_ms) >= 1_000 {
            last_stats_log_ms = pub_ms;
            let snap = framegen_policy::snapshot_stats();
            present_log::info(&format!(
                "lunet-fg: stats mode={} active={} base_fps={:.1} real_fps={:.1} synth_fps={:.1} gpu_synth_us={} submit_us={} synth_total={} late_drops={} cuts={}",
                mode.label(),
                snap.active,
                base_fps,
                snap.presented_real_fps(),
                snap.presented_synth_fps(),
                snap.gpu_synth_us,
                snap.synth_us,
                snap.generated_frames,
                snap.dropped_late_synth,
                snap.scene_cuts,
            ));
        }
    }
}

/// Enqueue interpolation or a measured copy. On refusal, ownership of the
/// acquire fence stays with the caller for immediate direct presentation.
pub(super) unsafe fn try_submit_guest_frame(
    window: &RetainedWindow,
    ahb_fns: AhbFns,
    ahb: *mut AHardwareBuffer,
    width: u32,
    height: u32,
    acquire_fd: i32,
    buffer_id: u32,
    producer_copy: lunet_pc_runtime::host_export_swapchain::FrameCopy,
    transfers: &crate::frame_transfer::TransferTracker,
    work: Work,
) -> Result<(), i32> {
    if ahb.is_null() || width < 64 || height < 64 {
        return Err(acquire_fd);
    }
    let Some(handle) = ensure_worker() else {
        if let Work::Copy(sample) = work {
            let _ = sample.failed("vulkan_unavailable");
        }
        return Err(acquire_fd);
    };

    let mut g = handle.queue.lock().unwrap_or_else(|e| e.into_inner());
    if STICKY_DISABLED.load(Ordering::Acquire)
        || matches!(work, Work::Interpolate) && !current_generation().is_enabled()
        || matches!(work, Work::Copy(sample) if !sample.current())
    {
        return Err(acquire_fd);
    }
    match work {
        Work::Interpolate => {
            g.prepare_copy = None;
            g.ready_copy = None;
        }
        Work::Copy(sample) if g.ready_copy != Some((width, height)) => {
            if g.prepare_copy.is_none() {
                g.prepare_copy = Some((width, height, sample));
                handle.cv.notify_one();
            }
            return Err(acquire_fd);
        }
        Work::Copy(sample) if g.next.is_some() => {
            // Don't drop a source frame to mask backpressure during an A/B
            // comparison. Invalidate queued copies before posting directly.
            let _ = sample.failed("copy_worker_busy");
            return Err(acquire_fd);
        }
        Work::Copy(_) => {}
    }
    unsafe {
        ahb_fns.acquire(ahb);
    }
    let incoming = IncomingFrame {
        work,
        window: window.clone(),
        ahb_fns,
        ahb,
        width,
        height,
        acquire_fd,
        buffer_id,
        producer_copy,
        transfers: transfers.clone(),
        arrived_at: Instant::now(),
    };

    let displaced = g.next.replace(incoming);
    drop(g);
    handle.cv.notify_one();
    if let Some(mut frame) = displaced {
        frame.release_unsubmitted();
    }
    Ok(())
}

/// Drop pending work and release targets on the Vulkan worker.
pub(crate) fn retire_targets() {
    if let Some(handle) = WORKER.get() {
        let mut g = handle.queue.lock().unwrap_or_else(|e| e.into_inner());
        g.prepare_copy = None;
        g.ready_copy = None;
        g.reset_requested = true;
        let displaced = g.next.take();
        drop(g);
        handle.cv.notify_one();
        if let Some(mut frame) = displaced {
            frame.release_unsubmitted();
        }
    }
}

pub fn reset_session() {
    adaptive_scanout::reset();
    retire_targets();
    framegen_policy::reset_stats();
}

pub fn is_available() -> bool {
    !STICKY_DISABLED.load(Ordering::Acquire)
}

pub fn is_routing_active() -> bool {
    current_generation().is_enabled() && is_available()
}

#[cfg(test)]
#[test]
fn unsent_host_slots_keep_their_gpu_fence_until_the_write_finishes() {
    use std::io::{Read, Write};
    use std::os::fd::{FromRawFd, IntoRawFd};
    use std::os::unix::net::UnixStream;

    let slots = HostSlotReleases { state: Mutex::new(SlotReleaseState::default()) };
    slots.reset_generation(7);
    for (is_synth, count) in [(false, HISTORY_SLOTS), (true, SYNTH_SLOTS)] {
        for i in 0..count {
            slots.mark_in_flight(7, is_synth, i);
        }
        let (mut writer, fence) = UnixStream::pair().unwrap();
        let fd = fence.into_raw_fd();
        slots.release(encode_slot_tag(7, is_synth, 1), fd);
        assert_eq!(slots.acquire_for_write(7, is_synth, 0, None), None);
        writer.write_all(&[1]).unwrap();
        let (idx, ready) = slots.acquire_for_write(7, is_synth, 0, None).unwrap();
        assert_eq!((idx, ready), (1, fd));
        let mut returned = unsafe { UnixStream::from_raw_fd(ready) };
        returned.read_exact(&mut [0]).unwrap();
        assert_eq!(slots.acquire_for_write(7, is_synth, idx, None), Some((idx, -1)));
    }
}
