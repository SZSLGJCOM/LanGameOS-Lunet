//! Transactional component store.
//!
//! Layout under the root:
//! - `store/<id>/<sha256>.bin` — committed payloads (immutable once placed).
//! - `staging/` — private copies being hashed; never read by anything else.
//! - `state.json` — installed components and the per-slot selection.
//! - `state.json.bak` — copy of the previous state, written before a transaction mutates anything.
//! - `trees/<id>/<sha256>/` — unpacked payloads used by guest sessions (immutable per digest).
//! - `sessions/<session>.json` — lease of the components a running session pinned.
//! - `journal.json` — write-ahead record of the transaction in flight.
//!
//! Anti-TOCTOU: the downloaded part is opened once (symlinks refused), size-checked on that
//! handle, and copied into a file the store creates with `create_new` while being hashed. Only
//! that private copy, whose digest was computed from the bytes actually written, is ever
//! renamed into `store/`; later changes to the part cannot reach the installed payload.
//!
//! Recovery: a journal in phase `Staged`/`Placed` rolls back (state restored from the backup,
//! freshly placed payload removed unless the restored state references it); phase
//! `StateWritten` rolls forward (only cleanup remains). Callers must serialize transactions on
//! one root (the Android side runs them on a single worker thread).

use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha2_compat::{Digest, Sha256};

use crate::download;
use crate::error::{ComponentError, Result};
use crate::manifest::{Catalog, ComponentManifest, Slot};
use crate::session::SetupProfile;
use crate::setup_bundle::{self, SetupFiles};
use crate::tier::GpuTier;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Installed {
    pub sha256: String,
    pub size: u64,
    pub slot: Slot,
    pub version: String,
}

/// `state.json` layout 1: installed components and selection over the original six slots.
/// Every binary reads it.
pub const STATE_SCHEMA_V1: u32 = 1;
/// `state.json` layout 2: adds version holds (`held`) and the `fexRootfs` / `wine` slots.
/// Written only while one of those is in use, so a store that does not use them stays at
/// layout 1 and remains readable by older binaries. An older binary reading layout 2 fails
/// to parse it (unknown field or slot) and reports an error without writing anything; this
/// binary refuses any layout above [`STATE_SCHEMA`] the same way instead of guessing.
pub const STATE_SCHEMA: u32 = 2;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct State {
    pub schema: u32,
    pub installed: BTreeMap<String, Installed>,
    pub selected: BTreeMap<Slot, String>,
    /// Version holds: component id → the only digest an install may commit for it.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub held: BTreeMap<String, String>,
}

impl State {
    /// Layout this state needs on disk (see [`STATE_SCHEMA`]).
    pub fn layout(&self) -> u32 {
        let new_slot = |slot: &Slot| {
            matches!(
                slot,
                Slot::FexRootfs | Slot::FexRootfsDir | Slot::SmokeHello | Slot::Wine | Slot::RootfsDesktop | Slot::FexDll
                    | Slot::SteamProton
            )
        };
        let uses_v2 = !self.held.is_empty()
            || self.selected.keys().any(new_slot)
            || self.installed.values().any(|i| new_slot(&i.slot));
        if uses_v2 { STATE_SCHEMA } else { STATE_SCHEMA_V1 }
    }
}

/// Parse `state.json`, refusing layouts this binary does not know before reading their fields.
pub fn decode_state(bytes: &[u8]) -> Result<State> {
    #[derive(Deserialize)]
    struct Probe {
        schema: u32,
    }
    let probe: Probe = serde_json::from_slice(bytes)?;
    if !(STATE_SCHEMA_V1..=STATE_SCHEMA).contains(&probe.schema) {
        return Err(ComponentError::UnsupportedSchema(probe.schema));
    }
    Ok(serde_json::from_slice(bytes)?)
}

