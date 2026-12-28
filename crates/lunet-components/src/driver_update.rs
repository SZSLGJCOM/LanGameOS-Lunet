//! Pre-switch independent driver update gate and real-game trial/rollback wiring.
//!
//! Installing a new driver component into [`Store`] does not automatically activate it when a
//! driver is already selected. Before promoting a staged candidate to the active `vulkanDriver`
//! selection, [`verify_staged_driver_candidate`] and [`DriverUpdateGate`] enforce:
//!
//! 1. **ABI domain isolation**: `android-bionic` vs. `guest-glibc` (`aarch64-glibc` /
//!    `aarch64-linux-gnu`) must match the target slot domain; a Bionic ICD can never enter the
//!    guest glibc Vulkan slot.
//! 2. **On-disk payload integrity**: re-hashes the installed payload file with SHA-256 and checks
//!    both digest and byte size against the catalog manifest.
//! 3. **Image correctness / smoke probe**: only [`ImageSmokeResult::Passed`] allows promotion;
//!    `NotRun` and `Failed` leave the current selection untouched.
//! 4. **In-session lease freeze + last-good rollback**: switching selection while a session lease
//!    exists never mutates the running session's pinned snapshot (`sessions/<session>.json`), and
//!    subsequent trial runs wire into [`Store::begin_last_good_combo`],
//!    [`Store::mark_last_good_combo_ready`], and [`Store::record_last_good_combo_not_ready`] so
//!    consecutive real-game failures automatically restore the previous last-known-good driver.

use std::fmt;
use std::fs;
use std::path::PathBuf;

use crate::error::ComponentError;
use crate::extract::hash_file_with_size;
use crate::game_config::GameConfig;
use crate::last_good_combo::{ComboIdentity, NotReadyResult, ReadyEvidence};
use crate::last_good_combo_store::ComboContext;
use crate::manifest::{
    Catalog, ComponentManifest, DriverKind, Slot, is_guest_glibc_driver_abi,
};
use crate::session::{GuestProfile, SessionSnapshot};
use crate::store::Store;
use crate::tier::GpuTier;

/// Outcome of the pre-promotion image correctness / readback smoke probe for a staged driver.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImageSmokeResult {
    /// Probe executed against the candidate driver and the read-back image matched.
    Passed,
    /// Probe executed and failed (crash, black screen, or image mismatch).
    Failed,
    /// Probe has not run; never sufficient to promote a driver candidate.
    NotRun,
}

/// Why a staged driver candidate was rejected prior to changing store selection.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DriverCandidateReject {
    /// Manifest does not belong to `Slot::VulkanDriver`.
    NotVulkanDriver(Slot),
    /// Manifest ABI or `driverCompat.driverKind` disagrees with the target driver domain.
    AbiDomainMismatch {
        expected: DriverKind,
        manifest_abi: String,
        declared_kind: Option<DriverKind>,
    },
    /// Candidate does not support the current device's [`GpuTier`].
    IncompatibleTier { component_id: String, tier: GpuTier },
    /// Candidate is not installed at the manifest's SHA-256 in the component store.
    NotInstalledOrStale { component_id: String },
    /// Installed payload file is missing, not a regular file, or unreadable.
    PayloadMissing { path: PathBuf },
    /// On-disk payload SHA-256 disagrees with manifest `sha256` (corruption or tampering).
    Sha256Mismatch { expected: String, actual: String },
    /// On-disk payload byte size disagrees with manifest `size`.
    SizeMismatch { expected: u64, found: u64 },
    /// Image correctness probe has not run.
    ImageSmokeNotRun,
    /// Image correctness probe failed.
    ImageSmokeFailed,
}

