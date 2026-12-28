//! Last-known-good driver combination trial state machine.
//!
//! A combination is identified by the Android ICD, the guest ICD, the translator
//! component, and the game version. A candidate is promoted to last-known-good
//! only after local presentation session-ready. A single not-ready or present
//! stall is recorded but does not roll back; consecutive not-ready outcomes
//! restore the last-known-good selection for the next pin and keep the reason.
//! The in-session lease stays frozen. This machine is not component-transaction
//! recovery (`Store::recover`). Stream success or a single frame must not
//! promote a combo. This module does not grant A6xx/A8xx local qualification.

use std::collections::BTreeMap;
use std::fmt;

/// Not-ready events required before a pending trial rolls back.
/// A single present stall or session-not-ready stays a session failure.
pub const CONSECUTIVE_NOT_READY_LIMIT: u32 = 2;

/// Game version written into a combo identity when the launch context has none.
pub const UNKNOWN_GAME_VERSION: &str = "unknown";

/// Android ICD / guest ICD / translator / game identity of one combination.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ComboIdentity {
    pub android_icd: String,
    pub guest_icd: String,
    pub translator: String,
    pub game: String,
}

impl ComboIdentity {
    pub fn new(
        android_icd: impl Into<String>,
        guest_icd: impl Into<String>,
        translator: impl Into<String>,
        game_id: &str,
        game_version: Option<&str>,
    ) -> Self {
        Self {
            android_icd: android_icd.into(),
            guest_icd: guest_icd.into(),
            translator: translator.into(),
            game: game_label(game_id, game_version),
        }
    }

    /// Stable label for logs: `android_icd=? guest_icd=? translator=? game=?`.
    pub fn label(&self) -> String {
        format!(
            "android_icd={} guest_icd={} translator={} game={}",
            self.android_icd, self.guest_icd, self.translator, self.game
        )
    }
}

/// A non-empty version already present in the launch context. Does not invent a number.
pub fn known_game_version(version: Option<&str>) -> Option<&str> {
    version.map(str::trim).filter(|value| !value.is_empty())
}

/// `{id}@{version}` or `{id}@unknown` when the launch context has no version.
pub fn game_label(id: &str, version: Option<&str>) -> String {
    format!(
        "{id}@{}",
        known_game_version(version).unwrap_or(UNKNOWN_GAME_VERSION)
    )
}

/// Evidence offered as session ready. Only [`ReadyEvidence::LocalPresent`] may promote.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReadyEvidence {
    /// Local guest presentation reached session ready.
    LocalPresent,
    /// Streaming success cannot qualify a local configuration.
    StreamSuccess,
    /// One presented frame is not session ready.
    SingleFrame,
}

/// Slot id to component id selection used by the next pin or a last-good restore.
pub type Selection = BTreeMap<String, String>;

/// The last combination that became ready, and the selection it used.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LastKnownGood {
    pub identity: ComboIdentity,
    pub selected: Selection,
}

/// What a rolled-back trial did to the store selection.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ComboRollback {
    pub failed: ComboIdentity,
    pub reason: String,
    pub restored: Option<ComboIdentity>,
}

impl fmt::Display for ComboRollback {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.restored {
            Some(good) => write!(
                f,
                "驱动组合 {} 连续未 ready：{}。已还原到上次可用组合 {}",
                self.failed.label(),
                self.reason,
                good.label()
            ),
            None => write!(
                f,
                "驱动组合 {} 连续未 ready：{}。没有可还原的上次可用组合",
                self.failed.label(),
                self.reason
            ),
        }
    }
}

/// Result of recording a not-ready event on a pending trial.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NotReadyResult {
    pub count: u32,
    pub rollback: Option<ComboRollback>,
}

/// Why a trial operation was refused.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TrialError {
    NoActiveTrial,
    SessionMismatch { expected: String, actual: String },
    AlreadyReady,
    ReadyEvidenceRejected,
    PendingOtherSession(String),
}

impl fmt::Display for TrialError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoActiveTrial => write!(f, "当前没有待验证的驱动组合"),
            Self::SessionMismatch { expected, actual } => {
                write!(f, "驱动组合属于会话 {expected}，与当前会话 {actual} 不匹配")
            }
            Self::AlreadyReady => {
                write!(f, "该会话的驱动组合已就绪，不能再回退或改写租赁")
            }
            Self::ReadyEvidenceRejected => {
                write!(f, "只有本地呈现 session ready 才能保留新组合")
            }
            Self::PendingOtherSession(session) => {
                write!(f, "会话 {session} 正在验证驱动组合")
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Candidate {
    identity: ComboIdentity,
    selected: Selection,
    session: String,
    ready: bool,
}

/// In-memory last-good trial machine. Persistence and session wiring belong elsewhere.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LastGoodComboMachine {
    last_known_good: Option<LastKnownGood>,
    candidate: Option<Candidate>,
    lease: Option<(String, Selection)>,
    store_selected: Selection,
    consecutive_not_ready: u32,
    last_rollback: Option<ComboRollback>,
}

impl LastGoodComboMachine {
    pub fn new(store_selected: Selection) -> Self {
        Self {
            store_selected,
            ..Self::default()
        }
    }

    pub fn last_known_good(&self) -> Option<&LastKnownGood> {
        self.last_known_good.as_ref()
    }

    pub fn store_selected(&self) -> &Selection {
        &self.store_selected
    }

