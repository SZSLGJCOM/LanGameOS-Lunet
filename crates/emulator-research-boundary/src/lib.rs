//! Shared, non-emulation safety contracts for LanGame research foundations.
//!
//! This crate deliberately owns no guest loader, ISA decoder, renderer, device,
//! filesystem, network transport, or thread runtime. It makes the absence of
//! those authorities explicit until a platform has approved specifications and
//! independently verified implementation gates.

#![forbid(unsafe_code)]

use std::error::Error;
use std::fmt::{self, Display, Formatter};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostCapability {
    Filesystem,
    Network,
    RawSystemCall,
    NativeGuestExecution,
    GraphicsDevice,
    AudioDevice,
}

pub const HOST_CAPABILITIES: [HostCapability; 6] = [
    HostCapability::Filesystem,
    HostCapability::Network,
    HostCapability::RawSystemCall,
    HostCapability::NativeGuestExecution,
    HostCapability::GraphicsDevice,
    HostCapability::AudioDevice,
];

/// Immutable host-authority policy for foundations that cannot safely execute
/// or load untrusted guest content yet.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ZeroCapabilityPolicy;

impl ZeroCapabilityPolicy {
    pub const fn permits(self, _capability: HostCapability) -> bool {
        false
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImageAccessPolicy {
    RejectBeforeParse,
}

/// Immutable research boundary shared by a platform's first Rust foundation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PlatformResearchBoundary {
    platform_id: &'static str,
    display_name: &'static str,
    guest_architecture: &'static str,
    image_access: ImageAccessPolicy,
    requires_sandboxed_worker: bool,
}

impl PlatformResearchBoundary {
    pub const fn reject_before_parse(
        platform_id: &'static str,
        display_name: &'static str,
        guest_architecture: &'static str,
    ) -> Self {
        Self {
            platform_id,
            display_name,
            guest_architecture,
            image_access: ImageAccessPolicy::RejectBeforeParse,
            requires_sandboxed_worker: true,
        }
    }

    pub const fn platform_id(self) -> &'static str {
        self.platform_id
    }

    pub const fn display_name(self) -> &'static str {
        self.display_name
    }

    pub const fn guest_architecture(self) -> &'static str {
        self.guest_architecture
    }

    pub const fn image_access(self) -> ImageAccessPolicy {
        self.image_access
    }

    pub const fn requires_sandboxed_worker(self) -> bool {
        self.requires_sandboxed_worker
    }

    /// Rejects before any guest content is accepted. A loader may only replace this contract
    /// after its public specification, source provenance, sandbox and deterministic tests have
    /// been approved.
    pub const fn reject_before_content_access(self) -> ResearchImageRejection {
        ResearchImageRejection {
            platform_id: self.platform_id,
            message: "guest image probing is unavailable until an approved loader and sandboxed worker exist",
        }
    }

    /// Compatibility entry point for research callers that already possess an image. The bytes
    /// remain deliberately unexamined; new zero-capability APIs should reject before accepting
    /// media bytes instead.
    pub fn reject_unapproved_image(self, _image: &[u8]) -> ResearchImageRejection {
        self.reject_before_content_access()
    }

    pub const fn host_policy(self) -> ZeroCapabilityPolicy {
        ZeroCapabilityPolicy
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResearchImageRejection {
    platform_id: &'static str,
    message: &'static str,
}

impl ResearchImageRejection {
    pub const fn platform_id(&self) -> &'static str {
        self.platform_id
    }

    pub const fn message(&self) -> &'static str {
        self.message
    }
}

impl Display for ResearchImageRejection {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}: {}", self.platform_id, self.message)
    }
}

impl Error for ResearchImageRejection {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zero_capability_policy_denies_every_host_authority() {
        let policy = ZeroCapabilityPolicy;
        for capability in HOST_CAPABILITIES {
            assert!(!policy.permits(capability));
        }
    }

    #[test]
    fn boundary_rejects_before_guest_bytes_are_parsed() {
        let boundary =
            PlatformResearchBoundary::reject_before_parse("test", "Test Research", "test ISA");

        assert_eq!(
            boundary.image_access(),
            ImageAccessPolicy::RejectBeforeParse
        );
        assert!(boundary.requires_sandboxed_worker());
        assert_eq!(
            boundary.reject_unapproved_image(&[0xff; 64]).platform_id(),
            "test"
        );
        assert_eq!(
            boundary.reject_before_content_access().platform_id(),
            "test"
        );
    }
}
