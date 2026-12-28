//! Health and readiness checks for a PC session.
//!
//! Aggregates three things into one verdict: required components are present and verified, a local
//! Vulkan driver was chosen, and presentation is not silently stalled (the watchdog from
//! [`crate::session`]). Blocking problems make local launch impossible; a presentation stall is
//! recoverable and reported as degraded.

use crate::gpu::DriverCandidate;
use crate::manifest::ComponentKind;
use crate::session::WatchdogVerdict;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ComponentStatus {
    pub kind: ComponentKind,
    pub present: bool,
    pub verified: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HealthInput<'a> {
    pub driver: Option<DriverCandidate>,
    pub components: &'a [ComponentStatus],
    pub required: &'a [ComponentKind],
    pub watchdog: WatchdogVerdict,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HealthIssue {
    MissingComponent(ComponentKind),
    UnverifiedComponent(ComponentKind),
    NoDriver,
    PresentationStalled { silent_ms: u64 },
}

impl HealthIssue {
    /// A blocking issue prevents local launch; a non-blocking one only degrades a running session.
    pub fn is_blocking(&self) -> bool {
        !matches!(self, HealthIssue::PresentationStalled { .. })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Health {
    Ready,
    Degraded,
    Blocked,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HealthReport {
    pub status: Health,
    pub issues: Vec<HealthIssue>,
}

pub fn evaluate(input: &HealthInput) -> HealthReport {
    let mut issues = Vec::new();

    for kind in input.required {
        match input.components.iter().find(|c| &c.kind == kind) {
            None => issues.push(HealthIssue::MissingComponent(*kind)),
            Some(c) if !c.present => issues.push(HealthIssue::MissingComponent(*kind)),
            Some(c) if !c.verified => issues.push(HealthIssue::UnverifiedComponent(*kind)),
            Some(_) => {}
        }
    }

    if input.driver.is_none() {
        issues.push(HealthIssue::NoDriver);
    }

    if let WatchdogVerdict::Stalled { silent_ms } = input.watchdog {
        issues.push(HealthIssue::PresentationStalled { silent_ms });
    }

    let status = if issues.iter().any(HealthIssue::is_blocking) {
        Health::Blocked
    } else if issues.is_empty() {
        Health::Ready
    } else {
        Health::Degraded
    };

    HealthReport { status, issues }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ok(kind: ComponentKind) -> ComponentStatus {
        ComponentStatus {
            kind,
            present: true,
            verified: true,
        }
    }

    const REQUIRED: [ComponentKind; 3] = [
        ComponentKind::BaseRuntime,
        ComponentKind::Proton,
        ComponentKind::Dxvk,
    ];

    #[test]
    fn everything_present_and_a_driver_chosen_is_ready() {
        let comps = [
            ok(ComponentKind::BaseRuntime),
            ok(ComponentKind::Proton),
            ok(ComponentKind::Dxvk),
        ];
        let report = evaluate(&HealthInput {
            driver: Some(DriverCandidate::PanVk),
            components: &comps,
            required: &REQUIRED,
            watchdog: WatchdogVerdict::Healthy,
        });
        assert_eq!(report.status, Health::Ready);
        assert!(report.issues.is_empty());
    }

    #[test]
    fn missing_or_unverified_required_component_blocks() {
        let comps = [
            ok(ComponentKind::BaseRuntime),
            ComponentStatus {
                kind: ComponentKind::Dxvk,
                present: true,
                verified: false,
            },
        ];
        let report = evaluate(&HealthInput {
            driver: Some(DriverCandidate::PanVk),
            components: &comps,
            required: &REQUIRED,
            watchdog: WatchdogVerdict::Healthy,
        });
        assert_eq!(report.status, Health::Blocked);
        assert!(
            report
                .issues
                .contains(&HealthIssue::MissingComponent(ComponentKind::Proton))
        );
        assert!(
            report
                .issues
                .contains(&HealthIssue::UnverifiedComponent(ComponentKind::Dxvk))
        );
    }

    #[test]
    fn no_driver_blocks_local() {
        let comps = [
            ok(ComponentKind::BaseRuntime),
            ok(ComponentKind::Proton),
            ok(ComponentKind::Dxvk),
        ];
        let report = evaluate(&HealthInput {
            driver: None,
            components: &comps,
            required: &REQUIRED,
            watchdog: WatchdogVerdict::Healthy,
        });
        assert_eq!(report.status, Health::Blocked);
        assert!(report.issues.contains(&HealthIssue::NoDriver));
    }

    #[test]
    fn presentation_stall_only_degrades() {
        let comps = [
            ok(ComponentKind::BaseRuntime),
            ok(ComponentKind::Proton),
            ok(ComponentKind::Dxvk),
        ];
        let report = evaluate(&HealthInput {
            driver: Some(DriverCandidate::TurnipA7xx),
            components: &comps,
            required: &REQUIRED,
            watchdog: WatchdogVerdict::Stalled { silent_ms: 3000 },
        });
        assert_eq!(report.status, Health::Degraded);
        assert_eq!(
            report.issues,
            vec![HealthIssue::PresentationStalled { silent_ms: 3000 }]
        );
    }
}