    /// Frozen in-session selection. Changes to [`Self::store_selected`] do not rewrite it.
    pub fn lease_selected(&self, session: &str) -> Option<&Selection> {
        self.lease
            .as_ref()
            .filter(|(id, _)| id == session)
            .map(|(_, selected)| selected)
    }

    pub fn last_rollback(&self) -> Option<&ComboRollback> {
        self.last_rollback.as_ref()
    }

    pub fn consecutive_not_ready(&self) -> u32 {
        self.consecutive_not_ready
    }

    pub fn pending_session(&self) -> Option<&str> {
        self.candidate
            .as_ref()
            .filter(|c| !c.ready)
            .map(|c| c.session.as_str())
    }

    /// Start a trial for `session`. The lease is frozen to `selected`.
    pub fn begin(
        &mut self,
        session: &str,
        identity: ComboIdentity,
        selected: Selection,
    ) -> Result<&ComboIdentity, TrialError> {
        if let Some(other) = self.pending_session().filter(|&id| id != session) {
            return Err(TrialError::PendingOtherSession(other.to_owned()));
        }
        self.store_selected = selected.clone();
        self.lease = Some((session.to_owned(), selected.clone()));
        self.consecutive_not_ready = 0;
        self.last_rollback = None;
        self.candidate = Some(Candidate {
            identity,
            selected,
            session: session.to_owned(),
            ready: false,
        });
        Ok(&self.candidate.as_ref().expect("just inserted").identity)
    }

    /// Promote the pending candidate only when evidence is local presentation ready.
    pub fn mark_ready(
        &mut self,
        session: &str,
        evidence: ReadyEvidence,
    ) -> Result<&ComboIdentity, TrialError> {
        let (identity, selected) = {
            let candidate = self.pending_for(session)?;
            if evidence != ReadyEvidence::LocalPresent {
                return Err(TrialError::ReadyEvidenceRejected);
            }
            candidate.ready = true;
            (candidate.identity.clone(), candidate.selected.clone())
        };
        self.consecutive_not_ready = 0;
        self.last_rollback = None;
        self.last_known_good = Some(LastKnownGood { identity, selected });
        Ok(&self.last_known_good.as_ref().expect("just promoted").identity)
    }

    /// Record a session-not-ready or present stall. Rolls back only at the consecutive limit.
    pub fn record_not_ready(
        &mut self,
        session: &str,
        reason: &str,
    ) -> Result<NotReadyResult, TrialError> {
        let _ = self.pending_for(session)?;
        self.consecutive_not_ready = self.consecutive_not_ready.saturating_add(1);
        if self.consecutive_not_ready < CONSECUTIVE_NOT_READY_LIMIT {
            return Ok(NotReadyResult {
                count: self.consecutive_not_ready,
                rollback: None,
            });
        }
        Ok(NotReadyResult {
            count: self.consecutive_not_ready,
            rollback: Some(self.rollback_pending(reason)),
        })
    }

    /// Leave the trial without restoring last-known-good. The current selection stays.
    pub fn abandon(&mut self, session: &str) -> Result<(), TrialError> {
        let _ = self.pending_for(session)?;
        self.candidate = None;
        self.consecutive_not_ready = 0;
        Ok(())
    }

    /// Update store selection for the next pin. The current lease is left unchanged.
    pub fn mid_session_select(&mut self, selected: Selection) {
        self.store_selected = selected;
    }

    /// Drop the in-session lease. A still-pending trial counts as one not-ready event.
    pub fn release(
        &mut self,
        session: &str,
        reason: &str,
    ) -> Result<Option<NotReadyResult>, TrialError> {
        match self.candidate.as_ref() {
            Some(candidate) if candidate.session == session && !candidate.ready => {
                let result = self.record_not_ready(session, reason)?;
                self.lease = None;
                Ok(Some(result))
            }
            Some(candidate) if candidate.session != session => Err(TrialError::SessionMismatch {
                expected: candidate.session.clone(),
                actual: session.to_owned(),
            }),
            _ => {
                if self.lease.as_ref().is_some_and(|(id, _)| id == session) {
                    self.lease = None;
                }
                if self.candidate.as_ref().is_some_and(|c| c.session == session) {
                    self.candidate = None;
                }
                Ok(None)
            }
        }
    }

    fn pending_for(&mut self, session: &str) -> Result<&mut Candidate, TrialError> {
        let candidate = self.candidate.as_mut().ok_or(TrialError::NoActiveTrial)?;
        if candidate.session != session {
            return Err(TrialError::SessionMismatch {
                expected: candidate.session.clone(),
                actual: session.to_owned(),
            });
        }
        if candidate.ready {
            return Err(TrialError::AlreadyReady);
        }
        Ok(candidate)
    }

    fn rollback_pending(&mut self, reason: &str) -> ComboRollback {
        let candidate = self.candidate.take().expect("pending trial");
        let restored = self.last_known_good.as_ref()
            .filter(|good| good.identity.game == candidate.identity.game)
            .cloned();
        if let Some(good) = restored.as_ref() {
            self.store_selected = good.selected.clone();
        }
        self.consecutive_not_ready = 0;
        let rollback = ComboRollback {
            failed: candidate.identity,
            reason: reason.to_owned(),
            restored: restored.map(|good| good.identity),
        };
        self.last_rollback = Some(rollback.clone());
        rollback
    }
}
