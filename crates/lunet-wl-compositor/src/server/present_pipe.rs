//! Bounded present-pipeline samples recorded on the present thread.
//!
//! Stage times that this thread does not own stay `None`. The log line never
//! includes framebuffer bytes, guest text, or filesystem paths.

use std::collections::VecDeque;

use lunet_pc_runtime::present_pipeline::{
    FrameSample, PipelineKind, aggregate, classify_kind, format_bounded_line,
};
use lunet_pc_runtime::present_transfer::{FrameSource, transfer_from_why};

use super::pacing::FrameId;
use super::{PresentFrame, PresentOutcome};

const WINDOW: usize = 32;
const EMIT_EVERY: u64 = 30;

pub(super) struct PresentPipe {
    samples: VecDeque<FrameSample>,
    sequence: u64,
}

impl PresentPipe {
    pub(super) fn new() -> Self {
        Self {
            samples: VecDeque::with_capacity(WINDOW),
            sequence: 0,
        }
    }

    pub(super) fn record(
        &mut self,
        id: FrameId,
        frame: &PresentFrame,
        outcome: &PresentOutcome,
        queued: u64,
        copy_convert_us: Option<u64>,
    ) {
        self.sequence = self.sequence.saturating_add(1);
        let source = match frame {
            PresentFrame::Cpu(_) => FrameSource::Shm,
            PresentFrame::Dmabuf { .. } => FrameSource::Dmabuf,
        };
        let (why, present_us, kind, drops) = match outcome {
            PresentOutcome::Shown {
                why, present_us, ..
            } => (*why, Some(*present_us), classify_kind(true, false), queued),
            PresentOutcome::Skipped => ("writer-pending", None, PipelineKind::Throughput, queued + 1),
            PresentOutcome::Detached => ("detached", None, PipelineKind::Detached, queued),
            PresentOutcome::Failed(_) => ("failed", None, PipelineKind::Throughput, queued + 1),
        };
        if self.samples.len() == WINDOW {
            self.samples.pop_front();
        }
        self.samples.push_back(FrameSample {
            frame_id: id,
            sequence: self.sequence,
            guest_commit_us: None,
            x11_damage_us: None,
            compositor_us: None,
            // Production copy_surface duration from the protocol thread (last_copy_us).
            // wall_us stays presenter lock/blit/post so it is not a stage-sum.
            copy_convert_us,
            lock_blit_post_us: present_us,
            wall_us: present_us,
            wait_us: None,
            drops,
            transfer: transfer_from_why(why, source),
            why,
            kind,
        });
    }

    pub(super) fn maybe_line(&mut self) -> Option<String> {
        if self.sequence != 1 && self.sequence % EMIT_EVERY != 0 {
            return None;
        }
        aggregate(self.samples.make_contiguous()).map(|agg| format_bounded_line(&agg))
    }
}

fn emit_line(line: &str) {
    #[cfg(target_os = "android")]
    crate::android::log::info(line);
    #[cfg(not(target_os = "android"))]
    eprintln!("{line}");
}

pub(super) fn emit_if_ready(pipe: &mut PresentPipe) {
    if let Some(line) = pipe.maybe_line() {
        emit_line(&line);
    }
}

#[cfg(test)]
#[path = "present_pipe_tests.rs"]
mod tests;
