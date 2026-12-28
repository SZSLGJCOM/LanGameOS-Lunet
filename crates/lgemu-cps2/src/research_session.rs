//! Development-only CPS-2 research session driver.
//!
//! This boundary consumes an already prepared crate-owned research lease and
//! explicit caller-supplied QSound firmware. It performs no path I/O, firmware
//! discovery, product-board registration, runtime integration, persistence, or
//! room setup.

use crate::{
    CPS2_EXECUTION_PROBE_HEIGHT, CPS2_EXECUTION_PROBE_RGBA_BYTES, CPS2_EXECUTION_PROBE_WIDTH,
    CPS2_QSOUND_MAX_SAMPLE_FRAMES_PER_VIDEO_FRAME, Cps2ExecutionProbeInput,
    Cps2MainAudioExecutionProbe, Cps2MainAudioExecutionProbeSummary, Cps2QSoundDspFirmware,
    Cps2QSoundStereoSample, Cps2ResearchExecutionLease, Cps2ResearchManifestError,
};
use std::error::Error;
use std::fmt::{self, Display, Formatter};

pub const CPS2_RESEARCH_SESSION_DRIVER_CONTRACT_ID: &str =
    "langameos.cps2.research-session-driver.v3";
pub const CPS2_RESEARCH_SESSION_PUBLICATION_LABEL: &str = "CPS-2 development-only source-bound RGBA and caller-firmware QSound research publication; not a product launch or playability claim";

/// Availability of one development-session capability.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Cps2ResearchSessionCapabilityStatus {
    /// Available only inside this bounded research session.
    ResearchOnly,
    /// Deliberately absent rather than reported as a successful no-op.
    Unsupported,
    /// Explicitly denied because it belongs to the product launch boundary.
    ProductDenied,
}

/// Fixed capability policy for the development-only session.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Cps2ResearchSessionCapabilities {
    pub frame_step: Cps2ResearchSessionCapabilityStatus,
    pub rgba_framebuffer: Cps2ResearchSessionCapabilityStatus,
    pub qsound_stereo: Cps2ResearchSessionCapabilityStatus,
    pub save_state: Cps2ResearchSessionCapabilityStatus,
    pub load_state: Cps2ResearchSessionCapabilityStatus,
    pub rollback: Cps2ResearchSessionCapabilityStatus,
    pub room: Cps2ResearchSessionCapabilityStatus,
    pub product_launch: Cps2ResearchSessionCapabilityStatus,
}

pub const CPS2_RESEARCH_SESSION_CAPABILITIES: Cps2ResearchSessionCapabilities =
    Cps2ResearchSessionCapabilities {
        frame_step: Cps2ResearchSessionCapabilityStatus::ResearchOnly,
        rgba_framebuffer: Cps2ResearchSessionCapabilityStatus::ResearchOnly,
        qsound_stereo: Cps2ResearchSessionCapabilityStatus::ResearchOnly,
        save_state: Cps2ResearchSessionCapabilityStatus::Unsupported,
        load_state: Cps2ResearchSessionCapabilityStatus::Unsupported,
        rollback: Cps2ResearchSessionCapabilityStatus::Unsupported,
        room: Cps2ResearchSessionCapabilityStatus::Unsupported,
        product_launch: Cps2ResearchSessionCapabilityStatus::ProductDenied,
    };

/// Observable lifecycle of the development-only session.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Cps2ResearchSessionStatus {
    Prepared,
    FramePublished {
        frame: u64,
        qsound_sample_frames: usize,
    },
    TerminalFault,
}

/// Summary returned only after video and audio have been published together.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Cps2ResearchSessionFrameSummary {
    pub frame: u64,
    pub qsound_sample_frames: usize,
    pub execution: Cps2MainAudioExecutionProbeSummary,
}

/// Borrowed view of the most recent complete research frame.
#[derive(Clone, Copy)]
pub struct Cps2ResearchSessionPublishedFrame<'a> {
    pub frame: u64,
    pub label: &'static str,
    pub width: usize,
    pub height: usize,
    pub rgba: &'a [u8],
    pub qsound_stereo: &'a [Cps2QSoundStereoSample],
}

impl fmt::Debug for Cps2ResearchSessionPublishedFrame<'_> {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Cps2ResearchSessionPublishedFrame")
            .field("frame", &self.frame)
            .field("label", &self.label)
            .field("width", &self.width)
            .field("height", &self.height)
            .field("rgba_bytes", &self.rgba.len())
            .field("qsound_sample_frames", &self.qsound_stereo.len())
            .finish()
    }
}

#[derive(Debug)]
pub enum Cps2ResearchSessionError {
    ProbeConstruction(Cps2ResearchManifestError),
    FrameExecution(String),
    TerminalFault(String),
}

impl Display for Cps2ResearchSessionError {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> fmt::Result {
        match self {
            Self::ProbeConstruction(error) => {
                write!(
                    formatter,
                    "CPS-2 development session construction failed: {error}"
                )
            }
            Self::FrameExecution(reason) => {
                write!(
                    formatter,
                    "CPS-2 development session frame failed: {reason}"
                )
            }
            Self::TerminalFault(reason) => {
                write!(
                    formatter,
                    "CPS-2 development session is terminally faulted: {reason}"
                )
            }
        }
    }
}

impl Error for Cps2ResearchSessionError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::ProbeConstruction(error) => Some(error),
            Self::FrameExecution(_) | Self::TerminalFault(_) => None,
        }
    }
}

