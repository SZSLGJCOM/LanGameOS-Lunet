//! Turnip must be measured against the Linux guest's glibc driver. A result
//! from an Android ICD cannot qualify it, even if the reported digest matches.

pub use crate::icd_report::CollectDecision as TurnipCollectDecision;
use crate::icd_report::{self, CollectReport};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CollectSource {
    LiveGuest,
}

pub type TurnipCollectReport = CollectReport<CollectSource>;

pub fn parse_turnip_collect_report(text: &str) -> TurnipCollectReport {
    CollectReport::parse(text, |source| {
        (source == "live_guest").then_some(CollectSource::LiveGuest)
    })
}

pub fn format_turnip_collect_report(report: &TurnipCollectReport) -> String {
    report.format(|CollectSource::LiveGuest| "live_guest")
}

pub fn apply_turnip_collection(
    package_icd_sha256: Option<&str>,
    report: Option<&TurnipCollectReport>,
) -> TurnipCollectDecision {
    icd_report::apply(
        package_icd_sha256,
        report,
        |CollectSource::LiveGuest| "live",
        |caps| Some(caps.clone()),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::{
        BackendDecision, DXVK_REQUIRED_EXTENSIONS, DXVK_REQUIRED_FEATURES, GpuBackend,
        NoBackendReason, SmokeTest, TurnipAbi, VulkanCaps, select_backend_with_turnip,
    };
    use crate::driver_plan::{
        TURNIP_MESA_PIN, VERIFIED_ADRENO_CHIP_ID, VERIFIED_ADRENO_ICD_SHA256,
    };
    use crate::gpu::{GpuFamily, KgslProbeBits, LocalSupport};
    use crate::turnip_assemble::{TurnipAssembleInput, TurnipPackageFacts, assemble_turnip_probe};

    fn passing_caps() -> VulkanCaps {
        VulkanCaps {
            api_major: 1,
            api_minor: 4,
            max_push_constants_size: 256,
            extensions: DXVK_REQUIRED_EXTENSIONS
                .iter()
                .map(|s| (*s).to_owned())
                .collect(),
            supported_features: DXVK_REQUIRED_FEATURES
                .iter()
                .map(|s| (*s).to_owned())
                .collect(),
        }
    }

    fn glibc_pkg() -> TurnipPackageFacts {
        TurnipPackageFacts {
            icd_found: true,
            abi: TurnipAbi::GlibcIcd,
            elf_ok: true,
            mesa_commit: TURNIP_MESA_PIN.to_owned(),
            icd_sha256: Some("ab".repeat(32)),
            target_chip_ids: None,
        }
    }

    fn kgsl_ok() -> KgslProbeBits {
        KgslProbeBits {
            sysfs_gpu_model: Some("Adreno730".into()),
            sysfs_gpu_chipid: Some("0x43050a01".into()),
            open_ok: true,
            chip_id: Some(0x4305_0a01),
            ver: None,
            ioctl_failed: false,
        }
    }

    fn decide(probe: &crate::backend::TurnipProbe) -> BackendDecision {
        select_backend_with_turnip(&GpuFamily::Adreno { model: 740 }, None, Some(probe))
    }

    fn live_report(smoke: &str) -> String {
        let mut text = format!(
            "source live_guest\nicd_sha256 {}\nsmoke {smoke}\napi 1.4\npush 256\n",
            "ab".repeat(32)
        );
        for ext in DXVK_REQUIRED_EXTENSIONS {
            text.push_str(&format!("ext {ext}\n"));
        }
        for feat in DXVK_REQUIRED_FEATURES {
            text.push_str(&format!("feature {feat}\n"));
        }
        text
    }

    fn assemble_from(decision: &TurnipCollectDecision) -> crate::backend::TurnipProbe {
        assemble_turnip_probe(&TurnipAssembleInput {
            package: Some(glibc_pkg()),
            kgsl: Some(kgsl_ok()),
            caps: decision.caps.clone(),
            smoke: decision.smoke,
        })
        .expect("glibc package must assemble")
    }

    #[test]
    fn missing_report_stays_not_run_and_is_not_invented() {
        assert!(VERIFIED_ADRENO_CHIP_ID.is_none());
        assert!(VERIFIED_ADRENO_ICD_SHA256.is_empty());
        let decision = apply_turnip_collection(Some(&"ab".repeat(32)), None);
        assert_eq!(decision.trace, "collect=not_run reason=no_live_report");
        assert!(decision.caps.is_none());
        assert!(decision.smoke.is_none());
        let probe = assemble_from(&decision);
        assert_eq!(probe.smoke, SmokeTest::NotRun);
        assert_eq!(
            decide(&probe),
            BackendDecision::NoLocal(NoBackendReason::SmokeNotRun)
        );
    }

    #[test]
    fn rejected_sources_cannot_become_passed() {
        let host = parse_turnip_collect_report(
            "source host_vulkan\nicd_sha256 abc\nsmoke passed\napi 1.4\npush 256\n",
        );
        assert!(host.source.is_none());
        let decision = apply_turnip_collection(None, Some(&host));
        assert_eq!(decision.trace, "collect=not_run reason=rejected_source");
        assert_eq!(assemble_from(&decision).smoke, SmokeTest::NotRun);

        let slot = parse_turnip_collect_report("source verified_slot\nsmoke passed\n");
        assert_eq!(
            apply_turnip_collection(None, Some(&slot)).trace,
            "collect=not_run reason=rejected_source"
        );

        let on_android = parse_turnip_collect_report(
            &live_report("passed").replace("live_guest", "live_android_icd"),
        );
        assert!(on_android.source.is_none());
        assert_eq!(
            apply_turnip_collection(Some(&"ab".repeat(32)), Some(&on_android)).smoke,
            None
        );

        let apk = parse_turnip_collect_report("source native_library_dir\nsmoke passed\n");
        assert_eq!(
            apply_turnip_collection(None, Some(&apk)).trace,
            "collect=not_run reason=rejected_source"
        );
    }

    #[test]
    fn sha_mismatch_is_ignored() {
        let report = parse_turnip_collect_report(&live_report("passed"));
        let decision = apply_turnip_collection(Some("cd".repeat(32).as_str()), Some(&report));
        assert_eq!(decision.trace, "collect=not_run reason=icd_mismatch");
        assert_eq!(assemble_from(&decision).smoke, SmokeTest::NotRun);
    }

    #[test]
    fn live_smoke_requires_both_driver_digests() {
        let digest = "ab".repeat(32);
        let mut report = parse_turnip_collect_report(&live_report("passed"));
        for package in [None, Some("")] {
            assert_eq!(apply_turnip_collection(package, Some(&report)).smoke, None);
        }
        report.icd_sha256 = None;
        assert_eq!(
            apply_turnip_collection(Some(&digest), Some(&report)).smoke,
            None
        );
        report.icd_sha256 = Some(digest.to_uppercase());
        assert_eq!(
            apply_turnip_collection(Some(&digest), Some(&report)).smoke,
            Some(SmokeTest::Passed)
        );
    }

    #[test]
    fn live_guest_collection_makes_a7xx_local_untested() {
        assert!(VERIFIED_ADRENO_CHIP_ID.is_none());
        assert!(VERIFIED_ADRENO_ICD_SHA256.is_empty());
        let report = parse_turnip_collect_report(&live_report("passed"));
        assert_eq!(report.source, Some(CollectSource::LiveGuest));
        assert_eq!(report.smoke, SmokeTest::Passed);
        assert_eq!(report.caps, passing_caps());
        let decision = apply_turnip_collection(Some(&"ab".repeat(32)), Some(&report));
        assert!(decision.trace.starts_with("collect=live smoke=passed"));
        let probe = assemble_from(&decision);
        assert_eq!(probe.smoke, SmokeTest::Passed);
        assert_eq!(
            decide(&probe),
            BackendDecision::Local {
                backend: GpuBackend::TurnipA7xx,
                support: LocalSupport::Untested,
            }
        );
    }

    #[test]
    fn format_turnip_collect_report_round_trips() {
        let original = parse_turnip_collect_report(&live_report("passed"));
        let again = parse_turnip_collect_report(&format_turnip_collect_report(&original));
        assert_eq!(again, original);
    }
}
