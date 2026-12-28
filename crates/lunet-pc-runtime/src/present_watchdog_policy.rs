//! Local presentation budgets. Steam updater progress is tracked by session::steam_watch_step.

use crate::session::PresentWatchdog;

pub const CONTENT_STALL_MS: u64 = 5_000;
pub const STEAM_USABLE_PRESENT_MS: u64 = 180_000;
pub const D3D11_FIRST_FRAME_MS: u64 = 300_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LocalSessionClass {
    Vkcube,
    D3d11OrWine,
    Steam,
    StartupOnly { first_frame_ms: u64 },
}

impl LocalSessionClass {
    pub fn first_frame_ms(self) -> u64 {
        match self {
            Self::Vkcube => CONTENT_STALL_MS,
            Self::D3d11OrWine => D3D11_FIRST_FRAME_MS,
            Self::Steam => STEAM_USABLE_PRESENT_MS,
            Self::StartupOnly { first_frame_ms } => first_frame_ms,
        }
    }

    /// Only the continuously redrawing probe can treat silence as a lost presentation.
    /// Games, launchers and the desktop may legitimately keep the same buffer.
    pub fn stall_watchdog(self) -> Option<PresentWatchdog> {
        matches!(self, Self::Vkcube).then(|| PresentWatchdog::new(CONTENT_STALL_MS))
    }
}
