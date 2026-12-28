//! Linux `/proc` walk used only inside the guest.
//!
//! Android may deny `getattr` on `proc_net_tcp_udp` while `open`+`read` still
//! works, so this path never probes readability with `access`/`metadata`.
//! Same-uid `fd` directories that refuse `readlink` are counted and skipped;
//! they are never replaced with invented process or socket identity.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io::{self, BufRead, BufReader, Write};
use std::path::Path;
use std::time::Instant;

use lunet_lsof::diag::{self, DiagMode};
use lunet_lsof::{
    Query, TcpRow, format_record, parse_args, parse_socket_inode, parse_tcp_table, row_matches,
    socket_name,
};

const TABLES: &[(&str, &str)] = &[
    ("/proc/self/net/tcp", "self-tcp"),
    ("/proc/self/net/tcp6", "self-tcp6"),
    ("/proc/net/tcp", "net-tcp"),
    ("/proc/net/tcp6", "net-tcp6"),
];

const INTERESTING_COMMS: &[&str] = &[
    "steam",
    "steamwebhelper",
    "proot",
    "libproot.so",
    "Xwayland",
];

struct Diag {
    table_open_ok: u32,
    table_open_fail: u32,
    table_hit: u32,
    table_inode_zero: u32,
    fd_scan: u32,
    fd_eacces: u32,
    fd_hit: u32,
    records: u32,
    self_uid: u32,
    self_pid: u32,
    pids_visible: String,
    fd_deny_sample: String,
    /// `lsof-diag` lines of this call; printed by [`Diag::flush`] per [`DiagMode`].
    lines: Vec<String>,
}

impl Diag {
    fn new(self_uid: u32) -> Self {
        Self {
            table_open_ok: 0,
            table_open_fail: 0,
            table_hit: 0,
            table_inode_zero: 0,
            fd_scan: 0,
            fd_eacces: 0,
            fd_hit: 0,
            records: 0,
            self_uid,
            self_pid: std::process::id(),
            pids_visible: String::new(),
            fd_deny_sample: String::new(),
            lines: Vec::new(),
        }
    }

    fn note_deny(&mut self, sample: String) {
        if self.fd_deny_sample.is_empty() {
            self.fd_deny_sample = sample;
        }
    }

    fn line(&mut self, line: String) {
        self.lines.push(line);
    }

    fn flush(&self, mode: DiagMode, previous: Option<&str>) {
        diag::flush(
            mode,
            Path::new(diag::DIAG_STATE_FILE),
            previous,
            &self.lines,
            &mut io::stderr(),
        );
    }

    fn emit(&mut self, query: &Query, elapsed_ms: u128) {
        let visible = if self.pids_visible.is_empty() {
            "none"
        } else {
            self.pids_visible.as_str()
        };
        let deny = if self.fd_deny_sample.is_empty() {
            "none"
        } else {
            self.fd_deny_sample.as_str()
        };
        let summary = format!(
            "lsof-diag summary wanted={}:{} table_open_ok={} table_open_fail={} table_hit={} table_inode_zero={} fd_scan={} fd_eacces={} fd_hit={} records={} elapsed_ms={} self_uid={} self_pid={} pids_visible={} fd_deny_sample={}",
            query.host,
            query.port,
            self.table_open_ok,
            self.table_open_fail,
            self.table_hit,
            self.table_inode_zero,
            self.fd_scan,
            self.fd_eacces,
            self.fd_hit,
            self.records,
            elapsed_ms,
            self.self_uid,
            self.self_pid,
            visible,
            deny
        );
        self.line(summary);
    }
}

pub fn run<I, S>(args: I) -> i32
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let query = match parse_args(args) {
        Ok(query) => query,
        Err(error) => {
            let _ = writeln!(io::stderr(), "{error}");
            return 1;
        }
    };

    let self_uid = match read_self_uid() {
        Some(uid) => uid,
        None => {
            let _ = writeln!(io::stderr(), "lsof: cannot read /proc/self/status");
            return 1;
        }
    };
    let started = Instant::now();
    let mode = DiagMode::from_env(std::env::var(diag::DIAG_ENV).ok().as_deref());
    let previous = diag::read_state(Path::new(diag::DIAG_STATE_FILE));
    let mut diag = Diag::new(self_uid);
    if mode.probe(previous.as_deref()) {
        probe_open_paths(&mut diag);
    }
    let hits = collect_table_hits(&query, &mut diag);
    if hits.is_empty() {
        diag.emit(&query, started.elapsed().as_millis());
        diag.flush(mode, previous.as_deref());
        return 1;
    }

    walk_same_uid_fds(&hits, &mut diag);
    diag.emit(&query, started.elapsed().as_millis());
    diag.flush(mode, previous.as_deref());
    i32::from(diag.records == 0)
}