impl fmt::Display for DriverCandidateReject {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotVulkanDriver(slot) => {
                write!(f, "组件槽位为 {}，不是 vulkanDriver", slot.name())
            }
            Self::AbiDomainMismatch {
                expected,
                manifest_abi,
                declared_kind,
            } => write!(
                f,
                "驱动 ABI 域不匹配：目标为 {}，清单 abi={manifest_abi:?}，driverKind={:?}",
                expected.as_str(),
                declared_kind.map(DriverKind::as_str)
            ),
            Self::IncompatibleTier { component_id, tier } => {
                write!(f, "驱动 {component_id} 不适用于 GPU 分级 {}", tier.name())
            }
            Self::NotInstalledOrStale { component_id } => {
                write!(f, "驱动 {component_id} 未安装或已安装摘要与清单不一致")
            }
            Self::PayloadMissing { path } => {
                write!(f, "驱动安装包缺失或不可读：{}", path.display())
            }
            Self::Sha256Mismatch { expected, actual } => {
                write!(f, "驱动安装包 SHA-256 校验不通过：期望 {expected}，实测 {actual}")
            }
            Self::SizeMismatch { expected, found } => {
                write!(f, "驱动安装包大小不符：期望 {expected} 字节，实测 {found} 字节")
            }
            Self::ImageSmokeNotRun => write!(f, "驱动图像探针尚未运行，禁止晋级切换"),
            Self::ImageSmokeFailed => write!(f, "驱动图像探针未通过，保持当前驱动不变"),
        }
    }
}

impl std::error::Error for DriverCandidateReject {}

/// Combined error returned by [`DriverUpdateGate::promote_candidate`].
#[derive(Debug)]
pub enum DriverUpdateError {
    Rejected(DriverCandidateReject),
    Store(ComponentError),
}

impl fmt::Display for DriverUpdateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Rejected(reason) => write!(f, "{reason}"),
            Self::Store(err) => write!(f, "{err}"),
        }
    }
}

impl std::error::Error for DriverUpdateError {}

impl From<DriverCandidateReject> for DriverUpdateError {
    fn from(value: DriverCandidateReject) -> Self {
        Self::Rejected(value)
    }
}

impl From<ComponentError> for DriverUpdateError {
    fn from(value: ComponentError) -> Self {
        Self::Store(value)
    }
}

/// Verified metadata for a staged driver candidate that passed all pre-switch checks.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VerifiedDriverCandidate {
    pub component_id: String,
    pub version: String,
    pub target_kind: DriverKind,
    pub manifest_abi: String,
    pub sha256: String,
    pub payload_path: PathBuf,
    pub mesa_commit: Option<String>,
}

/// Result of promoting a verified driver candidate in [`Store`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PromotionOutcome {
    pub candidate: VerifiedDriverCandidate,
    /// Previous selected `Slot::VulkanDriver` component ID before the switch, if any.
    pub previous_selection: Option<String>,
    /// `true` when at least one active session lease was running; those sessions stay frozen
    /// on their pinned leases and the promoted driver activates on the next `pin_session`.
    pub deferred_until_next_session: bool,
    /// Active session IDs whose pinned leases remained untouched.
    pub frozen_sessions: Vec<String>,
}

/// A newly pinned trial session backed by `last-good-combo.json` tracking.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DriverTrialSession {
    pub snapshot: SessionSnapshot,
    pub identity: ComboIdentity,
}

