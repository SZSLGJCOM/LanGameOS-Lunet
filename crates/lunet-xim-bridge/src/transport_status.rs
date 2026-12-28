//! Shared XIM-client transport status strings.
//!
//! These helpers never consult a session quit flag. An explicit quit is handled
//! *before* `poll_for_event` and reported as `status=closed reason=explicit-quit`.
//! A leftover ENOSYS/unimplemented I/O error without that causal quit is always
//! `status=error`.

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TransportFailure {
    pub stage: String,
    pub variant: String,
    pub display: String,
    pub debug: String,
    pub source_chain: String,
    pub raw_os: Option<i32>,
    pub kind: Option<std::io::ErrorKind>,
    pub syscall: String,
    pub fd_note: String,
}

fn is_expected_disconnect(detail: &str) -> bool {
    let lower = detail.to_ascii_lowercase();
    lower.contains("broken pipe")
        || lower.contains("connection reset")
        || lower.contains("connection aborted")
        || lower.contains("connection closed")
        || lower.contains("closed the connection")
        || lower.contains("unexpected eof")
        || lower.contains("unexpectedeof")
        || lower.contains("os error 32")
        || lower.contains("os error 104")
        || lower.contains("os error 107")
}

pub fn explicit_quit_source(stop: bool, quit_file_present: bool) -> Option<&'static str> {
    if stop {
        Some("command")
    } else {
        quit_file_present.then_some("file")
    }
}

pub fn explicit_quit_closed_status(source: &str, close_note: &str) -> String {
    format!("status=closed reason=explicit-quit source={source} {close_note}")
}

pub fn format_transport_failure(fail: &TransportFailure) -> String {
    use std::io::ErrorKind;
    let status = match fail.kind {
        Some(
            ErrorKind::BrokenPipe
            | ErrorKind::ConnectionReset
            | ErrorKind::ConnectionAborted
            | ErrorKind::NotConnected
            | ErrorKind::UnexpectedEof,
        ) => "disconnect",
        _ => "error",
    };
    let raw = fail
        .raw_os
        .map(|code| code.to_string())
        .unwrap_or_else(|| "none".to_string());
    format!(
        "status={status} stage={} syscall={} variant={} kind={} raw_os={} detail={} debug={} source={} {}",
        fail.stage,
        fail.syscall,
        fail.variant,
        fail.kind
            .map_or_else(|| "n/a".into(), |kind| format!("{kind:?}")),
        raw,
        one_line(&fail.display),
        one_line(&fail.debug),
        one_line(&fail.source_chain),
        fail.fd_note
    )
}

pub fn format_simple_failure(stage: &str, detail: &str) -> String {
    if is_expected_disconnect(detail) {
        format!("status=disconnect stage={stage} detail={detail}")
    } else {
        format!("status=error stage={stage} detail={detail}")
    }
}

fn one_line(value: &str) -> String {
    value.replace('\n', "; ").replace('\r', "")
}
