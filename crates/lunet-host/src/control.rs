//! Files that let a host without a console be managed from another `lunet-host` process.
//!
//! The host publishes its ready JSON and pairing text in its private state directory and
//! accepts console commands as request files under `control/`. Only accounts that can already
//! write that directory (the current user, SYSTEM and Administrators) can approve, reject or
//! stop the host, which is the same boundary that protects the trusted receiver list.

use std::{
    fs,
    path::{Path, PathBuf},
    thread,
    time::{Duration, Instant, SystemTime},
};

pub const READY_FILE: &str = "ready.json";
pub const PAIRING_FILE: &str = "pairing.txt";
pub const LOG_FILE: &str = "host.log";
/// Written instead of the ready file by a tray host whose startup failed and that keeps its
/// icon up; holds a `HostIssue`.
pub const FAILURE_FILE: &str = "failure.json";
/// Live warnings and encoder of a running host (`RuntimeFacts`), rewritten when they change.
pub const RUNTIME_FILE: &str = "runtime.json";
/// Live snapshot for the host window (`ui_snapshot.rs`).
pub const UI_SNAPSHOT_FILE: &str = "ui-snapshot.json";
/// Longest error summary a control log line carries, in characters, after redaction.
const MAX_LOGGED_ERROR_CHARS: usize = 160;
const CONTROL_DIRECTORY: &str = "control";
const REQUEST_EXTENSION: &str = "request";
const RESPONSE_EXTENSION: &str = "response";
/// Console commands are one short line.
const MAX_REQUEST_BYTES: u64 = 4 * 1024;
/// Hard cap on one reply; longer answers are paged (`clients page OFFSET`). A reply over the
/// cap is replaced by an error, so no request can make the host write more than this.
pub const MAX_RESPONSE_BYTES: usize = 64 * 1024;
/// Unread replies kept at once. With [`MAX_RESPONSE_BYTES`] this bounds `control/` to 4 MiB
/// of replies however many requests are posted and never collected.
const MAX_PENDING_RESPONSES: usize = 64;
/// A reply nobody collected within this time is abandoned: [`send`] waits far less.
const RESPONSE_TTL: Duration = Duration::from_secs(30);
const MAX_REQUESTS_PER_POLL: usize = 16;
const POLL_INTERVAL: Duration = Duration::from_millis(250);

fn control_directory(state_dir: &Path) -> PathBuf {
    state_dir.join(CONTROL_DIRECTORY)
}

/// Writes the files an operator reads when the host has no console. Called once the host
/// listens; failures are reported because the operator would otherwise have no pairing string.
pub fn publish(state_dir: &Path, ready: &serde_json::Value, pairing_text: Option<&str>) {
    let pairing = state_dir.join(PAIRING_FILE);
    let result = match pairing_text {
        Some(text) => crate::state_store::write_atomic(&pairing, text.as_bytes()),
        None => remove_if_present(&pairing),
    }
    .and_then(|()| {
        let bytes = serde_json::to_vec_pretty(ready).map_err(|error| error.to_string())?;
        crate::state_store::write_atomic(&state_dir.join(READY_FILE), &bytes)
    });
    if let Err(error) = result {
        eprintln!("lunet-host: cannot publish pairing information: {error}");
    }
}

/// Records why startup failed, for `lunet-host start` and `status`.
pub fn publish_failure(state_dir: &Path, failure: &crate::host_status::HostIssue) {
    let result = serde_json::to_vec_pretty(failure)
        .map_err(|error| error.to_string())
        .and_then(|bytes| crate::state_store::write_atomic(&state_dir.join(FAILURE_FILE), &bytes));
    if let Err(error) = result {
        eprintln!("lunet-host: cannot publish the startup failure: {error}");
    }
}

/// The failure a running tray host published, if any.
pub fn read_failure(state_dir: &Path) -> Option<crate::host_status::HostIssue> {
    let bytes = fs::read(state_dir.join(FAILURE_FILE)).ok()?;
    serde_json::from_slice(&bytes).ok()
}

/// Publishes the host's live warnings and encoder for `lunet-host status`.
pub fn publish_runtime(state_dir: &Path, facts: &crate::host_status::RuntimeFacts) {
    let result = serde_json::to_vec_pretty(facts)
        .map_err(|error| error.to_string())
        .and_then(|bytes| crate::state_store::write_atomic(&state_dir.join(RUNTIME_FILE), &bytes));
    if let Err(error) = result {
        eprintln!("lunet-host: cannot publish the runtime status: {error}");
    }
}

