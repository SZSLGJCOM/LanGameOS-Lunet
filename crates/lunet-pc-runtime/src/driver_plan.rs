//! Driver package pins, device constraints and the opt-in engineering ICD.
//! See [`GpuFamily::drivers`] for device-specific driver preference.

use std::path::Path;

use crate::gpu::GpuFamily;

/// K50 Pro fingerprint for the Android/Bionic PanVK ICD. Its guest glibc
/// counterpart has a separate pin.
pub const VERIFIED_MALI_GPU_ID: u32 = 0xa862_0004;
/// CSF uAPI that matches [`crate::backend::TESTED_KBASE_CSF_UAPI`].
pub const VERIFIED_MALI_KBASE_CSF_UAPI: (u16, u16) = (1, 18);
/// SHA-256 of the Verified Android ICD `.so` (not the guest glibc ICD).
pub const VERIFIED_MALI_ANDROID_ICD_SHA256: &str =
    "df3793e8f7b4766c2bba45d44872e7b9b65dfbff23e87f42f1f7cbedcfd6ed0d";
/// Scaffolding commit of panvk-kbase-android for the Verified Android ICD (`v26.3.1-3`).
pub const VERIFIED_MALI_ANDROID_SCAFFOLDING: &str = "cf70e02b";
/// Mesa base pin used to build the Verified Android ICD.
pub const VERIFIED_MALI_ANDROID_MESA_PIN: &str = "5a07217f";
/// `driverInfo` git fragment reported by the Verified Android ICD on device.
pub const VERIFIED_MALI_ANDROID_DRIVER_INFO: &str = "git-8145e98065, p0175";
/// Byte size of the Verified Android ICD `.so` (jniLibs `liblunet_panvk_android.so`).
pub const VERIFIED_MALI_ANDROID_ICD_SIZE: u64 = 35_676_632;
/// APK `jniLibs/arm64-v8a` file name for the Verified Android/Bionic ICD (not the Wine guest ELF).
pub const VERIFIED_MALI_ANDROID_ICD_JNI_NAME: &str = "liblunet_panvk_android.so";

/// Adreno Verified fingerprint slots — **NotRun** until a real-device triad is authorized.
///
/// Triad = chip_id/gen + kgsl + guest **glibc** ICD sha (not an Android/Bionic ICD track).
/// Empty / `None` means [`crate::backend::select_turnip`] never elevates to
/// [`crate::gpu::LocalSupport::Tested`]; Local+Untested is the ceiling without a device run.
/// Do **not** pin the package-level candidate ICD SHA (`7AFF8FC9…`) here.
pub const VERIFIED_ADRENO_GEN: Option<u8> = None;
pub const VERIFIED_ADRENO_CHIP_ID: Option<u32> = None;
pub const VERIFIED_ADRENO_MODEL: Option<u16> = None;
pub const VERIFIED_ADRENO_KGSL_VER: Option<u32> = None;
/// Empty = NotRun. Package candidate SHA stays out of product Verified until authorized+device.
pub const VERIFIED_ADRENO_ICD_SHA256: &str = "";
/// Empty = NotRun for the *Verified device* slot. Package pin is [`TURNIP_MESA_PIN`].
pub const VERIFIED_ADRENO_MESA_COMMIT: &str = "";

/// SHA-256 of the packaged Linux ICD after its runtime library path is fixed.
pub const LUNET_PANVK_GLIBC_SHA256: &str =
    "701206691b2908a9537f648a9fc2ff2eef97a40660438b1109853328f0c689f5";

/// Package-contract Mesa pin for the guest glibc Turnip(KGSL) ICD (not a device fingerprint).
/// Matches `mesa_commit.txt` of `glibc-turnip-kgsl-5a07217f034b`.
pub const TURNIP_MESA_PIN: &str = "5a07217f034b3e50d8c7c7794f97a2df1742613b";

