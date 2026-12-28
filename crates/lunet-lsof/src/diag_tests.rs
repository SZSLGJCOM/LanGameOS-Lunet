use super::diag::*;
use std::path::PathBuf;

fn scratch(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("lunet-lsof-diag-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn call(pid: u32, ms: u32, rport: u16, steam: u32, records: u32) -> Vec<String> {
    call_fds(pid, ms, rport, steam, records, 80, 0, "")
}

#[allow(clippy::too_many_arguments)]
fn call_fds(pid: u32, ms: u32, rport: u16, steam: u32, records: u32, fd_scan: u32, fd_eacces: u32, more: &str) -> Vec<String> {
    vec![
        format!("lsof-diag open_probe self_pid={pid} readlink_proc_self={pid}"),
        format!("lsof-diag open_probe path=/proc/{pid}/net/tcp file_open=err kind=PermissionDenied errno=Some(13) open2=ok"),
        format!("lsof-diag table_hit local=127.0.0.1:57343 rem=127.0.0.1:{rport} inode=4242 st=01 src=net-tcp"),
        format!("lsof-diag summary wanted=127.0.0.1:57343 table_open_ok=2 table_open_fail=2 table_hit=1 table_inode_zero=0 fd_scan={fd_scan} fd_eacces={fd_eacces} fd_hit={records} records={records} elapsed_ms={ms} self_uid=10200 self_pid={pid} pids_visible=steam:{steam},steamwebhelper:{},{more} fd_deny_sample=pid={} fd=7 readlink_empty", steam + 5, steam + 9),
    ]
}

#[test]
fn mode_from_env() {
    assert_eq!(DiagMode::from_env(None), DiagMode::OnChange);
    assert_eq!(DiagMode::from_env(Some("")), DiagMode::OnChange);
    assert_eq!(DiagMode::from_env(Some("always")), DiagMode::Always);
    assert_eq!(DiagMode::from_env(Some("1")), DiagMode::Always);
    assert_eq!(DiagMode::from_env(Some("off")), DiagMode::Off);
    assert_eq!(DiagMode::from_env(Some("0")), DiagMode::Off);
}

#[test]
fn per_call_values_do_not_change_the_signature() {
    let a = signature(&call(100, 3, 40000, 8984, 1));
    let b = signature(&call(222, 17, 51234, 9100, 1));
    assert_eq!(a, b);
    assert!(!a.contains("table_hit local") && !a.contains("open_probe"));
}

#[test]
fn fd_counts_and_extra_helper_processes_do_not_change_the_signature() {
    let a = signature(&call(100, 3, 40000, 8984, 1));
    let b = signature(&call_fds(101, 4, 40001, 8984, 1, 913, 0, "steamwebhelper:9200,"));
    assert_eq!(a, b);
    let some1 = signature(&call_fds(1, 1, 1, 8984, 1, 80, 2, ""));
    let some2 = signature(&call_fds(1, 1, 1, 8984, 1, 80, 5, ""));
    assert_eq!(some1, some2);
    assert_ne!(a, some1, "0 -> some denied fd dirs is a change");
    let more = signature(&call_fds(1, 1, 1, 8984, 1, 80, 0, "Xwayland:77,"));
    assert_ne!(a, more, "a new kind of visible process is a change");
}

#[test]
fn a_real_change_changes_the_signature() {
    let a = signature(&call(100, 3, 40000, 8984, 1));
    assert_ne!(a, signature(&call(100, 3, 40000, 8984, 0)));
    let mut fail = call(100, 3, 40000, 8984, 1);
    fail.push("lsof-diag table_open_fail path=/proc/self/net/tcp6 err=lunet-lsof transitional: bash could not read /proc/self/net/tcp6 (exit Some(1)); refusing to invent socket identity".into());
    assert_ne!(a, signature(&fail));
    // The error text after err= is kept as is.
    assert!(signature(&fail).contains("bash could not read /proc/self/net/tcp6"));
}

#[test]
fn on_change_prints_once_then_only_on_change() {
    let dir = scratch("onchange");
    let state = dir.join("lsof-diag.state");
    let mut out = Vec::new();
    // First call of a session: no state, probes run, full print.
    let prev = read_state(&state);
    assert!(DiagMode::OnChange.probe(prev.as_deref()));
    assert!(flush(DiagMode::OnChange, &state, prev.as_deref(), &call(1, 3, 40000, 8984, 1), &mut out));
    let first = String::from_utf8(out.clone()).unwrap();
    assert_eq!(first.lines().count(), 4);
    // Same picture: silent, no probes.
    let prev = read_state(&state);
    assert!(!DiagMode::OnChange.probe(prev.as_deref()));
    let same: Vec<String> = call(2, 9, 41000, 8984, 1).into_iter().filter(|l| !l.contains("open_probe")).collect();
    assert!(!flush(DiagMode::OnChange, &state, prev.as_deref(), &same, &mut out));
    assert_eq!(String::from_utf8(out.clone()).unwrap(), first);
    // A change prints again.
    let changed: Vec<String> = call(3, 9, 41000, 8984, 0).into_iter().filter(|l| !l.contains("open_probe")).collect();
    assert!(flush(DiagMode::OnChange, &state, read_state(&state).as_deref(), &changed, &mut out));
    // Session start (lunet-steam removes the state): full print with probes again.
    std::fs::remove_file(&state).unwrap();
    assert!(DiagMode::OnChange.probe(read_state(&state).as_deref()));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn always_and_off() {
    let dir = scratch("modes");
    let state = dir.join("lsof-diag.state");
    let lines = call(1, 3, 40000, 8984, 1);
    let mut out = Vec::new();
    assert!(flush(DiagMode::Always, &state, Some(&signature(&lines)), &lines, &mut out));
    assert!(!state.exists(), "always keeps no state");
    assert!(DiagMode::Always.probe(Some("x")));
    let mut quiet = Vec::new();
    assert!(!flush(DiagMode::Off, &state, None, &lines, &mut quiet));
    assert!(quiet.is_empty() && !DiagMode::Off.probe(None));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn unwritable_state_falls_back_to_printing_every_call() {
    let dir = scratch("nostate");
    let state = dir.join("missing-dir").join("lsof-diag.state");
    let lines = call(1, 3, 40000, 8984, 1);
    let mut out = Vec::new();
    assert!(flush(DiagMode::OnChange, &state, read_state(&state).as_deref(), &lines, &mut out));
    assert!(flush(DiagMode::OnChange, &state, read_state(&state).as_deref(), &lines, &mut out));
    let _ = std::fs::remove_dir_all(&dir);
}