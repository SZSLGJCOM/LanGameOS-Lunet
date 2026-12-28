//! Reap PRoot tracees after stop. SIGKILL of PRoot cannot run `--kill-on-exit`,
//! so leftovers may be reparented to init and must be TERMed by recorded identity.
//!
//! A pid number alone is not identity: the kernel can reuse it. Every recorded
//! tracee carries `starttime` (field 22 of `/proc/<pid>/stat`) and `uid`
//! (`Uid:` from `/proc/<pid>/status`). TERM is issued only after a fresh read
//! of those fields still matches. Existing `/proc` reads only; no extra privilege.

use std::process::Command;

/// Stable identity of a recorded guest tracee.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct TraceeId {
    pub pid: u32,
    pub starttime_ticks: u64,
    pub uid: u32,
}

/// Parse `/proc/<pid>/stat` for (pid, ppid, starttime). `comm` may contain spaces.
pub(crate) fn parse_proc_stat_identity(stat: &str) -> Option<(u32, u32, u64)> {
    let pid = stat.split_whitespace().next()?.parse().ok()?;
    let comm_end = stat.rfind(')')?;
    let mut rest = stat.get(comm_end + 1..)?.split_whitespace();
    let _state = rest.next()?;
    let ppid = rest.next()?.parse().ok()?;
    // ppid is field 4. Skip fields 5–21 to reach starttime (field 22).
    let starttime = rest.nth(17)?.parse().ok()?;
    Some((pid, ppid, starttime))
}

/// Real uid from `/proc/<pid>/status` (`Uid: real effective saved fs`).
pub(crate) fn parse_proc_status_uid(status: &str) -> Option<u32> {
    for line in status.lines() {
        if let Some(rest) = line.strip_prefix("Uid:") {
            return rest.split_whitespace().next()?.parse().ok();
        }
    }
    None
}

pub(crate) fn identity_matches(expected: &TraceeId, now: &TraceeId) -> bool {
    expected.pid == now.pid
        && expected.starttime_ticks == now.starttime_ticks
        && expected.uid == now.uid
}

pub(crate) fn read_proc_identity(pid: u32) -> Option<TraceeId> {
    if pid <= 1 {
        return None;
    }
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let (got_pid, _ppid, starttime) = parse_proc_stat_identity(&stat)?;
    if got_pid != pid {
        return None;
    }
    let status = std::fs::read_to_string(format!("/proc/{pid}/status")).ok()?;
    let uid = parse_proc_status_uid(&status)?;
    Some(TraceeId {
        pid,
        starttime_ticks: starttime,
        uid,
    })
}

/// Session-owned descendants of `root` (not `root` itself, never pid 0/1).
/// PRoot's guest (vkcube, Xwayland, …) is often a grandchild; a direct-child
/// scan misses it, and after PRoot exits it is reparented to init.
pub(crate) fn descendants_of(root: u32, entries: &[(u32, u32)]) -> Vec<u32> {
    use std::collections::{HashMap, HashSet, VecDeque};
    let mut kids: HashMap<u32, Vec<u32>> = HashMap::new();
    for &(pid, ppid) in entries {
        if pid > 1 && pid != ppid {
            kids.entry(ppid).or_default().push(pid);
        }
    }
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    let mut q = VecDeque::new();
    q.push_back(root);
    seen.insert(root);
    while let Some(cur) = q.pop_front() {
        let Some(children) = kids.get(&cur) else {
            continue;
        };
        for &pid in children {
            if pid <= 1 || !seen.insert(pid) {
                continue;
            }
            out.push(pid);
            q.push_back(pid);
        }
    }
    out
}

