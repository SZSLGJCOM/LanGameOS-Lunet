//! Desktop rootfs (`rootfsDesktop`) in the component store: whether it is installed, the
//! free-space gate of a desktop launch, and the pre-unpack ("prepare") the app starts after the
//! install so the first desktop launch does not wait for the import of a 1.2 GB tree.
//!
//! The pre-unpack runs `lunet_rootfs::import` into the content-addressed tree a desktop launch
//! boots (`trees/<id>/<sha256>`, [`Store::tree_path`]) on its own thread, outside
//! [`STORE_LOCK`], through `lunet_rootfs::resume`: the partial tree is the staging directory
//! `<sha256>.importing` with a journal. Pause, cancel, failure and a process kill keep it, and the
//! next import (the app's `prepare` or a desktop launch) resumes after its complete entries;
//! only `desktopDiscard` ([`discard_staging`]) removes it. GC skips it while a job runs
//! ([`desktop::preparing`]) and keeps a journaled one of an installed tree
//! ([`desktop::resumable`]); an imported tree of an installed component is kept by GC like every
//! installed tree.

use std::path::{Path, PathBuf};

use lunet_components::desktop::{self, PrepareStatus, Stage, Tree};
use lunet_components::manifest::{Catalog, ComponentManifest, Slot};
use lunet_components::store::Store;
use lunet_components::tier::GpuTier;
use serde_json::{Value, json};

use super::GuestComponents;
use crate::components_api::STORE_LOCK;

/// Stamp lunet-rootfs writes at the root of an imported tree (`lunet_rootfs::STAMP_NAME`; that
/// crate is only linked into Android builds).
const STAMP_NAME: &str = ".lunet-rootfs.sha256";

/// The desktop rootfs a desktop session boots.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct DesktopRootfs {
    pub(crate) component: ComponentManifest,
    /// Installed payload (verified tar.zst).
    pub(crate) payload: PathBuf,
    /// Import destination and PRoot guest root.
    pub(crate) tree: PathBuf,
}

impl DesktopRootfs {
    pub(crate) fn tree_state(&self) -> Tree {
        tree_state(&self.tree, &self.component.sha256)
    }

    /// Staging tree of the import (a paused unpack lives there).
    pub(crate) fn staging(&self) -> PathBuf {
        staging_dir(&self.tree)
    }
}

/// Whether `tree` holds an import of the payload with digest `sha256`.
pub(crate) fn tree_state(tree: &Path, sha256: &str) -> Tree {
    match std::fs::read_to_string(tree.join(STAMP_NAME)) {
        Ok(stamp) if stamp.trim().eq_ignore_ascii_case(sha256) => Tree::Present,
        _ => Tree::Missing,
    }
}

/// Tree state of a catalog component in `store` (used by the download and install checks).
pub(crate) fn component_tree(store: &Store, component: &ComponentManifest) -> Tree {
    tree_state(
        &store.tree_path(&component.id, &component.sha256),
        &component.sha256,
    )
}

/// The installed desktop rootfs a session on `tier` would pin, or `None` when none is installed.
pub(crate) fn installed(
    store: &Store,
    catalog: &Catalog,
    tier: GpuTier,
) -> Result<Option<DesktopRootfs>, String> {
    let Some(component) = super::installed_system(store, catalog, tier, Slot::RootfsDesktop)?
    else {
        return Ok(None);
    };
    let id = &component.id;
    Ok(Some(DesktopRootfs {
        payload: store.root().join(Store::payload_rel(id, &component.sha256)),
        tree: store.tree_path(id, &component.sha256),
        component: component.clone(),
    }))
}

/// Why a desktop launch is refused before anything is pinned.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum LaunchGate {
    /// No desktop rootfs is installed (`desktop_not_installed`).
    NotInstalled,
    /// The tree is missing and the free space cannot hold it (`space_insufficient`).
    SpaceInsufficient(String),
    /// The app's pre-unpack of the same tree is still running.
    Preparing,
    /// Catalog or store error.
    Store(String),
}

