//! Turnip gating: Adreno never goes Local without probe evidence; PanVK decisions are pinned.

use super::*;
use crate::driver_plan::TURNIP_MESA_PIN;

fn strings(items: &[&str]) -> Vec<String> {
    items.iter().map(|s| s.to_string()).collect()
}

fn caps(with_sparse: bool) -> VulkanCaps {
    let mut features = strings(DXVK_REQUIRED_FEATURES);
    if with_sparse {
        features.extend(strings(VKD3D_SPARSE_FEATURES));
    }
    VulkanCaps {
        api_major: 1,
        api_minor: 3,
        max_push_constants_size: 256,
        extensions: strings(DXVK_REQUIRED_EXTENSIONS),
        supported_features: features,
    }
}

/// Passing package + KGSL scaffolding; smoke/caps still set by caller.
fn turnip(installed: bool, smoke: SmokeTest) -> TurnipProbe {
    TurnipProbe {
        installed,
        caps: caps(true),
        smoke,
        abi: TurnipAbi::GlibcIcd,
        elf_ok: true,
        mesa_commit: TURNIP_MESA_PIN.to_owned(),
        kgsl_open_ok: true,
        kgsl_ioctl_failed: false,
        chip_id: Some(0x4305_0a01), // synthetic; Verified slot empty → stays Untested
        target_chip_ids: None,
        icd_sha256: None,
    }
}

const A740: GpuFamily = GpuFamily::Adreno { model: 740 };

#[test]
fn adreno_without_a_driver_package_is_refused() {
    let missing = BackendDecision::NoLocal(NoBackendReason::TurnipMissing);
    assert_eq!(select_backend(&A740, None), missing);
    assert_eq!(select_backend_with_turnip(&A740, None, None), missing);
    let not_installed = turnip(false, SmokeTest::Passed);
    assert_eq!(
        select_backend_with_turnip(&A740, None, Some(&not_installed)),
        missing
    );
}

#[test]
fn adreno_package_and_kgsl_gates_reject_to_sofa() {
    let mut forbidden = turnip(true, SmokeTest::Passed);
    forbidden.abi = TurnipAbi::Forbidden;
    assert_eq!(
        select_backend_with_turnip(&A740, None, Some(&forbidden)),
        BackendDecision::NoLocal(NoBackendReason::ForbiddenAbi)
    );
    let mut elf = turnip(true, SmokeTest::Passed);
    elf.elf_ok = false;
    assert_eq!(
        select_backend_with_turnip(&A740, None, Some(&elf)),
        BackendDecision::NoLocal(NoBackendReason::ElfReject)
    );
    let mut pin = turnip(true, SmokeTest::Passed);
    pin.mesa_commit = "deadbeefdeadbeef".into();
    assert_eq!(
        select_backend_with_turnip(&A740, None, Some(&pin)),
        BackendDecision::NoLocal(NoBackendReason::MesaPinMismatch)
    );
    let mut no_kgsl = turnip(true, SmokeTest::Passed);
    no_kgsl.kgsl_open_ok = false;
    assert_eq!(
        select_backend_with_turnip(&A740, None, Some(&no_kgsl)),
        BackendDecision::NoLocal(NoBackendReason::KgslOpenFailed)
    );
    let mut ioctl = turnip(true, SmokeTest::Passed);
    ioctl.kgsl_ioctl_failed = true;
    assert_eq!(
        select_backend_with_turnip(&A740, None, Some(&ioctl)),
        BackendDecision::NoLocal(NoBackendReason::KgslIoctlFailed)
    );
    let mut target = turnip(true, SmokeTest::Passed);
    target.target_chip_ids = Some(vec![0x1111_1111]);
    assert_eq!(
        select_backend_with_turnip(&A740, None, Some(&target)),
        BackendDecision::NoLocal(NoBackendReason::TargetMismatch)
    );
}