/// Serialize `state` with the lowest layout that holds it.
pub fn encode_state(state: &State) -> Result<Vec<u8>> {
    let mut state = state.clone();
    state.schema = state.layout();
    Ok(serde_json::to_vec_pretty(&state)?)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
enum Phase {
    Staged,
    Placed,
    StateWritten,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Journal {
    phase: Phase,
    /// Payload this transaction placed (relative to the root), if any.
    placed: Option<String>,
    staging: Option<String>,
    /// Present only for a catalog switch. Recovery restores these files together with state.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    setup_before: Option<SetupFiles>,
}

/// Points where tests inject a failure (rolled back in-process) or a crash (left on disk).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    /// Inside the payload copy into `staging/`, after part of a chunk was written.
    CopyPayload,
    /// Inside the `state.json` write, after part of the temp file was written.
    WriteState,
    AfterStage,
    AfterJournal,
    AfterPlace,
    AfterState,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fault {
    None,
    Fail,
    Crash,
    /// The filesystem reports that it is full (ENOSPC).
    NoSpace,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Recovery {
    Clean,
    RolledBack,
    RolledForward,
}

pub struct Store {
    root: PathBuf,
}

impl Store {
    pub fn open(root: impl Into<PathBuf>) -> Result<Self> {
        let root = root.into();
        for dir in ["store", "staging", "downloads"] {
            fs::create_dir_all(root.join(dir))?;
        }
        Ok(Self { root })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    fn state_path(&self) -> PathBuf {
        self.root.join("state.json")
    }
    fn backup_path(&self) -> PathBuf {
        self.root.join("state.json.bak")
    }
    fn journal_path(&self) -> PathBuf {
        self.root.join("journal.json")
    }

    pub fn payload_rel(component_id: &str, sha256: &str) -> String {
        format!("store/{component_id}/{sha256}.bin")
    }

    /// Absolute path of an installed payload (for the launcher).
    pub fn payload_path(&self, component_id: &str) -> Result<PathBuf> {
        let state = self.state()?;
        let installed = state.installed.get(component_id).ok_or_else(|| ComponentError::NotInstalled(component_id.into()))?;
        Ok(self.root.join(Self::payload_rel(component_id, &installed.sha256)))
    }

    pub fn state(&self) -> Result<State> {
        match fs::read(self.state_path()) {
            Ok(bytes) => decode_state(&bytes),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(State { schema: STATE_SCHEMA_V1, ..State::default() }),
            Err(e) => Err(e.into()),
        }
    }

    /// Install the completed download of `component` from its part file.
    pub fn install(&self, component: &ComponentManifest) -> Result<()> {
        self.install_with(component, &|_| Fault::None)
    }

    pub(crate) fn install_with(&self, component: &ComponentManifest, faults: &dyn Fn(Step) -> Fault) -> Result<()> {
        self.recover()?;
        // A state restored or edited outside a transaction may name payloads that are gone.
        self.reconcile()?;
        let part = download::part_path(&self.root, component);
        let staging_rel = format!("staging/{}-{}.tmp", component.id, &component.sha256[..16]);
        let staging = self.root.join(&staging_rel);
        let _ = fs::remove_file(&staging);
        let digest = match copy_hashed(&part, &staging, component.size, faults) {
            Ok(d) => d,
            Err(e) => {
                let _ = fs::remove_file(&staging);
                if matches!(e, ComponentError::SizeMismatch { .. }) {
                    download::discard(&self.root, component)?;
                }
                return Err(e);
            }
        };
        if digest != component.sha256 {
            let _ = fs::remove_file(&staging);
            download::discard(&self.root, component)?;
            return Err(ComponentError::DigestMismatch);
        }
        let placed_rel = Self::payload_rel(&component.id, &component.sha256);
        let mut state = self.state()?;
        if state.held.get(&component.id).is_some_and(|sha| *sha != component.sha256) {
            let _ = fs::remove_file(&staging);
            return Err(ComponentError::Held(component.id.clone()));
        }
        let already = state.installed.get(&component.id).is_some_and(|i| i.sha256 == component.sha256);
        let placing = !already && !self.root.join(&placed_rel).exists();
        let result = self.transaction(&mut state, faults, Some(&staging_rel), placing.then_some(placed_rel.as_str()), None, |store, state| {
            let target = store.root.join(&placed_rel);
            fs::create_dir_all(target.parent().expect("payload has parent"))?;
            if target.exists() {
                if !fs::symlink_metadata(&target)?.is_file()
                    || crate::extract::hash_file_with_size(&target)? != (component.size, component.sha256.clone())
                {
                    return Err(ComponentError::InvalidManifest("已保存的组件文件损坏，请先检查存储".into()));
                }
                fs::remove_file(&staging)?;
            } else {
                fs::rename(&staging, &target)?;
                sync_parent(&target)?;
            }
            state.installed.insert(
                component.id.clone(),
                Installed { sha256: component.sha256.clone(), size: component.size, slot: component.slot, version: component.version.clone() },
            );
            state.selected.entry(component.slot).or_insert_with(|| component.id.clone());
            Ok(())
        });
        if result.is_ok() {
            download::discard(&self.root, component)?;
            self.collect_garbage(&component.id)?;
        }
        result
    }

    /// Switch `slot` to an installed component that fits `tier`.
    pub fn select(&self, catalog: &Catalog, tier: GpuTier, slot: Slot, component_id: &str) -> Result<()> {
        self.select_with(catalog, tier, slot, component_id, &|_| Fault::None)
    }

    pub(crate) fn select_with(
        &self,
        catalog: &Catalog,
        tier: GpuTier,
        slot: Slot,
        component_id: &str,
        faults: &dyn Fn(Step) -> Fault,
    ) -> Result<()> {
        self.recover()?;
        let mut state = self.state()?;
        let installed = state.installed.get(component_id).ok_or_else(|| ComponentError::NotInstalled(component_id.into()))?;
        let manifest = catalog.get(component_id)?;
        if installed.slot != slot || manifest.slot != slot || manifest.sha256 != installed.sha256 || !manifest.supports(tier) {
            return Err(ComponentError::IncompatibleTier(component_id.into()));
        }
        self.transaction_pub(&mut state, faults, |_, state| {
            state.selected.insert(slot, component_id.to_owned());
            Ok(())
        })?;
        self.note_last_good_mid_session_select()?;
        Ok(())
    }

    /// Hold `component_id` at its installed digest: installs of another build are refused
    /// until [`Self::unhold`]. Selection is unaffected.
    pub fn hold(&self, component_id: &str) -> Result<()> {
        self.recover()?;
        let mut state = self.state()?;
        let sha = state
            .installed
            .get(component_id)
            .map(|i| i.sha256.clone())
            .ok_or_else(|| ComponentError::NotInstalled(component_id.into()))?;
        self.transaction_pub(&mut state, &|_| Fault::None, |_, state| {
            state.held.insert(component_id.to_owned(), sha);
            Ok(())
        })
    }

    /// Release a hold; a no-op when there is none.
    pub fn unhold(&self, component_id: &str) -> Result<()> {
        self.recover()?;
        let mut state = self.state()?;
        if !state.held.contains_key(component_id) {
            return Ok(());
        }
        self.transaction_pub(&mut state, &|_| Fault::None, |_, state| {
            state.held.remove(component_id);
            Ok(())
        })
    }

    /// Journalled state mutation shared by install and select.
    /// [`Self::transaction`] for a state-only change (nothing staged or placed).
    pub(crate) fn transaction_pub(
        &self,
        state: &mut State,
        faults: &dyn Fn(Step) -> Fault,
        apply: impl FnOnce(&Store, &mut State) -> Result<()>,
    ) -> Result<()> {
        self.transaction(state, faults, None, None, None, apply)
    }

    pub(crate) fn replace_setup(
        &self,
        state: &mut State,
        next: State,
        files: SetupFiles,
        faults: &dyn Fn(Step) -> Fault,
    ) -> Result<()> {
        let before = SetupFiles::read(self)?;
        self.transaction(state, faults, None, None, Some(before), |store, state| {
            files.write(store)?;
            *state = next;
            Ok(())
        })
    }

    fn transaction(
        &self,
        state: &mut State,
        faults: &dyn Fn(Step) -> Fault,
        staging: Option<&str>,
        placed: Option<&str>,
        setup_before: Option<SetupFiles>,
        apply: impl FnOnce(&Store, &mut State) -> Result<()>,
    ) -> Result<()> {
        if self.journal_path().exists() {
            return Err(ComponentError::JournalBusy);
        }
        let run = || -> Result<()> {
            inject(faults, Step::AfterStage)?;
            write_atomic(&self.backup_path(), &serde_json::to_vec(state)?)?;
            let mut journal = Journal {
                phase: Phase::Staged,
                placed: placed.map(str::to_owned),
                staging: staging.map(str::to_owned),
                setup_before,
            };
            write_atomic(&self.journal_path(), &serde_json::to_vec(&journal)?)?;
            inject(faults, Step::AfterJournal)?;
            apply(self, state)?;
            state.schema = state.layout();
            journal.phase = Phase::Placed;
            write_atomic(&self.journal_path(), &serde_json::to_vec(&journal)?)?;
            inject(faults, Step::AfterPlace)?;
            write_atomic_with(&self.state_path(), &encode_state(state)?, faults, Step::WriteState)?;
            journal.phase = Phase::StateWritten;
            write_atomic(&self.journal_path(), &serde_json::to_vec(&journal)?)?;
            inject(faults, Step::AfterState)?;
            Ok(())
        };
        match run() {
            Ok(()) => {
                self.recover()?;
                Ok(())
            }
            Err(ComponentError::Crashed) => Err(ComponentError::Crashed),
            Err(e) => {
                self.recover()?;
                Err(e)
            }
        }
    }

    /// Resolve any interrupted transaction. Safe to call at every start-up.
    pub fn recover(&self) -> Result<Recovery> {
        let journal_bytes = match fs::read(self.journal_path()) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                clear_dir(&self.root.join("staging"))?;
                crate::maintenance::empty_trash(&self.root)?;
                let _ = fs::remove_file(self.backup_path());
                return Ok(Recovery::Clean);
            }
            Err(e) => return Err(e.into()),
        };
        // An unreadable journal can only come from a torn write before the atomic rename landed,
        // which never happens with write_atomic; treat it as "nothing committed" all the same.
        let journal: Option<Journal> = serde_json::from_slice(&journal_bytes).ok();
        let outcome = match journal.as_ref().map(|j| j.phase) {
            Some(Phase::StateWritten) => Recovery::RolledForward,
            _ => {
                match fs::read(self.backup_path()) {
                    Ok(bytes) => {
                        let restored = decode_state(&bytes)?;
                        if let Some(files) = journal.as_ref().and_then(|entry| entry.setup_before.as_ref()) {
                            files.write(self)?;
                        }
                        write_atomic(&self.state_path(), &encode_state(&restored)?)?;
                        if let Some(rel) = journal.as_ref().and_then(|j| j.placed.as_deref()) {
                            let referenced = restored.installed.iter().any(|(id, i)| Self::payload_rel(id, &i.sha256) == rel);
                            if !referenced {
                                remove_if_present(&self.root.join(rel))?;
                            }
                        }
                    }
                    Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                    Err(e) => return Err(e.into()),
                }
                Recovery::RolledBack
            }
        };
        clear_dir(&self.root.join("staging"))?;
        crate::maintenance::empty_trash(&self.root)?;
        remove_if_present(&self.backup_path())?;
        remove_if_present(&self.journal_path())?;
        sync_dir(&self.root)?;
        Ok(outcome)
    }

    /// Drop payload versions of `component_id` that the state no longer references.
    fn collect_garbage(&self, component_id: &str) -> Result<()> {
        let state = self.state()?;
        let keep = state.installed.get(component_id).map(|i| format!("{}.bin", i.sha256));
        let rollback = setup_bundle::retained(self)?.get(component_id).map(|sha| format!("{sha}.bin"));
        // A running session's pinned payload survives an upgrade until the session ends.
        let leased: Vec<String> = self
            .leased()?
            .into_iter()
            .filter(|(id, _)| id == component_id)
            .map(|(_, sha)| format!("{sha}.bin"))
            .collect();
        let dir = self.root.join("store").join(component_id);
        let Ok(entries) = fs::read_dir(&dir) else { return Ok(()) };
        for entry in entries {
            let entry = entry?;
            let name = entry.file_name().to_string_lossy().into_owned();
            if Some(&name) != keep.as_ref() && Some(&name) != rollback.as_ref() && !leased.contains(&name) {
                remove_if_present(&entry.path())?;
            }
        }
        Ok(())
    }
}

fn inject(faults: &dyn Fn(Step) -> Fault, step: Step) -> Result<()> {
    match faults(step) {
        Fault::None => Ok(()),
        Fault::Fail => Err(ComponentError::Io(io::Error::other(format!("injected failure at {step:?}")))),
        Fault::Crash => Err(ComponentError::Crashed),
        Fault::NoSpace => Err(ComponentError::Io(io::Error::new(io::ErrorKind::StorageFull, format!("injected ENOSPC at {step:?}")))),
    }
}

/// Copy `part` (opened once, symlinks refused) into a new private file, hashing what is written.
fn copy_hashed(part: &Path, staging: &Path, expected: u64, faults: &dyn Fn(Step) -> Fault) -> Result<String> {
    let meta = fs::symlink_metadata(part)?;
    if !meta.is_file() {
        return Err(ComponentError::InvalidManifest("下载文件不是普通文件".into()));
    }
    let mut source = File::open(part)?;
    let opened = source.metadata()?;
    if opened.len() != expected {
        return Err(ComponentError::SizeMismatch { expected, found: opened.len() });
    }
    let mut out = OpenOptions::new().write(true).create_new(true).open(staging)?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 256 * 1024];
    let mut copied = 0u64;
    loop {
        let n = match source.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e.into()),
        };
        copied += n as u64;
        if copied > expected {
            return Err(ComponentError::SizeMismatch { expected, found: copied });
        }
        hasher.update(&buf[..n]);
        if let Err(e) = inject(faults, Step::CopyPayload) {
            out.write_all(&buf[..n / 2])?;
            return Err(e);
        }
        out.write_all(&buf[..n])?;
    }
    if copied != expected {
        return Err(ComponentError::SizeMismatch { expected, found: copied });
    }
    out.sync_all()?;
    Ok(format!("{:x}", hasher.finalize()))
}

