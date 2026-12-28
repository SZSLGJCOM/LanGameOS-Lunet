//! Use a completed, matching PanVK report or try the packaged Android driver.
//! Guest Wine tuning is keyed to the separate glibc driver.

use std::path::{Path, PathBuf};

use crate::android_icd_probe::load_icd_report;
use lunet_components::extract::hash_file;
#[cfg(any(test, all(target_os = "android", feature = "android-jni")))]
use lunet_pc_runtime::driver_plan::VERIFIED_MALI_ANDROID_ICD_JNI_NAME;
use lunet_pc_runtime::panvk_collect::{
    PanVkCollectDecision, PanVkCollectReport, apply_panvk_collection, format_panvk_collect_report,
    parse_panvk_collect_report,
};

const COLLECT_REPORT_NAME: &str = "panvk-collect.txt";
pub(crate) const GUEST_REPORT: &str = "panvk-glibc-collect.txt";

pub(crate) fn guest_report(store: &Path) -> Option<PanVkCollectReport> {
    std::fs::read_to_string(store.join("run").join(GUEST_REPORT))
        .ok()
        .map(|text| parse_panvk_collect_report(&text))
}

// Wine loads the guest glibc ICD, independently of the Android smoke probe.
// This is the measured p0175 build. A different payload keeps the driver's defaults.
const UNITY_DXVK_GUEST_SHA256: &str =
    "76f9f7aa5e0242f89587526c1dd251e20d23f2c1d4cf247491702e3cdb329bc7";

pub(crate) fn guest_icd_library(dir: &Path) -> Option<PathBuf> {
    let manifest = dir.join("icd.json");
    let meta = manifest.symlink_metadata().ok()?;
    if !meta.is_file() || meta.len() > 64 * 1024 {
        return None;
    }
    let json: serde_json::Value = serde_json::from_slice(&std::fs::read(manifest).ok()?).ok()?;
    if json["ICD"]["library_path"].as_str()? != "./libvulkan_panfrost.so" {
        return None;
    }
    let library = dir.join("libvulkan_panfrost.so");
    library
        .symlink_metadata()
        .ok()?
        .is_file()
        .then_some(library)
}

/// Resolve only the single ICD selected by the launcher. A dual ICD, unknown
/// manifest layout or an unverified replacement must not inherit the tuning.
fn unity_dxvk_tuning_candidate(
    runtime: &Path,
    component: Option<&Path>,
    manifest: &str,
    gpu_id: Option<u32>,
    csf: Option<(u16, u16)>,
) -> Option<PathBuf> {
    use lunet_pc_runtime::driver_plan::{
        ENGINEERING_VK_ICD_DIR_NAME, ENGINEERING_VK_ICD_GUEST_PATH, VERIFIED_MALI_GPU_ID,
        VERIFIED_MALI_KBASE_CSF_UAPI,
    };
    if gpu_id != Some(VERIFIED_MALI_GPU_ID) || csf != Some(VERIFIED_MALI_KBASE_CSF_UAPI) {
        return None;
    }
    match manifest {
        ENGINEERING_VK_ICD_GUEST_PATH => {
            guest_icd_library(&runtime.join(ENGINEERING_VK_ICD_DIR_NAME))
        }
        "/opt/lunet/vulkan/icd.json" => component.and_then(guest_icd_library),
        _ => None,
    }
}

pub(crate) fn unity_dxvk_tuning_supported(
    runtime: &Path,
    component: Option<&Path>,
    manifest: &str,
    gpu_id: Option<u32>,
    csf: Option<(u16, u16)>,
) -> bool {
    unity_dxvk_tuning_candidate(runtime, component, manifest, gpu_id, csf)
        .as_deref()
        .and_then(|path| hash_file(path).ok())
        .as_deref()
        == Some(UNITY_DXVK_GUEST_SHA256)
}

fn load_panvk_collection_for_package(
    store_root: Option<&Path>,
    android_icd_sha256: Option<&str>,
) -> PanVkCollectDecision {
    load_icd_report(store_root, COLLECT_REPORT_NAME, |text| {
        let report = text.map(parse_panvk_collect_report);
        apply_panvk_collection(android_icd_sha256, report.as_ref())
    })
}

