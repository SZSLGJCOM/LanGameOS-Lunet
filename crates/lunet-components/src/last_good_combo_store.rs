//! Persist and apply [`crate::last_good_combo`] through the component store.
//!
//! The contract state machine stays in [`crate::last_good_combo`]. This module
//! records it under the store root, applies a restored selection to `state.json`
//! for the next pin, and leaves the in-session lease file untouched. It is not
//! component-transaction recovery and is not invoked from [`Store::recover`].

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::error::{ComponentError, Result};
use crate::last_good_combo::{
    ComboIdentity, ComboRollback, LastGoodComboMachine, NotReadyResult, ReadyEvidence, Selection,
    TrialError, UNKNOWN_GAME_VERSION, CONSECUTIVE_NOT_READY_LIMIT,
};
use crate::manifest::Slot;
use crate::session::{Pinned, SessionSnapshot};
use crate::store::{write_atomic, Fault, Store};

/// Layout of [`LAST_GOOD_COMBO_FILE`]. Older binaries that do not know this file ignore it.
pub const LAST_GOOD_COMBO_FILE: &str = "last-good-combo.json";
/// Current layout of [`LastGoodDocument`].
pub const LAST_GOOD_SCHEMA: u32 = 1;

/// Host and game versions that a snapshot does not carry by itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ComboContext<'a> {
    pub android_icd: &'a str,
    pub game_version: Option<&'a str>,
}

impl<'a> ComboContext<'a> {
    pub fn new(android_icd: &'a str, game_version: Option<&'a str>) -> Self {
        Self {
            android_icd,
            game_version,
        }
    }
}

/// Build a contract identity from a pinned snapshot. Missing ICD or translator
/// slots are written as `none`; a missing game version is `@unknown`.
pub fn combo_identity_from_snapshot(
    snapshot: &SessionSnapshot,
    context: ComboContext<'_>,
) -> ComboIdentity {
    let android_icd = context.android_icd.trim();
    let android_icd = if android_icd.is_empty() {
        UNKNOWN_GAME_VERSION
    } else {
        android_icd
    };
    let guest_icd = snapshot
        .get(Slot::VulkanDriver)
        .map(component_label)
        .unwrap_or_else(|| "none".to_owned());
    let translator = translator_label(snapshot);
    let game_id = snapshot
        .game
        .as_deref()
        .unwrap_or_else(|| snapshot.profile.name());
    ComboIdentity::new(
        android_icd,
        guest_icd,
        translator,
        game_id,
        context.game_version,
    )
}

pub fn selection_from_snapshot(snapshot: &SessionSnapshot) -> Selection {
    snapshot
        .components
        .iter()
        .map(|component| (component.slot.name().to_owned(), component.id.clone()))
        .collect()
}

pub fn selection_from_store(selected: &BTreeMap<Slot, String>) -> Selection {
    selected
        .iter()
        .map(|(slot, id)| (slot.name().to_owned(), id.clone()))
        .collect()
}

fn component_label(component: &Pinned) -> String {
    format!("{}@{}", component.id, component.version)
}

fn translator_label(snapshot: &SessionSnapshot) -> String {
    let parts: Vec<String> = [Slot::X86Emulator, Slot::FexDll, Slot::Dxvk, Slot::Vkd3d]
        .into_iter()
        .filter_map(|slot| snapshot.get(slot).map(component_label))
        .collect();
    if parts.is_empty() {
        "none".to_owned()
    } else {
        parts.join(",")
    }
}

fn trial_error(err: TrialError) -> ComponentError {
    ComponentError::InvalidInput(err.to_string())
}

