//! Desktop (KDE Plasma) session contract shared by the component store, the guest session
//! worker (`lunet-core`) and the app.
//!
//! - The desktop boots its own rootfs variant ([`Slot::RootfsDesktop`], profile
//!   [`crate::session::GuestProfile::Desktop`]) and only from the component store; the guest entry is
//!   [`PROGRAM`] (`guest/lunet-plasma` baked into the rootfs). A Vulkan driver is optional: the
//!   desktop renders with llvmpipe.
//! - File protocol in the session runtime directory (the host side of the guest's `/run/lunet`):
//!   the guest writes [`READY_FILE`] once `org.kde.plasmashell` owns its bus name, the host writes
//!   [`QUIT_FILE`] to ask for a logout, and the guest writes [`END_FILE`] (`logout` or
//!   `host_stop`) when the session ends on its own terms.
//! - [`session_end`] turns that end mark and the way the guest stopped into a [`SessionEnd`]
//!   (the `session_end=` status token).
//! - [`space_needed`] / [`check_space`] are the one free-space rule for download, install,
//!   unpack ([`Stage::Prepare`]) and launch.
//! - [`PrepareJob`] tracks the import of a rootfs tree (the `prepare` component operation, or a
//!   session launch that imports it). A tree under import is skipped by garbage collection
//!   ([`preparing`]) and cannot be imported twice at once.
//! - An interrupted unpack resumes (`lunet_rootfs::resume`): its staging tree carries
//!   [`IMPORT_JOURNAL`], garbage collection keeps it while its tree is wanted ([`resumable`]),
//!   and only the app's discard removes it.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::error::{ComponentError, Result};
use crate::manifest::{ComponentManifest, Slot};
use crate::store::write_atomic;

/// Guest program of a desktop session.
pub const PROGRAM: &str = "/usr/local/bin/lunet-plasma";
/// Startup timeout for nested KWin and plasmashell on llvmpipe.
pub const FIRST_FRAME_MS: u64 = 180_000;
/// Written by the guest when the shell is up (`ready_ms=…`, `signal=org.kde.plasmashell`).
pub const READY_FILE: &str = "plasma-ready";
/// Written by the host: the guest watcher logs Plasma out when it appears.
pub const QUIT_FILE: &str = "plasma-quit";
/// Written by the guest: `logout` or `host_stop`.
pub const END_FILE: &str = "plasma-end";
/// Suffix of the staging tree `lunet_rootfs::import` unpacks into beside its destination.
pub const IMPORT_STAGING_SUFFIX: &str = ".importing";
/// Journal `lunet_rootfs::resume` keeps at the root of a staging tree it can resume
/// (`lunet_rootfs::resume::JOURNAL_NAME`; that crate is only linked into Android builds).
pub const IMPORT_JOURNAL: &str = ".lunet-import-journal";
/// Free space kept in reserve on top of what a step writes.
pub const SPACE_MARGIN: u64 = 512 << 20;
/// Unpacked size assumed for a rootfs entry without `unpackedSize`: zstd-19 rootfs bundles
/// measured at about 3.6x (`build-plasma-rootfs.sh`), rounded up.
pub const UNPACKED_ESTIMATE_RATIO: u64 = 4;

/// How a desktop session ended (`session_end=` token).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SessionEnd {
    /// The user logged out inside Plasma.
    UserLogout,
    /// The app asked for the end (logout request or stop).
    HostStop,
    /// The guest died without a logout.
    Crash,
    /// The shell never became ready within [`FIRST_FRAME_MS`].
    Timeout,
}

impl SessionEnd {
    pub const ALL: [SessionEnd; 4] = [Self::UserLogout, Self::HostStop, Self::Crash, Self::Timeout];

    /// Stable app contract (`DesktopSessionEnd` in the app); never rename.
    pub fn code(self) -> &'static str {
        match self {
            Self::UserLogout => "user_logout",
            Self::HostStop => "host_stop",
            Self::Crash => "crash",
            Self::Timeout => "timeout",
        }
    }
}

/// Content of [`END_FILE`], or the host's own logout request when the file is missing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EndMark {
    Logout,
    HostStop,
}

impl EndMark {
    pub fn parse(text: &str) -> Option<Self> {
        match text.trim() {
            "logout" => Some(Self::Logout),
            "host_stop" => Some(Self::HostStop),
            _ => None,
        }
    }
}

/// How the session worker saw the guest stop.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stopped {
    /// The app stopped the session (the worker killed the guest).
    ByHost,
    /// The guest exited by itself with status 0.
    ExitedClean,
    /// The guest exited by itself with a failure status or a signal.
    ExitedFailed,
    /// The shell was not ready within its budget; the worker killed the guest.
    ReadyTimeout,
}

/// The [`SessionEnd`] of a desktop session. `mark` is [`read_end`], or [`EndMark::HostStop`]
/// when the file is missing but the app had asked for a logout.
pub fn session_end(mark: Option<EndMark>, stopped: Stopped) -> SessionEnd {
    match (stopped, mark) {
        (Stopped::ReadyTimeout, _) => SessionEnd::Timeout,
        (Stopped::ByHost, _) | (_, Some(EndMark::HostStop)) => SessionEnd::HostStop,
        (_, Some(EndMark::Logout)) | (Stopped::ExitedClean, None) => SessionEnd::UserLogout,
        (Stopped::ExitedFailed, None) => SessionEnd::Crash,
    }
}