/// [`write_atomic`] with a write-layer injection point. A failed write removes its temp file and
/// leaves the target untouched; only a simulated crash leaves the torn temp file behind.
fn write_atomic_with(path: &Path, bytes: &[u8], faults: &dyn Fn(Step) -> Fault, step: Step) -> Result<()> {
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    let written = (|| -> Result<()> {
        let mut file = File::create(&tmp)?;
        if let Err(e) = inject(faults, step) {
            file.write_all(&bytes[..bytes.len() / 2])?;
            return Err(e);
        }
        file.write_all(bytes)?;
        file.sync_all()?;
        Ok(())
    })();
    if let Err(e) = written {
        if !matches!(e, ComponentError::Crashed) {
            let _ = fs::remove_file(&tmp);
        }
        return Err(e);
    }
    fs::rename(&tmp, path)?;
    Ok(sync_parent(path)?)
}

/// Write via a sibling temp file, fsync, rename, then fsync the directory.
pub(crate) fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    {
        let mut file = File::create(&tmp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
    }
    fs::rename(&tmp, path)?;
    sync_parent(path)
}

fn sync_parent(path: &Path) -> io::Result<()> {
    match path.parent() {
        Some(parent) => sync_dir(parent),
        None => Ok(()),
    }
}

/// Avoid syncing a file and its parent on every launch while the store is locked.
/// Only generated guest files can be reused this way, never transaction records.
pub(crate) fn write_guest_file(path: &Path, bytes: &[u8], _unix_mode: Option<u32>) -> io::Result<()> {
    #[cfg(unix)]
    use std::os::unix::fs::{MetadataExt, PermissionsExt};

    if let Ok(meta) = path.symlink_metadata()
        && meta.is_file()
        && meta.len() == bytes.len() as u64
    {
        #[cfg(unix)]
        let reusable = meta.nlink() == 1 && _unix_mode.is_none_or(|mode| meta.mode() & 0o7777 == mode);
        #[cfg(not(unix))]
        let reusable = true;
        if reusable && fs::read(path).is_ok_and(|current| current == bytes) {
            return Ok(());
        }
    }
    write_atomic(path, bytes)?;
    #[cfg(unix)]
    if let Some(mode) = _unix_mode {
        fs::set_permissions(path, fs::Permissions::from_mode(mode))?;
    }
    Ok(())
}

