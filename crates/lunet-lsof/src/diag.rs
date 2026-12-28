//! When `lunet-lsof` prints its `lsof-diag` lines. Steam runs `lsof` again and again; the full
//! diagnostics (open probes, table hits, summary) are printed once per session and after that
//! only when they change. The record of the last print lives in [`DIAG_STATE_FILE`], which the
//! guest launcher (`lunet-steam`) removes at session start. Exit codes and stdout records are
//! never affected; only stderr diagnostics are gated.

use std::io::{self, Write};
use std::path::Path;

/// Env override: `always`/`1` prints on every call (old behaviour), `off`/`0` never prints,
/// anything else (or unset) prints once and then on change.
pub const DIAG_ENV: &str = "LUNET_LSOF_DIAG";
/// Guest file with the signature of the last printed diagnostics.
pub const DIAG_STATE_FILE: &str = "/run/lunet/lsof-diag.state";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiagMode {
    Always,
    OnChange,
    Off,
}

impl DiagMode {
    pub fn from_env(value: Option<&str>) -> Self {
        match value.map(str::trim) {
            Some("always" | "1") => Self::Always,
            Some("off" | "0") => Self::Off,
            _ => Self::OnChange,
        }
    }

    /// Whether the (syscall-heavy) open probes run: always in [`DiagMode::Always`], once per
    /// session (no state yet) in [`DiagMode::OnChange`], never in [`DiagMode::Off`].
    pub fn probe(self, previous: Option<&str>) -> bool {
        match self {
            Self::Always => true,
            Self::OnChange => previous.is_none(),
            Self::Off => false,
        }
    }

    pub fn should_emit(self, previous: Option<&str>, signature: &str) -> bool {
        match self {
            Self::Always => true,
            Self::OnChange => previous != Some(signature),
            Self::Off => false,
        }
    }
}

/// Per-call values left out of the signature: pids, timings and the number of fds scanned
/// change on every call without anything being different (the remote ends of table hits are
/// left out with the table-hit lines).
const VOLATILE_KEYS: &[&str] = &["self_pid", "elapsed_ms", "readlink_proc_self", "fd_scan"];
/// Keys whose digits are pids: masked, the rest of the value is kept.
const PID_KEYS: &[&str] = &["path", "fd_deny_sample"];

/// `steam:8984,steamwebhelper:9001,steamwebhelper:9002,` -> `steam,steamwebhelper`: which
/// processes were visible, not how many or in which order.
fn visible_comms(value: &str) -> String {
    let mut comms: Vec<&str> = value
        .split(',')
        .filter(|e| !e.is_empty())
        .map(|e| e.split(':').next().unwrap_or(e))
        .collect();
    comms.sort_unstable();
    comms.dedup();
    comms.join(",")
}

fn mask_digits(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut in_digits = false;
    for c in value.chars() {
        if c.is_ascii_digit() {
            if !in_digits {
                out.push('N');
            }
            in_digits = true;
        } else {
            out.push(c);
            in_digits = false;
        }
    }
    out
}

fn normalize_line(line: &str) -> String {
    line.split(' ')
        .filter_map(|token| match token.split_once('=') {
            Some((key, _)) if VOLATILE_KEYS.contains(&key) => None,
            Some(("pids_visible", value)) => Some(format!("pids_visible={}", visible_comms(value))),
            // Denied fd dirs come and go with short-lived processes; only none vs some counts.
            Some(("fd_eacces", value)) => Some(format!(
                "fd_eacces={}",
                if value == "0" { "0" } else { "some" }
            )),
            Some((key, value)) if PID_KEYS.contains(&key) => {
                Some(format!("{key}={}", mask_digits(value)))
            }
            _ => Some(mask_digits_if_pid_like(token)),
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Bare tokens after `fd_deny_sample=` (e.g. `fd=12`) carry pid/fd numbers too.
fn mask_digits_if_pid_like(token: &str) -> String {
    match token.split_once('=') {
        Some((key @ ("pid" | "fd"), value)) => format!("{key}={}", mask_digits(value)),
        _ => token.to_owned(),
    }
}

/// Signature of one call's diagnostics: table-hit detail lines are left out (their remote
/// ports change per call; their count is in the summary), the open probes are kept only when
/// they ran, per-call values are dropped or masked.
pub fn signature(lines: &[String]) -> String {
    lines
        .iter()
        .filter(|l| !l.starts_with("lsof-diag table_hit ") && !l.starts_with("lsof-diag open_probe "))
        .map(|l| normalize_line(l))
        .collect::<Vec<_>>()
        .join("\n")
}

pub fn read_state(path: &Path) -> Option<String> {
    std::fs::read_to_string(path).ok()
}

/// Temp file + rename so a concurrent `lsof` never reads half a state.
pub fn write_state(path: &Path, signature: &str) -> io::Result<()> {
    let tmp = path.with_extension(format!("tmp.{}", std::process::id()));
    std::fs::write(&tmp, signature)?;
    std::fs::rename(&tmp, path).inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })
}

/// Prints `lines` to `out` and records the signature when `mode` says so. Returns whether it
/// printed. A failed state write is ignored: the next call then prints again (old behaviour).
pub fn flush(mode: DiagMode, state: &Path, previous: Option<&str>, lines: &[String], out: &mut dyn Write) -> bool {
    let sig = signature(lines);
    if !mode.should_emit(previous, &sig) {
        return false;
    }
    for line in lines {
        let _ = writeln!(out, "{line}");
    }
    if mode == DiagMode::OnChange {
        let _ = write_state(state, &sig);
    }
    true
}