/// All descendants of the session PRoot, with pid+starttime+uid identity.
/// Used at stop so grandchildren that will become init orphans are recorded
/// before `--kill-on-exit` / TERM can reparent them.
pub(crate) fn scan_proc_descendants(root: u32) -> Vec<TraceeId> {
    if root <= 1 {
        return Vec::new();
    }
    let Ok(dir) = std::fs::read_dir("/proc") else {
        return Vec::new();
    };
    let mut start_by_pid = std::collections::HashMap::<u32, u64>::new();
    let mut entries = Vec::<(u32, u32)>::new();
    for ent in dir.flatten() {
        let name = ent.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        if !name.bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }
        let Ok(stat) = std::fs::read_to_string(ent.path().join("stat")) else {
            continue;
        };
        let Some((pid, ppid, starttime)) = parse_proc_stat_identity(&stat) else {
            continue;
        };
        entries.push((pid, ppid));
        start_by_pid.insert(pid, starttime);
    }
    // Only open `/proc/<pid>/status` for actual descendants of `root`, never for unrelated system
    // processes.
    descendants_of(root, &entries)
        .into_iter()
        .filter_map(|pid| {
            let starttime_ticks = start_by_pid.remove(&pid)?;
            let status = std::fs::read_to_string(format!("/proc/{pid}/status")).ok()?;
            let uid = parse_proc_status_uid(&status)?;
            Some(TraceeId {
                pid,
                starttime_ticks,
                uid,
            })
        })
        .collect()
}

/// Precise TERM of one pid (`kill -TERM <pid>`), not a name-based pkill.
/// Callers that do not own a live `std::process::Child` must use
/// [`term_if_same_identity`] instead of this function.
pub(crate) fn term_one_pid(pid: u32) {
    if pid <= 1 || pid == std::process::id() {
        return;
    }
    for program in ["/system/bin/kill", "kill"] {
        if Command::new(program)
            .args(["-TERM", &pid.to_string()])
            .status()
            .is_ok()
        {
            return;
        }
    }
}

/// TERM only if `/proc/<pid>` still has the recorded starttime and uid.
pub(crate) fn term_if_same_identity(expected: &TraceeId) -> bool {
    if expected.pid <= 1 || expected.pid == std::process::id() {
        return false;
    }
    let Some(now) = read_proc_identity(expected.pid) else {
        return false;
    };
    if !identity_matches(expected, &now) {
        return false;
    }
    term_one_pid(expected.pid);
    true
}

/// Wine can reparent a process between descendant scans. Only consider a
/// same-uid process whose fd 2 still points to this launch's private pipe.
/// Holding the read end for the entire scan prevents pipe inode reuse.
#[cfg(any(target_os = "android", target_os = "linux"))]
pub(crate) fn term_stderr_writers(pipe: &std::fs::File) {
    use rustix::process::{Pid, Signal, getuid, kill_process};
    use std::os::unix::fs::{FileTypeExt, MetadataExt};

    let Ok(source) = pipe.metadata() else { return };
    if !source.file_type().is_fifo() {
        return;
    }
    let Ok(entries) = std::fs::read_dir("/proc") else {
        return;
    };
    let uid = getuid().as_raw();
    for entry in entries.flatten() {
        let Ok(pid) = entry.file_name().to_string_lossy().parse::<u32>() else {
            continue;
        };
        if pid <= 1 || pid == std::process::id() || !entry.metadata().is_ok_and(|m| m.uid() == uid)
        {
            continue;
        }
        let writer = entry.path().join("fd/2");
        let same_pipe = || {
            std::fs::metadata(&writer)
                .is_ok_and(|fd| fd.dev() == source.dev() && fd.ino() == source.ino())
        };
        if same_pipe()
            && let Some(id) = read_proc_identity(pid)
            && id.uid == uid
            && same_pipe()
            && read_proc_identity(pid).as_ref() == Some(&id)
            && let Some(process) = Pid::from_raw(pid as i32)
        {
            // The regular group/descendant teardown still runs if a writer
            // already exited or /proc access was denied.
            let _ = kill_process(process, Signal::TERM);
        }
    }
}