fn collect_table_hits(query: &Query, diag: &mut Diag) -> BTreeMap<u64, TcpRow> {
    let mut hits = BTreeMap::new();
    let mut zero_seen = BTreeSet::new();
    for &(path, src) in TABLES {
        match read_table_text(path) {
            Ok(text) => {
                diag.table_open_ok += 1;
                for row in parse_tcp_table(&text) {
                    if !row_matches(&row, query) {
                        continue;
                    }
                    if row.inode == 0 {
                        let key = zero_key(&row);
                        if !zero_seen.insert(key) {
                            continue;
                        }
                        diag.table_hit += 1;
                        diag.table_inode_zero += 1;
                        diag.line(format!(
                            "lsof-diag table_hit local={}:{} rem={}:{} inode=0 st={} src={src} note=inode_zero_not_used_for_fd_match",
                            row.local_ip,
                            row.local_port,
                            row.remote_ip,
                            row.remote_port,
                            row.state
                        ));
                        continue;
                    }
                    if hits.contains_key(&row.inode) {
                        continue;
                    }
                    diag.table_hit += 1;
                    diag.line(format!(
                        "lsof-diag table_hit local={}:{} rem={}:{} inode={} st={} src={src}",
                        row.local_ip,
                        row.local_port,
                        row.remote_ip,
                        row.remote_port,
                        row.inode,
                        row.state
                    ));
                    hits.insert(row.inode, row);
                }
            }
            Err(error) => {
                diag.table_open_fail += 1;
                if diag.table_open_fail == 1 {
                    diag.line(format!("lsof-diag table_open_fail path={path} err={error}"));
                }
            }
        }
    }
    hits
}

fn zero_key(row: &TcpRow) -> String {
    format!(
        "{}|{}|{}|{}",
        row.local_ip, row.local_port, row.remote_ip, row.remote_port
    )
}

fn describe_open_error(error: &io::Error) -> String {
    format!(
        "err kind={:?} errno={:?}",
        error.kind(),
        error.raw_os_error()
    )
}

/// Open `path` with `open(2)` rather than `openat(2)`.
///
/// This guest's PRoot rewrites `open` for `/proc/self/net/tcp` and `/proc/net/tcp`
/// so a tracee can read the kernel table. Rust `File::open` uses `openat`, which
/// is not rewritten; the untranslated syscall then fails with EACCES (13) from
/// SELinux `proc_net_tcp_udp` — the same path is readable via translated `open`.
/// `/proc/<pid>/net/tcp` and the tcp6 tables are not rewritten even for `open`.
/// This is an ABI translation gap, not a second access-control bypass: the
/// process still has to be the same untrusted_app/PRoot Steam context that
/// bash `open` already could use. We do not change PRoot, uid, mounts, or
/// `/proc` visibility.
#[allow(unsafe_code)]
fn open_via_open2(path: &str) -> io::Result<File> {
    use std::ffi::CString;
    use std::os::fd::{FromRawFd, OwnedFd};

    let c_path = CString::new(path)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "path contains interior NUL"))?;
    // SAFETY: `c_path` is a valid NUL-terminated C string. Flags request a
    // read-only, close-on-exec descriptor. A negative return is handled
    // below and is never wrapped into a `File`.
    let fd = unsafe { libc::open(c_path.as_ptr(), libc::O_RDONLY | libc::O_CLOEXEC) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: `fd` is a newly opened descriptor exclusively owned here.
    Ok(File::from(unsafe { OwnedFd::from_raw_fd(fd) }))
}

fn probe_open_paths(diag: &mut Diag) {
    let pid = std::process::id();
    let self_link = fs::read_link("/proc/self")
        .ok()
        .and_then(|p| p.to_str().map(str::to_owned))
        .unwrap_or_else(|| "unreadable".to_owned());
    diag.line(format!(
        "lsof-diag open_probe self_pid={pid} readlink_proc_self={self_link}"
    ));
    let mut paths: Vec<String> = TABLES.iter().map(|(p, _)| (*p).to_owned()).collect();
    paths.push(format!("/proc/{pid}/net/tcp"));
    paths.push(format!("/proc/{pid}/net/tcp6"));
    for path in paths {
        let file_open = match File::open(&path) {
            Ok(_) => "ok".to_owned(),
            Err(error) => describe_open_error(&error),
        };
        let open2 = match open_via_open2(&path) {
            Ok(_) => "ok".to_owned(),
            Err(error) => describe_open_error(&error),
        };
        diag.line(format!(
            "lsof-diag open_probe path={path} file_open={file_open} open2={open2}"
        ));
    }
}

