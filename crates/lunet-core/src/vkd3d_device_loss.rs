//! Stop a PanVK game that keeps submitting work to a lost Vulkan device.
//! A silent game or a static stderr tail alone is never a failure.

use std::collections::VecDeque;

const SAMPLE_MS: u64 = 500;
const MIN_STALL_MS: u64 = 3_000;
const MAX_GAP_MS: u64 = 1_500;
const MIN_SAMPLES: u8 = 3;

pub(crate) struct SubmissionError {
    pid: u32,
    stamp_ms: u64,
    line: String,
}

fn parse_error(line: &str) -> Option<SubmissionError> {
    // Match the timestamped VKD3D-Proton diagnostics, including the exact VkResult.
    // Unstamped lines cannot prove that the same error is still being produced.
    if line.len() > 256 {
        return None;
    }
    let (prefix, message) = line.strip_suffix(", vr -4.")?.split_once(":err:vkd3d-proton:")?;
    if !matches!(
        message,
        "vkd3d_memory_transfer_queue_flush_locked: Failed to submit command buffer"
            | "vkd3d_memory_transfer_queue_wait_semaphore: Failed to wait for timeline semaphore"
            | "vkd3d_wait_for_gpu_timeline_semaphore: Failed to wait for Vulkan timeline semaphore"
            | "dxgi_vk_swap_chain_wait_semaphore: Failed to wait for present semaphore"
            | "dxgi_vk_swap_chain_submit_blit: Failed to submit swapchain blit"
    ) {
        return None;
    }
    let (time, ids) = prefix.split_once(':')?;
    let (pid, tid) = ids.split_once(':')?;
    let pid = u32::from_str_radix(pid, 16).ok()?;
    u32::from_str_radix(tid, 16).ok()?;
    let (seconds, millis) = time.split_once('.')?;
    if millis.len() != 3 {
        return None;
    }
    let stamp_ms = seconds.parse::<u64>().ok()?.checked_mul(1_000)?
        .checked_add(millis.parse().ok()?)?;
    Some(SubmissionError { pid, stamp_ms, line: line.to_owned() })
}

/// Called under the live stderr queue's try-lock. Copy only one bounded diagnostic.
pub(crate) fn latest_error(tail: &VecDeque<String>) -> Option<SubmissionError> {
    tail.iter().rev().take(64).find_map(|line| parse_error(line))
}

#[derive(Default)]
pub(crate) struct DeviceLossWatch {
    // Surface generation, completed presents, guest content commits.
    progress: Option<(u64, u64, u64)>,
    stalled_since_ms: u64,
    sampled_ms: u64,
    last_error: Option<(u32, u64)>,
    last_fresh_ms: u64,
    fresh_samples: u8,
}

pub(crate) struct DeviceLoss {
    pub(crate) stalled_ms: u64,
    pub(crate) line: String,
}