/// Returns `true` when `commit` is a valid 8..=64-character ASCII hexadecimal git commit string.
pub fn is_valid_mesa_commit(commit: &str) -> bool {
    let c = commit.trim();
    (8..=64).contains(&c.len()) && c.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Returns `true` when `sha` is an exact 64-character lowercase ASCII hexadecimal SHA-256 digest.
pub fn is_valid_sha256_hex(sha: &str) -> bool {
    sha.len() == 64 && sha.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// Policy controlling how Turnip Mesa commit, ICD digest, and target chip allow-list are checked
/// in [`crate::backend::select_backend_with_turnip_policy`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum TurnipPinPolicy {
    /// Legacy default: require the compile-time [`TURNIP_MESA_PIN`] contract.
    #[default]
    CompiledDefault,
    /// Independent catalog-driven driver update: accept any valid 8..=64-char hex Mesa commit
    /// installed via a verified catalog manifest, optionally pinned to an expected commit,
    /// exact 64-char lowercase SHA-256 digest, and/or allowed KGSL `chip_id`s.
    CatalogManifest {
        expected_mesa_commit: Option<String>,
        expected_icd_sha256: Option<String>,
        allowed_chip_ids: Option<Vec<u32>>,
    },
}

impl TurnipPinPolicy {
    /// Checks whether a probed Mesa commit satisfies this policy.
    pub fn matches_mesa_commit(&self, probe_commit: &str) -> bool {
        match self {
            Self::CompiledDefault => {
                let c = probe_commit.trim().to_ascii_lowercase();
                if c.is_empty() {
                    return false;
                }
                let pin = TURNIP_MESA_PIN.to_ascii_lowercase();
                c == pin || (c.len() >= 8 && pin.starts_with(&c)) || c.starts_with(&pin)
            }
            Self::CatalogManifest {
                expected_mesa_commit,
                ..
            } => {
                if !is_valid_mesa_commit(probe_commit) {
                    return false;
                }
                let Some(expected) = expected_mesa_commit.as_deref() else {
                    return true;
                };
                if !is_valid_mesa_commit(expected) {
                    return false;
                }
                let c = probe_commit.trim().to_ascii_lowercase();
                let e = expected.trim().to_ascii_lowercase();
                c == e || e.starts_with(&c) || c.starts_with(&e)
            }
        }
    }

    /// Checks whether a probed guest ICD SHA-256 satisfies this policy.
    /// When [`Self::CatalogManifest`] specifies `expected_icd_sha256`, an exact 64-char
    /// lowercase hex match is required.
    pub fn matches_icd_sha256(&self, probe_sha256: Option<&str>) -> bool {
        match self {
            Self::CompiledDefault => true,
            Self::CatalogManifest {
                expected_icd_sha256: None,
                ..
            } => true,
            Self::CatalogManifest {
                expected_icd_sha256: Some(expected),
                ..
            } => {
                is_valid_sha256_hex(expected)
                    && probe_sha256.is_some_and(|actual| actual == expected)
            }
        }
    }

    /// Checks whether a probed KGSL `chip_id` satisfies this policy's `allowed_chip_ids`, if set.
    pub fn matches_chip_id(&self, probe_chip_id: Option<u32>) -> bool {
        match self {
            Self::CompiledDefault => true,
            Self::CatalogManifest {
                allowed_chip_ids: None,
                ..
            } => true,
            Self::CatalogManifest {
                allowed_chip_ids: Some(allowed),
                ..
            } => probe_chip_id.is_some_and(|chip| allowed.contains(&chip)),
        }
    }
}

/// GPU family filter for [`DriverCompatibilityRecord`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GpuFamilyConstraint {
    /// Adreno numeric model range (inclusive), e.g. `600..=699`, `700..=799`, `800..=899`.
    AdrenoRange { min_model: u16, max_model: u16 },
    /// Arm Mali / Immortalis GPU; empty `model_prefixes` accepts any Mali model.
    Mali { model_prefixes: Vec<String> },
}

/// Device hardware facts evaluated by [`DriverCompatibilityRecord::matches_device`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceDriverFacts<'a> {
    pub family: &'a GpuFamily,
    /// Qualcomm KGSL `chip_id` when probed on Adreno.
    pub chip_id: Option<u32>,
    /// Arm kbase `gpu_id` when probed on Mali.
    pub gpu_id: Option<u32>,
    /// Arm kbase CSF/JM `(major, minor)` uAPI version when probed on Mali.
    pub kbase_uapi: Option<(u16, u16)>,
}