pub(crate) fn merge_tracees(recorded: &mut Vec<TraceeId>, found: &[TraceeId]) {
    for t in found {
        if t.pid <= 1 {
            continue;
        }
        recorded.retain(|r| r.pid != t.pid || identity_matches(r, t));
        if !recorded.iter().any(|r| identity_matches(r, t)) {
            recorded.push(t.clone());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[cfg(target_os = "linux")]
    fn device_loss_targets_only_the_current_stderr_pipe() {
        use std::os::fd::OwnedFd;
        use std::os::unix::process::ExitStatusExt;
        use std::process::Stdio;
        use std::time::Duration;

        let start = || {
            Command::new("/bin/sleep")
                .arg("5")
                .stderr(Stdio::piped())
                .spawn()
                .unwrap()
        };
        let mut writer = start();
        let mut other_session = start();
        let pipe = std::fs::File::from(OwnedFd::from(writer.stderr.take().unwrap()));
        term_stderr_writers(&pipe);
        for _ in 0..100 {
            if writer.try_wait().unwrap().is_some() {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let exit = writer.try_wait().unwrap();
        let other = other_session.try_wait().unwrap();
        for process in [&mut writer, &mut other_session] {
            let _ = process.kill();
            process.wait().unwrap();
        }
        assert_eq!(exit.and_then(|status| status.signal()), Some(15));
        assert_eq!(other, None);
    }

    const VKCUBE_STAT: &str = "19962 (vkcube) S 1 921 0 0 -1 1077936128 4700 0 70 0 62 119 0 0 10 -10 4 0 26687977 364081152 7166";

    #[test]
    fn parse_proc_stat_reads_pid_ppid_and_starttime() {
        assert_eq!(
            parse_proc_stat_identity(VKCUBE_STAT),
            Some((19962, 1, 26687977))
        );
        let spaced = VKCUBE_STAT.replace("(vkcube)", "(name with ) and spaces)");
        assert_eq!(
            parse_proc_stat_identity(&spaced),
            Some((19962, 1, 26687977))
        );
        assert!(parse_proc_stat_identity("10 (name with spaces) S 42 1").is_none());
    }

    #[test]
    fn parse_proc_status_uid_reads_real_uid() {
        let status =
            "Name:\tvkcube\nUid:\t10286\t10286\t10286\t10286\nGid:\t10286\t10286\t10286\t10286\n";
        assert_eq!(parse_proc_status_uid(status), Some(10286));
        assert_eq!(parse_proc_status_uid("Name:\tfoo\n"), None);
    }

    #[test]
    fn identity_mismatch_on_starttime_or_uid_must_not_match() {
        let recorded = TraceeId {
            pid: 19962,
            starttime_ticks: 26687977,
            uid: 10286,
        };
        assert!(identity_matches(&recorded, &recorded));
        let reused = TraceeId {
            pid: 19962,
            starttime_ticks: 26687978,
            uid: 10286,
        };
        assert!(
            !identity_matches(&recorded, &reused),
            "PID reuse with a new starttime must not TERM"
        );
        let other_uid = TraceeId {
            pid: 19962,
            starttime_ticks: 26687977,
            uid: 10287,
        };
        assert!(!identity_matches(&recorded, &other_uid));
    }

    #[test]
    fn descendants_skip_system_processes_and_never_include_the_root() {
        let entries = [(0, 10), (1, 10), (10, 10), (20, 10), (30, 20), (10, 30)];
        assert_eq!(descendants_of(10, &entries), vec![20, 30]);
    }

    #[test]
    fn descendants_include_grandchildren_and_skip_unrelated() {
        // proot 10 -> shim 20 -> vkcube 30; also direct child 21; unrelated orphan 99.
        let entries = [(10, 1), (20, 10), (30, 20), (21, 10), (99, 1)];
        let mut d = descendants_of(10, &entries);
        d.sort_unstable();
        assert_eq!(d, vec![20, 21, 30]);
        assert_eq!(descendants_of(20, &entries), vec![30]);
        assert!(descendants_of(30, &entries).is_empty());
        assert!(!d.contains(&99));
        assert!(!d.contains(&10));
    }

    #[test]
    fn orphans_reparented_to_init_stay_in_recorded_set() {
        let vk = TraceeId {
            pid: 19962,
            starttime_ticks: 26687977,
            uid: 10286,
        };
        let mut recorded = Vec::new();
        merge_tracees(&mut recorded, std::slice::from_ref(&vk));
        assert_eq!(recorded, std::slice::from_ref(&vk));
        merge_tracees(&mut recorded, &[]);
        assert_eq!(recorded, vec![vk]);
    }

    #[test]
    fn merge_replaces_stale_identity_for_reused_pid() {
        let old = TraceeId {
            pid: 19962,
            starttime_ticks: 26687977,
            uid: 10286,
        };
        let reused = TraceeId {
            pid: 19962,
            starttime_ticks: 99999999,
            uid: 10286,
        };
        let mut recorded = vec![old];
        merge_tracees(&mut recorded, std::slice::from_ref(&reused));
        assert_eq!(recorded, vec![reused]);
    }
}