impl std::fmt::Display for LaunchGate {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotInstalled => write!(f, "桌面环境未安装"),
            Self::SpaceInsufficient(detail) | Self::Store(detail) => write!(f, "{detail}"),
            Self::Preparing => write!(f, "桌面环境正在解压，请稍候再进入"),
        }
    }
}

/// Launch-time gate of a desktop session: the desktop rootfs is installed, its pre-unpack is
/// not running, and when its tree still has to be imported the app-measured free space
/// (`components.freeBytes`) can hold what is left to write: the launch's import resumes a paused
/// unpack ([`desktop::resume_space_needed`]).
pub(crate) fn launch_gate(spec: &GuestComponents, tier: GpuTier) -> Result<(), LaunchGate> {
    let catalog =
        Catalog::parse(&spec.catalog, &spec.abi).map_err(|e| LaunchGate::Store(e.to_string()))?;
    let rootfs = {
        let _serial = STORE_LOCK
            .lock()
            .map_err(|_| LaunchGate::Store("组件库锁异常".to_owned()))?;
        let store =
            Store::open(PathBuf::from(&spec.root)).map_err(|e| LaunchGate::Store(e.to_string()))?;
        installed(&store, &catalog, tier).map_err(LaunchGate::Store)?
    }
    .ok_or(LaunchGate::NotInstalled)?;
    if desktop::preparing(&rootfs.tree) {
        return Err(LaunchGate::Preparing);
    }
    let needed = desktop::resume_space_needed(
        Stage::Launch,
        &rootfs.component,
        rootfs.tree_state(),
        &rootfs.staging(),
    );
    desktop::check_space(needed, spec.free_bytes)
        .map_err(|e| LaunchGate::SpaceInsufficient(e.to_string()))
}

/// lunet-rootfs' staging directory of `tree`.
fn staging_dir(tree: &Path) -> PathBuf {
    let mut name = tree
        .file_name()
        .map(|n| n.to_os_string())
        .unwrap_or_default();
    name.push(desktop::IMPORT_STAGING_SUFFIX);
    tree.with_file_name(name)
}

/// Remove the paused unpack of `rootfs` (`desktopDiscard`); refused while an import of it runs.
/// Returns whether there was one.
pub(crate) fn discard_staging(rootfs: &DesktopRootfs) -> Result<bool, String> {
    if desktop::preparing(&rootfs.tree) {
        return Err("桌面环境正在解压，请先暂停".to_owned());
    }
    let staging = rootfs.staging();
    if staging.exists() {
        lunet_components::consistency::remove_tree(&staging)
            .map_err(|e| format!("清理未完成的解压目录失败：{e}"))?;
        return Ok(true);
    }
    Ok(false)
}

/// `prepareStatus` reply: `state` is `idle` / `running` / `done` / `cancelled` / `failed`;
/// `running` adds `phase` (`verify` / `scan` / `unpack`), `done`, `total` and `percent` (null
/// until the unpack phase knows its total); `failed` adds `code` (`verify_failed` /
/// `unpack_failed` / `space_insufficient`) and `detail`. A stamped tree is `done` whatever this
/// process ran.
/// Every state but `running` adds `resumeBytes`, the payload size: the payload is downloaded and
/// verified, so the app shows 「继续安装」; a paused unpack (journaled staging tree) resumes after
/// its complete entries.
pub(crate) fn status_value(rootfs: &DesktopRootfs) -> Value {
    if rootfs.tree_state() == Tree::Present {
        return json!({ "state": "done" });
    }
    let mut value = job_value(&rootfs.tree);
    if value["state"] != "running" {
        value["resumeBytes"] = json!(rootfs.component.size);
    }
    value
}

fn job_value(tree: &Path) -> Value {
    let status = desktop::prepare_status(tree);
    let percent = status.percent();
    match status {
        PrepareStatus::Idle => json!({ "state": "idle" }),
        PrepareStatus::Running { phase, done, total } => json!({
            "state": "running", "phase": phase.name(), "done": done, "total": total, "percent": percent
        }),
        PrepareStatus::Done => json!({ "state": "done" }),
        PrepareStatus::Cancelled => json!({ "state": "cancelled" }),
        PrepareStatus::Failed { code, detail } => {
            json!({ "state": "failed", "code": code, "detail": detail })
        }
    }
}

