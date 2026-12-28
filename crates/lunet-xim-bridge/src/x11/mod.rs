//! Real XIM transport on an X11 display via MIT `xim` 0.5 + `x11rb`.

mod client;
mod plain_stream;
mod server;

pub use client::run_client;
pub use server::run_server;

use std::path::{Path, PathBuf};

pub(crate) fn env_path(name: &str, default: &str) -> PathBuf {
    std::env::var_os(name)
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(default))
}

pub(crate) fn env_u64(name: &str, default: u64) -> u64 {
    std::env::var(name)
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(default)
}

pub(crate) fn append_line(path: &Path, line: &str) {
    use std::io::Write;
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
    {
        let _ = writeln!(file, "{line}");
    }
}

fn write_identity_flag(path: &Path, session: u64, generation: u64) -> Result<(), String> {
    let body = format!("session={session} generation={generation}\n");
    crate::control::atomic_write(path.to_owned(), body.as_bytes())
        .map_err(|err| format!("xim ready: {err:?}"))
}

/// X11 and the file mailbox both carry input. Watch the directory because the
/// sender publishes commands by renaming a new file into place.
struct InputWait {
    notifications: Option<std::fs::File>,
}

impl InputWait {
    fn new(directories: &[&Path]) -> Self {
        #[cfg(target_os = "linux")]
        let notifications = Self::watch(directories)
            .map_err(|err| eprintln!("lunet-xim mailbox notifications unavailable: {err}"))
            .ok();
        #[cfg(not(target_os = "linux"))]
        let notifications = {
            let _ = directories;
            None
        };
        Self { notifications }
    }

    #[cfg(target_os = "linux")]
    fn watch(directories: &[&Path]) -> std::io::Result<std::fs::File> {
        use std::ffi::CString;
        use std::os::fd::{AsRawFd, FromRawFd};
        use std::os::unix::ffi::OsStrExt;

        // SAFETY: on success the returned descriptor is new and owned by this File.
        let fd = unsafe { libc::inotify_init1(libc::IN_NONBLOCK | libc::IN_CLOEXEC) };
        if fd < 0 {
            return Err(std::io::Error::last_os_error());
        }
        let file = unsafe { std::fs::File::from_raw_fd(fd) };
        for directory in directories {
            let path = CString::new(directory.as_os_str().as_bytes())?;
            // SAFETY: path is NUL-terminated and file stays open throughout the call.
            let wd = unsafe {
                libc::inotify_add_watch(
                    file.as_raw_fd(),
                    path.as_ptr(),
                    libc::IN_MOVED_TO | libc::IN_CLOSE_WRITE,
                )
            };
            if wd < 0 {
                return Err(std::io::Error::last_os_error());
            }
        }
        Ok(file)
    }

    fn wait(&mut self, stream: &impl std::os::fd::AsRawFd) -> std::io::Result<()> {
        use std::io::{Error, ErrorKind, Read};
        use std::os::fd::AsRawFd;
        let mailbox = self.notifications.as_ref().map_or(-1, AsRawFd::as_raw_fd);
        let mut fds = [stream.as_raw_fd(), mailbox].map(|fd| libc::pollfd {
            fd,
            events: libc::POLLIN,
            revents: 0,
        });
        // A replaced guest bind can lose its watch. Without inotify, keep the
        // original mailbox latency while allowing X11 to wake us immediately.
        let timeout_ms = if mailbox >= 0 { 250 } else { 5 };
        // SAFETY: both files remain borrowed, and poll writes only to the two pollfd entries.
        let n = unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as _, timeout_ms) };
        if n < 0 {
            let err = Error::last_os_error();
            if err.kind() != ErrorKind::Interrupted {
                return Err(err);
            }
        }
        if fds[1].revents != 0
            && let Some(file) = self.notifications.as_mut()
        {
            // The mailbox itself holds the data. Coalesce bursts into one read
            // and return to the X11 loop even if more events are pending.
            match file.read(&mut [0; 4096]) {
                Ok(0) => self.notifications = None,
                Ok(_) => {}
                Err(err)
                    if matches!(err.kind(), ErrorKind::WouldBlock | ErrorKind::Interrupted) => {}
                Err(err) => {
                    eprintln!("lunet-xim mailbox notifications stopped: {err}");
                    self.notifications = None;
                }
            }
        }
        Ok(())
    }
}