/// Whether the guest reported the shell ready.
pub fn ready(runtime: &Path) -> bool {
    runtime.join(READY_FILE).is_file()
}

/// The guest's end mark, if it wrote one.
pub fn read_end(runtime: &Path) -> Option<EndMark> {
    fs::read_to_string(runtime.join(END_FILE))
        .ok()
        .as_deref()
        .and_then(EndMark::parse)
}

/// Ask the guest to log out (atomic write of [`QUIT_FILE`]).
pub fn request_logout(runtime: &Path) -> io::Result<()> {
    write_atomic(&runtime.join(QUIT_FILE), b"logout\n")
}

/// Remove the protocol files a previous session left, before the guest is spawned.
pub fn clear_protocol_files(runtime: &Path) -> io::Result<()> {
    for name in [READY_FILE, QUIT_FILE, END_FILE] {
        match fs::remove_file(runtime.join(name)) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
            _ => {}
        }
    }
    Ok(())
}

/// Step that needs free space for a rootfs component.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    /// Before the transfer: the rest of the download, the install copy and the unpack.
    Download,
    /// The download is complete: the install copy and the unpack.
    Install,
    /// The payload is installed: the unpack.
    Prepare,
    /// A session start: the unpack when the tree is not prepared yet.
    Launch,
}

/// Whether the unpacked tree of the component already exists.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tree {
    Present,
    Missing,
}

/// Bytes the unpacked tree takes: `unpackedSize`, else [`UNPACKED_ESTIMATE_RATIO`] x `size`.
pub fn unpacked_bytes(component: &ComponentManifest) -> u64 {
    component
        .unpacked_size
        .unwrap_or_else(|| component.size.saturating_mul(UNPACKED_ESTIMATE_RATIO))
}

/// Free bytes `stage` needs for `component`, [`SPACE_MARGIN`] included; 0 when nothing is left
/// to write. Peak use from a download start: the rest of the part file, then the install copy
/// (the part is deleted after the commit), then the unpacked tree next to the payload.
pub fn space_needed(
    stage: Stage,
    component: &ComponentManifest,
    downloaded: u64,
    tree: Tree,
) -> u64 {
    let size = component.size;
    let unpacked = unpacked_bytes(component);
    let writes = match (stage, tree) {
        (Stage::Prepare | Stage::Launch, Tree::Present) => return 0,
        (Stage::Prepare | Stage::Launch, Tree::Missing) => unpacked,
        (Stage::Install, Tree::Present) => size,
        (Stage::Install, Tree::Missing) => size.max(unpacked),
        (Stage::Download, Tree::Present) => size.saturating_sub(downloaded).saturating_add(size),
        (Stage::Download, Tree::Missing) => size
            .saturating_sub(downloaded)
            .saturating_add(size.max(unpacked)),
    };
    writes.saturating_add(SPACE_MARGIN)
}

/// Refuse when `free` (measured by the app) is below `needed`. Without a measurement nothing is
/// checked: older app builds send none.
pub fn check_space(needed: u64, free: Option<u64>) -> Result<()> {
    match free {
        Some(free) if free < needed => Err(ComponentError::SpaceInsufficient { needed, free }),
        _ => Ok(()),
    }
}

/// Whether the space rule applies to a component: the desktop rootfs only (other slots keep
/// their behaviour).
pub fn space_checked(slot: Slot) -> bool {
    slot == Slot::RootfsDesktop
}

/// Phase of a tree import, mirroring `lunet_rootfs::Phase`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PreparePhase {
    Verify,
    Scan,
    Unpack,
}

impl PreparePhase {
    pub fn name(self) -> &'static str {
        match self {
            Self::Verify => "verify",
            Self::Scan => "scan",
            Self::Unpack => "unpack",
        }
    }
}

/// Last known state of a tree import in this process.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PrepareStatus {
    /// Nothing ran in this process (the tree may still exist from an earlier run).
    Idle,
    Running {
        phase: PreparePhase,
        done: u64,
        total: u64,
    },
    Done,
    /// Cancelled (paused): a resumable staging tree stays until the app discards it.
    Cancelled,
    /// Failed; `code` is `space_insufficient`, `verify_failed` or `unpack_failed`.
    Failed {
        code: &'static str,
        detail: String,
    },
}

impl PrepareStatus {
    /// Whole percent of the unpack phase (verify and scan count as 0), when known.
    pub fn percent(&self) -> Option<u64> {
        match self {
            Self::Running {
                phase: PreparePhase::Unpack,
                done,
                total,
            } if *total > 0 => Some(done.min(total).saturating_mul(100) / total),
            Self::Running { .. } => Some(0),
            Self::Done => Some(100),
            Self::Idle | Self::Cancelled | Self::Failed { .. } => None,
        }
    }
}