/// The pre-unpack thread and the import bookkeeping shared with a desktop launch. Android only:
/// lunet-rootfs is linked into the `android-jni` build.
#[cfg(feature = "android-jni")]
pub(crate) mod import {
    use lunet_components::desktop::{PrepareJob, PreparePhase, PrepareStatus};
    use lunet_pc_runtime::manifest::Sha256Digest;
    use lunet_rootfs::{ImportOutcome, Phase, RootfsError};

    use super::DesktopRootfs;

    pub(crate) fn phase(phase: Phase) -> PreparePhase {
        match phase {
            Phase::Verify => PreparePhase::Verify,
            Phase::Scan => PreparePhase::Scan,
            Phase::Unpack => PreparePhase::Unpack,
        }
    }

    /// Final [`PrepareStatus`] of an import.
    pub(crate) fn outcome(result: &Result<ImportOutcome, RootfsError>) -> PrepareStatus {
        match result {
            Ok(_) => PrepareStatus::Done,
            Err(RootfsError::Cancelled) => PrepareStatus::Cancelled,
            Err(RootfsError::DigestMismatch) => PrepareStatus::Failed {
                code: "verify_failed",
                detail: "桌面环境安装包校验失败".to_owned(),
            },
            Err(e) => PrepareStatus::Failed {
                code: "unpack_failed",
                detail: format!("桌面环境解压失败：{e:?}"),
            },
        }
    }

    fn digest(hex: &str) -> Option<Sha256Digest> {
        let hex = hex.trim();
        if hex.len() != 64 || !hex.is_ascii() {
            return None;
        }
        let mut out = [0u8; 32];
        for (i, byte) in out.iter_mut().enumerate() {
            *byte = u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16).ok()?;
        }
        Some(Sha256Digest(out))
    }

    /// Start the pre-unpack of `rootfs` on its own thread. Refused while one runs for the same
    /// tree; progress, cancel and the outcome go through [`lunet_components::desktop`].
    pub(crate) fn start(rootfs: DesktopRootfs) -> Result<(), String> {
        let job = PrepareJob::begin(&rootfs.tree).map_err(|e| e.to_string())?;
        // A staging tree left by a pause, a failure or a killed process is resumed.
        let Some(sha) = digest(&rootfs.component.sha256) else {
            let detail = "桌面环境组件摘要无效".to_owned();
            job.finish(PrepareStatus::Failed {
                code: "verify_failed",
                detail: detail.clone(),
            });
            return Err(detail);
        };
        std::thread::Builder::new()
            .name("lunet-desktop-prepare".into())
            .spawn(move || {
                let result = lunet_rootfs::resume::import(&rootfs.payload, &sha, &rootfs.tree, &mut |p| {
                    job.report(phase(p.phase), p.done, p.total)
                });
                job.finish(outcome(&result));
            })
            .map(|_| ())
            .map_err(|e| format!("无法启动解压线程：{e}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tree_state_follows_the_stamp() {
        let dir = std::env::temp_dir().join(format!("lunet-desktop-tree-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(tree_state(&dir, "ab"), Tree::Missing);
        std::fs::write(dir.join(STAMP_NAME), "AB\n").unwrap();
        assert_eq!(tree_state(&dir, "ab"), Tree::Present);
        assert_eq!(tree_state(&dir, "cd"), Tree::Missing);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn staging_dir_is_the_lunet_rootfs_one() {
        assert_eq!(
            staging_dir(Path::new("/s/trees/plasma/abc")),
            PathBuf::from("/s/trees/plasma/abc.importing")
        );
        assert_eq!(
            desktop::staging_target(&staging_dir(Path::new("/s/trees/plasma/abc"))),
            Some(PathBuf::from("/s/trees/plasma/abc"))
        );
    }

    #[test]
    fn gate_messages_carry_the_app_codes() {
        assert_eq!(LaunchGate::NotInstalled.to_string(), "桌面环境未安装");
        let space = desktop::check_space(10 << 30, Some(1 << 30))
            .unwrap_err()
            .to_string();
        assert!(
            LaunchGate::SpaceInsufficient(space)
                .to_string()
                .starts_with("space_insufficient")
        );
    }
}