#[test]
fn adreno_needs_a_passing_smoke_test_and_dxvk_requirements() {
    let not_run = turnip(true, SmokeTest::NotRun);
    assert_eq!(
        select_backend_with_turnip(&A740, None, Some(&not_run)),
        BackendDecision::NoLocal(NoBackendReason::SmokeNotRun)
    );
    let failed = turnip(true, SmokeTest::Failed);
    assert_eq!(
        select_backend_with_turnip(&A740, None, Some(&failed)),
        BackendDecision::NoLocal(NoBackendReason::SmokeFailed)
    );
    let mut old_api = turnip(true, SmokeTest::Passed);
    old_api.caps.api_minor = 2;
    assert_eq!(
        select_backend_with_turnip(&A740, None, Some(&old_api)),
        BackendDecision::NoLocal(NoBackendReason::DxvkRequirementsUnmet(dxvk_gap(
            &old_api.caps
        )))
    );
}

#[test]
fn adreno_with_full_evidence_is_local_but_still_untested() {
    let ok = turnip(true, SmokeTest::Passed);
    assert_eq!(
        select_backend_with_turnip(&A740, None, Some(&ok)),
        BackendDecision::Local {
            backend: GpuBackend::TurnipA7xx,
            support: LocalSupport::Untested,
        }
    );
    // Short Mesa pin prefix (≥8) also matches the package contract.
    let mut short_pin = ok.clone();
    short_pin.mesa_commit = TURNIP_MESA_PIN[..8].to_owned();
    assert_eq!(
        select_backend_with_turnip(&A740, None, Some(&short_pin)),
        BackendDecision::Local {
            backend: GpuBackend::TurnipA7xx,
            support: LocalSupport::Untested,
        }
    );
    // Adreno 6xx (relaxing only vk12.storageBuffer8BitAccess for DXVK 2.x/Sarek) and Adreno 8xx
    // (8 Elite / 830 / 840) go Local as Untested when full Turnip probe evidence passes.
    let mut a650_probe = ok.clone();
    a650_probe
        .caps
        .supported_features
        .retain(|f| f != "vk12.storageBuffer8BitAccess");
    assert_eq!(
        select_backend_with_turnip(&GpuFamily::Adreno { model: 650 }, None, Some(&a650_probe)),
        BackendDecision::Local {
            backend: GpuBackend::TurnipA6xx,
            support: LocalSupport::Untested,
        }
    );
    assert_eq!(
        select_backend_with_turnip(&GpuFamily::Adreno { model: 830 }, None, Some(&ok)),
        BackendDecision::Local {
            backend: GpuBackend::TurnipA8xx,
            support: LocalSupport::Untested,
        }
    );
    assert_eq!(
        select_backend_with_turnip(&GpuFamily::Adreno { model: 540 }, None, Some(&ok)),
        BackendDecision::NoLocal(NoBackendReason::UnsupportedGpu),
    );
}

/// Pins the PanVK (K50 Pro, Mali-G710) decisions as they were before the Turnip gate; a Turnip
/// probe must never change them.
#[test]
fn panvk_decisions_are_unchanged() {
    let mali = GpuFamily::Mali {
        model: "G710".into(),
    };
    let k50 = |caps: VulkanCaps, smoke| PanVkProbe {
        caps,
        kernel: MaliKernel::KbaseCsf { uapi: (1, 18) },
        smoke,
        gpu_id: crate::driver_plan::VERIFIED_MALI_GPU_ID,
        android_icd_sha256: crate::driver_plan::VERIFIED_MALI_ANDROID_ICD_SHA256.to_owned(),
    };
    let ok = turnip(true, SmokeTest::Passed);
    for t in [None, Some(&ok)] {
        assert_eq!(
            select_backend_with_turnip(&mali, None, t),
            BackendDecision::NoLocal(NoBackendReason::PanVkMissing)
        );
        assert_eq!(
            select_backend_with_turnip(&mali, Some(&k50(caps(false), SmokeTest::Passed)), t),
            BackendDecision::Local {
                backend: GpuBackend::PanVk {
                    d3d12_limited: true
                },
                support: LocalSupport::Tested,
            }
        );
        assert_eq!(
            select_backend_with_turnip(&mali, Some(&k50(caps(true), SmokeTest::Passed)), t),
            BackendDecision::Local {
                backend: GpuBackend::PanVk {
                    d3d12_limited: false
                },
                support: LocalSupport::Tested,
            }
        );
        assert_eq!(
            select_backend_with_turnip(&mali, Some(&k50(caps(true), SmokeTest::NotRun)), t),
            BackendDecision::NoLocal(NoBackendReason::SmokeNotRun)
        );
        let jm = PanVkProbe {
            kernel: MaliKernel::KbaseJm { uapi: (11, 40) },
            ..k50(caps(true), SmokeTest::Passed)
        };
        assert_eq!(
            select_backend_with_turnip(&mali, Some(&jm), t),
            BackendDecision::NoLocal(NoBackendReason::KernelUntested(jm.kernel))
        );
    }
    assert_eq!(
        mali.drivers(),
        &[DriverCandidate::PanVk, DriverCandidate::VendorBridge]
    );
    // Mali Verified triad must remain the K50 Android ICD fingerprint.
    assert_eq!(
        crate::driver_plan::VERIFIED_MALI_ANDROID_ICD_SHA256,
        "df3793e8f7b4766c2bba45d44872e7b9b65dfbff23e87f42f1f7cbedcfd6ed0d"
    );
    assert_eq!(crate::driver_plan::VERIFIED_MALI_GPU_ID, 0xa862_0004);
    assert_eq!(crate::driver_plan::VERIFIED_MALI_KBASE_CSF_UAPI, (1, 18));
}