/// Pre-switch verification gate for an already-installed `Slot::VulkanDriver` candidate:
///
/// 1. Validates slot + ABI domain (`android-bionic` vs. `guest-glibc`, rejecting Bionic drivers
///    offered for guest glibc and vice versa).
/// 2. Checks `GpuTier` compatibility.
/// 3. Verifies the component is installed at `manifest.sha256` and re-hashes the on-disk payload
///    file with SHA-256 to detect corruption or tampering.
/// 4. Requires [`ImageSmokeResult::Passed`].
pub fn verify_staged_driver_candidate(
    store: &Store,
    manifest: &ComponentManifest,
    device_abi: &str,
    target_kind: DriverKind,
    tier: GpuTier,
    smoke: ImageSmokeResult,
) -> std::result::Result<VerifiedDriverCandidate, DriverCandidateReject> {
    if manifest.slot != Slot::VulkanDriver {
        return Err(DriverCandidateReject::NotVulkanDriver(manifest.slot));
    }

    let declared_kind = manifest.driver_compat.as_ref().and_then(|c| c.driver_kind);
    let abi_ok = match target_kind {
        DriverKind::GuestGlibc => {
            is_guest_glibc_driver_abi(&manifest.abi)
                && declared_kind.is_none_or(|k| k == DriverKind::GuestGlibc)
        }
        DriverKind::AndroidBionic => {
            manifest.abi == device_abi
                && !is_guest_glibc_driver_abi(&manifest.abi)
                && declared_kind.is_none_or(|k| k == DriverKind::AndroidBionic)
        }
    };
    if !abi_ok {
        return Err(DriverCandidateReject::AbiDomainMismatch {
            expected: target_kind,
            manifest_abi: manifest.abi.clone(),
            declared_kind,
        });
    }

    if !manifest.supports(tier) {
        return Err(DriverCandidateReject::IncompatibleTier {
            component_id: manifest.id.clone(),
            tier,
        });
    }

    let state = store.state().map_err(|_| DriverCandidateReject::NotInstalledOrStale {
        component_id: manifest.id.clone(),
    })?;
    let installed = state
        .installed
        .get(&manifest.id)
        .filter(|i| i.slot == Slot::VulkanDriver && i.sha256 == manifest.sha256)
        .ok_or_else(|| DriverCandidateReject::NotInstalledOrStale {
            component_id: manifest.id.clone(),
        })?;

    let payload_path = store
        .root()
        .join(Store::payload_rel(&manifest.id, &installed.sha256));
    let meta = fs::symlink_metadata(&payload_path).map_err(|_| {
        DriverCandidateReject::PayloadMissing {
            path: payload_path.clone(),
        }
    })?;
    if !meta.is_file() {
        return Err(DriverCandidateReject::PayloadMissing { path: payload_path });
    }
    let (actual_size, actual_sha256) = hash_file_with_size(&payload_path).map_err(|_| {
        DriverCandidateReject::PayloadMissing {
            path: payload_path.clone(),
        }
    })?;
    if actual_sha256 != manifest.sha256 {
        return Err(DriverCandidateReject::Sha256Mismatch {
            expected: manifest.sha256.clone(),
            actual: actual_sha256,
        });
    }
    if actual_size != manifest.size {
        return Err(DriverCandidateReject::SizeMismatch {
            expected: manifest.size,
            found: actual_size,
        });
    }

    match smoke {
        ImageSmokeResult::Passed => {}
        ImageSmokeResult::NotRun => return Err(DriverCandidateReject::ImageSmokeNotRun),
        ImageSmokeResult::Failed => return Err(DriverCandidateReject::ImageSmokeFailed),
    }

    Ok(VerifiedDriverCandidate {
        component_id: manifest.id.clone(),
        version: manifest.version.clone(),
        target_kind,
        manifest_abi: manifest.abi.clone(),
        sha256: actual_sha256,
        payload_path,
        mesa_commit: manifest
            .driver_compat
            .as_ref()
            .and_then(|c| c.mesa_commit.clone()),
    })
}

/// Orchestrates independent driver promotion, lease-safe selection updates, real-game trials,
/// and automatic fallback to the previous last-known-good combination.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DriverUpdateGate {
    pub device_abi: String,
    pub target_kind: DriverKind,
    pub tier: GpuTier,
}

impl DriverUpdateGate {
    pub fn new(device_abi: impl Into<String>, target_kind: DriverKind, tier: GpuTier) -> Self {
        Self {
            device_abi: device_abi.into(),
            target_kind,
            tier,
        }
    }

    /// Verify a staged driver candidate and, only if all checks pass, update `Store`'s selection
    /// for `Slot::VulkanDriver`.
    ///
    /// If any session lease is currently active (`sessions/<session>.json`), selection updates
    /// only affect the next `pin_session`; every running session lease remains frozen.
    pub fn promote_candidate(
        &self,
        store: &Store,
        catalog: &Catalog,
        component_id: &str,
        smoke: ImageSmokeResult,
    ) -> std::result::Result<PromotionOutcome, DriverUpdateError> {
        let manifest = catalog.get(component_id)?;
        let candidate = verify_staged_driver_candidate(
            store,
            manifest,
            &self.device_abi,
            self.target_kind,
            self.tier,
            smoke,
        )?;
        let previous_selection = store.state()?.selected.get(&Slot::VulkanDriver).cloned();
        let frozen_sessions = active_sessions(store);
        store.select(catalog, self.tier, Slot::VulkanDriver, component_id)?;
        Ok(PromotionOutcome {
            candidate,
            previous_selection,
            deferred_until_next_session: !frozen_sessions.is_empty(),
            frozen_sessions,
        })
    }