/// Owns one strictly isolated CPS-2 development session.
///
/// The constructor consumes a lease that can only originate from a crate-owned
/// research manifest. There is no constructor from board media, filesystem
/// paths, product IDs, or runtime descriptors.
pub struct Cps2ResearchSessionDriver {
    manifest_id: String,
    selected_set_id: String,
    probe: Cps2MainAudioExecutionProbe,
    qsound_scratch: [Cps2QSoundStereoSample; CPS2_QSOUND_MAX_SAMPLE_FRAMES_PER_VIDEO_FRAME],
    published_rgba: Vec<u8>,
    published_qsound: [Cps2QSoundStereoSample; CPS2_QSOUND_MAX_SAMPLE_FRAMES_PER_VIDEO_FRAME],
    published_qsound_frames: usize,
    published_frame: Option<u64>,
    fault_reason: Option<String>,
}

impl fmt::Debug for Cps2ResearchSessionDriver {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Cps2ResearchSessionDriver")
            .field("contract_id", &CPS2_RESEARCH_SESSION_DRIVER_CONTRACT_ID)
            .field("manifest_id", &self.manifest_id)
            .field("selected_set_id", &self.selected_set_id)
            .field("status", &self.status())
            .finish_non_exhaustive()
    }
}

impl Cps2ResearchSessionDriver {
    pub fn new(
        lease: Cps2ResearchExecutionLease,
        firmware: Cps2QSoundDspFirmware,
    ) -> Result<Self, Cps2ResearchSessionError> {
        let manifest_id = lease.manifest_id().to_owned();
        let selected_set_id = lease.selected_set_id().to_owned();
        let probe = lease
            .open_main_audio_probe_with_qsound_firmware(firmware)
            .map_err(Cps2ResearchSessionError::ProbeConstruction)?;

        Ok(Self {
            manifest_id,
            selected_set_id,
            probe,
            qsound_scratch: [[0; 2]; CPS2_QSOUND_MAX_SAMPLE_FRAMES_PER_VIDEO_FRAME],
            published_rgba: vec![0; CPS2_EXECUTION_PROBE_RGBA_BYTES],
            published_qsound: [[0; 2]; CPS2_QSOUND_MAX_SAMPLE_FRAMES_PER_VIDEO_FRAME],
            published_qsound_frames: 0,
            published_frame: None,
            fault_reason: None,
        })
    }

    pub const fn capabilities(&self) -> Cps2ResearchSessionCapabilities {
        CPS2_RESEARCH_SESSION_CAPABILITIES
    }

    pub fn manifest_id(&self) -> &str {
        &self.manifest_id
    }

    pub fn selected_set_id(&self) -> &str {
        &self.selected_set_id
    }

    pub fn status(&self) -> Cps2ResearchSessionStatus {
        if self.fault_reason.is_some() {
            Cps2ResearchSessionStatus::TerminalFault
        } else if let Some(frame) = self.published_frame {
            Cps2ResearchSessionStatus::FramePublished {
                frame,
                qsound_sample_frames: self.published_qsound_frames,
            }
        } else {
            Cps2ResearchSessionStatus::Prepared
        }
    }

    pub fn fault_reason(&self) -> Option<&str> {
        self.fault_reason.as_deref()
    }

    pub fn published_frame(&self) -> Option<Cps2ResearchSessionPublishedFrame<'_>> {
        self.published_frame
            .map(|frame| Cps2ResearchSessionPublishedFrame {
                frame,
                label: CPS2_RESEARCH_SESSION_PUBLICATION_LABEL,
                width: CPS2_EXECUTION_PROBE_WIDTH,
                height: CPS2_EXECUTION_PROBE_HEIGHT,
                rgba: &self.published_rgba,
                qsound_stereo: &self.published_qsound[..self.published_qsound_frames],
            })
    }

    /// Advances one CPS-2 research frame and publishes its framebuffer and exact
    /// QSound slice as one transaction.
    pub fn run_frame(
        &mut self,
        input: Cps2ExecutionProbeInput,
    ) -> Result<Cps2ResearchSessionFrameSummary, Cps2ResearchSessionError> {
        if let Some(reason) = self.fault_reason() {
            return Err(Cps2ResearchSessionError::TerminalFault(reason.to_owned()));
        }

        let plan = self
            .probe
            .next_qsound_frame_plan()
            .map_err(|reason| self.record_fault(reason))?;
        let execution = self
            .probe
            .run_frame_with_qsound_output(input, &mut self.qsound_scratch[..plan.sample_frames])
            .map_err(|reason| self.record_fault(reason))?;

        let output = self.probe.main_cpu().output();
        if output.width != CPS2_EXECUTION_PROBE_WIDTH
            || output.height != CPS2_EXECUTION_PROBE_HEIGHT
            || output.rgba.len() != CPS2_EXECUTION_PROBE_RGBA_BYTES
        {
            return Err(self.record_fault(format!(
                "CPS-2 research output contract changed to {}x{} with {} RGBA bytes",
                output.width,
                output.height,
                output.rgba.len()
            )));
        }

        self.published_rgba.copy_from_slice(output.rgba);
        self.published_qsound[..plan.sample_frames]
            .copy_from_slice(&self.qsound_scratch[..plan.sample_frames]);
        self.published_qsound_frames = plan.sample_frames;
        self.published_frame = Some(execution.frame);

        Ok(Cps2ResearchSessionFrameSummary {
            frame: execution.frame,
            qsound_sample_frames: plan.sample_frames,
            execution,
        })
    }

    fn record_fault(&mut self, reason: String) -> Cps2ResearchSessionError {
        self.fault_reason = Some(reason.clone());
        Cps2ResearchSessionError::FrameExecution(reason)
    }
}

#[cfg(test)]
mod tests;