#[test]
fn catalog_manifest_policy_unlocks_new_mesa_commit_including_adreno_840() {
    let a840 = GpuFamily::Adreno { model: 840 };
    let new_commit = "9f8e7d6c5b4a3210fedcba987654321098765432";
    let icd_sha = "1234567890abcdef".repeat(4);

    let mut probe = turnip(true, SmokeTest::Passed);
    probe.mesa_commit = new_commit.to_owned();
    probe.icd_sha256 = Some(icd_sha.clone());
    probe.chip_id = Some(0x4405_0000);

    // CompiledDefault still rejects the newer Mesa commit to preserve legacy pin semantics.
    assert_eq!(
        select_backend_with_turnip(&a840, None, Some(&probe)),
        BackendDecision::NoLocal(NoBackendReason::MesaPinMismatch)
    );

    // CatalogManifest with matching commit prefix, exact lowercase SHA-256, and chip_id unlocks
    // Local/Untested on Adreno 840 without recompiling the app.
    let pinned_catalog = crate::driver_plan::TurnipPinPolicy::CatalogManifest {
        expected_mesa_commit: Some(new_commit[..12].to_owned()),
        expected_icd_sha256: Some(icd_sha),
        allowed_chip_ids: Some(vec![0x4405_0000]),
    };
    assert_eq!(
        select_backend_with_turnip_policy(&a840, None, Some(&probe), &pinned_catalog),
        BackendDecision::Local {
            backend: GpuBackend::TurnipA8xx,
            support: LocalSupport::Untested,
        }
    );

    // Open CatalogManifest (any valid 8..=64 hex commit) also unlocks A740 as Local/Untested.
    let open_catalog = crate::driver_plan::TurnipPinPolicy::CatalogManifest {
        expected_mesa_commit: None,
        expected_icd_sha256: None,
        allowed_chip_ids: None,
    };
    assert_eq!(
        select_backend_with_turnip_policy(&A740, None, Some(&probe), &open_catalog),
        BackendDecision::Local {
            backend: GpuBackend::TurnipA7xx,
            support: LocalSupport::Untested,
        }
    );

    // With VendorBridge ready, a passing catalog Turnip wins over VendorBridge; if Turnip fails
    // smoke or SHA-256, VendorBridge remains the Untested fallback.
    let ready_bridge = VendorBridgeProbe {
        host_vk_api: (1, 1),
        bridge_shipped: true,
        dxvk_sarek_present: true,
        ahb_export_ok: true,
    };
    assert_eq!(
        select_backend_with_vendor_bridge_and_policy(
            &a840,
            None,
            Some(&probe),
            Some(&ready_bridge),
            &pinned_catalog,
        ),
        BackendDecision::Local {
            backend: GpuBackend::TurnipA8xx,
            support: LocalSupport::Untested,
        }
    );
    let mut bad_sha = probe.clone();
    bad_sha.icd_sha256 = Some("0".repeat(64));
    assert_eq!(
        select_backend_with_vendor_bridge_and_policy(
            &a840,
            None,
            Some(&bad_sha),
            Some(&ready_bridge),
            &pinned_catalog,
        ),
        BackendDecision::Local {
            backend: GpuBackend::VendorBridge,
            support: LocalSupport::Untested,
        }
    );
}