#[cfg(unix)]
fn sync_dir(dir: &Path) -> io::Result<()> {
    File::open(dir)?.sync_all()
}

#[cfg(not(unix))]
fn sync_dir(_dir: &Path) -> io::Result<()> {
    Ok(())
}

pub(crate) fn remove_if_present(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

fn clear_dir(dir: &Path) -> io::Result<()> {
    let Ok(entries) = fs::read_dir(dir) else { return Ok(()) };
    for entry in entries {
        remove_if_present(&entry?.path())?;
    }
    Ok(())
}

/// Per-slot outcome for the current GPU tier.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SlotStatus {
    pub slot: Slot,
    /// Component the session will use, if any fits the tier.
    pub active: Option<String>,
    /// The active launcher's ABI determines whether its interpreter is a separate package.
    #[serde(skip)]
    pub active_abi: Option<String>,
    /// The explicit selection was unusable and another installed component was chosen.
    pub fallback: bool,
    /// Catalog entries for this slot and tier, highest priority first.
    pub candidates: Vec<String>,
}

/// Effective component per slot: the selection when it fits the tier, else the best installed
/// candidate. Never mutates state; the UI persists a switch through [`Store::select`].
pub fn resolve(catalog: &Catalog, state: &State, tier: GpuTier) -> Vec<SlotStatus> {
    Slot::ALL
        .into_iter()
        .map(|slot| {
            let mut fitting: Vec<&ComponentManifest> =
                catalog.components.iter().filter(|c| c.slot == slot && c.supports(tier)).collect();
            fitting.sort_by(|a, b| b.priority.cmp(&a.priority).then_with(|| a.id.cmp(&b.id)));
            let usable = |id: &str| {
                fitting.iter().any(|c| c.id == id && state.installed.get(id).is_some_and(|i| i.slot == slot && i.sha256 == c.sha256))
            };
            let selected = state.selected.get(&slot).filter(|id| usable(id)).cloned();
            let fallback_id = || fitting.iter().map(|c| c.id.clone()).find(|id| usable(id));
            let (active, fallback) = match selected {
                Some(id) => (Some(id), false),
                None => {
                    let id = fallback_id();
                    let fallback = id.is_some() && state.selected.contains_key(&slot);
                    (id, fallback)
                }
            };
            let active_abi = active.as_ref().and_then(|id| catalog.get(id).ok()).map(|c| c.abi.clone());
            SlotStatus { slot, active, active_abi, fallback, candidates: fitting.iter().map(|c| c.id.clone()).collect() }
        })
        .collect()
}

/// Whether the Linux guest can start locally with the resolved components.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GuestReadiness {
    Ready,
    NeedsComponents,
    Unsupported,
}

/// Check the resolved components for the same profile the setup screen presents.
pub fn setup_readiness(tier: GpuTier, slots: &[SlotStatus], profile: SetupProfile) -> GuestReadiness {
    if !tier.supports_local_guest() {
        return GuestReadiness::Unsupported;
    }
    let has = |slot: Slot| slots.iter().any(|s| s.slot == slot && s.active.is_some());
    let wine = slots.iter().find(|s| s.slot == Slot::Wine).and_then(|s| s.active_abi.as_deref());
    if profile.required_slots(wine).into_iter().all(has) {
        GuestReadiness::Ready
    } else {
        GuestReadiness::NeedsComponents
    }
}
