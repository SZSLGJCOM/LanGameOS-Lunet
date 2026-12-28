//! Automatic single-shot fallback from `NativeDirect` (`liblunet-vfs.so`) to `PRoot`
//! when an unintercepted Android `untrusted_app` seccomp syscall terminates the guest
//! with `SIGSYS` (`exit_code=159` / `signal=31`) before the first frame is presented.

#![forbid(unsafe_code)]

use crate::native_guest::GuestRuntimeMode;

/// True when the guest exit status or stderr tail indicates an Android seccomp `SIGSYS` kill.
pub fn is_sigsys_exit(exit_code: Option<i32>, signal: Option<i32>, stderr_tail: &str) -> bool {
    if exit_code == Some(159) || signal == Some(31) {
        return true;
    }
    let lower = stderr_tail.to_ascii_lowercase();
    lower.contains("sigsys")
        || lower.contains("bad system call")
        || lower.contains("signal=31")
        || lower.contains("exit_code=159")
}

/// True only when a `NativeDirect` guest crashed with `SIGSYS` on its initial attempt before
/// presenting any frame — guaranteeing at most one automatic PRoot retry per session.
pub fn should_fallback_to_proot(
    mode: GuestRuntimeMode,
    exit_code: Option<i32>,
    signal: Option<i32>,
    presented_frames: u64,
    attempt: u8,
    stderr_tail: &str,
) -> bool {
    mode == GuestRuntimeMode::NativeDirect
        && attempt == 0
        && presented_frames == 0
        && is_sigsys_exit(exit_code, signal, stderr_tail)
}

/// Format a bounded diagnostic marker saved to `guest/run/native-sigsys-fallback.log`.
pub fn format_fallback_marker(
    exit_code: Option<i32>,
    signal: Option<i32>,
    stderr_tail: &str,
) -> String {
    let tail_lines: Vec<&str> = stderr_tail
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .rev()
        .take(6)
        .collect();
    let tail = tail_lines.into_iter().rev().collect::<Vec<_>>().join("\n");
    format!(
        "native_direct_sigsys_fallback exit_code={exit_code:?} signal={signal:?} action=retrying_proot\n{tail}\n"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_sigsys_by_exit_code_signal_or_stderr() {
        assert!(is_sigsys_exit(Some(159), None, ""));
        assert!(is_sigsys_exit(None, Some(31), ""));
        assert!(is_sigsys_exit(None, None, "Bad system call (core dumped)"));
        assert!(is_sigsys_exit(Some(1), None, "liblunet-vfs: SIGSYS nr=435"));
        assert!(!is_sigsys_exit(Some(139), Some(11), "Segmentation fault"));
        assert!(!is_sigsys_exit(Some(0), None, ""));
    }

    #[test]
    fn fallback_fires_once_only_for_native_direct_before_first_frame() {
        assert!(should_fallback_to_proot(
            GuestRuntimeMode::NativeDirect,
            Some(159),
            None,
            0,
            0,
            ""
        ));
        assert!(!should_fallback_to_proot(
            GuestRuntimeMode::NativeDirect,
            Some(159),
            None,
            0,
            1,
            ""
        ));
        assert!(!should_fallback_to_proot(
            GuestRuntimeMode::NativeDirect,
            Some(159),
            None,
            5,
            0,
            ""
        ));
        assert!(!should_fallback_to_proot(
            GuestRuntimeMode::Proot,
            Some(159),
            None,
            0,
            0,
            ""
        ));
        assert!(!should_fallback_to_proot(
            GuestRuntimeMode::NativeDirect,
            Some(139),
            Some(11),
            0,
            0,
            "SIGSEGV"
        ));
    }

    #[test]
    fn marker_keeps_bounded_recent_stderr_lines() {
        let marker = format_fallback_marker(Some(159), Some(31), "line1\nline2\nSIGSYS nr=440\n");
        assert!(marker.contains("native_direct_sigsys_fallback"));
        assert!(marker.contains("exit_code=Some(159)"));
        assert!(marker.contains("SIGSYS nr=440"));
    }
}