    /// Pin a new session using the current store selection and start a `last-good-combo` trial.
    pub fn start_trial_session(
        &self,
        store: &Store,
        catalog: &Catalog,
        profile: GuestProfile,
        session: &str,
        game: Option<(&str, &GameConfig)>,
        context: ComboContext<'_>,
    ) -> crate::error::Result<DriverTrialSession> {
        let snapshot = store.pin_session_for(catalog, self.tier, profile, session, game)?;
        let identity = store.begin_last_good_combo(&snapshot, context)?;
        Ok(DriverTrialSession { snapshot, identity })
    }

    /// Confirm a real-game trial as ready. Only [`ReadyEvidence::LocalPresent`] promotes the
    /// combination to last-known-good; stream or single-frame evidence is rejected.
    pub fn confirm_trial_ready(
        &self,
        store: &Store,
        session: &str,
        evidence: ReadyEvidence,
    ) -> crate::error::Result<ComboIdentity> {
        store.mark_last_good_combo_ready(session, evidence)
    }

    /// Record a real-game not-ready event on a pending trial. At
    /// [`crate::last_good_combo::CONSECUTIVE_NOT_READY_LIMIT`], `Store` automatically restores the
    /// previous last-known-good driver selection for the next session pin while leaving the active
    /// in-session lease untouched.
    pub fn record_trial_not_ready(
        &self,
        store: &Store,
        session: &str,
        reason: &str,
    ) -> crate::error::Result<NotReadyResult> {
        store.record_last_good_combo_not_ready(session, reason)
    }
}