fn read_table_text(path: &str) -> io::Result<String> {
    if !TABLES.iter().any(|(candidate, _)| *candidate == path) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "refusing unexpected tcp table path",
        ));
    }
    // Same Steam/PRoot context: File::open and musl libc::open both fail with
    // EACCES (13). On aarch64, musl implements open() as the openat syscall,
    // which this PRoot does not rewrite. Guest bash redirection still opens
    // the translated /proc/self/net/tcp and /proc/net/tcp (measured earlier).
    // That is not treated as a new access-control bypass; it is the existing
    // PRoot-visible open path. Replacing it with libc::open was measured and
    // failed (table_open_ok=0). Do not invent another entry point.
    let output = match std::process::Command::new("bash")
        .arg("-c")
        .arg(format!("cat < '{path}'"))
        .output()
    {
        Ok(output) => output,
        Err(error) => {
            return Err(io::Error::new(
                error.kind(),
                lunet_lsof::missing_table_helper_error("bash", &error),
            ));
        }
    };
    if !output.status.success() {
        return Err(io::Error::other(format!(
            "lunet-lsof transitional: bash could not read {path} (exit {:?}); refusing to invent socket identity",
            output.status.code()
        )));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

fn walk_same_uid_fds(hits: &BTreeMap<u64, TcpRow>, diag: &mut Diag) {
    let proc_dir = match fs::read_dir("/proc") {
        Ok(dir) => dir,
        Err(_) => return,
    };
    for entry in proc_dir.flatten() {
        let name = entry.file_name();
        let Some(pid) = name.to_str().and_then(|s| s.parse::<u32>().ok()) else {
            continue;
        };
        let pid_path = entry.path();
        let Some((uid, ppid)) = read_uid_ppid(&pid_path.join("status")) else {
            continue;
        };
        if uid != diag.self_uid {
            continue;
        }
        if let Ok(comm) = fs::read_to_string(pid_path.join("comm")) {
            let comm = comm.trim();
            if INTERESTING_COMMS.contains(&comm) {
                diag.pids_visible.push_str(&format!("{comm}:{pid},"));
            }
        }
        let fd_dir = pid_path.join("fd");
        let fds = match fs::read_dir(&fd_dir) {
            Ok(dir) => dir,
            Err(_) => {
                diag.fd_eacces += 1;
                diag.note_deny(format!("pid={pid} fd_dir_not_traversable"));
                continue;
            }
        };
        for fd_entry in fds.flatten() {
            let fd_name = fd_entry.file_name();
            let Some(fd) = fd_name.to_str().and_then(|s| s.parse::<u32>().ok()) else {
                continue;
            };
            diag.fd_scan += 1;
            let target = match fs::read_link(fd_entry.path()) {
                Ok(target) => target,
                Err(_) => {
                    diag.fd_eacces += 1;
                    diag.note_deny(format!("pid={pid} fd={fd} readlink_empty"));
                    continue;
                }
            };
            let Some(target) = target.to_str() else {
                continue;
            };
            let Some(inode) = parse_socket_inode(target) else {
                continue;
            };
            let Some(row) = hits.get(&inode) else {
                continue;
            };
            let name = socket_name(row);
            print!("{}", format_record(pid, uid, ppid, fd, &name));
            diag.fd_hit += 1;
            diag.records += 1;
        }
    }
}

fn read_self_uid() -> Option<u32> {
    let file = File::open("/proc/self/status").ok()?;
    let reader = BufReader::new(file);
    for line in reader.lines().map_while(Result::ok) {
        if let Some(rest) = line.strip_prefix("Uid:") {
            return rest.split_whitespace().next()?.parse().ok();
        }
    }
    None
}

fn read_uid_ppid(path: &Path) -> Option<(u32, u32)> {
    let file = File::open(path).ok()?;
    let reader = BufReader::new(file);
    let mut uid = None;
    let mut ppid = None;
    for line in reader.lines().map_while(Result::ok) {
        if let Some(rest) = line.strip_prefix("Uid:") {
            uid = rest.split_whitespace().next().and_then(|s| s.parse().ok());
        } else if let Some(rest) = line.strip_prefix("PPid:") {
            ppid = rest.split_whitespace().next().and_then(|s| s.parse().ok());
        }
    }
    Some((uid?, ppid?))
}
