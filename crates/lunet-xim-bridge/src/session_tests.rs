use super::{
    Capability, HostToken, RejectReason, SessionEvent, SessionId, XimSession, XimSessionConfig,
};
use crate::decode_xim_commit;

use crate::ximecho_feedback::UNICODE_FIXTURE as FIXTURE;

fn open_focused_session() -> (XimSession, HostToken) {
    let mut session = XimSession::new(XimSessionConfig {
        session: SessionId(7),
        generation: 3,
    });
    let (im, _) = session.open_im().expect("open");
    let (ic, _) = session.create_ic(im).expect("create ic");
    assert_eq!(
        session.set_ic_focus(ic).expect("focus"),
        SessionEvent::Focused { ic }
    );
    let token = HostToken {
        session: SessionId(7),
        generation: 3,
        ic: Some(ic),
    };
    (session, token)
}

#[test]
fn focused_ic_receives_xim_commit_bytes() {
    let (mut session, token) = open_focused_session();
    let record = session.host_commit(token, FIXTURE).expect("commit");
    let (im, ic, text) = decode_xim_commit(&record.wire).expect("decode");
    assert_eq!(im, record.input_method_id);
    assert_eq!(ic, record.input_context_id);
    assert_eq!(ic, token.ic.expect("ic").0);
    assert_eq!(text, FIXTURE);
    assert_eq!(text.chars().count(), FIXTURE.chars().count());
}

#[test]
fn no_focus_and_wrong_identity_refuse_text() {
    let mut session = XimSession::new(XimSessionConfig {
        session: SessionId(1),
        generation: 1,
    });
    let (im, _) = session.open_im().unwrap();
    let (ic, _) = session.create_ic(im).unwrap();
    let token = HostToken {
        session: SessionId(1),
        generation: 1,
        ic: Some(ic),
    };
    assert_eq!(
        session.host_commit(token, FIXTURE).unwrap_err(),
        RejectReason::NoFocusedIc
    );

    session.set_ic_focus(ic).unwrap();
    let mut wrong_session = token;
    wrong_session.session = SessionId(99);
    assert_eq!(
        session.host_commit(wrong_session, FIXTURE).unwrap_err(),
        RejectReason::SessionMismatch
    );
    let mut wrong_gen = token;
    wrong_gen.generation = 2;
    assert_eq!(
        session.host_commit(wrong_gen, FIXTURE).unwrap_err(),
        RejectReason::GenerationMismatch
    );

    let (im2, _) = session.open_im().unwrap();
    let (other, _) = session.create_ic(im2).unwrap();
    let mut other_token = token;
    other_token.ic = Some(other);
    assert_eq!(
        session.host_commit(other_token, FIXTURE).unwrap_err(),
        RejectReason::IcMismatch {
            focused: ic,
            requested: other,
        }
    );
}

#[test]
fn unset_focus_and_close_leave_no_delivery_target() {
    let (mut session, token) = open_focused_session();
    let ic = token.ic.expect("ic");
    assert_eq!(
        session.unset_ic_focus(ic).unwrap(),
        SessionEvent::Unfocused { ic }
    );
    assert_eq!(session.focused_ic(), None);
    assert_eq!(
        session.host_commit(token, FIXTURE).unwrap_err(),
        RejectReason::NoFocusedIc
    );

    session.set_ic_focus(ic).unwrap();
    let closed = session.close();
    assert_eq!(
        closed,
        SessionEvent::Closed {
            leftover_ics: 1,
            had_focus: true,
        }
    );
    assert!(session.is_closed());
    assert_eq!(session.ic_count(), 0);
    assert_eq!(session.focused_ic(), None);
    assert_eq!(
        session.host_commit(token, FIXTURE).unwrap_err(),
        RejectReason::SessionClosed
    );
}

#[test]
fn unsupported_ops_are_named_refusals() {
    let (session, token) = open_focused_session();
    assert!(session.supports(Capability::CommitUtf8));
    assert!(!session.supports(Capability::Preedit));
    assert_eq!(
        session.host_preedit(token, "\u{62fc}\u{97f3}").unwrap_err(),
        RejectReason::Unsupported(Capability::Preedit)
    );
    assert_eq!(
        session.host_finish_only(token).unwrap_err(),
        RejectReason::Unsupported(Capability::FinishOnly)
    );
    assert_eq!(
        session.host_utf16_delete(token, 1, 0).unwrap_err(),
        RejectReason::Unsupported(Capability::Utf16Delete)
    );
    assert_eq!(
        session.host_surrounding(token).unwrap_err(),
        RejectReason::Unsupported(Capability::Surrounding)
    );
}

#[test]
fn app_set_and_unset_focus_are_host_visible_events() {
    let (mut session, token) = open_focused_session();
    let ic = token.ic.expect("ic");
    assert_eq!(session.focused_ic(), Some(ic));
    session.unset_ic_focus(ic).unwrap();
    assert_eq!(session.focused_ic(), None);
    session.set_ic_focus(ic).unwrap();
    assert_eq!(session.focused_ic(), Some(ic));
}

#[test]
fn production_commit_log_omits_payload_and_codepoints() {
    let (mut session, token) = open_focused_session();
    let record = session.host_commit(token, FIXTURE).expect("commit");
    let log = XimSession::log_commit_meta(&record);
    assert!(log.contains("utf8_len="));
    assert!(log.contains("scalars="));
    assert!(!log.contains("codepoints"));
    assert!(!log.contains(FIXTURE));
    for ch in FIXTURE.chars() {
        assert!(
            !log.contains(ch),
            "production log must not include fixture scalar U+{:04X}",
            ch as u32
        );
    }
    let reject = XimSession::log_reject_meta(&RejectReason::NoFocusedIc);
    assert!(reject.contains("NoFocusedIc"));
    assert!(!reject.contains(FIXTURE));
}