fn active_sessions(store: &Store) -> Vec<String> {
    let Ok(entries) = fs::read_dir(store.root().join("sessions")) else {
        return Vec::new();
    };
    let mut sessions = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|s| s.to_str()) != Some("json") {
            continue;
        }
        let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        if store.session_lease(stem).ok().flatten().is_some() {
            sessions.push(stem.to_owned());
        }
    }
    sessions.sort();
    sessions
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha2_compat::{Digest, Sha256};
    use std::io::{self, Read};
    use std::path::Path;
    use std::sync::atomic::{AtomicU32, Ordering};

    use crate::download::{self, RangeSource};
    use crate::last_good_combo::CONSECUTIVE_NOT_READY_LIMIT;
    use crate::manifest::{DriverCompatSpec, SCHEMA_VERSION};

    const DEVICE_ABI: &str = "arm64-v8a";

    fn scratch() -> PathBuf {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let dir = std::env::temp_dir().join(format!(
            "lunet-driver-update-test-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn sha(bytes: &[u8]) -> String {
        Sha256::digest(bytes)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect()
    }

    struct MemSource<'a>(&'a [u8]);

    impl RangeSource for MemSource<'_> {
        fn open(&mut self, offset: u64) -> io::Result<(u16, Option<String>, Box<dyn Read + '_>)> {
            let start = offset as usize;
            let slice = &self.0[start..];
            if offset == 0 {
                Ok((200, None, Box::new(slice)))
            } else {
                Ok((
                    206,
                    Some(format!("bytes {start}-{}/{}", self.0.len() - 1, self.0.len())),
                    Box::new(slice),
                ))
            }
        }
    }

    fn install_component(root: &Path, store: &Store, c: &ComponentManifest, payload: &[u8]) {
        download::download(root, c, &mut MemSource(payload)).unwrap();
        store.install(c).unwrap();
    }

    fn rootfs_manifest(payload: &[u8]) -> ComponentManifest {
        ComponentManifest {
            id: "rootfs-base".into(),
            slot: Slot::Rootfs,
            version: "1.0".into(),
            schema: SCHEMA_VERSION,
            abi: "aarch64-rootfs".into(),
            sha256: sha(payload),
            size: payload.len() as u64,
            part_size: None,
            file: "rootfs-base.tar.zst".into(),
            source: "primary".into(),
            gpu_tiers: Vec::new(),
            priority: 0,
            entry: Some(".".into()),
            unpacked_size: None,
            driver_compat: None,
        }
    }

    fn driver_manifest(
        id: &str,
        version: &str,
        abi: &str,
        payload: &[u8],
        tiers: Vec<GpuTier>,
        compat: Option<DriverCompatSpec>,
    ) -> ComponentManifest {
        ComponentManifest {
            id: id.into(),
            slot: Slot::VulkanDriver,
            version: version.into(),
            schema: SCHEMA_VERSION,
            abi: abi.into(),
            sha256: sha(payload),
            size: payload.len() as u64,
            part_size: None,
            file: format!("{id}.tar.zst"),
            source: "primary".into(),
            gpu_tiers: tiers,
            priority: 10,
            entry: Some("icd.json".into()),
            unpacked_size: None,
            driver_compat: compat,
        }
    }

    #[test]
    fn catalog_parse_accepts_guest_glibc_driver_abis_and_optional_driver_compat() {
        let payload = b"turnip-glibc-payload";
        let digest = sha(payload);

        // Legacy JSON without driverCompat still parses cleanly.
        let legacy_json = format!(
            r#"{{
              "schema": 1,
              "components": [{{
                "id": "turnip-legacy",
                "slot": "vulkanDriver",
                "version": "25.0",
                "schema": 1,
                "abi": "arm64-v8a",
                "sha256": "{digest}",
                "size": {},
                "file": "turnip-legacy.tar.zst",
                "source": "primary",
                "gpuTiers": ["adrenoA7xx"],
                "entry": "icd.json"
              }}]
            }}"#,
            payload.len()
        );
        let legacy = Catalog::parse(&legacy_json, DEVICE_ABI).expect("legacy JSON must parse");
        assert_eq!(
            legacy.get("turnip-legacy").unwrap().driver_kind(DEVICE_ABI),
            Some(DriverKind::AndroidBionic)
        );
        assert!(legacy.get("turnip-legacy").unwrap().driver_compat.is_none());

        // Guest glibc driver manifests with aarch64-glibc and aarch64-linux-gnu + driverCompat.
        for abi_tag in ["aarch64-glibc", "aarch64-linux-gnu"] {
            let modern_json = format!(
                r#"{{
                  "schema": 1,
                  "components": [{{
                    "id": "turnip-next",
                    "slot": "vulkanDriver",
                    "version": "25.2.0",
                    "schema": 1,
                    "abi": "{abi_tag}",
                    "sha256": "{digest}",
                    "size": {},
                    "file": "turnip-next.tar.zst",
                    "source": "primary",
                    "gpuTiers": ["adrenoA8xx"],
                    "entry": "icd.json",
                    "driverCompat": {{
                      "driverKind": "guest-glibc",
                      "mesaCommit": "9f8e7d6c5b4a3210",
                      "chipIds": [1141178368],
                      "dxvkMinVersion": "2.4.1",
                      "vkd3dMinVersion": "2.13"
                    }}
                  }}]
                }}"#,
                payload.len()
            );
            let cat = Catalog::parse(&modern_json, DEVICE_ABI).expect(abi_tag);
            let entry = cat.get("turnip-next").unwrap();
            assert_eq!(entry.driver_kind(DEVICE_ABI), Some(DriverKind::GuestGlibc));
            assert_eq!(
                entry.driver_compat.as_ref().and_then(|c| c.mesa_commit.as_deref()),
                Some("9f8e7d6c5b4a3210")
            );
        }

        // Contradictory driverKind vs abi (guest-glibc declared on arm64-v8a) must be rejected.
        let conflict_json = format!(
            r#"{{
              "schema": 1,
              "components": [{{
                "id": "turnip-conflict",
                "slot": "vulkanDriver",
                "version": "25.2.0",
                "schema": 1,
                "abi": "arm64-v8a",
                "sha256": "{digest}",
                "size": {},
                "file": "turnip-conflict.tar.zst",
                "source": "primary",
                "entry": "icd.json",
                "driverCompat": {{ "driverKind": "guest-glibc" }}
              }}]
            }}"#,
            payload.len()
        );
        assert!(Catalog::parse(&conflict_json, DEVICE_ABI).is_err());

        // Invalid mesaCommit must be rejected.
        let bad_commit_json = format!(
            r#"{{
              "schema": 1,
              "components": [{{
                "id": "turnip-bad-commit",
                "slot": "vulkanDriver",
                "version": "25.2.0",
                "schema": 1,
                "abi": "aarch64-glibc",
                "sha256": "{digest}",
                "size": {},
                "file": "turnip-bad-commit.tar.zst",
                "source": "primary",
                "entry": "icd.json",
                "driverCompat": {{ "mesaCommit": "xyz-not-hex" }}
              }}]
            }}"#,
            payload.len()
        );
        assert!(Catalog::parse(&bad_commit_json, DEVICE_ABI).is_err());
    }

    #[test]
    fn abi_domain_mismatch_is_rejected_and_selection_stays_unchanged() {
        let root = scratch();
        let store = Store::open(&root).unwrap();
        let v1_bytes = b"turnip-glibc-v1";
        let bionic_bytes = b"adrenotools-bionic-icd";

        let v1 = driver_manifest(
            "turnip-v1",
            "25.1",
            "aarch64-glibc",
            v1_bytes,
            vec![GpuTier::AdrenoA8xx],
            Some(DriverCompatSpec {
                driver_kind: Some(DriverKind::GuestGlibc),
                mesa_commit: Some("5a07217f034b".into()),
                ..DriverCompatSpec::default()
            }),
        );
        let bionic = driver_manifest(
            "bionic-icd",
            "25.2",
            DEVICE_ABI,
            bionic_bytes,
            vec![GpuTier::AdrenoA8xx],
            Some(DriverCompatSpec {
                driver_kind: Some(DriverKind::AndroidBionic),
                ..DriverCompatSpec::default()
            }),
        );
        install_component(&root, &store, &v1, v1_bytes);
        install_component(&root, &store, &bionic, bionic_bytes);
        let cat = Catalog {
            schema: SCHEMA_VERSION,
            components: vec![v1, bionic],
        };

        let guest_gate = DriverUpdateGate::new(DEVICE_ABI, DriverKind::GuestGlibc, GpuTier::AdrenoA8xx);
        let err = guest_gate
            .promote_candidate(&store, &cat, "bionic-icd", ImageSmokeResult::Passed)
            .unwrap_err();
        assert!(matches!(
            err,
            DriverUpdateError::Rejected(DriverCandidateReject::AbiDomainMismatch {
                expected: DriverKind::GuestGlibc,
                ..
            })
        ));
        assert_eq!(store.state().unwrap().selected[&Slot::VulkanDriver], "turnip-v1");

        // Conversely, guest-glibc ICD cannot be promoted into an Android/Bionic host slot.
        let host_gate = DriverUpdateGate::new(DEVICE_ABI, DriverKind::AndroidBionic, GpuTier::AdrenoA8xx);
        let err = host_gate
            .promote_candidate(&store, &cat, "turnip-v1", ImageSmokeResult::Passed)
            .unwrap_err();
        assert!(matches!(
            err,
            DriverUpdateError::Rejected(DriverCandidateReject::AbiDomainMismatch {
                expected: DriverKind::AndroidBionic,
                ..
            })
        ));
    }

    #[test]
    fn tampered_payload_sha256_is_rejected_before_switch() {
        let root = scratch();
        let store = Store::open(&root).unwrap();
        let v1_bytes = b"turnip-glibc-v1";
        let v2_bytes = b"turnip-glibc-v2-clean";

        let v1 = driver_manifest("turnip-v1", "25.1", "aarch64-glibc", v1_bytes, vec![GpuTier::AdrenoA7xx], None);
        let v2 = driver_manifest("turnip-v2", "25.2", "aarch64-linux-gnu", v2_bytes, vec![GpuTier::AdrenoA7xx], None);
        install_component(&root, &store, &v1, v1_bytes);
        install_component(&root, &store, &v2, v2_bytes);
        let cat = Catalog {
            schema: SCHEMA_VERSION,
            components: vec![v1, v2],
        };

        // Tamper with the on-disk payload after installation.
        let payload_path = store.payload_path("turnip-v2").unwrap();
        fs::write(&payload_path, b"turnip-glibc-v2-CORRP").unwrap();

        let gate = DriverUpdateGate::new(DEVICE_ABI, DriverKind::GuestGlibc, GpuTier::AdrenoA7xx);
        let err = gate
            .promote_candidate(&store, &cat, "turnip-v2", ImageSmokeResult::Passed)
            .unwrap_err();
        assert!(matches!(
            err,
            DriverUpdateError::Rejected(DriverCandidateReject::Sha256Mismatch { .. })
        ));
        assert_eq!(store.state().unwrap().selected[&Slot::VulkanDriver], "turnip-v1");
    }

    #[test]
    fn image_smoke_not_run_or_failed_blocks_promotion_without_touching_selection() {
        let root = scratch();
        let store = Store::open(&root).unwrap();
        let v1_bytes = b"turnip-v1";
        let v2_bytes = b"turnip-v2";

        let v1 = driver_manifest("turnip-v1", "25.1", "aarch64-glibc", v1_bytes, vec![GpuTier::AdrenoA7xx], None);
        let v2 = driver_manifest("turnip-v2", "25.2", "aarch64-glibc", v2_bytes, vec![GpuTier::AdrenoA7xx], None);
        install_component(&root, &store, &v1, v1_bytes);
        install_component(&root, &store, &v2, v2_bytes);
        let cat = Catalog {
            schema: SCHEMA_VERSION,
            components: vec![v1, v2],
        };

        let gate = DriverUpdateGate::new(DEVICE_ABI, DriverKind::GuestGlibc, GpuTier::AdrenoA7xx);
        assert!(matches!(
            gate.promote_candidate(&store, &cat, "turnip-v2", ImageSmokeResult::NotRun),
            Err(DriverUpdateError::Rejected(DriverCandidateReject::ImageSmokeNotRun))
        ));
        assert!(matches!(
            gate.promote_candidate(&store, &cat, "turnip-v2", ImageSmokeResult::Failed),
            Err(DriverUpdateError::Rejected(DriverCandidateReject::ImageSmokeFailed))
        ));
        assert_eq!(store.state().unwrap().selected[&Slot::VulkanDriver], "turnip-v1");
    }

    #[test]
    fn verified_promotion_freezes_active_lease_and_rolls_back_after_consecutive_game_failures() {
        let root = scratch();
        let store = Store::open(&root).unwrap();
        let rootfs_bytes = b"rootfs-image";
        let v1_bytes = b"turnip-v1-known-good";
        let v2_bytes = b"turnip-v2-candidate";

        let rootfs = rootfs_manifest(rootfs_bytes);
        let v1 = driver_manifest(
            "turnip-v1",
            "25.1",
            "aarch64-glibc",
            v1_bytes,
            vec![GpuTier::AdrenoA8xx],
            Some(DriverCompatSpec {
                driver_kind: Some(DriverKind::GuestGlibc),
                mesa_commit: Some("5a07217f034b".into()),
                ..DriverCompatSpec::default()
            }),
        );
        let v2 = driver_manifest(
            "turnip-v2",
            "25.2",
            "aarch64-linux-gnu",
            v2_bytes,
            vec![GpuTier::AdrenoA8xx],
            Some(DriverCompatSpec {
                driver_kind: Some(DriverKind::GuestGlibc),
                mesa_commit: Some("9f8e7d6c5b4a".into()),
                ..DriverCompatSpec::default()
            }),
        );

        install_component(&root, &store, &rootfs, rootfs_bytes);
        install_component(&root, &store, &v1, v1_bytes);
        install_component(&root, &store, &v2, v2_bytes);
        let cat = Catalog {
            schema: SCHEMA_VERSION,
            components: vec![rootfs, v1, v2],
        };

        let gate = DriverUpdateGate::new(DEVICE_ABI, DriverKind::GuestGlibc, GpuTier::AdrenoA8xx);
        let ctx = ComboContext::new("host-adreno-v1", Some("1.0.0"));

        // 1) Establish v1 as last-known-good via LocalPresent ready while keeping s-live active.
        let live = gate
            .start_trial_session(&store, &cat, GuestProfile::Vkcube, "s-live", None, ctx)
            .unwrap();
        assert_eq!(live.snapshot.get(Slot::VulkanDriver).unwrap().id, "turnip-v1");
        assert!(gate
            .confirm_trial_ready(&store, "s-live", ReadyEvidence::StreamSuccess)
            .is_err());
        assert!(gate
            .confirm_trial_ready(&store, "s-live", ReadyEvidence::SingleFrame)
            .is_err());
        gate.confirm_trial_ready(&store, "s-live", ReadyEvidence::LocalPresent)
            .unwrap();

        // 2) While s-live is still running, promote v2 after ABI + SHA-256 + image smoke pass.
        //    Selection switches to v2 for the NEXT session, while s-live's lease stays frozen on v1.
        let outcome = gate
            .promote_candidate(&store, &cat, "turnip-v2", ImageSmokeResult::Passed)
            .unwrap();
        assert_eq!(outcome.previous_selection.as_deref(), Some("turnip-v1"));
        assert_eq!(outcome.candidate.component_id, "turnip-v2");
        assert_eq!(outcome.candidate.mesa_commit.as_deref(), Some("9f8e7d6c5b4a"));
        assert!(outcome.deferred_until_next_session);
        assert_eq!(outcome.frozen_sessions, vec!["s-live"]);
        assert_eq!(store.state().unwrap().selected[&Slot::VulkanDriver], "turnip-v2");
        assert_eq!(
            store
                .session_lease("s-live")
                .unwrap()
                .unwrap()
                .get(Slot::VulkanDriver)
                .unwrap()
                .id,
            "turnip-v1"
        );
        assert!(live.snapshot.get(Slot::VulkanDriver).unwrap().payload.is_file());

        // 3) End s-live and launch real-game trial with v2.
        store.release_session("s-live").unwrap();
        let trial = gate
            .start_trial_session(&store, &cat, GuestProfile::Vkcube, "s-trial", None, ctx)
            .unwrap();
        assert_eq!(trial.snapshot.get(Slot::VulkanDriver).unwrap().id, "turnip-v2");

        // First not-ready does not roll back yet.
        let first = gate
            .record_trial_not_ready(&store, "s-trial", "present stall")
            .unwrap();
        assert_eq!(first.count, 1);
        assert!(first.rollback.is_none());
        assert_eq!(store.state().unwrap().selected[&Slot::VulkanDriver], "turnip-v2");

        // Second consecutive not-ready automatically rolls store selection back to v1 while
        // keeping s-trial's active lease frozen on v2.
        let second = gate
            .record_trial_not_ready(&store, "s-trial", "game crashed before ready")
            .unwrap();
        assert_eq!(second.count, CONSECUTIVE_NOT_READY_LIMIT);
        let rollback = second.rollback.expect("must roll back to v1");
        assert_eq!(rollback.failed.guest_icd, "turnip-v2@25.2");
        assert_eq!(
            rollback.restored.as_ref().unwrap().guest_icd,
            "turnip-v1@25.1"
        );
        assert_eq!(store.state().unwrap().selected[&Slot::VulkanDriver], "turnip-v1");
        assert_eq!(
            store
                .session_lease("s-trial")
                .unwrap()
                .unwrap()
                .get(Slot::VulkanDriver)
                .unwrap()
                .id,
            "turnip-v2"
        );

        // Next session automatically pins the restored last-known-good driver (v1).
        store.release_session("s-trial").unwrap();
        let next = store
            .pin_session(&cat, GpuTier::AdrenoA8xx, GuestProfile::Vkcube, "s-after")
            .unwrap();
        assert_eq!(next.get(Slot::VulkanDriver).unwrap().id, "turnip-v1");
    }
}
