use super::{
    decode_request, encode_request, exchange, take_request_file, write_reply_file, ControlOp,
    ControlReply, ControlRequest, MAX_TEXT_BYTES,
};
use crate::ximecho_feedback::UNICODE_FIXTURE as FIXTURE;
use std::time::Duration;

#[test]
fn request_roundtrip_keeps_utf8_without_debug_body() {
    let request = ControlRequest {
        op: ControlOp::Commit,
        session: 9,
        generation: 2,
        text: FIXTURE.to_string(),
    };
    let wire = encode_request(&request).expect("encode");
    let decoded = decode_request(&wire).expect("decode");
    assert_eq!(decoded, request);
    let rendered = format!("{request:?}");
    assert!(!rendered.contains(FIXTURE));
    assert!(rendered.contains("utf8_len"));
    assert!(!rendered.contains("codepoints"));
}

#[test]
fn rejects_overlong_and_invalid_utf8() {
    let too_long = "a".repeat((MAX_TEXT_BYTES as usize) + 1);
    let request = ControlRequest {
        op: ControlOp::Commit,
        session: 1,
        generation: 1,
        text: too_long,
    };
    assert!(encode_request(&request).is_err());

    let mut wire = encode_request(&ControlRequest {
        op: ControlOp::Commit,
        session: 1,
        generation: 1,
        text: "ok".into(),
    })
    .unwrap();
    let last = wire.len() - 1;
    wire[last] = 0xff;
    assert!(matches!(
        decode_request(&wire),
        Err(super::ControlError::BadUtf8)
    ));
}

