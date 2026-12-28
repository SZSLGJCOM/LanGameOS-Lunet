use std::collections::VecDeque;
use std::path::Path;

use crate::control::{
    closed_matches_session, format_closed, identity_line_matches, FocusHostEvent, INBOX_NAME, OUTBOX_NAME,
};

/// Serial commit cap used by the host pump. Extra commits are reported busy.
pub const XIM_COMMIT_QUEUE_MAX: usize = 8;

/// Exact mailbox/FIFO names dropped at session start or host finalize.
/// Evidence, logs, focus history, host-status, and closed records are not listed.
pub const XIM_STARTUP_TEMP: &[&str] = &[
    "xim-ready",
    "xim-client-ready",
    INBOX_NAME,
    OUTBOX_NAME,
    "xim-tick",
    "xim-focus-event",
    "xim-client-cmd",
    "x11-quit",
];

pub fn file_identity_matches(path: &Path, session: u64, generation: u64) -> bool {
    std::fs::read_to_string(path)
        .ok()
        .is_some_and(|text| identity_line_matches(&text, session, generation))
}

pub fn other_session_owns_ready(runtime: &Path, session: u64, generation: u64) -> bool {
    match std::fs::read_to_string(runtime.join("xim-ready")) {
        Ok(text) if !text.trim().is_empty() => !identity_line_matches(&text, session, generation),
        _ => false,
    }
}

pub fn xim_ready_matches(runtime: &Path, session: u64, generation: u64) -> bool {
    if let Ok(closed) = std::fs::read_to_string(runtime.join("xim-closed"))
        && closed_matches_session(&closed, session, generation)
    {
        return false;
    }
    let Ok(text) = std::fs::read_to_string(runtime.join("xim-ready")) else {
        return false;
    };
    identity_line_matches(&text, session, generation)
}

pub fn write_xim_host_status(runtime: &Path, status: &str, reason: &str) {
    let _ = std::fs::write(
        runtime.join("xim-host-status"),
        format!("status={status} reason={reason}\n"),
    );
}

/// A published handle is reusable only while its worker thread is still running.
/// Ready files are the XIM handshake, not liveness.
pub fn session_is_reusable(handle_nonzero: bool, worker_finished: bool) -> bool {
    handle_nonzero && !worker_finished
}

/// Invalidate this session's handshake and write closed without touching mailboxes
/// such as `x11-quit` (the worker may still need that file to exit).
pub fn close_xim_handshake(runtime: &Path, session: u64, generation: u64, writer: &str) {
    if other_session_owns_ready(runtime, session, generation) {
        return;
    }
    for name in ["xim-ready", "xim-client-ready"] {
        let path = runtime.join(name);
        if file_identity_matches(&path, session, generation) {
            let _ = std::fs::remove_file(&path);
        }
    }
    let _ = std::fs::write(runtime.join("xim-closed"), format_closed(writer, session, generation));
}

/// Remove this session's control files only. Never delete another session's ready
/// or any evidence/log/history file.
pub fn finalize_xim_runtime(runtime: &Path, session: u64, generation: u64, writer: &str) {
    close_xim_handshake(runtime, session, generation, writer);
    // A new owner may have published readiness while the old handshake closed.
    if other_session_owns_ready(runtime, session, generation) {
        return;
    }
    for &name in XIM_STARTUP_TEMP {
        if !matches!(name, "xim-ready" | "xim-client-ready") {
            let _ = std::fs::remove_file(runtime.join(name));
        }
    }
}

/// Startup whitelist: drop leftover mailboxes, keep evidence and logs.
pub fn cleanup_stale_xim(runtime: &Path) {
    for name in XIM_STARTUP_TEMP {
        let _ = std::fs::remove_file(runtime.join(name));
    }
}

/// The session holds one lock across queue updates and pump ownership.
/// Producers start a pump only on the idle-to-active transition.
#[derive(Default)]
pub struct CommitQueue {
    pending: VecDeque<String>,
    running: bool,
}

impl CommitQueue {
    /// Returns whether the caller must start the receiver.
    pub fn enqueue(&mut self, text: String) -> Result<bool, &'static str> {
        if self.pending.len() >= XIM_COMMIT_QUEUE_MAX {
            return Err("xim busy");
        }
        self.pending.push_back(text);
        Ok(!std::mem::replace(&mut self.running, true))
    }

    pub fn take_next(&mut self) -> Option<String> {
        let next = self.pending.pop_front();
        if next.is_none() {
            self.running = false;
        }
        next
    }

    pub fn cancel(&mut self) {
        self.pending.clear();
        self.running = false;
    }
}

pub fn focus_event_is_current(
    event: &FocusHostEvent,
    session: u64,
    generation: u64,
    last_seq: u64,
) -> bool {
    event.session == session && event.generation == generation && event.seq > last_seq
}
