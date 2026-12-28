//! Assemble a production [`PanVkProbe`] from device facts + packaged Android ICD metadata.
//!
//! Does **not** invent Local/`Tested`: callers still pass the result through
//! [`crate::backend::select_panvk`] / [`select_backend`]. Missing required fields yield
//! `None` (→ `PanVkMissing` / honest SOFA). Fingerprint failures stay non-Tested inside
//! `select_panvk`. There is no Valhall / VendorHost / MaliBridge shortcut.

use crate::backend::{MaliKernel, PanVkProbe, SmokeTest, VulkanCaps};
use crate::driver_plan::{
    VERIFIED_MALI_ANDROID_ICD_SHA256, VERIFIED_MALI_GPU_ID, VERIFIED_MALI_KBASE_CSF_UAPI,
};

#[path = "panvk_recorded.rs"]
mod recorded;

/// Device + package facts needed to build a [`PanVkProbe`] without a live ICD smoke runner.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PanVkAssembleInput {
    /// `/dev/mali0` exists and is openable for the CSF VERSION_CHECK handshake.
    pub mali0_present: bool,
    /// Mali `gpu_id` (on CSF Valhall this matches `VkPhysicalDeviceProperties.deviceID`).
    pub gpu_id: Option<u32>,
    /// Result of `KBASE_IOCTL_VERSION_CHECK_CSF` (major, minor).
    pub csf_uapi: Option<(u16, u16)>,
    /// SHA-256 hex of the packaged Android/Bionic ICD (`liblunet_panvk_android.so`).
    pub android_icd_sha256: Option<String>,
    /// Optional live caps; when absent and the Verified triad matches, the recorded fill caps
    /// from the K50 gate are used so `select_panvk` can evaluate DXVK suitability.
    pub caps: Option<VulkanCaps>,
    /// Optional live smoke. When absent, smoke stays `NotRun` even if the Verified triad
    /// matches. Recorded fill evidence must not be synthesized as `SmokeTest::Passed`.
    pub smoke: Option<SmokeTest>,
}

/// Recorded v26.3.1-3 Android capabilities from the K50 fill probe, independent of DXVK's
/// current requirements. Unqueried or false features are never added to this snapshot.
/// Used only when both the current Verified triad and the recorded identity match.
pub fn verified_fill_caps() -> VulkanCaps {
    recorded::caps()
}

fn verified_triad(gpu_id: u32, sha: &str, uapi: (u16, u16)) -> bool {
    gpu_id == VERIFIED_MALI_GPU_ID
        && sha.eq_ignore_ascii_case(VERIFIED_MALI_ANDROID_ICD_SHA256)
        && uapi == VERIFIED_MALI_KBASE_CSF_UAPI
        && recorded::matches(gpu_id, sha, uapi)
}