fn default_true() -> bool {
    true
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PersistedIdentity {
    android_icd: String,
    guest_icd: String,
    translator: String,
    game: String,
}

impl From<&ComboIdentity> for PersistedIdentity {
    fn from(identity: &ComboIdentity) -> Self {
        Self {
            android_icd: identity.android_icd.clone(),
            guest_icd: identity.guest_icd.clone(),
            translator: identity.translator.clone(),
            game: identity.game.clone(),
        }
    }
}

impl From<PersistedIdentity> for ComboIdentity {
    fn from(identity: PersistedIdentity) -> Self {
        Self {
            android_icd: identity.android_icd,
            guest_icd: identity.guest_icd,
            translator: identity.translator,
            game: identity.game,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PersistedGood {
    identity: PersistedIdentity,
    selected: Selection,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PersistedPending {
    session: String,
    identity: PersistedIdentity,
    selected: Selection,
    ready: bool,
    not_ready_count: u32,
    /// False after [`Store::release_last_good_combo`] on a still-pending trial.
    #[serde(default = "default_true")]
    lease_held: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PersistedRollback {
    failed: PersistedIdentity,
    reason: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    restored: Option<PersistedIdentity>,
}

impl From<&ComboRollback> for PersistedRollback {
    fn from(rollback: &ComboRollback) -> Self {
        Self {
            failed: PersistedIdentity::from(&rollback.failed),
            reason: rollback.reason.clone(),
            restored: rollback.restored.as_ref().map(PersistedIdentity::from),
        }
    }
}

impl From<PersistedRollback> for ComboRollback {
    fn from(rollback: PersistedRollback) -> Self {
        Self {
            failed: rollback.failed.into(),
            reason: rollback.reason,
            restored: rollback.restored.map(Into::into),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct LastGoodDocument {
    schema: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    last_known_good: Option<PersistedGood>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pending: Option<PersistedPending>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    last_rollback: Option<PersistedRollback>,
    /// Not-ready count carried from a released pending trial of the same identity.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    carried: Option<PersistedPending>,
}

impl Default for LastGoodDocument {
    fn default() -> Self {
        Self {
            schema: LAST_GOOD_SCHEMA,
            last_known_good: None,
            pending: None,
            last_rollback: None,
            carried: None,
        }
    }
}

struct Loaded {
    machine: LastGoodComboMachine,
    document: LastGoodDocument,
}

impl Store {
    fn last_good_path(&self) -> PathBuf {
        self.root().join(LAST_GOOD_COMBO_FILE)
    }

    fn read_last_good_document(&self) -> Result<LastGoodDocument> {
        match fs::read(self.last_good_path()) {
            Ok(bytes) => decode_last_good(&bytes),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(LastGoodDocument::default()),
            Err(e) => Err(e.into()),
        }
    }

    fn write_last_good_document(&self, document: &LastGoodDocument) -> Result<()> {
        let mut document = document.clone();
        document.schema = LAST_GOOD_SCHEMA;
        write_atomic(
            &self.last_good_path(),
            &serde_json::to_vec_pretty(&document)?,
        )?;
        Ok(())
    }

    fn load_last_good(&self) -> Result<Loaded> {
        let document = self.read_last_good_document()?;
        let store_selected = selection_from_store(&self.state()?.selected);
        let machine = rebuild_machine(&document, store_selected)?;
        Ok(Loaded { machine, document })
    }

    fn capture_pending(
        machine: &LastGoodComboMachine,
        document: &LastGoodDocument,
        session: &str,
        identity: Option<&ComboIdentity>,
        selected: Option<&Selection>,
        lease_held: bool,
    ) -> Result<Option<PersistedPending>> {
        if let Some(pending_session) = machine.pending_session() {
            let pending = document.pending.as_ref().filter(|p| p.session == pending_session);
            let identity = identity
                .map(PersistedIdentity::from)
                .or_else(|| pending.map(|p| p.identity.clone()))
                .ok_or_else(|| ComponentError::InvalidInput("无法保存待验证的驱动组合".into()))?;
            let selected = selected
                .or_else(|| pending.map(|p| &p.selected))
                .unwrap_or_else(|| machine.store_selected());
            return Ok(Some(PersistedPending {
                session: pending_session.to_owned(),
                identity,
                selected: selected.clone(),
                ready: false,
                not_ready_count: machine.consecutive_not_ready(),
                lease_held,
            }));
        }
        if machine.lease_selected(session).is_some() {
            if let (Some(identity), Some(selected)) = (identity, selected) {
                return Ok(Some(PersistedPending {
                    session: session.to_owned(),
                    identity: PersistedIdentity::from(identity),
                    selected: selected.clone(),
                    ready: true,
                    not_ready_count: 0,
                    lease_held: true,
                }));
            }
            if let Some(pending) = document.pending.as_ref().filter(|p| p.session == session) {
                return Ok(Some(PersistedPending {
                    ready: true,
                    not_ready_count: 0,
                    lease_held: true,
                    ..pending.clone()
                }));
            }
        }
        Ok(document.pending.as_ref().filter(|p| p.session != session).cloned())
    }

    fn save_last_good(
        &self,
        machine: &LastGoodComboMachine,
        document: &mut LastGoodDocument,
        session: &str,
        identity: Option<&ComboIdentity>,
        selected: Option<&Selection>,
        lease_held: bool,
    ) -> Result<()> {
        if let Some(good) = machine.last_known_good() {
            document.last_known_good = Some(PersistedGood {
                identity: PersistedIdentity::from(&good.identity),
                selected: good.selected.clone(),
            });
        } else {
            document.last_known_good = None;
        }
        document.pending = Self::capture_pending(
            machine, document, session, identity, selected, lease_held,
        )?;
        if let Some(rollback) = machine.last_rollback() {
            document.last_rollback = Some(PersistedRollback::from(rollback));
        }
        self.write_last_good_document(document)?;
        Ok(())
    }

    fn apply_last_good_store_selection(&self, selected: &Selection) -> Result<()> {
        let desired = slots_from_selection(selected)?;
        let mut state = self.state()?;
        if state.selected == desired {
            return Ok(());
        }
        self.transaction_pub(&mut state, &|_| Fault::None, |_, state| {
            for (slot, id) in &desired {
                state.selected.insert(*slot, id.clone());
            }
            Ok(())
        })?;
        Ok(())
    }

    /// Record the combination `snapshot` is about to try. A still-pending trial
    /// whose lease was already released carries its not-ready count when the
    /// new identity matches. This is never invoked from [`Store::recover`].
    pub fn begin_last_good_combo(
        &self,
        snapshot: &SessionSnapshot,
        context: ComboContext<'_>,
    ) -> Result<ComboIdentity> {
        let identity = combo_identity_from_snapshot(snapshot, context);
        let selected = selection_from_snapshot(snapshot);
        let mut loaded = self.load_last_good()?;
        if let Some(pending) = loaded.document.pending.clone() {
            let released = !pending.lease_held;
            if released {
                if ComboIdentity::from(pending.identity.clone()) == identity
                    && pending.not_ready_count > 0
                {
                    loaded.document.carried = Some(pending.clone());
                }
                if loaded.machine.pending_session().is_some() {
                    loaded
                        .machine
                        .abandon(&pending.session)
                        .map_err(trial_error)?;
                }
                loaded.document.pending = None;
            } else if pending.session != snapshot.session {
                return Err(trial_error(TrialError::PendingOtherSession(
                    pending.session,
                )));
            }
        }
        loaded
            .machine
            .begin(&snapshot.session, identity.clone(), selected.clone())
            .map_err(trial_error)?;
        if let Some(carried) = loaded.document.carried.take() {
            let carried_identity = ComboIdentity::from(carried.identity);
            if carried_identity == identity && carried.not_ready_count > 0 {
                let replay = carried
                    .not_ready_count
                    .min(CONSECUTIVE_NOT_READY_LIMIT.saturating_sub(1));
                for _ in 0..replay {
                    if loaded.machine.consecutive_not_ready() >= replay {
                        break;
                    }
                    loaded
                        .machine
                        .record_not_ready(&snapshot.session, "上次会话未 ready")
                        .map_err(trial_error)?;
                }
            }
        }
        self.save_last_good(
            &loaded.machine,
            &mut loaded.document,
            &snapshot.session,
            Some(&identity),
            Some(&selected),
            true,
        )?;
        eprintln!(
            "lunet-components: last-good-combo start {}",
            identity.label()
        );
        Ok(identity)
    }

    /// Promote a pending trial only when evidence is local presentation ready.
    pub fn mark_last_good_combo_ready(
        &self,
        session: &str,
        evidence: ReadyEvidence,
    ) -> Result<ComboIdentity> {
        let mut loaded = self.load_last_good()?;
        let identity = loaded
            .machine
            .mark_ready(session, evidence)
            .map_err(trial_error)?
            .clone();
        let selected = loaded
            .machine
            .last_known_good()
            .map(|good| good.selected.clone());
        self.save_last_good(
            &loaded.machine,
            &mut loaded.document,
            session,
            Some(&identity),
            selected.as_ref(),
            true,
        )?;
        eprintln!(
            "lunet-components: last-good-combo ready {}",
            identity.label()
        );
        Ok(identity)
    }

    /// Record a not-ready event. Store selection changes only at the consecutive limit.
    pub fn record_last_good_combo_not_ready(
        &self,
        session: &str,
        reason: &str,
    ) -> Result<NotReadyResult> {
        let mut loaded = self.load_last_good()?;
        let result = loaded
            .machine
            .record_not_ready(session, reason)
            .map_err(trial_error)?;
        if let Some(rollback) = &result.rollback {
            eprintln!("lunet-components: last-good-combo rolled-back {rollback}");
        }
        let lease_held = loaded.machine.lease_selected(session).is_some();
        self.save_last_good(
            &loaded.machine,
            &mut loaded.document,
            session,
            None,
            None,
            lease_held,
        )?;
        if result.rollback.as_ref().is_some_and(|rollback| rollback.restored.is_some()) {
            self.apply_last_good_store_selection(loaded.machine.store_selected())?;
        }
        Ok(result)
    }

    /// Drop a pending trial without restoring last-known-good.
    pub fn abandon_last_good_combo(&self, session: &str) -> Result<()> {
        let mut loaded = self.load_last_good()?;
        loaded.machine.abandon(session).map_err(trial_error)?;
        loaded.document.pending = None;
        loaded.document.carried = None;
        self.save_last_good(
            &loaded.machine,
            &mut loaded.document,
            session,
            None,
            None,
            false,
        )?;
        Ok(())
    }

    /// Drop the in-session lease bookkeeping. A still-pending trial counts as
    /// one not-ready and does not immediately roll back.
    pub fn release_last_good_combo(
        &self,
        session: &str,
        reason: &str,
    ) -> Result<Option<NotReadyResult>> {
        let document = self.read_last_good_document()?;
        if document
            .pending
            .as_ref()
            .is_some_and(|pending| pending.session == session && !pending.lease_held)
        {
            return Ok(None);
        }
        if document.pending.is_none() && document.last_known_good.is_none() {
            return Ok(None);
        }
        let mut loaded = self.load_last_good()?;
        let result = match loaded.machine.release(session, reason) {
            Ok(result) => result,
            Err(TrialError::NoActiveTrial) | Err(TrialError::SessionMismatch { .. }) => {
                return Ok(None);
            }
            Err(err) => return Err(trial_error(err)),
        };
        let lease_held = false;
        self.save_last_good(
            &loaded.machine,
            &mut loaded.document,
            session,
            None,
            None,
            lease_held,
        )?;
        if result
            .as_ref()
            .and_then(|outcome| outcome.rollback.as_ref())
            .is_some_and(|rollback| rollback.restored.is_some())
        {
            self.apply_last_good_store_selection(loaded.machine.store_selected())?;
        }
        Ok(result)
    }

    /// The most recent rollback recorded for any session, if the document still holds it.
    pub fn latest_last_good_combo_rollback(&self) -> Result<Option<ComboRollback>> {
        Ok(self
            .read_last_good_document()?
            .last_rollback
            .map(Into::into))
    }

    /// Keep the last-good machine's store selection in sync without rewriting the lease.
    pub(crate) fn note_last_good_mid_session_select(&self) -> Result<()> {
        if !self.last_good_path().is_file() {
            return Ok(());
        }
        let mut loaded = self.load_last_good()?;
        loaded
            .machine
            .mid_session_select(selection_from_store(&self.state()?.selected));
        // Store selection already lives in state.json; rebuild uses that as authority.
        // The lease file is not written here.
        let _ = loaded;
        Ok(())
    }
}

fn rebuild_machine(
    document: &LastGoodDocument,
    store_selected: Selection,
) -> Result<LastGoodComboMachine> {
    let mut machine = LastGoodComboMachine::new(store_selected.clone());
    if let Some(good) = &document.last_known_good {
        let identity = ComboIdentity::from(good.identity.clone());
        machine
            .begin("__last-good-restore__", identity, good.selected.clone())
            .map_err(trial_error)?;
        machine
            .mark_ready("__last-good-restore__", ReadyEvidence::LocalPresent)
            .map_err(trial_error)?;
        machine
            .release("__last-good-restore__", "unused")
            .map_err(trial_error)?;
    }
    if store_selected != *machine.store_selected() {
        machine.mid_session_select(store_selected);
    }
    if let Some(pending) = &document.pending {
        machine
            .begin(
                &pending.session,
                pending.identity.clone().into(),
                pending.selected.clone(),
            )
            .map_err(trial_error)?;
        if pending.ready {
            machine
                .mark_ready(&pending.session, ReadyEvidence::LocalPresent)
                .map_err(trial_error)?;
        } else {
            let replay = pending
                .not_ready_count
                .min(CONSECUTIVE_NOT_READY_LIMIT.saturating_sub(1));
            for _ in 0..replay {
                machine
                    .record_not_ready(&pending.session, "restored not-ready")
                    .map_err(trial_error)?;
            }
        }
    }
    Ok(machine)
}

fn slots_from_selection(selected: &Selection) -> Result<BTreeMap<Slot, String>> {
    let mut slots = BTreeMap::new();
    for (name, id) in selected {
        let Some(slot) = Slot::parse(name) else {
            return Err(ComponentError::InvalidInput(format!(
                "未知的组件槽位：{name}"
            )));
        };
        slots.insert(slot, id.clone());
    }
    Ok(slots)
}

fn decode_last_good(bytes: &[u8]) -> Result<LastGoodDocument> {
    #[derive(Deserialize)]
    struct Probe {
        schema: u32,
    }
    let probe: Probe = serde_json::from_slice(bytes)?;
    if probe.schema != LAST_GOOD_SCHEMA {
        return Err(ComponentError::UnsupportedSchema(probe.schema));
    }
    Ok(serde_json::from_slice(bytes)?)
}
