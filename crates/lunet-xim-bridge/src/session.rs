//! Session identity, IC focus, and honest capability rejection.

use crate::commit::{encode_xim_commit, CommitRecord};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SessionId(pub u64);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ImId(pub u16);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct IcId(pub u16);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HostToken {
    pub session: SessionId,
    pub generation: u64,
    pub ic: Option<IcId>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Capability {
    CommitUtf8,
    Preedit,
    Surrounding,
    FinishOnly,
    Utf16Delete,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RejectReason {
    SessionMismatch,
    GenerationMismatch,
    NoFocusedIc,
    IcMismatch { focused: IcId, requested: IcId },
    SessionClosed,
    Unsupported(Capability),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SessionEvent {
    ImOpened { im: ImId },
    IcCreated { im: ImId, ic: IcId },
    Focused { ic: IcId },
    Unfocused { ic: IcId },
    IcDestroyed { ic: IcId },
    Closed { leftover_ics: usize, had_focus: bool },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct XimSessionConfig {
    pub session: SessionId,
    pub generation: u64,
}

#[derive(Clone, Debug)]
struct InputContext {
    im: ImId,
}

#[derive(Clone, Debug)]
pub struct XimSession {
    session: SessionId,
    generation: u64,
    closed: bool,
    next_im: u16,
    next_ic: u16,
    ics: Vec<(IcId, InputContext)>,
    focused: Option<IcId>,
}

impl XimSession {
    pub fn new(config: XimSessionConfig) -> Self {
        Self {
            session: config.session,
            generation: config.generation,
            closed: false,
            next_im: 1,
            next_ic: 1,
            ics: Vec::new(),
            focused: None,
        }
    }

    pub fn session_id(&self) -> SessionId {
        self.session
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn is_closed(&self) -> bool {
        self.closed
    }

    pub fn focused_ic(&self) -> Option<IcId> {
        self.focused
    }

    pub fn ic_count(&self) -> usize {
        self.ics.len()
    }

    pub fn supports(&self, capability: Capability) -> bool {
        matches!(capability, Capability::CommitUtf8)
    }

    pub fn open_im(&mut self) -> Result<(ImId, SessionEvent), RejectReason> {
        self.ensure_open()?;
        let im = ImId(self.next_im);
        self.next_im = self.next_im.saturating_add(1);
        Ok((im, SessionEvent::ImOpened { im }))
    }

    pub fn create_ic(&mut self, im: ImId) -> Result<(IcId, SessionEvent), RejectReason> {
        self.ensure_open()?;
        let ic = IcId(self.next_ic);
        self.next_ic = self.next_ic.saturating_add(1);
        self.ics.push((ic, InputContext { im }));
        Ok((ic, SessionEvent::IcCreated { im, ic }))
    }

    pub fn set_ic_focus(&mut self, ic: IcId) -> Result<SessionEvent, RejectReason> {
        self.ensure_open()?;
        self.lookup_ic(ic)?;
        self.focused = Some(ic);
        Ok(SessionEvent::Focused { ic })
    }

    pub fn unset_ic_focus(&mut self, ic: IcId) -> Result<SessionEvent, RejectReason> {
        self.ensure_open()?;
        self.lookup_ic(ic)?;
        if self.focused == Some(ic) {
            self.focused = None;
        }
        Ok(SessionEvent::Unfocused { ic })
    }

    pub fn destroy_ic(&mut self, ic: IcId) -> Result<SessionEvent, RejectReason> {
        self.ensure_open()?;
        let idx = self
            .ics
            .iter()
            .position(|(id, _)| *id == ic)
            .ok_or(RejectReason::IcMismatch {
                focused: self.focused.unwrap_or(IcId(0)),
                requested: ic,
            })?;
        self.ics.remove(idx);
        if self.focused == Some(ic) {
            self.focused = None;
        }
        Ok(SessionEvent::IcDestroyed { ic })
    }

    pub fn close(&mut self) -> SessionEvent {
        let leftover_ics = self.ics.len();
        let had_focus = self.focused.is_some();
        self.ics.clear();
        self.focused = None;
        self.closed = true;
        SessionEvent::Closed {
            leftover_ics,
            had_focus,
        }
    }

    pub fn host_commit(
        &mut self,
        token: HostToken,
        text: &str,
    ) -> Result<CommitRecord, RejectReason> {
        let ic = self.authorize(token)?;
        let (im, _) = self.lookup_ic(ic)?;
        Ok(encode_xim_commit(im.0, ic.0, text))
    }

    pub fn host_preedit(&self, token: HostToken, _text: &str) -> Result<(), RejectReason> {
        self.authorize(token)?;
        Err(RejectReason::Unsupported(Capability::Preedit))
    }

    pub fn host_finish_only(&self, token: HostToken) -> Result<(), RejectReason> {
        self.authorize(token)?;
        Err(RejectReason::Unsupported(Capability::FinishOnly))
    }

    pub fn host_utf16_delete(
        &self,
        token: HostToken,
        _before: u32,
        _after: u32,
    ) -> Result<(), RejectReason> {
        self.authorize(token)?;
        Err(RejectReason::Unsupported(Capability::Utf16Delete))
    }

    pub fn host_surrounding(&self, token: HostToken) -> Result<(), RejectReason> {
        self.authorize(token)?;
        Err(RejectReason::Unsupported(Capability::Surrounding))
    }

    pub fn log_commit_meta(record: &CommitRecord) -> String {
        format!(
            "lunet-xim commit im={} ic={} utf8_len={} scalars={}",
            record.input_method_id,
            record.input_context_id,
            record.utf8_len,
            record.scalars
        )
    }

    pub fn log_reject_meta(reason: &RejectReason) -> String {
        format!("lunet-xim reject {reason:?}")
    }

    fn authorize(&self, token: HostToken) -> Result<IcId, RejectReason> {
        if self.closed {
            return Err(RejectReason::SessionClosed);
        }
        if token.session != self.session {
            return Err(RejectReason::SessionMismatch);
        }
        if token.generation != self.generation {
            return Err(RejectReason::GenerationMismatch);
        }
        let focused = self.focused.ok_or(RejectReason::NoFocusedIc)?;
        if let Some(requested) = token.ic
            && requested != focused
        {
            return Err(RejectReason::IcMismatch { focused, requested });
        }
        Ok(focused)
    }

    fn ensure_open(&self) -> Result<(), RejectReason> {
        if self.closed {
            Err(RejectReason::SessionClosed)
        } else {
            Ok(())
        }
    }

    fn lookup_ic(&self, ic: IcId) -> Result<(ImId, &InputContext), RejectReason> {
        self.ics
            .iter()
            .find(|(id, _)| *id == ic)
            .map(|(_, ctx)| (ctx.im, ctx))
            .ok_or(RejectReason::IcMismatch {
                focused: self.focused.unwrap_or(IcId(0)),
                requested: ic,
            })
    }
}

#[cfg(test)]
#[path = "session_tests.rs"]
mod tests;