/// Compatibility matrix entry describing how Android/Bionic ICD, guest/glibc ICD, DXVK, and
/// VKD3D-Proton map to a GPU family, optional `chip_ids` / `gpu_ids`, and optional `min_kbase_uapi`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DriverCompatibilityRecord {
    /// Component or stack identifier for diagnostics.
    pub id: String,
    /// Required GPU family (Adreno tier range or Mali).
    pub gpu_family: GpuFamilyConstraint,
    /// Paired Android/Bionic host ICD version or identifier, if applicable.
    pub android_bionic_icd: Option<String>,
    /// Paired guest/glibc ICD version or Mesa commit, if applicable.
    pub guest_glibc_icd: Option<String>,
    /// Minimum DXVK version tag required with this driver stack, if constrained.
    pub dxvk_min_version: Option<String>,
    /// Minimum VKD3D-Proton version tag required with this driver stack, if constrained.
    pub vkd3d_min_version: Option<String>,
    /// Allowed Adreno KGSL `chip_id`s; empty means any chip within `gpu_family`.
    pub chip_ids: Vec<u32>,
    /// Allowed Arm Mali `gpu_id`s; empty means any `gpu_id` within `gpu_family`.
    pub gpu_ids: Vec<u32>,
    /// Minimum Arm kbase `(major, minor)` uAPI version required; `None` means unrestricted.
    pub min_kbase_uapi: Option<(u16, u16)>,
}

impl DriverCompatibilityRecord {
    /// Returns `true` iff `device` satisfies GPU family, optional `chip_ids`, optional `gpu_ids`,
    /// and optional `min_kbase_uapi` constraints.
    pub fn matches_device(&self, device: &DeviceDriverFacts<'_>) -> bool {
        let family_ok = match (&self.gpu_family, device.family) {
            (
                GpuFamilyConstraint::AdrenoRange {
                    min_model,
                    max_model,
                },
                GpuFamily::Adreno { model },
            ) => (*min_model..=*max_model).contains(model),
            (
                GpuFamilyConstraint::Mali { model_prefixes },
                GpuFamily::Mali { model },
            ) => {
                model_prefixes.is_empty()
                    || model_prefixes.iter().any(|prefix| {
                        let p = prefix.trim().to_ascii_lowercase();
                        !p.is_empty() && model.to_ascii_lowercase().starts_with(&p)
                    })
            }
            _ => false,
        };
        if !family_ok {
            return false;
        }
        if !self.chip_ids.is_empty()
            && !device.chip_id.is_some_and(|id| self.chip_ids.contains(&id))
        {
            return false;
        }
        if !self.gpu_ids.is_empty()
            && !device.gpu_id.is_some_and(|id| self.gpu_ids.contains(&id))
        {
            return false;
        }
        if let Some(min_uapi) = self.min_kbase_uapi
            && !device.kbase_uapi.is_some_and(|uapi| uapi >= min_uapi)
        {
            return false;
        }
        true
    }
}

/// Host subdirectory (under the session runtime dir, bound at `/run/lunet`) that may
/// hold an opt-in engineering Vulkan ICD for A/B test runs.
pub const ENGINEERING_VK_ICD_DIR_NAME: &str = "vk-icd";
/// Empty marker that must sit next to `icd.json`; without it the override is ignored.
pub const ENGINEERING_VK_ICD_ENABLE_NAME: &str = "enable";
/// ICD manifest file name required inside [`ENGINEERING_VK_ICD_DIR_NAME`].
pub const ENGINEERING_VK_ICD_JSON_NAME: &str = "icd.json";
/// Guest path applied to `VK_ICD_FILENAMES` / `VK_DRIVER_FILES` when the override is on.
pub const ENGINEERING_VK_ICD_GUEST_PATH: &str = "/run/lunet/vk-icd/icd.json";

fn is_plain_regular_file(path: &Path) -> bool {
    match path.symlink_metadata() {
        Ok(meta) => meta.file_type().is_file(),
        Err(_) => false,
    }
}

fn is_plain_directory(path: &Path) -> bool {
    match path.symlink_metadata() {
        Ok(meta) => meta.file_type().is_dir(),
        Err(_) => false,
    }
}

/// If `host_runtime/vk-icd/enable` is present, require a regular `icd.json` in that
/// same directory (no symlink, no path from the caller) and return the guest ICD path.
///
/// Absent `enable` → `Ok(None)` (default component ICD is unchanged).
/// `enable` present but the tree is invalid → `Err`, so a test run cannot silently
/// fall back to the stock ICD.
pub fn engineering_vk_icd_guest_path(
    host_runtime: &Path,
) -> Result<Option<&'static str>, String> {
    let dir = host_runtime.join(ENGINEERING_VK_ICD_DIR_NAME);
    let enable = dir.join(ENGINEERING_VK_ICD_ENABLE_NAME);
    if !enable.exists() {
        return Ok(None);
    }
    if !is_plain_directory(&dir) {
        return Err("engineering vk-icd: vk-icd must be a regular directory".into());
    }
    if !is_plain_regular_file(&enable) {
        return Err("engineering vk-icd: enable must be a regular file".into());
    }
    let json = dir.join(ENGINEERING_VK_ICD_JSON_NAME);
    if !is_plain_regular_file(&json) {
        return Err("engineering vk-icd: icd.json must be a regular file (enable is present)".into());
    }
    Ok(Some(ENGINEERING_VK_ICD_GUEST_PATH))
}

