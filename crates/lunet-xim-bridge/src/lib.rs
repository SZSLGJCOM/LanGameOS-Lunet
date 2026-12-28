//! Session-scoped XIM string bridge.
//!
//! Host-facing state enforces session identity, generation, and focused-IC
//! delivery. Wire bytes are the public XIM `Request::Commit` encoding from
//! the MIT `xim-parser` crate (https://crates.io/crates/xim-parser,
//! https://github.com/Riey/xim-rs). The optional `x11` feature talks real
//! XIM transport (`XIM_SERVERS`, `_XIM_XCONNECT`, open/createIC/focus/commit)
//! through MIT `xim` 0.5 + `x11rb`.
//!
//! Production logs include im/ic/byte counts/scalar counts/status/reject
//! reasons only. They must never include text or codepoints.

mod commit;
mod control;
#[cfg(any(test, all(unix, feature = "x11")))]
mod paint;
mod runtime;
mod session;
#[cfg(any(test, all(unix, feature = "x11")))]
mod transport_status;
mod ximecho_feedback;

pub use commit::{CommitRecord, DecodeError, decode_xim_commit, encode_xim_commit};
pub use control::{
    ControlError, ControlOp, ControlReply, ControlRequest, ControlStatus, FocusHostEvent,
    INBOX_NAME, MAX_TEXT_BYTES, OUTBOX_NAME, closed_matches_session,
    decode_request, encode_request, exchange, format_closed, format_focus_json, format_focus_line,
    identity_line_matches, parse_focus_json, take_command_file, take_command_file_read_unlink,
    take_request_file, write_command_file, write_reply_file,
};
pub use runtime::{
    CommitQueue, XIM_COMMIT_QUEUE_MAX, XIM_STARTUP_TEMP, cleanup_stale_xim, close_xim_handshake,
    file_identity_matches, finalize_xim_runtime, focus_event_is_current, other_session_owns_ready,
    session_is_reusable, write_xim_host_status, xim_ready_matches,
};
pub use ximecho_feedback::{FeedbackStats, LastDisplay, format_lines};

pub use session::{
    Capability, HostToken, IcId, ImId, RejectReason, SessionEvent, SessionId, XimSession,
    XimSessionConfig,
};

#[cfg(all(unix, feature = "x11"))]
pub mod x11;