/// Build a [`PanVkProbe`] when mali0 + gpu_id + CSF uAPI + Android ICD SHA are all present.
///
/// - Incomplete fields → `None` (production keeps `panvk=None` only in this case).
/// - Complete fields → `Some`, even if the fingerprint will fail inside `select_panvk`
///   (`FingerprintMismatch` rather than `PanVkMissing`).
/// - Verified triad match without live caps → attach recorded fill caps so DXVK can be evaluated
///   once live smoke is present.
/// - Missing live smoke stays `SmokeTest::NotRun` and must not be synthesized as `Passed`.
///   `select_panvk` then must not yield `LocalSupport::Tested`.
pub fn assemble_panvk_probe(input: &PanVkAssembleInput) -> Option<PanVkProbe> {
    if !input.mali0_present {
        return None;
    }
    let gpu_id = input.gpu_id?;
    let uapi = input.csf_uapi?;
    let sha = input.android_icd_sha256.as_ref()?.clone();
    if sha.len() != 64 {
        return None;
    }
    let triad_ok = verified_triad(gpu_id, &sha, uapi);
    let caps = match &input.caps {
        Some(c) => c.clone(),
        None if triad_ok => verified_fill_caps(),
        None => return None,
    };
    let smoke = match input.smoke {
        Some(s) => s,
        None => SmokeTest::NotRun,
    };
    Some(PanVkProbe {
        caps,
        kernel: MaliKernel::KbaseCsf { uapi },
        smoke,
        gpu_id,
        android_icd_sha256: sha,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::{BackendDecision, NoBackendReason, select_backend};
    use crate::gpu::{GpuFamily, LocalSupport};

    #[test]
    fn recorded_caps_preserve_measured_values_independently_of_dxvk_requirements() {
        let caps = verified_fill_caps();
        // The v26.3.1-3 Android probe recorded 185 extensions, including optional ones.
        assert_eq!(caps.extensions.len(), 185);
        assert!(
            caps.extensions
                .iter()
                .any(|e| e == "VK_KHR_dynamic_rendering")
        );
        assert!(
            caps.supported_features
                .iter()
                .any(|f| f == "core.shaderInt64")
        );
        for unsupported in [
            "core.shaderFloat64",
            "core.sparseBinding",
            "core.sparseResidencyImage2D",
        ] {
            assert!(!caps.supported_features.iter().any(|f| f == unsupported));
        }
    }

    #[test]
    fn missing_any_field_yields_none() {
        let base = PanVkAssembleInput {
            mali0_present: true,
            gpu_id: Some(VERIFIED_MALI_GPU_ID),
            csf_uapi: Some(VERIFIED_MALI_KBASE_CSF_UAPI),
            android_icd_sha256: Some(VERIFIED_MALI_ANDROID_ICD_SHA256.to_owned()),
            caps: None,
            smoke: None,
        };
        assert!(assemble_panvk_probe(&base).is_some());
        assert!(
            assemble_panvk_probe(&PanVkAssembleInput {
                mali0_present: false,
                ..base.clone()
            })
            .is_none()
        );
        assert!(
            assemble_panvk_probe(&PanVkAssembleInput {
                gpu_id: None,
                ..base.clone()
            })
            .is_none()
        );
        assert!(
            assemble_panvk_probe(&PanVkAssembleInput {
                csf_uapi: None,
                ..base.clone()
            })
            .is_none()
        );
        assert!(
            assemble_panvk_probe(&PanVkAssembleInput {
                android_icd_sha256: None,
                ..base
            })
            .is_none()
        );
    }

    #[test]
    fn verified_triad_without_live_smoke_must_not_assemble_to_tested() {
        let probe = assemble_panvk_probe(&PanVkAssembleInput {
            mali0_present: true,
            gpu_id: Some(VERIFIED_MALI_GPU_ID),
            csf_uapi: Some(VERIFIED_MALI_KBASE_CSF_UAPI),
            android_icd_sha256: Some(VERIFIED_MALI_ANDROID_ICD_SHA256.to_owned()),
            caps: None,
            smoke: None,
        })
        .expect("verified triad");
        assert_eq!(probe.smoke, SmokeTest::NotRun);
        let decision = select_backend(
            &GpuFamily::Mali {
                model: "G710".into(),
            },
            Some(&probe),
        );
        assert_eq!(
            decision,
            BackendDecision::NoLocal(NoBackendReason::SmokeNotRun)
        );
        assert!(!matches!(
            decision,
            BackendDecision::Local {
                support: LocalSupport::Tested,
                ..
            }
        ));
    }

    #[test]
    fn verified_triad_with_live_passed_smoke_still_selects_tested() {
        let probe = assemble_panvk_probe(&PanVkAssembleInput {
            mali0_present: true,
            gpu_id: Some(VERIFIED_MALI_GPU_ID),
            csf_uapi: Some(VERIFIED_MALI_KBASE_CSF_UAPI),
            android_icd_sha256: Some(VERIFIED_MALI_ANDROID_ICD_SHA256.to_owned()),
            caps: None,
            smoke: Some(SmokeTest::Passed),
        })
        .expect("verified triad");
        assert_eq!(probe.smoke, SmokeTest::Passed);
        let decision = select_backend(
            &GpuFamily::Mali {
                model: "G710".into(),
            },
            Some(&probe),
        );
        assert!(matches!(
            decision,
            BackendDecision::Local {
                support: LocalSupport::Tested,
                ..
            }
        ));
    }

    #[test]
    fn bad_fingerprint_still_assembles_but_select_rejects() {
        let probe = assemble_panvk_probe(&PanVkAssembleInput {
            mali0_present: true,
            gpu_id: Some(0xdead_beef),
            csf_uapi: Some(VERIFIED_MALI_KBASE_CSF_UAPI),
            android_icd_sha256: Some(VERIFIED_MALI_ANDROID_ICD_SHA256.to_owned()),
            caps: Some(verified_fill_caps()),
            smoke: Some(SmokeTest::Passed),
        })
        .expect("complete fields");
        let decision = select_backend(
            &GpuFamily::Mali {
                model: "G710".into(),
            },
            Some(&probe),
        );
        assert_eq!(
            decision,
            BackendDecision::NoLocal(NoBackendReason::FingerprintMismatch)
        );
    }
}
