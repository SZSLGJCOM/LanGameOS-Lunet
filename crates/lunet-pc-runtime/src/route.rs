//! Choose local play or PC streaming for one launch.

use crate::backend::GpuBackend;
use crate::gpu::LocalSupport;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UserPreference {
    Auto,
    PreferLocal,
    PreferStream,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RouteInput {
    pub local_support: LocalSupport,
    /// Required components are installed and verified.
    pub local_ready: bool,
    /// A paired PC host is reachable and can run this title.
    pub stream_available: bool,
    /// The title is known to fail or be too heavy locally (compat database).
    pub local_known_bad: bool,
    pub preference: UserPreference,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RouteDecision {
    Local,
    Stream,
    Unavailable(UnavailableReason),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnavailableReason {
    /// Local could work after installing components, and no PC host.
    NeedsComponents,
    NoRoute,
}

/// With no probe result, only a tested driver may run locally.
pub fn decide(input: &RouteInput) -> RouteDecision {
    decide_with_backend(input, None)
}

/// Use the backend selected by the live probe. An unregistered GPU model alone
/// cannot qualify, even when the player explicitly prefers local play.
pub fn decide_with_backend(input: &RouteInput, backend: Option<GpuBackend>) -> RouteDecision {
    let driver_ready = match input.local_support {
        LocalSupport::Tested => true,
        LocalSupport::Untested => backend.is_some(),
        LocalSupport::Unsupported => false,
    };
    let local_possible = driver_ready && !input.local_known_bad;
    let local_now = local_possible && input.local_ready;
    if local_now && (!input.stream_available || input.preference != UserPreference::PreferStream) {
        RouteDecision::Local
    } else if input.stream_available {
        RouteDecision::Stream
    } else if local_possible {
        RouteDecision::Unavailable(UnavailableReason::NeedsComponents)
    } else {
        RouteDecision::Unavailable(UnavailableReason::NoRoute)
    }
}

/// Only a paired host with a mapping for this title can resume a failed launch.
pub fn after_local_failure(stream_available: bool) -> RouteDecision {
    if stream_available {
        RouteDecision::Stream
    } else {
        RouteDecision::Unavailable(UnavailableReason::NoRoute)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base() -> RouteInput {
        RouteInput {
            local_support: LocalSupport::Tested,
            local_ready: true,
            stream_available: true,
            local_known_bad: false,
            preference: UserPreference::Auto,
        }
    }

    #[test]
    fn tested_gpu_runs_locally_on_auto() {
        assert_eq!(decide(&base()), RouteDecision::Local);
    }

    #[test]
    fn all_probed_backends_share_the_same_launch_policy() {
        for (backend, support) in [
            (GpuBackend::TurnipA8xx, LocalSupport::Untested),
            (GpuBackend::TurnipA7xx, LocalSupport::Untested),
            (GpuBackend::TurnipA6xx, LocalSupport::Untested),
            (GpuBackend::PanVk { d3d12_limited: true }, LocalSupport::Tested),
            (GpuBackend::PanVk { d3d12_limited: false }, LocalSupport::Tested),
            (GpuBackend::VendorBridge, LocalSupport::Untested),
        ] {
            let mut input = RouteInput { local_support: support, ..base() };
            let route = |input: &RouteInput| decide_with_backend(input, Some(backend));
            assert_eq!(route(&input), RouteDecision::Local, "{backend:?}");
            input.preference = UserPreference::PreferStream;
            assert_eq!(route(&input), RouteDecision::Stream);
            input.preference = UserPreference::Auto;
            input.stream_available = false;
            assert_eq!(route(&input), RouteDecision::Local, "{backend:?}");
            input.local_ready = false;
            assert_eq!(route(&input), RouteDecision::Unavailable(UnavailableReason::NeedsComponents));
            input.local_ready = true;
            input.local_known_bad = true;
            assert_eq!(route(&input), RouteDecision::Unavailable(UnavailableReason::NoRoute));
        }
    }

    #[test]
    fn missing_backend_or_failed_checks_cannot_be_overridden_by_preference() {
        let mut input = RouteInput {
            local_support: LocalSupport::Untested,
            stream_available: false,
            ..base()
        };
        let none = RouteDecision::Unavailable(UnavailableReason::NoRoute);
        let bridge = Some(GpuBackend::VendorBridge);
        assert_eq!(decide(&input), none);
        input.preference = UserPreference::PreferLocal;
        assert_eq!(decide(&input), none);
        assert_eq!(decide_with_backend(&input, bridge), RouteDecision::Local);
        input.local_ready = false;
        assert_eq!(decide_with_backend(&input, bridge),
                   RouteDecision::Unavailable(UnavailableReason::NeedsComponents));
        input.local_ready = true;
        input.local_known_bad = true;
        assert_eq!(decide_with_backend(&input, bridge), none);
        input.stream_available = true;
        assert_eq!(decide_with_backend(&input, bridge), RouteDecision::Stream);
        input.local_known_bad = false;
        input.local_support = LocalSupport::Unsupported;
        assert_eq!(decide_with_backend(&input, bridge), RouteDecision::Stream);
    }

    #[test]
    fn unsupported_or_known_bad_goes_to_stream_or_nowhere() {
        let i = RouteInput {
            local_support: LocalSupport::Unsupported,
            ..base()
        };
        assert_eq!(decide(&i), RouteDecision::Stream);
        let none = RouteInput {
            stream_available: false,
            ..i
        };
        assert_eq!(
            decide(&none),
            RouteDecision::Unavailable(UnavailableReason::NoRoute)
        );
        let bad = RouteInput {
            local_known_bad: true,
            preference: UserPreference::PreferLocal,
            ..base()
        };
        assert_eq!(decide(&bad), RouteDecision::Stream);
    }

    #[test]
    fn missing_components_without_stream_asks_for_install() {
        let i = RouteInput {
            local_ready: false,
            stream_available: false,
            ..base()
        };
        assert_eq!(
            decide(&i),
            RouteDecision::Unavailable(UnavailableReason::NeedsComponents)
        );
    }

    #[test]
    fn explicit_preferences_win_when_both_routes_work() {
        let s = RouteInput {
            preference: UserPreference::PreferStream,
            ..base()
        };
        assert_eq!(decide(&s), RouteDecision::Stream);
        let l = RouteInput {
            local_support: LocalSupport::Unsupported,
            preference: UserPreference::PreferLocal,
            ..base()
        };
        assert_eq!(decide(&l), RouteDecision::Stream);
    }

    #[test]
    fn local_failure_is_stream_only_when_a_host_is_reachable() {
        assert_eq!(after_local_failure(true), RouteDecision::Stream);
        assert_eq!(
            after_local_failure(false),
            RouteDecision::Unavailable(UnavailableReason::NoRoute)
        );
    }
}