struct Entry {
    status: PrepareStatus,
    cancel: Arc<AtomicBool>,
}

static JOBS: Mutex<BTreeMap<PathBuf, Entry>> = Mutex::new(BTreeMap::new());

fn jobs() -> std::sync::MutexGuard<'static, BTreeMap<PathBuf, Entry>> {
    JOBS.lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// One running import of `tree`. Dropping it without [`Self::finish`] records a failure, so a
/// panicking importer never leaves the tree marked as running.
pub struct PrepareJob {
    tree: PathBuf,
    cancel: Arc<AtomicBool>,
    finished: bool,
}

impl PrepareJob {
    /// Register an import of `tree`; refused while another import of it runs.
    pub fn begin(tree: &Path) -> Result<Self> {
        let mut jobs = jobs();
        if jobs
            .get(tree)
            .is_some_and(|e| matches!(e.status, PrepareStatus::Running { .. }))
        {
            return Err(ComponentError::InvalidInput(
                "桌面环境正在解压，请稍候".into(),
            ));
        }
        let cancel = Arc::new(AtomicBool::new(false));
        jobs.insert(
            tree.to_path_buf(),
            Entry {
                status: PrepareStatus::Running {
                    phase: PreparePhase::Verify,
                    done: 0,
                    total: 0,
                },
                cancel: Arc::clone(&cancel),
            },
        );
        Ok(Self {
            tree: tree.to_path_buf(),
            cancel,
            finished: false,
        })
    }

    pub fn tree(&self) -> &Path {
        &self.tree
    }

    /// Record progress; returns `false` once the import was cancelled (the importer's observer
    /// contract).
    pub fn report(&self, phase: PreparePhase, done: u64, total: u64) -> bool {
        if let Some(entry) = jobs().get_mut(&self.tree) {
            entry.status = PrepareStatus::Running { phase, done, total };
        }
        !self.cancel.load(Ordering::Acquire)
    }

    pub fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Acquire)
    }

    /// Record the outcome (`Done`, `Cancelled` or `Failed`).
    pub fn finish(mut self, status: PrepareStatus) {
        self.finished = true;
        set_status(&self.tree, status);
    }
}

impl Drop for PrepareJob {
    fn drop(&mut self) {
        if !self.finished {
            set_status(
                &self.tree,
                PrepareStatus::Failed {
                    code: "unpack_failed",
                    detail: "解压中断".into(),
                },
            );
        }
    }
}

fn set_status(tree: &Path, status: PrepareStatus) {
    if let Some(entry) = jobs().get_mut(tree) {
        entry.status = status;
    }
}

/// Last state of the import of `tree` in this process.
pub fn prepare_status(tree: &Path) -> PrepareStatus {
    jobs()
        .get(tree)
        .map_or(PrepareStatus::Idle, |e| e.status.clone())
}

/// Ask a running import of `tree` to stop; returns whether one was running.
pub fn cancel_prepare(tree: &Path) -> bool {
    match jobs().get(tree) {
        Some(entry) if matches!(entry.status, PrepareStatus::Running { .. }) => {
            entry.cancel.store(true, Ordering::Release);
            true
        }
        _ => false,
    }
}

/// Whether `tree` is being imported right now (garbage collection keeps it and its staging tree).
pub fn preparing(tree: &Path) -> bool {
    jobs()
        .get(tree)
        .is_some_and(|e| matches!(e.status, PrepareStatus::Running { .. }))
}

/// For a `trees/<id>/<name>` entry: the tree it belongs to when `name` is a staging tree.
pub fn staging_target(entry: &Path) -> Option<PathBuf> {
    let name = entry.file_name()?.to_str()?;
    let sha = name.strip_suffix(IMPORT_STAGING_SUFFIX)?;
    Some(entry.with_file_name(sha))
}

/// Whether the staging tree `staging` is a paused, resumable unpack (it has [`IMPORT_JOURNAL`]).
pub fn resumable(staging: &Path) -> bool {
    staging.join(IMPORT_JOURNAL).is_file()
}

/// Bytes the paused unpack in `staging` already wrote (`bytes` of its journal); 0 without one.
pub fn staged_bytes(staging: &Path) -> u64 {
    fs::read_to_string(staging.join(IMPORT_JOURNAL))
        .ok()
        .and_then(|text| {
            text.lines()
                .find_map(|line| line.strip_prefix("bytes ")?.trim().parse().ok())
        })
        .unwrap_or(0)
}

/// [`space_needed`] of an unpack ([`Stage::Prepare`] / [`Stage::Launch`]) that resumes the paused
/// one in `staging`: what it already wrote is not written again; the reserve stays.
pub fn resume_space_needed(
    stage: Stage,
    component: &ComponentManifest,
    tree: Tree,
    staging: &Path,
) -> u64 {
    let needed = space_needed(stage, component, 0, tree);
    if needed == 0 {
        return 0;
    }
    needed
        .saturating_sub(staged_bytes(staging))
        .max(SPACE_MARGIN)
}

#[cfg(test)]
#[path = "desktop_tests.rs"]
mod tests;