/// The live facts a running host published, if any.
pub fn read_runtime(state_dir: &Path) -> Option<crate::host_status::RuntimeFacts> {
    let path = state_dir.join(RUNTIME_FILE);
    crate::state_store::reject_link(&path).ok()?;
    let bytes = fs::read(path).ok()?;
    serde_json::from_slice(&bytes).ok()
}

/// Removes the published files and stale control messages; identity and trust are untouched.
pub fn unpublish(state_dir: &Path) {
    for path in [
        state_dir.join(READY_FILE),
        state_dir.join(PAIRING_FILE),
        state_dir.join(FAILURE_FILE),
        state_dir.join(RUNTIME_FILE),
        state_dir.join(UI_SNAPSHOT_FILE),
    ] {
        if let Err(error) = remove_if_present(&path) {
            eprintln!("lunet-host: {error}");
        }
    }
    if let Err(error) = clear_messages(state_dir) {
        eprintln!("lunet-host: {error}");
    }
}

/// The window only writes to a private channel created by the host. Prepare it under
/// the state lock, before either a ready or failed host can receive its first request.
pub fn prepare(state_dir: &Path) -> Result<(), String> {
    crate::state_store::private_directory(&control_directory(state_dir))?;
    clear_messages(state_dir)
}

/// Deletes request/response files left by an earlier host or a timed-out command.
fn clear_messages(state_dir: &Path) -> Result<(), String> {
    let directory = control_directory(state_dir);
    crate::state_store::reject_link(&directory)?;
    let entries = match fs::read_dir(&directory) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(format!("{}: {error}", directory.display())),
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if is_message(&path, REQUEST_EXTENSION) || is_message(&path, RESPONSE_EXTENSION) {
            remove_if_present(&path)?;
        }
    }
    Ok(())
}

fn is_message(path: &Path, extension: &str) -> bool {
    path.extension().is_some_and(|value| value == extension)
}

fn remove_if_present(path: &Path) -> Result<(), String> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(format!("{}: {error}", path.display())),
    }
}

fn read_message(path: &Path, limit: u64) -> Result<String, String> {
    crate::state_store::reject_link(path)?;
    let length = fs::metadata(path)
        .map_err(|error| format!("{}: {error}", path.display()))?
        .len();
    if length > limit {
        return Err(format!("{}: control message is too large", path.display()));
    }
    fs::read_to_string(path).map_err(|error| format!("{}: {error}", path.display()))
}

/// Takes pending requests, deleting each one; returns `(request id, command)`.
pub fn take_requests(state_dir: &Path) -> Vec<(String, String)> {
    let Ok(entries) = fs::read_dir(control_directory(state_dir)) else {
        return Vec::new();
    };
    let mut requests = Vec::new();
    for entry in entries.flatten() {
        if requests.len() == MAX_REQUESTS_PER_POLL {
            break;
        }
        let path = entry.path();
        let Some(id) = path
            .file_stem()
            .and_then(|stem| stem.to_str())
            .filter(|_| is_message(&path, REQUEST_EXTENSION))
            .map(str::to_owned)
        else {
            continue;
        };
        let message = read_message(&path, MAX_REQUEST_BYTES);
        if let Err(error) = remove_if_present(&path) {
            eprintln!("lunet-host: {error}");
            continue;
        }
        match message {
            Ok(command) => requests.push((id, command.trim().to_owned())),
            Err(error) => eprintln!("lunet-host: ignored control request: {error}"),
        }
    }
    requests
}

/// The reply that replaces one over [`MAX_RESPONSE_BYTES`] (status line, then the message).
pub const OVERSIZED_REPLY: &str =
    "error\nlunet-host: 回复超过 64 KiB 上限，没有发送；设备列表请分页读取（clients page 0）";

/// Writes the reply for request `id`, never more than [`MAX_RESPONSE_BYTES`] and never more
/// than [`MAX_PENDING_RESPONSES`] unread replies.
pub fn respond(state_dir: &Path, id: &str, text: &str) {
    let directory = control_directory(state_dir);
    let pending = prune_responses(&directory, SystemTime::now());
    if pending >= MAX_PENDING_RESPONSES {
        eprintln!(
            "lunet-host: control reply dropped: {pending} replies are waiting to be collected"
        );
        return;
    }
    let text = if text.len() > MAX_RESPONSE_BYTES {
        eprintln!(
            "lunet-host: control reply of {} bytes replaced by an error",
            text.len()
        );
        OVERSIZED_REPLY
    } else {
        text
    };
    let path = directory.join(format!("{id}.{RESPONSE_EXTENSION}"));
    if let Err(error) = crate::state_store::write_atomic(&path, text.as_bytes()) {
        eprintln!("lunet-host: cannot answer control request: {error}");
    }
}