#[test]
fn catalog_manifest_policy_enforces_sha256_commit_abi_chip_and_smoke_gates() {
    let a840 = GpuFamily::Adreno { model: 840 };
    let new_commit = "abcdef0123456789abcdef0123456789abcdef01";
    let icd_sha = "abcdef01".repeat(8);
    let policy = crate::driver_plan::TurnipPinPolicy::CatalogManifest {
        expected_mesa_commit: Some(new_commit.to_owned()),
        expected_icd_sha256: Some(icd_sha.clone()),
        allowed_chip_ids: Some(vec![0x4405_0000]),
    };

    let base = || {
        let mut p = turnip(true, SmokeTest::Passed);
        p.mesa_commit = new_commit.to_owned();
        p.icd_sha256 = Some(icd_sha.clone());
        p.chip_id = Some(0x4405_0000);
        p
    };

    // SHA-256 mismatch, uppercase hex, or missing SHA-256 must be rejected.
    let mut wrong_sha = base();
    wrong_sha.icd_sha256 = Some("0".repeat(64));
    assert_eq!(
        select_backend_with_turnip_policy(&a840, None, Some(&wrong_sha), &policy),
        BackendDecision::NoLocal(NoBackendReason::IcdSha256Mismatch)
    );
    assert_eq!(NoBackendReason::IcdSha256Mismatch.tag(), "icd_sha256_mismatch");

    let mut upper_sha = base();
    upper_sha.icd_sha256 = Some(icd_sha.to_ascii_uppercase());
    assert_eq!(
        select_backend_with_turnip_policy(&a840, None, Some(&upper_sha), &policy),
        BackendDecision::NoLocal(NoBackendReason::IcdSha256Mismatch)
    );

    let mut missing_sha = base();
    missing_sha.icd_sha256 = None;
    assert_eq!(
        select_backend_with_turnip_policy(&a840, None, Some(&missing_sha), &policy),
        BackendDecision::NoLocal(NoBackendReason::IcdSha256Mismatch)
    );

    // Invalid or mismatched Mesa commit must be rejected.
    for bad_commit in ["", "1234567", "not-a-hex-commit", "0000000011111111"] {
        let mut p = base();
        p.mesa_commit = bad_commit.to_owned();
        assert_eq!(
            select_backend_with_turnip_policy(&a840, None, Some(&p), &policy),
            BackendDecision::NoLocal(NoBackendReason::MesaPinMismatch),
            "bad_commit={bad_commit}"
        );
    }

    // Bionic ABI and ELF reject stay strictly blocked.
    let mut bionic = base();
    bionic.abi = TurnipAbi::Forbidden;
    assert_eq!(
        select_backend_with_turnip_policy(&a840, None, Some(&bionic), &policy),
        BackendDecision::NoLocal(NoBackendReason::ForbiddenAbi)
    );
    let mut bad_elf = base();
    bad_elf.elf_ok = false;
    assert_eq!(
        select_backend_with_turnip_policy(&a840, None, Some(&bad_elf), &policy),
        BackendDecision::NoLocal(NoBackendReason::ElfReject)
    );

    // Disallowed chip_id or missing chip_id must fail TargetMismatch.
    let mut wrong_chip = base();
    wrong_chip.chip_id = Some(0x9999_9999);
    assert_eq!(
        select_backend_with_turnip_policy(&a840, None, Some(&wrong_chip), &policy),
        BackendDecision::NoLocal(NoBackendReason::TargetMismatch)
    );
    let mut no_chip = base();
    no_chip.chip_id = None;
    assert_eq!(
        select_backend_with_turnip_policy(&a840, None, Some(&no_chip), &policy),
        BackendDecision::NoLocal(NoBackendReason::TargetMismatch)
    );

    // Smoke test cannot be skipped under CatalogManifest.
    let mut not_run = base();
    not_run.smoke = SmokeTest::NotRun;
    assert_eq!(
        select_backend_with_turnip_policy(&a840, None, Some(&not_run), &policy),
        BackendDecision::NoLocal(NoBackendReason::SmokeNotRun)
    );
    let mut failed = base();
    failed.smoke = SmokeTest::Failed;
    assert_eq!(
        select_backend_with_turnip_policy(&a840, None, Some(&failed), &policy),
        BackendDecision::NoLocal(NoBackendReason::SmokeFailed)
    );
}
