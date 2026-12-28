//! PanVK accepts measurements from the guest or the packaged Android ICD.
//! Only a verified device and driver combination can supply missing capabilities.

use crate::backend::VulkanCaps;
pub use crate::icd_report::CollectDecision as PanVkCollectDecision;
use crate::icd_report::{self, CollectReport};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CollectSource {
    LiveGuest,
    LiveAndroidIcd,
}

impl CollectSource {
    fn label(self) -> &'static str {
        match self {
            Self::LiveGuest => "live_guest",
            Self::LiveAndroidIcd => "live_android_icd",
        }
    }
}

pub type PanVkCollectReport = CollectReport<CollectSource>;

pub fn parse_panvk_collect_report(text: &str) -> PanVkCollectReport {
    CollectReport::parse(text, |source| match source {
        "live_guest" => Some(CollectSource::LiveGuest),
        "live_android_icd" => Some(CollectSource::LiveAndroidIcd),
        _ => None,
    })
}

pub fn format_panvk_collect_report(report: &PanVkCollectReport) -> String {
    report.format(CollectSource::label)
}

fn report_caps(caps: &VulkanCaps) -> Option<VulkanCaps> {
    // A smoke-only report must leave room for the verified PanVK capability set.
    if caps.api_major == 0
        && caps.api_minor == 0
        && caps.extensions.is_empty()
        && caps.supported_features.is_empty()
    {
        None
    } else {
        Some(caps.clone())
    }
}