/// Persist a live report under `{store}/run/panvk-collect.txt` when the store already
/// exists. Failures are ignored; the in-memory decision is still returned to the probe.
fn persist_live_report(store_root: Option<&Path>, report: &PanVkCollectReport) {
    let Some(root) = store_root else {
        return;
    };
    if !root.is_dir() {
        return;
    }
    let run = root.join("run");
    if !run.is_dir() && std::fs::create_dir(&run).is_err() {
        return;
    }
    let path = run.join(COLLECT_REPORT_NAME);
    let _ = std::fs::write(path, format_panvk_collect_report(report));
}

/// Recheck the packaged file immediately before the live probe loads it.
pub(crate) fn confirm_attached_icd_sha256(
    icd_path: &Path,
    expected_android_icd_sha256: &str,
) -> Option<String> {
    if expected_android_icd_sha256.len() != 64 || !icd_path.is_file() {
        return None;
    }
    let actual = hash_file(icd_path).ok()?;
    actual
        .eq_ignore_ascii_case(expected_android_icd_sha256)
        .then_some(actual)
}

#[cfg(all(target_os = "android", feature = "android-jni"))]
fn try_live_android_icd_report(
    native_lib_dir: Option<&Path>,
    android_icd_sha256: Option<&str>,
) -> Option<PanVkCollectReport> {
    let sha = android_icd_sha256?;
    let icd = native_lib_dir?.join(VERIFIED_MALI_ANDROID_ICD_JNI_NAME);
    crate::android_panvk_live_smoke::try_run(&icd, sha)
}

#[cfg(not(all(target_os = "android", feature = "android-jni")))]
fn try_live_android_icd_report(_: Option<&Path>, _: Option<&str>) -> Option<PanVkCollectReport> {
    None
}

/// Product-path collection: prefer a matching on-disk live report; otherwise try a
/// live packaged-ICD smoke. Failure or inability to run leaves caps/smoke unset
/// (`NotRun`), never a forged `Passed`.
pub(crate) fn collect_panvk_for_package(
    store_root: Option<&Path>,
    android_icd_sha256: Option<&str>,
    native_lib_dir: Option<&Path>,
) -> PanVkCollectDecision {
    let disk = load_panvk_collection_for_package(store_root, android_icd_sha256);
    if disk.has_outcome() {
        return disk;
    }
    if let Some(report) = try_live_android_icd_report(native_lib_dir, android_icd_sha256) {
        let decision = apply_panvk_collection(android_icd_sha256, Some(&report));
        if decision.has_outcome() {
            persist_live_report(store_root, &report);
        }
        return decision;
    }
    disk
}

#[cfg(test)]
mod tests {
    use super::*;
    use lunet_pc_runtime::backend::{BackendDecision, NoBackendReason, SmokeTest, select_backend};
    use lunet_pc_runtime::driver_plan::{
        VERIFIED_MALI_ANDROID_ICD_SHA256, VERIFIED_MALI_GPU_ID, VERIFIED_MALI_KBASE_CSF_UAPI,
    };
    use lunet_pc_runtime::gpu::{GpuFamily, LocalSupport};
    use lunet_pc_runtime::panvk_assemble::{PanVkAssembleInput, assemble_panvk_probe};

