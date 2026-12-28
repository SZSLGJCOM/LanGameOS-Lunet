//! Android driver fingerprints and the two locations used for live Vulkan reports.

use std::path::Path;

use lunet_components::extract::hash_file_with_size;
use lunet_pc_runtime::icd_report::CollectDecision;

/// A matching failure is conclusive. A stale or unfinished store report must
/// still allow the guest's current measurement to be used.
pub(crate) fn load_icd_report(
    store_root: Option<&Path>,
    name: &str,
    evaluate: impl Fn(Option<&str>) -> CollectDecision,
) -> CollectDecision {
    let mut decision = evaluate(None);
    let Some(root) = store_root else {
        return decision;
    };
    let paths = [
        root.join("run").join(name),
        root.parent().unwrap_or(root).join("guest/run").join(name),
    ];
    for path in paths {
        if let Ok(text) = std::fs::read_to_string(path) {
            decision = evaluate(Some(&text));
            if decision.has_outcome() {
                break;
            }
        }
    }
    decision
}

/// Outcome of hashing the packaged Android/Bionic ICD in `nativeLibraryDir`.
/// Distinguishes a missing file from an I/O failure so probe explain does not
/// collapse both into a generic hash-failed tag.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum AndroidIcdHash {
    Hashed { size: u64, sha256: String },
    Missing,
    Unreadable,
}

/// Hash `liblunet_panvk_android.so` under the APK `nativeLibraryDir`.
pub(crate) fn hash_android_icd(native_lib_dir: &Path) -> AndroidIcdHash {
    let path =
        native_lib_dir.join(lunet_pc_runtime::driver_plan::VERIFIED_MALI_ANDROID_ICD_JNI_NAME);
    match hash_file_with_size(&path) {
        Ok((size, sha256)) => AndroidIcdHash::Hashed { size, sha256 },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => AndroidIcdHash::Missing,
        Err(_) => AndroidIcdHash::Unreadable,
    }
}

/// Explain why `assemble_panvk_probe` yielded `None`, without inventing a SHA or Tested.
pub(crate) fn classify_panvk_assemble(
    dir_present: bool,
    icd: Option<&AndroidIcdHash>,
    assembled: bool,
    mali0: bool,
    gpu_id: bool,
    csf: bool,
) -> &'static str {
    if assembled {
        return "assembled";
    }
    if !dir_present {
        return "native_lib_dir_missing";
    }
    match icd {
        None => "android_icd_hash_failed",
        Some(AndroidIcdHash::Missing) => "android_icd_file_missing",
        Some(AndroidIcdHash::Unreadable) => "android_icd_unreadable",
        Some(AndroidIcdHash::Hashed { .. }) => {
            if !mali0 {
                "mali0_absent"
            } else if !gpu_id {
                "gpu_id_missing"
            } else if !csf {
                "csf_uapi_missing"
            } else {
                "assemble_incomplete"
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Android can supply a native library directory even when the optional ICD is absent.
    #[test]
    fn packaged_icd_absent_explains_file_missing_and_does_not_assemble() {
        let dir = std::env::temp_dir().join(format!(
            "lunet-android-icd-missing-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).expect("temp native dir");
        let outcome = hash_android_icd(&dir);
        assert_eq!(outcome, AndroidIcdHash::Missing);
        assert_eq!(
            classify_panvk_assemble(true, Some(&outcome), false, true, true, true),
            "android_icd_file_missing"
        );
        assert_eq!(
            classify_panvk_assemble(false, None, false, true, true, true),
            "native_lib_dir_missing"
        );
        let assembled = lunet_pc_runtime::panvk_assemble::assemble_panvk_probe(
            &lunet_pc_runtime::panvk_assemble::PanVkAssembleInput {
                mali0_present: true,
                gpu_id: Some(lunet_pc_runtime::driver_plan::VERIFIED_MALI_GPU_ID),
                csf_uapi: Some(lunet_pc_runtime::driver_plan::VERIFIED_MALI_KBASE_CSF_UAPI),
                android_icd_sha256: None,
                caps: None,
                smoke: None,
            },
        );
        assert!(
            assembled.is_none(),
            "missing SHA must not assemble a PanVkProbe"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn hash_covers_the_packaged_bytes_even_when_they_differ_from_the_pin() {
        let dir = std::env::temp_dir().join(format!(
            "lunet-android-icd-present-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).expect("temp native dir");
        let path = dir.join(lunet_pc_runtime::driver_plan::VERIFIED_MALI_ANDROID_ICD_JNI_NAME);
        std::fs::write(&path, b"lunet-icd-fixture\n").expect("write fixture");
        match hash_android_icd(&dir) {
            AndroidIcdHash::Hashed { size, sha256 } => {
                assert_eq!(size, 18);
                assert_ne!(
                    size,
                    lunet_pc_runtime::driver_plan::VERIFIED_MALI_ANDROID_ICD_SIZE
                );
                assert_eq!(
                    sha256,
                    "bf8d93e4ae6b8ecbd925acda513349eb46c365a9fda2e0cd0c5edc5297c69e58"
                );
                assert_ne!(
                    sha256,
                    lunet_pc_runtime::driver_plan::VERIFIED_MALI_ANDROID_ICD_SHA256
                );
                assert_eq!(
                    classify_panvk_assemble(
                        true,
                        Some(&AndroidIcdHash::Hashed {
                            size,
                            sha256: sha256.clone()
                        }),
                        false,
                        true,
                        true,
                        true
                    ),
                    "assemble_incomplete"
                );
            }
            other => panic!("expected hashed fixture, got {other:?}"),
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn unreadable_and_hashed_reasons_stay_distinct() {
        assert_eq!(
            classify_panvk_assemble(
                true,
                Some(&AndroidIcdHash::Unreadable),
                false,
                true,
                true,
                true
            ),
            "android_icd_unreadable"
        );
        let hashed = AndroidIcdHash::Hashed {
            size: 1,
            sha256: "00".repeat(32),
        };
        assert_eq!(
            classify_panvk_assemble(true, Some(&hashed), true, true, true, true),
            "assembled"
        );
        assert_eq!(
            classify_panvk_assemble(true, Some(&hashed), false, false, true, true),
            "mali0_absent"
        );
    }

    #[test]
    fn optional_arm64_driver_matches_its_packaging_pin_when_present() {
        use lunet_pc_runtime::driver_plan::{
            VERIFIED_MALI_ANDROID_ICD_JNI_NAME, VERIFIED_MALI_ANDROID_ICD_SHA256,
            VERIFIED_MALI_ANDROID_ICD_SIZE,
        };
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../apps/lunet/app/src/main/jniLibs/arm64-v8a");
        let expected = if dir
            .join(VERIFIED_MALI_ANDROID_ICD_JNI_NAME)
            .try_exists()
            .unwrap()
        {
            AndroidIcdHash::Hashed {
                size: VERIFIED_MALI_ANDROID_ICD_SIZE,
                sha256: VERIFIED_MALI_ANDROID_ICD_SHA256.to_owned(),
            }
        } else {
            AndroidIcdHash::Missing
        };
        assert_eq!(hash_android_icd(&dir), expected);
    }
}