pub fn apply_panvk_collection(
    package_android_icd_sha256: Option<&str>,
    report: Option<&PanVkCollectReport>,
) -> PanVkCollectDecision {
    icd_report::apply(
        package_android_icd_sha256.map(str::trim),
        report,
        CollectSource::label,
        report_caps,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::{BackendDecision, NoBackendReason, SmokeTest, select_backend};
    use crate::driver_plan::{
        VERIFIED_MALI_ANDROID_ICD_SHA256, VERIFIED_MALI_GPU_ID, VERIFIED_MALI_KBASE_CSF_UAPI,
    };
    use crate::gpu::{GpuFamily, LocalSupport};
    use crate::panvk_assemble::{PanVkAssembleInput, assemble_panvk_probe, verified_fill_caps};

    fn verified_input(caps: Option<VulkanCaps>, smoke: Option<SmokeTest>) -> PanVkAssembleInput {
        PanVkAssembleInput {
            mali0_present: true,
            gpu_id: Some(VERIFIED_MALI_GPU_ID),
            csf_uapi: Some(VERIFIED_MALI_KBASE_CSF_UAPI),
            android_icd_sha256: Some(VERIFIED_MALI_ANDROID_ICD_SHA256.to_owned()),
            caps,
            smoke,
        }
    }

    fn decide(probe: &crate::backend::PanVkProbe) -> BackendDecision {
        select_backend(
            &GpuFamily::Mali {
                model: "G710".into(),
            },
            Some(probe),
        )
    }

    fn live_report(source: &str, smoke: &str) -> String {
        format!(
            "source {source}\nicd_sha256 {sha}\nsmoke {smoke}\n",
            sha = VERIFIED_MALI_ANDROID_ICD_SHA256
        )
    }

    fn assemble_from(decision: &PanVkCollectDecision) -> crate::backend::PanVkProbe {
        assemble_panvk_probe(&verified_input(decision.caps.clone(), decision.smoke))
            .expect("verified triad must assemble")
    }

    #[test]
    fn missing_report_stays_not_run_and_is_not_invented() {
        let decision = apply_panvk_collection(Some(VERIFIED_MALI_ANDROID_ICD_SHA256), None);
        assert_eq!(decision.trace, "collect=not_run reason=no_live_report");
        assert!(decision.caps.is_none());
        assert!(decision.smoke.is_none());
        let probe = assemble_from(&decision);
        assert_eq!(probe.smoke, SmokeTest::NotRun);
        assert_eq!(
            decide(&probe),
            BackendDecision::NoLocal(NoBackendReason::SmokeNotRun)
        );
        assert!(!matches!(
            decide(&probe),
            BackendDecision::Local {
                support: LocalSupport::Tested,
                ..
            }
        ));
    }

    #[test]
    fn rejected_sources_cannot_become_passed() {
        for source in [
            "host_vulkan",
            "host_system_vulkan",
            "recorded_fill",
            "verified_slot",
            "native_library_dir",
            "fixture",
            "bench",
            "k50_pro_wine_dxvk_smoke",
        ] {
            let report = parse_panvk_collect_report(&format!(
                "source {source}\nicd_sha256 {sha}\nsmoke passed\napi 1.4\npush 256\n",
                sha = VERIFIED_MALI_ANDROID_ICD_SHA256
            ));
            assert!(report.source.is_none(), "source {source} must be rejected");
            let decision =
                apply_panvk_collection(Some(VERIFIED_MALI_ANDROID_ICD_SHA256), Some(&report));
            assert_eq!(
                decision.trace, "collect=not_run reason=rejected_source",
                "source {source}"
            );
            assert!(decision.smoke.is_none());
            assert_eq!(assemble_from(&decision).smoke, SmokeTest::NotRun);
        }
    }

    #[test]
    fn wine_dxvk_fixture_text_is_not_a_live_source() {
        // Bench logs are not structured collect reports; missing `source live_*`
        // must not become Passed even if the log body mentions a PASS.
        let report = parse_panvk_collect_report(
            "D3D11_CLEAR_READBACK PASS\nadapter Mali-G710 MC10\npanvk 26.2.99\n",
        );
        assert!(report.source.is_none());
        assert_eq!(report.smoke, SmokeTest::NotRun);
        let decision =
            apply_panvk_collection(Some(VERIFIED_MALI_ANDROID_ICD_SHA256), Some(&report));
        assert_eq!(decision.trace, "collect=not_run reason=rejected_source");
    }

    #[test]
    fn matching_invalid_driver_ids_do_not_qualify_a_live_probe() {
        for invalid in ["partial", &"z".repeat(64)] {
            let report = parse_panvk_collect_report(&format!(
                "source live_guest\nicd_sha256 {invalid}\nsmoke passed\n"
            ));
            let decision = apply_panvk_collection(Some(invalid), Some(&report));
            assert_eq!(decision.smoke, None);
            assert_eq!(decision.trace, "collect=not_run reason=icd_mismatch");
        }
    }

    #[test]
    fn sha_mismatch_is_ignored() {
        let report = parse_panvk_collect_report(&live_report("live_guest", "passed"));
        let decision = apply_panvk_collection(Some("cd".repeat(32).as_str()), Some(&report));
        assert_eq!(decision.trace, "collect=not_run reason=icd_mismatch");
        assert_eq!(assemble_from(&decision).smoke, SmokeTest::NotRun);
        assert!(!matches!(
            decide(&assemble_from(&decision)),
            BackendDecision::Local {
                support: LocalSupport::Tested,
                ..
            }
        ));
    }

    #[test]
    fn empty_package_sha_is_not_skipped() {
        let report = parse_panvk_collect_report(&live_report("live_guest", "passed"));
        let decision = apply_panvk_collection(Some(""), Some(&report));
        assert_eq!(decision.trace, "collect=not_run reason=icd_mismatch");
        assert_eq!(assemble_from(&decision).smoke, SmokeTest::NotRun);
        assert!(!matches!(
            decide(&assemble_from(&decision)),
            BackendDecision::Local {
                support: LocalSupport::Tested,
                ..
            }
        ));
    }

    #[test]
    fn missing_package_sha_is_not_skipped() {
        let report = parse_panvk_collect_report(&live_report("live_guest", "passed"));
        let decision = apply_panvk_collection(None, Some(&report));
        assert_eq!(decision.trace, "collect=not_run reason=icd_mismatch");
        assert_eq!(assemble_from(&decision).smoke, SmokeTest::NotRun);
    }

    #[test]
    fn missing_report_sha_is_not_accepted() {
        let report = parse_panvk_collect_report("source live_guest\nsmoke passed\n");
        assert!(report.icd_sha256.is_none());
        let decision =
            apply_panvk_collection(Some(VERIFIED_MALI_ANDROID_ICD_SHA256), Some(&report));
        assert_eq!(decision.trace, "collect=not_run reason=icd_mismatch");
        assert_eq!(assemble_from(&decision).smoke, SmokeTest::NotRun);
    }

    #[test]
    fn live_guest_passed_without_caps_uses_fill_and_selects_tested() {
        let report = parse_panvk_collect_report(&live_report("live_guest", "passed"));
        assert_eq!(report.source, Some(CollectSource::LiveGuest));
        assert_eq!(report.smoke, SmokeTest::Passed);
        let decision =
            apply_panvk_collection(Some(VERIFIED_MALI_ANDROID_ICD_SHA256), Some(&report));
        assert!(
            decision
                .trace
                .starts_with("collect=live_guest smoke=passed")
        );
        assert!(decision.caps.is_none());
        assert_eq!(decision.smoke, Some(SmokeTest::Passed));
        let probe = assemble_from(&decision);
        assert_eq!(probe.smoke, SmokeTest::Passed);
        assert_eq!(probe.caps, verified_fill_caps());
        assert!(matches!(
            decide(&probe),
            BackendDecision::Local {
                support: LocalSupport::Tested,
                ..
            }
        ));
    }

    #[test]
    fn live_android_icd_passed_selects_tested() {
        let report = parse_panvk_collect_report(&live_report("live_android_icd", "passed"));
        assert_eq!(report.source, Some(CollectSource::LiveAndroidIcd));
        let decision =
            apply_panvk_collection(Some(VERIFIED_MALI_ANDROID_ICD_SHA256), Some(&report));
        assert!(
            decision
                .trace
                .starts_with("collect=live_android_icd smoke=passed")
        );
        let probe = assemble_from(&decision);
        assert!(matches!(
            decide(&probe),
            BackendDecision::Local {
                support: LocalSupport::Tested,
                ..
            }
        ));
    }

    #[test]
    fn live_failed_smoke_is_not_tested() {
        let report = parse_panvk_collect_report(&live_report("live_guest", "failed"));
        let decision =
            apply_panvk_collection(Some(VERIFIED_MALI_ANDROID_ICD_SHA256), Some(&report));
        assert!(
            decision
                .trace
                .starts_with("collect=live_guest smoke=failed")
        );
        let probe = assemble_from(&decision);
        assert_eq!(probe.smoke, SmokeTest::Failed);
        assert_eq!(
            decide(&probe),
            BackendDecision::NoLocal(NoBackendReason::SmokeFailed)
        );
        assert!(!matches!(
            decide(&probe),
            BackendDecision::Local {
                support: LocalSupport::Tested,
                ..
            }
        ));
    }

    #[test]
    fn format_round_trips_a_live_report() {
        let original = parse_panvk_collect_report(&live_report("live_android_icd", "passed"));
        let again = parse_panvk_collect_report(&format_panvk_collect_report(&original));
        assert_eq!(original, again);
    }
}
