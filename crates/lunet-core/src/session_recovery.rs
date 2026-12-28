//! Each Android guest handle owns its recovery state. The handle ID is the
//! generation reported for both live and retired sessions.

use lunet_pc_runtime::session::FailureKind;

pub(crate) struct SessionGeneration(pub(crate) u64);

#[derive(PartialEq, Eq)]
enum RecoverySurface {
    InSession,
    Reenterable,
    PresentationFault,
}

pub(crate) struct SessionRecoveryMachine {
    generation: SessionGeneration,
    surface: RecoverySurface,
}

impl SessionRecoveryMachine {
    pub(crate) fn for_session(generation: SessionGeneration) -> Self {
        Self {
            generation,
            surface: RecoverySurface::InSession,
        }
    }

    /// Preserve the worker's first result when stop or cleanup runs again.
    pub(crate) fn finish_guest(&mut self, failure: Option<FailureKind>) {
        if self.surface == RecoverySurface::InSession {
            self.surface = match failure {
                Some(FailureKind::NoFrame | FailureKind::PresentationLost) => {
                    RecoverySurface::PresentationFault
                }
                _ => RecoverySurface::Reenterable,
            };
        }
    }

    pub(crate) fn status_tokens(&self) -> String {
        let surface = match self.surface {
            RecoverySurface::InSession => "in_session",
            RecoverySurface::Reenterable => "reenterable",
            RecoverySurface::PresentationFault => "presentation_fault",
        };
        format!(
            " recovery_generation={} recovery_surface={surface}",
            self.generation.0
        )
    }
}
