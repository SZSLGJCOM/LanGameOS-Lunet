//! Client side of lunet-host's `state-dir\control\` file channel (see lunet-host `control.rs`):
//! a request is one short line written atomically as `control\<uuid>.request`; the host answers
//! with `control\<uuid>.response` (`ok` or `error`, a newline, then the text). No sockets.
//!
//! lunet-host is a binary crate, so the few lines of protocol are mirrored here; the format is
//! covered on both sides by tests and documented in lunet-host's README.

use std::{
    fs::{self, File, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
    thread,
    time::{Duration, Instant},
};

pub const CONTROL_DIRECTORY: &str = "control";
pub const LOG_FILE: &str = "host.log";
const REQUEST_EXTENSION: &str = "request";
const RESPONSE_EXTENSION: &str = "response";
/// Same limits as the host: requests are one short line, replies at most 64 KiB.
pub const MAX_REQUEST_BYTES: usize = 4 * 1024;
pub const MAX_RESPONSE_BYTES: u64 = 64 * 1024;
const POLL_INTERVAL: Duration = Duration::from_millis(100);

/// One answered command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reply {
    pub ok: bool,
    pub text: String,
}

impl Reply {
    /// `ok\n…` / `error\n…` as the host writes it; anything else is a malformed reply.
    pub fn parse(raw: &str) -> Result<Self, String> {
        let (status, text) = raw.split_once('\n').unwrap_or((raw, ""));
        match status {
            "ok" => Ok(Self {
                ok: true,
                text: text.to_owned(),
            }),
            "error" => Ok(Self {
                ok: false,
                text: text.to_owned(),
            }),
            _ => Err("主机返回了无法识别的回复".to_owned()),
        }
    }
}

/// Whether a host currently holds `host.lock` in `state_dir`. Read-only: creates nothing.
pub fn host_running(state_dir: &Path) -> bool {
    let path = state_dir.join("host.lock");
    let Ok(file) = OpenOptions::new().read(true).write(true).open(&path) else {
        return false;
    };
    // Other status readers are not owners. Release explicitly before returning so a
    // following start does not have to wait for Windows to finish closing this handle.
    match file.try_lock_shared() {
        Ok(()) => {
            let _ = file.unlock();
            false
        }
        Err(fs::TryLockError::WouldBlock) => true,
        Err(fs::TryLockError::Error(_)) => false,
    }
}