impl DeviceLossWatch {
    /// Session time excludes detached intervals. A new Surface or any rendering
    /// progress invalidates earlier evidence, including progress between polls.
    pub(crate) fn tick(
        &mut self,
        now_ms: u64,
        surface: Option<u64>,
        presented: u64,
        commits: u64,
        read_error: impl FnOnce() -> Option<SubmissionError>,
    ) -> Option<DeviceLoss> {
        let progress = surface.map(|generation| (generation, presented, commits));
        if progress != self.progress || now_ms.saturating_sub(self.sampled_ms) > MAX_GAP_MS {
            *self = Self {
                progress,
                stalled_since_ms: now_ms,
                sampled_ms: now_ms,
                ..Self::default()
            };
            return None;
        }
        if surface.is_none() || now_ms.saturating_sub(self.sampled_ms) < SAMPLE_MS {
            return None;
        }
        self.sampled_ms = now_ms;
        let error = read_error()?;
        if let Some((pid, stamp)) = self.last_error
            && pid == error.pid
        {
            if error.stamp_ms <= stamp {
                return None;
            }
            if now_ms.saturating_sub(self.last_fresh_ms) > MAX_GAP_MS || error.stamp_ms - stamp > MAX_GAP_MS {
                self.fresh_samples = 0;
            }
        } else {
            self.fresh_samples = 0;
        }
        self.last_error = Some((error.pid, error.stamp_ms));
        self.last_fresh_ms = now_ms;
        self.fresh_samples = self.fresh_samples.saturating_add(1);
        let stalled_ms = now_ms.saturating_sub(self.stalled_since_ms);
        (self.fresh_samples >= MIN_SAMPLES && stalled_ms >= MIN_STALL_MS)
            .then_some(DeviceLoss { stalled_ms, line: error.line })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SUBMIT: &str = "189873.793:010c:025c:err:vkd3d-proton:vkd3d_memory_transfer_queue_flush_locked: Failed to submit command buffer, vr -4.";
    const WAIT: &str = "189873.800:010c:024c:err:vkd3d-proton:vkd3d_wait_for_gpu_timeline_semaphore: Failed to wait for Vulkan timeline semaphore, vr -4.";

    fn error_at(ms: u64) -> Option<SubmissionError> {
        parse_error(&SUBMIT.replace("189873.793", &format!("{}.{:03}", 189873 + ms / 1000, ms % 1000)))
    }

    #[test]
    fn requires_a_timestamped_vkd3d_submit_or_wait_with_exact_device_lost_code() {
        let lines = VecDeque::from([SUBMIT.into(), WAIT.into(), "unrelated".into()]);
        let latest = latest_error(&lines).unwrap();
        assert_eq!(latest.line, WAIT);
        assert_eq!(latest.stamp_ms, 189_873_800);
        for other in [
            SUBMIT.replace("vr -4.", "vr -40."),
            SUBMIT.replace("vr -4.", "vr -2."),
            SUBMIT.replace("submit command buffer", "create pipeline"),
            SUBMIT.replace("vkd3d-proton", "other"),
            SUBMIT.replace("189873.793:", ""),
            SUBMIT.replace("189873", "18446744073709551615"),
        ] {
            assert!(parse_error(&other).is_none(), "{other}");
        }
    }

    #[test]
    fn repeated_fresh_errors_stop_a_stalled_game_before_or_after_first_present() {
        for frames in [0, 84] {
            let mut watch = DeviceLossWatch::default();
            for now in (0..3000).step_by(500) {
                assert!(watch.tick(now, Some(1), frames, 7, || error_at(now)).is_none());
            }
            let lost = watch.tick(3000, Some(1), frames, 7, || error_at(3000)).unwrap();
            assert_eq!(lost.stalled_ms, 3000);
            assert!(lost.line.contains("189876.000"));
        }
    }

    #[test]
    fn old_tail_unrelated_new_lines_or_silent_loading_never_terminate_the_game() {
        let mut tail = VecDeque::from([SUBMIT.into(), WAIT.into()]);
        let mut watch = DeviceLossWatch::default();
        let mut samples = 0;
        for now in (0..=60_000).step_by(10) {
            assert!(watch.tick(now, Some(1), 2, 8, || {
                samples += 1;
                if now == 10_000 {
                    tail.push_back("another log entry".into());
                } else if now == 20_000 {
                    tail.clear();
                }
                latest_error(&tail)
            }).is_none());
        }
        assert_eq!(samples, 120);
    }

    #[test]
    fn progress_pause_or_surface_change_discards_previous_evidence() {
        for (surface, frames, commits) in [(Some(1), 2, 1), (Some(1), 1, 2), (Some(2), 1, 1), (None, 1, 1)] {
            let mut watch = DeviceLossWatch::default();
            for now in (0..3000).step_by(500) {
                assert!(watch.tick(now, Some(1), 1, 1, || error_at(now)).is_none());
            }
            assert!(watch.tick(3000, surface, frames, commits, || panic!("unexpected sample")).is_none());
            for now in (3500..6000).step_by(500) {
                assert!(watch.tick(now, surface.or(Some(1)), frames, commits, || error_at(now)).is_none());
            }
        }
    }

    #[test]
    fn isolated_errors_from_different_processes_or_after_long_gaps_do_not_accumulate() {
        let mut watch = DeviceLossWatch::default();
        for now in (0..=12_000).step_by(500) {
            assert!(watch.tick(now, Some(1), 10, 10, || {
                if now <= 6_000 {
                    let mut error = error_at(now)?;
                    error.pid = (now / 500 % 2) as u32;
                    Some(error)
                } else if now % 2_000 == 0 {
                    error_at(now)
                } else {
                    None
                }
            }).is_none());
        }
    }
}