/// Deletes replies older than [`RESPONSE_TTL`]; returns how many remain.
fn prune_responses(directory: &Path, now: SystemTime) -> usize {
    let Ok(entries) = fs::read_dir(directory) else {
        return 0;
    };
    let mut remaining = 0;
    for entry in entries.flatten() {
        let path = entry.path();
        if !is_message(&path, RESPONSE_EXTENSION) {
            continue;
        }
        let expired = entry
            .metadata()
            .and_then(|metadata| metadata.modified())
            .is_ok_and(|modified| {
                now.duration_since(modified)
                    .is_ok_and(|age| age >= RESPONSE_TTL)
            });
        if expired && remove_if_present(&path).is_ok() {
            continue;
        }
        remaining += 1;
    }
    remaining
}

/// Queues a console command without waiting; returns the request file to withdraw it.
pub fn post(state_dir: &Path, command: &str) -> Result<PathBuf, String> {
    let id = uuid::Uuid::new_v4().to_string();
    let request = control_directory(state_dir).join(format!("{id}.{REQUEST_EXTENSION}"));
    crate::state_store::write_atomic(&request, command.as_bytes())?;
    Ok(request)
}

/// Withdraws a posted request the host has not taken yet.
pub fn withdraw(request: &Path) -> Result<(), String> {
    remove_if_present(request)
}

/// Runs a console command in the host that owns `state_dir` and returns its reply.
pub fn send(state_dir: &Path, command: &str, timeout: Duration) -> Result<String, String> {
    let request = post(state_dir, command)?;
    let response = request.with_extension(RESPONSE_EXTENSION);
    let deadline = Instant::now() + timeout;
    loop {
        if response.exists() {
            let reply = read_message(&response, MAX_RESPONSE_BYTES as u64);
            remove_if_present(&response)?;
            return reply;
        }
        if Instant::now() >= deadline {
            // The host may still pick the request up later; withdraw it if it has not.
            remove_if_present(&request)?;
            return Err(format!(
                "主机 {} 秒内没有响应（可查看 {}）",
                timeout.as_secs(),
                state_dir.join(LOG_FILE).display()
            ));
        }
        thread::sleep(POLL_INTERVAL);
    }
}

/// The name a control request is logged under: its first word (`clients page` for pages),
/// never its arguments, which may hold confirmation codes. Anything else is `<unknown>`.
fn command_name(command: &str) -> &str {
    let mut words = command.split_whitespace();
    let first = words.next().unwrap_or_default();
    let plain = !first.is_empty()
        && first.len() <= 24
        && first
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte == b'-');
    match (plain, first, words.next()) {
        (false, ..) => "<unknown>",
        (true, "clients", Some("page")) => "clients page",
        (true, "approve-request", _) => "approve-request",
        (true, "reject-request", _) => "reject-request",
        (true, first, _) => first,
    }
}

/// The one `host.log` line for a handled request: command name, outcome, reply size and time.
/// Reply bodies (client pages, stats snapshots) are never logged; an error keeps a short,
/// redacted summary of its first line.
pub fn reply_log_line(command: &str, reply: &str, elapsed: Duration) -> String {
    let (status, message) = reply.split_once('\n').unwrap_or((reply, ""));
    let head = format!(
        "lunet-host: control {}: {}, {} bytes, {} ms",
        command_name(command),
        match status {
            "ok" => "ok",
            "error" => "error",
            _ => "reply",
        },
        reply.len(),
        elapsed.as_millis()
    );
    if status != "error" {
        return head;
    }
    let first = message
        .lines()
        .find(|line| !line.trim().is_empty())
        .unwrap_or_default();
    let first = first.trim().trim_start_matches("lunet-host: ");
    let redacted = crate::log_tail::redact(first);
    let mut summary: String = redacted.chars().take(MAX_LOGGED_ERROR_CHARS).collect();
    if summary.len() < redacted.len() {
        summary.push('…');
    }
    format!("{head}: {summary}")
}