pub(crate) fn reject_link(path: &Path) -> Result<(), String> {
    match fs::symlink_metadata(path) {
        Ok(metadata) => {
            let link = metadata.file_type().is_symlink();
            #[cfg(windows)]
            let link = {
                use std::os::windows::fs::MetadataExt;
                link || metadata.file_attributes() & 0x400 != 0 // FILE_ATTRIBUTE_REPARSE_POINT
            };
            if link {
                return Err(format!("主机状态不能是链接：{}", path.display()));
            }
            Ok(())
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(format!("{}: {error}", path.display())),
    }
}

/// Reads a state file the host published, refusing links and anything over `limit` bytes.
pub fn read_bounded(path: &Path, limit: u64) -> Result<Vec<u8>, String> {
    reject_link(path)?;
    let length = fs::metadata(path)
        .map_err(|error| format!("{}: {error}", path.display()))?
        .len();
    if length > limit {
        return Err(format!("{} 超过 {limit} 字节", path.display()));
    }
    fs::read(path).map_err(|error| format!("{}: {error}", path.display()))
}

fn write_new(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let directory = path.parent().ok_or("请求文件没有上级目录")?;
    reject_link(directory)?;
    if !directory.is_dir() {
        // The host creates `control\` privately; never create it with default permissions here.
        return Err(format!("{} 不存在，主机没有在运行", directory.display()));
    }
    let temporary = directory.join(format!(".ui-{}.tmp", uuid::Uuid::new_v4()));
    let result = (|| {
        let mut file: File = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary)
            .map_err(|error| error.to_string())?;
        file.write_all(bytes)
            .and_then(|()| file.sync_all())
            .map_err(|error| error.to_string())?;
        drop(file);
        fs::rename(&temporary, path).map_err(|error| error.to_string())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result.map_err(|error| format!("{}: {error}", path.display()))
}

fn control_directory(state_dir: &Path) -> PathBuf {
    state_dir.join(CONTROL_DIRECTORY)
}

/// Runs one console command in the host that owns `state_dir` and returns its reply.
pub fn send(state_dir: &Path, command: &str, timeout: Duration) -> Result<Reply, String> {
    if command.len() > MAX_REQUEST_BYTES || command.contains(['\n', '\r']) {
        return Err("控制命令必须是一行且不超过 4 KiB".to_owned());
    }
    let id = uuid::Uuid::new_v4().to_string();
    let directory = control_directory(state_dir);
    let request = directory.join(format!("{id}.{REQUEST_EXTENSION}"));
    let response = directory.join(format!("{id}.{RESPONSE_EXTENSION}"));
    write_new(&request, command.as_bytes())?;
    let deadline = Instant::now() + timeout;
    loop {
        if response.exists() {
            let raw = read_bounded(&response, MAX_RESPONSE_BYTES);
            let _ = fs::remove_file(&response);
            let raw = String::from_utf8(raw?).map_err(|_| "主机回复不是 UTF-8".to_owned())?;
            return Reply::parse(&raw);
        }
        if Instant::now() >= deadline {
            // The host may still take it later; withdraw it if it has not.
            let _ = fs::remove_file(&request);
            return Err(format!(
                "主机 {} 秒内没有响应（可查看 {}）",
                timeout.as_secs(),
                state_dir.join(LOG_FILE).display()
            ));
        }
        thread::sleep(POLL_INTERVAL);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temporary_state() -> PathBuf {
        let path = std::env::temp_dir().join(format!("lunet-host-ui-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(path.join(CONTROL_DIRECTORY)).unwrap();
        path
    }

    /// A stand-in host that answers like lunet-host's `control::serve_requests`.
    fn answer_once(state: PathBuf, reply: &'static str) -> thread::JoinHandle<String> {
        thread::spawn(move || {
            let directory = state.join(CONTROL_DIRECTORY);
            loop {
                for entry in fs::read_dir(&directory).unwrap().flatten() {
                    let path = entry.path();
                    if path.extension().is_some_and(|value| value == "request") {
                        let command = fs::read_to_string(&path).unwrap();
                        fs::remove_file(&path).unwrap();
                        fs::write(path.with_extension("response"), reply).unwrap();
                        return command;
                    }
                }
                thread::sleep(Duration::from_millis(20));
            }
        })
    }

    #[test]
    fn request_and_reply_round_trip_through_files_only() {
        let state = temporary_state();
        let host = answer_once(state.clone(), "ok\nlunet-host: approved 1 pending pairing(s)");
        let reply = send(
            &state,
            "approve-request 9f1c2d3e-0000-4000-8000-000000000001",
            Duration::from_secs(10),
        )
        .unwrap();
        assert_eq!(
            host.join().unwrap(),
            "approve-request 9f1c2d3e-0000-4000-8000-000000000001"
        );
        assert!(reply.ok);
        assert_eq!(reply.text, "lunet-host: approved 1 pending pairing(s)");
        assert_eq!(
            fs::read_dir(state.join(CONTROL_DIRECTORY)).unwrap().count(),
            0,
            "request and response are both gone"
        );
        fs::remove_dir_all(state).unwrap();
    }

    #[test]
    fn unanswered_request_is_withdrawn() {
        let state = temporary_state();
        assert!(send(&state, "stats", Duration::from_millis(250)).is_err());
        assert_eq!(fs::read_dir(state.join(CONTROL_DIRECTORY)).unwrap().count(), 0);
        fs::remove_dir_all(state).unwrap();
    }

    #[test]
    fn missing_control_directory_is_not_created() {
        let state = std::env::temp_dir().join(format!("lunet-host-ui-{}", uuid::Uuid::new_v4()));
        assert!(send(&state, "stats", Duration::from_millis(100)).is_err());
        assert!(!state.exists());
    }

    #[test]
    fn multi_line_or_oversized_commands_are_refused() {
        let state = temporary_state();
        assert!(send(&state, "stats\nquit", Duration::from_millis(100)).is_err());
        assert!(send(&state, &"x".repeat(5000), Duration::from_millis(100)).is_err());
        fs::remove_dir_all(state).unwrap();
    }

    #[test]
    fn replies_parse_like_the_host_writes_them() {
        assert_eq!(
            Reply::parse("error\nlunet-host: nope").unwrap(),
            Reply {
                ok: false,
                text: "lunet-host: nope".to_owned()
            }
        );
        assert!(Reply::parse("ok").unwrap().ok);
        assert!(Reply::parse("garbage").is_err());
    }

    #[test]
    fn a_free_lock_file_means_no_host() {
        let state = temporary_state();
        assert!(!host_running(&state));
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(state.join("host.lock"))
            .unwrap();
        assert!(!host_running(&state));
        lock.try_lock_shared().unwrap();
        assert!(!host_running(&state), "a second status probe is not a host");
        lock.unlock().unwrap();
        lock.try_lock().unwrap();
        assert!(host_running(&state));
        drop(lock);
        fs::remove_dir_all(state).unwrap();
    }
}