    fn scratch(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "lunet-panvk-collect-{}-{}-{}",
            label,
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn unity_dxvk_tuning_tracks_the_selected_guest_library_and_rejects_other_stacks() {
        use lunet_pc_runtime::driver_plan::ENGINEERING_VK_ICD_GUEST_PATH;

        let root = scratch("unity-dxvk");
        let component = root.join("component");
        let engineering = root.join("vk-icd");
        let pin = "/opt/lunet/vulkan/icd.json";
        let gpu = Some(VERIFIED_MALI_GPU_ID);
        let csf = Some(VERIFIED_MALI_KBASE_CSF_UAPI);
        let candidate = |path, id, version| {
            unity_dxvk_tuning_candidate(&root, Some(&component), path, id, version)
        };
        for dir in [&component, &engineering] {
            std::fs::create_dir_all(dir).unwrap();
            std::fs::write(
                dir.join("icd.json"),
                r#"{"ICD":{"library_path":"./libvulkan_panfrost.so"}}"#,
            )
            .unwrap();
            std::fs::write(dir.join("libvulkan_panfrost.so"), b"other build").unwrap();
        }
        assert_eq!(
            candidate(pin, gpu, csf),
            Some(component.join("libvulkan_panfrost.so"))
        );
        assert_eq!(
            candidate(ENGINEERING_VK_ICD_GUEST_PATH, gpu, csf),
            Some(engineering.join("libvulkan_panfrost.so"))
        );
        assert!(!unity_dxvk_tuning_supported(
            &root,
            Some(&component),
            pin,
            gpu,
            csf
        ));
        assert!(candidate(pin, Some(0xb0020000), csf).is_none());
        assert!(candidate(pin, gpu, Some((1, 21))).is_none());
        assert!(candidate(pin, gpu, None).is_none());
        assert!(candidate("/opt/lunet/vulkan/icd.json:/other.json", gpu, csf).is_none());
        std::fs::write(
            component.join("icd.json"),
            r#"{"ICD":{"library_path":"../other.so"}}"#,
        )
        .unwrap();
        assert!(candidate(pin, gpu, csf).is_none());
        std::fs::remove_dir_all(root).unwrap();
    }

    fn write_report(root: &Path, body: &str) -> PathBuf {
        let run = root.join("run");
        std::fs::create_dir_all(&run).unwrap();
        let path = run.join(COLLECT_REPORT_NAME);
        std::fs::write(&path, body).unwrap();
        path
    }

    fn verified_input(
        caps: Option<lunet_pc_runtime::backend::VulkanCaps>,
        smoke: Option<SmokeTest>,
    ) -> PanVkAssembleInput {
        PanVkAssembleInput {
            mali0_present: true,
            gpu_id: Some(VERIFIED_MALI_GPU_ID),
            csf_uapi: Some(VERIFIED_MALI_KBASE_CSF_UAPI),
            android_icd_sha256: Some(VERIFIED_MALI_ANDROID_ICD_SHA256.to_owned()),
            caps,
            smoke,
        }
    }

    fn decide(probe: &lunet_pc_runtime::backend::PanVkProbe) -> BackendDecision {
        select_backend(
            &GpuFamily::Mali {
                model: "G710".into(),
            },
            Some(probe),
        )
    }

    fn live_body(source: &str, smoke: &str) -> String {
        format!(
            "source {source}\nicd_sha256 {sha}\nsmoke {smoke}\n",
            sha = VERIFIED_MALI_ANDROID_ICD_SHA256
        )
    }

    fn assemble(decision: &PanVkCollectDecision) -> lunet_pc_runtime::backend::PanVkProbe {
        assemble_panvk_probe(&verified_input(decision.caps.clone(), decision.smoke))
            .expect("verified triad must assemble")
    }

    #[test]
    fn missing_store_stays_not_run_and_is_not_tested() {
        let decision =
            collect_panvk_for_package(None, Some(VERIFIED_MALI_ANDROID_ICD_SHA256), None);
        assert_eq!(decision.trace, "collect=not_run reason=no_live_report");
        assert!(decision.smoke.is_none());
        let probe = assemble(&decision);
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
    fn host_live_runner_is_not_invented_from_a_present_icd_file() {
        // On the host, a dummy ICD file must not become Passed; the Android runner
        // is cfg-gated and the file is not a live measurement.
        let dir = scratch("dummy-icd");
        std::fs::write(dir.join(VERIFIED_MALI_ANDROID_ICD_JNI_NAME), b"not-an-icd").unwrap();
        let decision = collect_panvk_for_package(
            Some(&dir),
            Some(VERIFIED_MALI_ANDROID_ICD_SHA256),
            Some(&dir),
        );
        assert_eq!(decision.trace, "collect=not_run reason=no_live_report");
        assert!(decision.smoke.is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn rejected_disk_report_cannot_become_passed() {
        let root = scratch("rejected");
        write_report(
            &root,
            &format!(
                "source recorded_fill\nicd_sha256 {sha}\nsmoke passed\n",
                sha = VERIFIED_MALI_ANDROID_ICD_SHA256
            ),
        );
        let decision =
            collect_panvk_for_package(Some(&root), Some(VERIFIED_MALI_ANDROID_ICD_SHA256), None);
        assert_eq!(decision.trace, "collect=not_run reason=rejected_source");
        assert_eq!(assemble(&decision).smoke, SmokeTest::NotRun);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn wine_fixture_text_on_disk_is_not_live_passed() {
        let root = scratch("fixture");
        write_report(
            &root,
            "D3D11_CLEAR_READBACK PASS\nadapter Mali-G710 MC10\npanvk 26.2.99\n",
        );
        let decision =
            collect_panvk_for_package(Some(&root), Some(VERIFIED_MALI_ANDROID_ICD_SHA256), None);
        assert_eq!(decision.trace, "collect=not_run reason=rejected_source");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn guest_path_report_is_loaded() {
        let root = scratch("guest-parent");
        let store = root.join("store");
        std::fs::create_dir(&store).unwrap();
        let report_path = root.join("guest").join("run").join(COLLECT_REPORT_NAME);
        std::fs::create_dir_all(report_path.parent().unwrap()).unwrap();
        std::fs::write(&report_path, live_body("live_guest", "passed")).unwrap();
        let decision =
            load_panvk_collection_for_package(Some(&store), Some(VERIFIED_MALI_ANDROID_ICD_SHA256));
        assert!(
            decision
                .trace
                .starts_with("collect=live_guest smoke=passed")
        );
        assert!(matches!(
            decide(&assemble(&decision)),
            BackendDecision::Local {
                support: LocalSupport::Tested,
                ..
            }
        ));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn live_disk_report_selects_tested_and_is_not_rerun() {
        let root = scratch("live-disk");
        write_report(&root, &live_body("live_android_icd", "passed"));
        let decision =
            collect_panvk_for_package(Some(&root), Some(VERIFIED_MALI_ANDROID_ICD_SHA256), None);
        assert!(
            decision
                .trace
                .starts_with("collect=live_android_icd smoke=passed")
        );
        assert!(matches!(
            decide(&assemble(&decision)),
            BackendDecision::Local {
                support: LocalSupport::Tested,
                ..
            }
        ));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn live_failed_disk_report_is_not_tested() {
        let root = scratch("live-failed");
        write_report(&root, &live_body("live_guest", "failed"));
        let decision =
            collect_panvk_for_package(Some(&root), Some(VERIFIED_MALI_ANDROID_ICD_SHA256), None);
        assert!(
            decision
                .trace
                .starts_with("collect=live_guest smoke=failed")
        );
        let probe = assemble(&decision);
        assert_eq!(probe.smoke, SmokeTest::Failed);
        assert_eq!(
            decide(&probe),
            BackendDecision::NoLocal(NoBackendReason::SmokeFailed)
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn sha_mismatch_disk_report_stays_not_run() {
        let root = scratch("mismatch");
        write_report(
            &root,
            "source live_guest\nicd_sha256 0000000000000000000000000000000000000000000000000000000000000000\nsmoke passed\n",
        );
        let decision =
            collect_panvk_for_package(Some(&root), Some(VERIFIED_MALI_ANDROID_ICD_SHA256), None);
        assert_eq!(decision.trace, "collect=not_run reason=icd_mismatch");
        assert_eq!(assemble(&decision).smoke, SmokeTest::NotRun);
        let _ = std::fs::remove_dir_all(&root);
    }

    fn write_guest_report(store: &Path, body: &str) -> PathBuf {
        let path = store
            .parent()
            .expect("scratch store has a parent")
            .join("guest")
            .join("run")
            .join(COLLECT_REPORT_NAME);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, body).unwrap();
        path
    }

    #[test]
    fn rejected_store_report_falls_back_to_guest_run() {
        let root = scratch("rejected-fallback");
        let store = root.join("store");
        std::fs::create_dir(&store).unwrap();
        write_report(
            &store,
            &format!(
                "source recorded_fill\nicd_sha256 {sha}\nsmoke passed\n",
                sha = VERIFIED_MALI_ANDROID_ICD_SHA256
            ),
        );
        write_guest_report(&store, &live_body("live_guest", "passed"));
        let decision =
            load_panvk_collection_for_package(Some(&store), Some(VERIFIED_MALI_ANDROID_ICD_SHA256));
        assert!(
            decision
                .trace
                .starts_with("collect=live_guest smoke=passed")
        );
        assert!(matches!(
            decide(&assemble(&decision)),
            BackendDecision::Local {
                support: LocalSupport::Tested,
                ..
            }
        ));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn only_a_completed_store_probe_takes_precedence_over_the_guest() {
        let root = scratch("probe-precedence");
        let store = root.join("store");
        write_guest_report(&store, &live_body("live_guest", "passed"));
        let load = || {
            load_panvk_collection_for_package(Some(&store), Some(VERIFIED_MALI_ANDROID_ICD_SHA256))
        };
        write_report(&store, &live_body("live_android_icd", "not_run"));
        assert_eq!(load().smoke, Some(SmokeTest::Passed));

        write_report(&store, &live_body("live_android_icd", "failed"));
        assert_eq!(load().smoke, Some(SmokeTest::Failed));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn mismatch_store_report_falls_back_to_guest_run() {
        let root = scratch("mismatch-fallback");
        let store = root.join("store");
        std::fs::create_dir(&store).unwrap();
        write_report(
            &store,
            "source live_guest\nicd_sha256 0000000000000000000000000000000000000000000000000000000000000000\nsmoke passed\n",
        );
        write_guest_report(&store, &live_body("live_guest", "passed"));
        let decision =
            load_panvk_collection_for_package(Some(&store), Some(VERIFIED_MALI_ANDROID_ICD_SHA256));
        assert!(
            decision
                .trace
                .starts_with("collect=live_guest smoke=passed")
        );
        assert_eq!(assemble(&decision).smoke, SmokeTest::Passed);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn rejected_store_and_guest_reports_stay_not_run() {
        let root = scratch("both-rejected");
        let store = root.join("store");
        std::fs::create_dir(&store).unwrap();
        write_report(
            &store,
            &format!(
                "source recorded_fill\nicd_sha256 {sha}\nsmoke passed\n",
                sha = VERIFIED_MALI_ANDROID_ICD_SHA256
            ),
        );
        write_guest_report(
            &store,
            &format!(
                "source recorded_fill\nicd_sha256 {sha}\nsmoke passed\n",
                sha = VERIFIED_MALI_ANDROID_ICD_SHA256
            ),
        );
        let decision =
            load_panvk_collection_for_package(Some(&store), Some(VERIFIED_MALI_ANDROID_ICD_SHA256));
        assert_eq!(decision.trace, "collect=not_run reason=rejected_source");
        assert_eq!(assemble(&decision).smoke, SmokeTest::NotRun);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn confirm_attached_icd_rehashes_file_and_rejects_mismatch() {
        let dir = scratch("attached-sha");
        let path = dir.join("liblunet_panvk_android.so");
        std::fs::write(&path, b"lunet-attached-icd-fixture").unwrap();
        let actual = hash_file(&path).expect("fixture must hash");
        assert_eq!(
            actual,
            "07e458c4a0077f1e3d48486c6ee118f75bd2190ad283641962444eb69a890c23"
        );
        assert_eq!(
            confirm_attached_icd_sha256(
                &path,
                "07e458c4a0077f1e3d48486c6ee118f75bd2190ad283641962444eb69a890c23"
            ),
            Some(actual.clone())
        );
        // A caller-supplied expected SHA that does not match the attached
        // bytes must not be accepted (and so cannot be written into a report).
        assert_eq!(
            confirm_attached_icd_sha256(&path, VERIFIED_MALI_ANDROID_ICD_SHA256),
            None
        );
        assert_eq!(confirm_attached_icd_sha256(&path, ""), None);
        assert_eq!(
            confirm_attached_icd_sha256(
                &dir.join("missing.so"),
                "07e458c4a0077f1e3d48486c6ee118f75bd2190ad283641962444eb69a890c23"
            ),
            None
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