#[test]
fn mailbox_exchange_answers_owner_request() {
    let dir = std::env::temp_dir().join(format!(
        "lunet-xim-control-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let request = ControlRequest {
        op: ControlOp::Commit,
        session: 4,
        generation: 1,
        text: FIXTURE.to_string(),
    };
    let dir_for_server = dir.clone();
    let server = std::thread::spawn(move || {
        for _ in 0..200 {
            if let Ok(Some(got)) = take_request_file(&dir_for_server) {
                assert_eq!(got.session, 4);
                write_reply_file(
                    &dir_for_server,
                    &ControlReply::ok(1, 1, got.text.len() as u32, got.text.chars().count() as u32),
                )
                .unwrap();
                return;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        panic!("server missed inbox");
    });
    let reply = exchange(&dir, &request, Duration::from_secs(2)).expect("exchange");
    server.join().unwrap();
    assert!(reply.is_ok());
    assert_eq!(reply.utf8_len, FIXTURE.len() as u32);
    assert_eq!(reply.scalars, FIXTURE.chars().count() as u32);
    let _ = std::fs::remove_dir_all(dir);
}


#[test]
fn command_file_uses_rename_and_rejects_empty() {
    let dir = std::env::temp_dir().join(format!(
        "lunet-xim-cmd-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("xim-client-cmd");
    crate::write_command_file(&path, "unset").unwrap();
    assert_eq!(crate::take_command_file(&path).unwrap().as_deref(), Some("unset"));
    assert_eq!(crate::take_command_file(&path).unwrap(), None);
    std::fs::write(&path, "").unwrap();
    assert_eq!(crate::take_command_file(&path).unwrap(), None);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn command_file_mailbox_unlink_consumes_atomic_writer() {
    let dir = std::env::temp_dir().join(format!(
        "lunet-xim-cmd-unlink-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("xim-client-cmd");
    crate::write_command_file(&path, "set").unwrap();
    assert_eq!(crate::take_command_file_read_unlink(&path).unwrap().as_deref(), Some("set"));
    assert_eq!(crate::take_command_file_read_unlink(&path).unwrap(), None);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn closed_flag_requires_state_and_matching_identity() {
    let session = 9u64;
    let generation = 11u64;
    let body = crate::format_closed("host-stop", session, generation);
    assert!(body.contains("writer=host-stop"));
    assert!(crate::closed_matches_session(&body, session, generation));
    assert!(!crate::closed_matches_session(&body, session, generation + 1));
    assert!(!crate::closed_matches_session("ready\n", session, generation));
    assert!(!crate::closed_matches_session("closed\n", session, generation));
}

#[test]
fn focus_json_roundtrip_keeps_session_generation_and_seq() {
    let event = crate::FocusHostEvent {
        session: 3,
        generation: 7,
        seq: 4,
        event: "focused".into(),
        im: 1,
        ic: 1,
    };
    let line = crate::format_focus_json(&event);
    assert_eq!(crate::parse_focus_json(&line), Some(event.clone()));
    assert!(crate::format_focus_line(&event).contains("seq=4"));
    assert!(crate::parse_focus_json(r#"{"event":"focused","im":1,"ic":1}"#).is_none());
}

#[test]
fn finalize_is_session_scoped_and_keeps_evidence() {
    let root = std::env::temp_dir().join(format!(
        "lunet-xim-finalize-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let _ = std::fs::create_dir_all(&root);
    let session = 44u64;
    let generation = 55u64;
    std::fs::write(
        root.join("xim-ready"),
        format!("session={session} generation={generation}\n"),
    )
    .unwrap();
    std::fs::write(root.join("xim-evidence.jsonl"), "keep-evidence\n").unwrap();
    std::fs::write(root.join("xim-server.log"), "keep\n").unwrap();
    std::fs::write(root.join("xim-session.log"), "keep-session\n").unwrap();
    std::fs::write(root.join("xim-focus.jsonl"), "{\"event\":\"focused\"}\n").unwrap();
    std::fs::write(root.join("xim-inbox"), b"mail").unwrap();
    std::fs::write(root.join("xim-outbox"), b"reply").unwrap();
    std::fs::write(root.join("x11-quit"), b"quit\n").unwrap();
    assert!(crate::xim_ready_matches(&root, session, generation));
    crate::close_xim_handshake(&root, session, generation, "host-stop");
    assert_eq!(std::fs::read(root.join("xim-outbox")).unwrap(), b"reply");
    assert_eq!(std::fs::read(root.join("x11-quit")).unwrap(), b"quit\n");
    crate::finalize_xim_runtime(&root, session, generation, "host-stop");
    assert!(!root.join("xim-outbox").exists());
    assert!(!crate::xim_ready_matches(&root, session, generation));
    let closed = std::fs::read_to_string(root.join("xim-closed")).unwrap();
    assert!(crate::closed_matches_session(&closed, session, generation));
    assert!(closed.contains("writer=host-stop"));
    assert!(root.join("xim-evidence.jsonl").exists());
    assert!(root.join("xim-server.log").exists());
    assert!(root.join("xim-session.log").exists());
    assert!(root.join("xim-focus.jsonl").exists());
    assert!(!root.join("xim-inbox").exists());
    assert!(!root.join("x11-quit").exists());
    assert!(!root.join("xim-ready").exists());

    std::fs::write(root.join("xim-ready"), "session=99 generation=100\n").unwrap();
    std::fs::write(root.join("xim-inbox"), b"other").unwrap();
    crate::finalize_xim_runtime(&root, session, generation, "host-stop");
    assert_eq!(
        std::fs::read_to_string(root.join("xim-ready")).unwrap().trim(),
        "session=99 generation=100"
    );
    assert!(root.join("xim-inbox").exists());
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn startup_cleanup_uses_temp_whitelist_not_glob() {
    assert!(crate::XIM_STARTUP_TEMP.contains(&"xim-ready"));
    assert!(crate::XIM_STARTUP_TEMP.contains(&"xim-inbox"));
    let history = [
        "xim-evidence.jsonl",
        "xim-server.log",
        "xim-session.log",
        "xim-focus.jsonl",
    ];
    let root = std::env::temp_dir().join(format!(
        "lunet-xim-startup-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let _ = std::fs::create_dir_all(&root);
    std::fs::write(root.join("xim-ready"), "session=1 generation=2\n").unwrap();
    for file in history {
        assert!(!crate::XIM_STARTUP_TEMP.contains(&file), "{file}");
        std::fs::write(root.join(file), file).unwrap();
    }
    std::fs::write(root.join("xim-inbox"), b"old").unwrap();
    crate::cleanup_stale_xim(&root);
    assert!(!root.join("xim-ready").exists());
    assert!(!root.join("xim-inbox").exists());
    for file in history {
        assert_eq!(std::fs::read_to_string(root.join(file)).unwrap(), file);
    }
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn commit_queue_busy_and_stop_cancels_pending() {
    let mut queue = crate::CommitQueue::default();
    for i in 0..crate::XIM_COMMIT_QUEUE_MAX {
        assert_eq!(queue.enqueue(format!("t{i}")), Ok(i == 0));
    }
    assert_eq!(queue.enqueue("overflow".into()), Err("xim busy"));
    assert_eq!(queue.take_next().as_deref(), Some("t0"));
    assert_eq!(queue.enqueue("during".into()), Ok(false));
    queue.cancel();
    assert_eq!(queue.take_next(), None);
    assert_eq!(queue.enqueue("late".into()), Ok(true));
    queue.cancel();
    assert_eq!(queue.take_next(), None);
}

#[test]
fn commit_arriving_during_delivery_keeps_the_same_pump() {
    let mut queue = crate::CommitQueue::default();
    assert_eq!(queue.enqueue("first".into()), Ok(true));
    assert_eq!(queue.take_next().as_deref(), Some("first"));
    assert_eq!(queue.enqueue("second".into()), Ok(false));
    assert_eq!(queue.take_next().as_deref(), Some("second"));
    assert_eq!(queue.take_next(), None);
    assert_eq!(queue.enqueue("restart".into()), Ok(true));
}

#[test]
fn old_focus_events_are_rejected_for_new_identity() {
    let old = crate::FocusHostEvent {
        session: 1,
        generation: 2,
        seq: 9,
        event: "focused".into(),
        im: 1,
        ic: 1,
    };
    assert!(!crate::focus_event_is_current(&old, 3, 4, 0));
    let current = crate::FocusHostEvent {
        session: 3,
        generation: 4,
        seq: 1,
        event: "focused".into(),
        im: 1,
        ic: 1,
    };
    assert!(crate::focus_event_is_current(&current, 3, 4, 0));
    assert!(!crate::focus_event_is_current(&current, 3, 4, 1));
}

#[test]
fn session_is_reusable_requires_running_worker() {
    assert!(crate::session_is_reusable(true, false));
    assert!(!crate::session_is_reusable(true, true));
    assert!(!crate::session_is_reusable(false, false));
}

#[test]
fn close_handshake_writes_closed_without_dropping_quit_or_evidence() {
    let root = std::env::temp_dir().join(format!(
        "lunet-xim-handshake-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let _ = std::fs::create_dir_all(&root);
    let session = 8u64;
    let generation = 9u64;
    std::fs::write(root.join("xim-ready"), format!("session={session} generation={generation}\n")).unwrap();
    std::fs::write(root.join("xim-evidence.jsonl"), "keep\n").unwrap();
    std::fs::write(root.join("x11-quit"), b"quit\n").unwrap();
    assert!(crate::xim_ready_matches(&root, session, generation));
    crate::close_xim_handshake(&root, session, generation, "worker-exit");
    assert!(!crate::xim_ready_matches(&root, session, generation));
    let closed = std::fs::read_to_string(root.join("xim-closed")).unwrap();
    assert!(crate::closed_matches_session(&closed, session, generation));
    assert!(closed.contains("writer=worker-exit"));
    assert!(root.join("x11-quit").exists());
    assert_eq!(std::fs::read_to_string(root.join("xim-evidence.jsonl")).unwrap(), "keep\n");
    let _ = std::fs::remove_dir_all(&root);
}


#[test]
fn non_quit_enosys_from_read_event_is_real_error() {
    use crate::transport_status::{
        TransportFailure, format_simple_failure, format_transport_failure,
    };
    let display = "Function not implemented (os error 38)";
    assert!(format_simple_failure("filter", display).starts_with("status=error "));
    let line = format_transport_failure(&TransportFailure {
        stage: "read-event".into(),
        variant: "IoError".into(),
        display: display.into(),
        debug: "IoError(Os { code: 38, kind: Uncategorized, message: \"Function not implemented\" })"
            .into(),
        source_chain: "ConnectionError::IoError -> std::io::Error kind=Uncategorized raw_os=Some(38)"
            .into(),
        raw_os: Some(38),
        kind: Some(std::io::ErrorKind::Unsupported),
        syscall: "read".into(),
        fd_note: "fd=3 flags=0x802 (O_RDWR|O_NONBLOCK)".into(),
    });
    assert!(line.starts_with("status=error"), "{line}");
    assert!(line.contains("stage=read-event"), "{line}");
    assert!(line.contains("syscall=read"), "{line}");
    assert!(line.contains("variant=IoError"), "{line}");
    assert!(line.contains("raw_os=38"), "{line}");
    assert!(line.contains("os error 38"), "{line}");
    assert!(!line.contains("status=disconnect"), "{line}");
    assert!(!line.contains("status=closed"), "{line}");
    assert!(!line.contains("reason=explicit-quit"), "{line}");
}

#[test]
fn explicit_quit_closed_status_is_not_an_enosys_mask() {
    use crate::transport_status::{explicit_quit_closed_status, explicit_quit_source};
    assert_eq!(explicit_quit_source(true, false), Some("command"));
    assert_eq!(explicit_quit_source(true, true), Some("command"));
    assert_eq!(explicit_quit_source(false, true), Some("file"));
    assert_eq!(explicit_quit_source(false, false), None);
    let line = explicit_quit_closed_status(
        "file",
        "close=flush-ok transport=x11-flush-then-close fd=3 flags=0x802 (O_RDWR|O_NONBLOCK)",
    );
    assert!(line.contains("status=closed"), "{line}");
    assert!(line.contains("reason=explicit-quit"), "{line}");
    assert!(line.contains("source=file"), "{line}");
    assert!(!line.contains("os error 38"), "{line}");
}

#[test]
fn x11_server_closed_connection_is_disconnect_not_error() {
    use crate::transport_status::{format_transport_failure, TransportFailure};
    let line = format_transport_failure(&TransportFailure {
        stage: "read-event".into(),
        variant: "IoError".into(),
        display: "The X11 server closed the connection".into(),
        debug: "IoError(Error { kind: UnexpectedEof })".into(),
        source_chain: "ConnectionError::IoError -> std::io::Error kind=UnexpectedEof raw_os=None"
            .into(),
        raw_os: None,
        kind: Some(std::io::ErrorKind::UnexpectedEof),
        syscall: "read".into(),
        fd_note: "fd=3 flags=0x802 (O_RDWR|O_NONBLOCK)".into(),
    });
    assert!(line.starts_with("status=disconnect"), "{line}");
    assert!(line.contains("syscall=read"), "{line}");
}
