//! GPU tiers that decide which driver/translation components a device may select.

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum GpuTier {
    AdrenoA6xx,
    AdrenoA7xx,
    AdrenoA8xx,
    Mali,
    /// No compatible local driver in the component catalog.
    Other,
}

impl GpuTier {
    pub fn name(self) -> &'static str {
        match self {
            Self::AdrenoA6xx => "adrenoA6xx",
            Self::AdrenoA7xx => "adrenoA7xx",
            Self::AdrenoA8xx => "adrenoA8xx",
            Self::Mali => "mali",
            Self::Other => "other",
        }
    }

    pub const ALL: [GpuTier; 5] = [Self::AdrenoA6xx, Self::AdrenoA7xx, Self::AdrenoA8xx, Self::Mali, Self::Other];

    /// Inverse of [`Self::name`].
    pub fn parse(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|t| t.name() == name)
    }

    /// Catalog eligibility only. The selected driver still needs a successful probe.
    pub fn supports_local_guest(self) -> bool {
        matches!(
            self,
            Self::AdrenoA6xx | Self::AdrenoA7xx | Self::AdrenoA8xx | Self::Mali
        )
    }
}