/// Replace `VK_ICD_FILENAMES` and `VK_DRIVER_FILES` when the engineering ICD is opted in.
/// Returns whether the env was changed.
pub fn apply_engineering_vk_icd(
    env: &mut Vec<(String, String)>,
    host_runtime: &Path,
) -> Result<bool, String> {
    let Some(path) = engineering_vk_icd_guest_path(host_runtime)? else {
        return Ok(false);
    };
    env.retain(|(key, _)| key != "VK_ICD_FILENAMES" && key != "VK_DRIVER_FILES");
    env.push(("VK_ICD_FILENAMES".into(), path.into()));
    env.push(("VK_DRIVER_FILES".into(), path.into()));
    Ok(true)
}

/// One-line host log for [`apply_engineering_vk_icd`]: result and the `VK_ICD_FILENAMES` value.
pub fn describe_engineering_vk_icd_apply(
    result: &Result<bool, String>,
    env: &[(String, String)],
) -> String {
    let path = env
        .iter()
        .find(|(key, _)| key == "VK_ICD_FILENAMES")
        .map(|(_, value)| value.as_str())
        .unwrap_or("(unset)");
    match result {
        Ok(true) => format!("apply_engineering_vk_icd result=applied VK_ICD_FILENAMES={path}"),
        Ok(false) => format!("apply_engineering_vk_icd result=skipped VK_ICD_FILENAMES={path}"),
        Err(error) => format!(
            "apply_engineering_vk_icd result=error error={error} VK_ICD_FILENAMES={path}"
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verified_android_icd_fingerprint_is_pinned() {
        assert_eq!(VERIFIED_MALI_GPU_ID, 0xa862_0004);
        assert_eq!(VERIFIED_MALI_KBASE_CSF_UAPI, (1, 18));
        assert_eq!(VERIFIED_MALI_ANDROID_ICD_SHA256.len(), 64);
        assert_eq!(
            VERIFIED_MALI_ANDROID_ICD_SHA256,
            "df3793e8f7b4766c2bba45d44872e7b9b65dfbff23e87f42f1f7cbedcfd6ed0d"
        );
        assert_eq!(VERIFIED_MALI_ANDROID_SCAFFOLDING, "cf70e02b");
        assert_eq!(VERIFIED_MALI_ANDROID_MESA_PIN, "5a07217f");
        assert_eq!(VERIFIED_MALI_ANDROID_DRIVER_INFO, "git-8145e98065, p0175");
        assert_eq!(VERIFIED_MALI_ANDROID_ICD_SIZE, 35_676_632);
        assert_eq!(VERIFIED_MALI_ANDROID_ICD_JNI_NAME, "liblunet_panvk_android.so");
    }

    #[test]
    fn adreno_verified_fingerprint_slots_are_notrun() {
        assert_eq!(VERIFIED_ADRENO_GEN, None);
        assert_eq!(VERIFIED_ADRENO_CHIP_ID, None);
        assert_eq!(VERIFIED_ADRENO_MODEL, None);
        assert_eq!(VERIFIED_ADRENO_KGSL_VER, None);
        assert!(VERIFIED_ADRENO_ICD_SHA256.is_empty());
        assert!(VERIFIED_ADRENO_MESA_COMMIT.is_empty());
        assert_eq!(
            TURNIP_MESA_PIN,
            "5a07217f034b3e50d8c7c7794f97a2df1742613b"
        );
        assert!(TURNIP_MESA_PIN.starts_with(VERIFIED_MALI_ANDROID_MESA_PIN));
    }

    fn icd_test_root(case: &str) -> std::path::PathBuf {
        let time = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("lunet-vk-icd-{case}-{}-{time}", std::process::id()));
        std::fs::create_dir(&root).unwrap();
        root
    }

    #[test]
    fn engineering_vk_icd_is_off_by_default() {
        let root = icd_test_root("off");
        let mut env = vec![(
            "VK_ICD_FILENAMES".into(),
            "/opt/lunet/vulkan/icd.json".into(),
        )];
        assert_eq!(engineering_vk_icd_guest_path(&root).unwrap(), None);
        assert!(!apply_engineering_vk_icd(&mut env, &root).unwrap());
        assert_eq!(env[0].1, "/opt/lunet/vulkan/icd.json");
        assert_eq!(
            describe_engineering_vk_icd_apply(&Ok(false), &env),
            "apply_engineering_vk_icd result=skipped VK_ICD_FILENAMES=/opt/lunet/vulkan/icd.json"
        );
        // json without the enable marker must not override
        let dir = root.join(ENGINEERING_VK_ICD_DIR_NAME);
        std::fs::create_dir(&dir).unwrap();
        std::fs::write(dir.join(ENGINEERING_VK_ICD_JSON_NAME), "{}").unwrap();
        assert!(!apply_engineering_vk_icd(&mut env, &root).unwrap());
        assert_eq!(env[0].1, "/opt/lunet/vulkan/icd.json");
        assert_eq!(
            describe_engineering_vk_icd_apply(&Ok(false), &env),
            "apply_engineering_vk_icd result=skipped VK_ICD_FILENAMES=/opt/lunet/vulkan/icd.json"
        );
        assert_eq!(
            describe_engineering_vk_icd_apply(&Ok(false), &[]),
            "apply_engineering_vk_icd result=skipped VK_ICD_FILENAMES=(unset)"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn engineering_vk_icd_replaces_component_paths_when_enabled() {
        let root = icd_test_root("on");
        let dir = root.join(ENGINEERING_VK_ICD_DIR_NAME);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(ENGINEERING_VK_ICD_ENABLE_NAME), b"").unwrap();
        std::fs::write(dir.join(ENGINEERING_VK_ICD_JSON_NAME), "{}").unwrap();
        let mut env = vec![
            (
                "VK_ICD_FILENAMES".into(),
                "/opt/lunet/vulkan/icd.json".into(),
            ),
            ("VK_DRIVER_FILES".into(), "/opt/lunet/vulkan/icd.json".into()),
            ("GALLIUM_DRIVER".into(), "zink".into()),
        ];
        assert_eq!(
            engineering_vk_icd_guest_path(&root).unwrap(),
            Some(ENGINEERING_VK_ICD_GUEST_PATH)
        );
        assert!(apply_engineering_vk_icd(&mut env, &root).unwrap());
        assert_eq!(
            env.iter()
                .filter(|(k, _)| k == "VK_ICD_FILENAMES" || k == "VK_DRIVER_FILES")
                .map(|(_, v)| v.as_str())
                .collect::<Vec<_>>(),
            [ENGINEERING_VK_ICD_GUEST_PATH, ENGINEERING_VK_ICD_GUEST_PATH]
        );
        assert_eq!(env.iter().find(|(k, _)| k == "GALLIUM_DRIVER").unwrap().1, "zink");
        assert_eq!(
            describe_engineering_vk_icd_apply(&Ok(true), &env),
            format!(
                "apply_engineering_vk_icd result=applied VK_ICD_FILENAMES={ENGINEERING_VK_ICD_GUEST_PATH}"
            )
        );
        // enable without icd.json is fail-closed
        std::fs::remove_file(dir.join(ENGINEERING_VK_ICD_JSON_NAME)).unwrap();
        let missing = apply_engineering_vk_icd(&mut env, &root);
        assert!(missing.is_err());
        let described = describe_engineering_vk_icd_apply(&missing, &env);
        assert!(described.starts_with("apply_engineering_vk_icd result=error error="), "{described}");
        assert!(
            described.contains(&format!("VK_ICD_FILENAMES={ENGINEERING_VK_ICD_GUEST_PATH}")),
            "{described}"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn turnip_pin_policy_distinguishes_compiled_default_and_catalog_manifest() {
        assert!(TurnipPinPolicy::CompiledDefault.matches_mesa_commit(TURNIP_MESA_PIN));
        assert!(TurnipPinPolicy::CompiledDefault.matches_mesa_commit(&TURNIP_MESA_PIN[..8]));
        assert!(!TurnipPinPolicy::CompiledDefault.matches_mesa_commit("deadbeefcafe0001"));

        let sha = "a1b2c3d4".repeat(8);
        let policy = TurnipPinPolicy::CatalogManifest {
            expected_mesa_commit: Some("deadbeefcafe".into()),
            expected_icd_sha256: Some(sha.clone()),
            allowed_chip_ids: Some(vec![0x4405_0000, 0x4305_0a01]),
        };
        assert!(policy.matches_mesa_commit("deadbeefcafe000123456789abcdef0123456789"));
        assert!(policy.matches_mesa_commit("deadbeef"));
        assert!(!policy.matches_mesa_commit("deadbee")); // < 8 hex chars
        assert!(!policy.matches_mesa_commit("deadbeef-dirty")); // non-hex
        assert!(!policy.matches_mesa_commit("1111222233334444"));
        assert!(policy.matches_icd_sha256(Some(&sha)));
        assert!(!policy.matches_icd_sha256(Some(&sha.to_ascii_uppercase())));
        assert!(!policy.matches_icd_sha256(None));
        assert!(policy.matches_chip_id(Some(0x4405_0000)));
        assert!(!policy.matches_chip_id(Some(0x9999_9999)));
        assert!(!policy.matches_chip_id(None));

        let open_commit = TurnipPinPolicy::CatalogManifest {
            expected_mesa_commit: None,
            expected_icd_sha256: None,
            allowed_chip_ids: None,
        };
        assert!(open_commit.matches_mesa_commit("0123456789abcdef"));
        assert!(!open_commit.matches_mesa_commit("not-hex!"));
        assert!(!open_commit.matches_mesa_commit("1234567"));
    }

    #[test]
    fn driver_compatibility_record_matches_adreno_and_mali_devices() {
        let adreno_rec = DriverCompatibilityRecord {
            id: "turnip-a8xx-25.2".into(),
            gpu_family: GpuFamilyConstraint::AdrenoRange {
                min_model: 800,
                max_model: 899,
            },
            android_bionic_icd: None,
            guest_glibc_icd: Some("deadbeefcafe0001".into()),
            dxvk_min_version: Some("2.4.1".into()),
            vkd3d_min_version: Some("2.13".into()),
            chip_ids: vec![0x4405_0000],
            gpu_ids: Vec::new(),
            min_kbase_uapi: None,
        };
        let a840 = GpuFamily::Adreno { model: 840 };
        let a740 = GpuFamily::Adreno { model: 740 };
        assert!(adreno_rec.matches_device(&DeviceDriverFacts {
            family: &a840,
            chip_id: Some(0x4405_0000),
            gpu_id: None,
            kbase_uapi: None,
        }));
        assert!(!adreno_rec.matches_device(&DeviceDriverFacts {
            family: &a840,
            chip_id: Some(0x4405_0001),
            gpu_id: None,
            kbase_uapi: None,
        }));
        assert!(!adreno_rec.matches_device(&DeviceDriverFacts {
            family: &a740,
            chip_id: Some(0x4405_0000),
            gpu_id: None,
            kbase_uapi: None,
        }));

        let mali_rec = DriverCompatibilityRecord {
            id: "panvk-g710-csf".into(),
            gpu_family: GpuFamilyConstraint::Mali {
                model_prefixes: vec!["G710".into(), "G615".into()],
            },
            android_bionic_icd: Some("v26.3.1-3".into()),
            guest_glibc_icd: Some("5a07217f".into()),
            dxvk_min_version: Some("2.4".into()),
            vkd3d_min_version: Some("2.12".into()),
            chip_ids: Vec::new(),
            gpu_ids: vec![VERIFIED_MALI_GPU_ID],
            min_kbase_uapi: Some((1, 18)),
        };
        let g710 = GpuFamily::Mali {
            model: "G710 MC10".into(),
        };
        assert!(mali_rec.matches_device(&DeviceDriverFacts {
            family: &g710,
            chip_id: None,
            gpu_id: Some(VERIFIED_MALI_GPU_ID),
            kbase_uapi: Some((1, 18)),
        }));
        assert!(!mali_rec.matches_device(&DeviceDriverFacts {
            family: &g710,
            chip_id: None,
            gpu_id: Some(VERIFIED_MALI_GPU_ID),
            kbase_uapi: Some((1, 17)),
        }));
        assert!(!mali_rec.matches_device(&DeviceDriverFacts {
            family: &g710,
            chip_id: None,
            gpu_id: Some(0x0000_0001),
            kbase_uapi: Some((1, 18)),
        }));
        assert!(!mali_rec.matches_device(&DeviceDriverFacts {
            family: &a840,
            chip_id: Some(0x4405_0000),
            gpu_id: Some(VERIFIED_MALI_GPU_ID),
            kbase_uapi: Some((1, 18)),
        }));
    }

}