/// Polls `state_dir` for requests until `running` returns false.
pub fn serve_requests(
    state_dir: PathBuf,
    running: impl Fn() -> bool,
    mut handle: impl FnMut(&str) -> String,
) {
    while running() {
        for (id, command) in take_requests(&state_dir) {
            let started = Instant::now();
            let reply = handle(&command);
            eprintln!("{}", reply_log_line(&command, &reply, started.elapsed()));
            respond(&state_dir, &id, &reply);
        }
        thread::sleep(POLL_INTERVAL);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };

    fn temporary_state() -> PathBuf {
        std::env::temp_dir().join(format!("lunet-control-{}", uuid::Uuid::new_v4()))
    }

    #[test]
    fn first_window_request_needs_no_prior_cli_command() {
        let state = temporary_state();
        let owner = crate::state_store::lock(&state).unwrap();
        prepare(&state).unwrap();
        let request = control_directory(&state).join("window.request");
        fs::write(&request, b"settings get").unwrap();
        publish(&state, &serde_json::json!({}), None);
        assert_eq!(fs::read(&request).unwrap(), b"settings get");
        prepare(&state).unwrap();
        assert!(!request.exists(), "previous host's messages must not be replayed");
        drop(owner);
        fs::remove_dir_all(state).unwrap();
    }

    #[test]
    fn request_reaches_the_host_and_reply_returns_once() {
        let state = temporary_state();
        crate::state_store::private_directory(&state).unwrap();
        let running = Arc::new(AtomicBool::new(true));
        let host = {
            let (state, running) = (state.clone(), running.clone());
            thread::spawn(move || {
                serve_requests(
                    state,
                    || running.load(Ordering::SeqCst),
                    |command| format!("handled {command}"),
                )
            })
        };
        let reply = send(&state, "approve 0123", Duration::from_secs(10)).unwrap();
        assert_eq!(reply, "handled approve 0123");
        running.store(false, Ordering::SeqCst);
        host.join().unwrap();
        assert_eq!(fs::read_dir(control_directory(&state)).unwrap().count(), 0);
        fs::remove_dir_all(state).unwrap();
    }

    #[test]
    fn unanswered_request_times_out_and_is_withdrawn() {
        let state = temporary_state();
        assert!(send(&state, "quit", Duration::from_millis(300)).is_err());
        assert!(take_requests(&state).is_empty());
        fs::remove_dir_all(state).unwrap();
    }

    #[test]
    fn replies_are_capped_and_large_ones_still_arrive() {
        let state = temporary_state();
        crate::state_store::private_directory(&state).unwrap();
        let directory = control_directory(&state);
        // Larger than the old 4 KiB message limit, within the reply cap: delivered whole.
        let large = format!("ok\n{}", "x".repeat(MAX_RESPONSE_BYTES - 3));
        respond(&state, "large", &large);
        let path = directory.join("large.response");
        assert_eq!(
            read_message(&path, MAX_RESPONSE_BYTES as u64).unwrap(),
            large
        );
        fs::remove_file(&path).unwrap();
        // One byte over: replaced by the error, nothing large is written.
        respond(&state, "huge", &format!("{large}y"));
        let path = directory.join("huge.response");
        assert_eq!(fs::read_to_string(&path).unwrap(), OVERSIZED_REPLY);
        fs::remove_file(&path).unwrap();
        // Requests keep their small limit.
        crate::state_store::write_atomic(
            &directory.join("big.request"),
            "approve ".repeat(1_000).as_bytes(),
        )
        .unwrap();
        assert!(
            take_requests(&state).is_empty(),
            "oversized request ignored"
        );
        assert_eq!(fs::read_dir(&directory).unwrap().count(), 0, "and removed");
        fs::remove_dir_all(state).unwrap();
    }

    #[test]
    fn uncollected_replies_are_bounded_and_expire() {
        let state = temporary_state();
        crate::state_store::private_directory(&state).unwrap();
        let directory = control_directory(&state);
        for index in 0..MAX_PENDING_RESPONSES + 10 {
            respond(&state, &format!("flood-{index}"), "ok\nreply");
        }
        assert_eq!(
            fs::read_dir(&directory).unwrap().count(),
            MAX_PENDING_RESPONSES,
            "replies beyond the cap are dropped"
        );
        // Once they are older than the TTL they are abandoned and new replies fit again.
        let later = SystemTime::now() + RESPONSE_TTL + Duration::from_secs(1);
        assert_eq!(prune_responses(&directory, later), 0);
        respond(&state, "fresh", "ok\nreply");
        assert_eq!(fs::read_dir(&directory).unwrap().count(), 1);
        fs::remove_dir_all(state).unwrap();
    }

    #[test]
    fn unpublish_keeps_identity_and_trust_files() {
        let state = temporary_state();
        crate::state_store::private_directory(&state).unwrap();
        for kept in ["host-identity.dpapi", "trusted-clients.json", LOG_FILE] {
            fs::write(state.join(kept), b"kept").unwrap();
        }
        publish(
            &state,
            &serde_json::json!({"pairingUri": "lunet://pair?x"}),
            Some("pairing"),
        );
        assert_eq!(fs::read(state.join(PAIRING_FILE)).unwrap(), b"pairing");
        assert!(state.join(READY_FILE).exists());
        crate::state_store::write_atomic(&control_directory(&state).join("stale.request"), b"quit")
            .unwrap();
        publish_runtime(&state, &crate::host_status::RuntimeFacts::default());
        assert_eq!(read_runtime(&state), Some(Default::default()));
        unpublish(&state);
        assert!(!state.join(READY_FILE).exists());
        assert!(!state.join(RUNTIME_FILE).exists());
        assert!(!state.join(PAIRING_FILE).exists());
        assert!(take_requests(&state).is_empty());
        for kept in ["host-identity.dpapi", "trusted-clients.json", LOG_FILE] {
            assert_eq!(fs::read(state.join(kept)).unwrap(), b"kept");
        }
        fs::remove_dir_all(state).unwrap();
    }

    const CODE: &str = "0123456789abcdef0123456789abcdef";

    #[test]
    fn log_lines_carry_name_size_and_time_but_never_reply_bodies() {
        let page = format!(
            "ok\n{{\"clients\":[{{\"name\":\"Secret Phone\",\"fingerprint\":\"sha256:{}\"}}]}}",
            "a".repeat(64)
        );
        let line = reply_log_line("clients page 0", &page, Duration::from_millis(7));
        assert_eq!(
            line,
            format!(
                "lunet-host: control clients page: ok, {} bytes, 7 ms",
                page.len()
            )
        );
        assert!(!line.contains("Secret Phone"));
        let stats = "ok\n{\"version\":2,\"sessions\":[]}";
        assert!(!reply_log_line("stats", stats, Duration::ZERO).contains("sessions"));
        // Arguments (confirmation codes) never reach the log, only the command name.
        let approve = reply_log_line(
            &format!("approve {CODE}"),
            "ok\nlunet-host: approved 1 pending pairing(s)",
            Duration::from_millis(1),
        );
        assert!(
            approve.starts_with("lunet-host: control approve: ok,"),
            "{approve}"
        );
        assert!(!approve.contains(CODE));
        assert_eq!(
            command_name("Robert'); DROP TABLE"),
            "<unknown>",
            "not a command word"
        );
        assert_eq!(command_name(""), "<unknown>");
        assert_eq!(command_name("handled x"), "handled");
    }

    #[test]
    fn error_summaries_are_redacted_and_bounded() {
        let line = reply_log_line(
            "reject x",
            &format!("error\nlunet-host: no request with code {CODE}\nsecond line"),
            Duration::from_millis(3),
        );
        assert_eq!(
            line,
            "lunet-host: control reject: error, 83 bytes, 3 ms: no request with code <已隐藏核验码>"
        );
        let secret = reply_log_line("stats", "error\nauthorization_token=abc", Duration::ZERO);
        assert!(secret.ends_with(": <已隐藏：该行可能含有凭据>"), "{secret}");
        assert!(!secret.contains("abc"));
        let long = format!("error\n{}", "长".repeat(1000));
        let line = reply_log_line("keyframe", &long, Duration::ZERO);
        assert!(line.ends_with('…'));
        assert!(line.chars().count() < 260, "{}", line.chars().count());
    }

    /// A served request leaves one bounded line per reply, however large the reply.
    #[test]
    fn serving_a_large_reply_logs_only_its_size() {
        let body = "x".repeat(40 * 1024);
        let reply = format!("ok\n{body}");
        let line = reply_log_line("clients page 0", &reply, Duration::from_millis(2));
        assert!(line.len() < 100, "{line}");
        assert!(line.contains(&format!("{} bytes", reply.len())));
    }
}
