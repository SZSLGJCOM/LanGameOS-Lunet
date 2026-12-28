//! Send an owned Android buffer reference to the APK's isolated Gralloc4 helper.
//! Its stdin is a full-duplex Unix socket retained until the helper exits.

use std::ffi::{c_int, c_void};
use std::io::{self, Read};
use std::os::fd::{AsRawFd, OwnedFd};
use std::os::unix::net::UnixStream;
use std::os::unix::process::ExitStatusExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use crate::ahb_blit::RetainedAhb;
use lunet_pc_runtime::host_export_helper::{
    GRALLOC4_HELPER_NAME, GRALLOC4_HELPER_TIMEOUT_MS, HelperReply, HelperSuccess,
};

static NATIVE_LIB_DIR: Mutex<Option<PathBuf>> = Mutex::new(None);

unsafe extern "C" {
    fn AHardwareBuffer_sendHandleToUnixSocket(buffer: *mut c_void, socketFd: c_int) -> c_int;
}

pub fn set_native_library_dir(dir: PathBuf) {
    *NATIVE_LIB_DIR.lock().unwrap_or_else(|e| e.into_inner()) = Some(dir);
}

fn library_dir() -> Result<PathBuf, String> {
    NATIVE_LIB_DIR
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
        .ok_or_else(|| "nativeLibraryDir is not set for the Gralloc4 helper".into())
}

const MAX_REPLY: usize = 16 * 1024;

fn read_reply(mut socket: &UnixStream, deadline: Instant) -> io::Result<String> {
    let mut bytes = Vec::with_capacity(512);
    let mut chunk = [0; 1024];
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(io::ErrorKind::TimedOut.into());
        }
        socket.set_read_timeout(Some(remaining))?;
        let count = match socket.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                return Err(io::ErrorKind::TimedOut.into());
            }
            Err(e) => return Err(e),
        };
        if bytes.len() + count > MAX_REPLY {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Gralloc4 reply too large",
            ));
        }
        bytes.extend_from_slice(&chunk[..count]);
    }
    String::from_utf8(bytes).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
}

pub(super) fn query_ahb(ahb: &RetainedAhb) -> Result<HelperSuccess, String> {
    let dir = library_dir()?;
    let (socket, peer) = UnixStream::pair().map_err(|e| format!("Gralloc4 socket: {e}"))?;
    let mut child = Command::new(dir.join(GRALLOC4_HELPER_NAME))
        .args(["--fd", "0"])
        .env("LD_LIBRARY_PATH", &dir)
        .stdin(Stdio::from(OwnedFd::from(peer)))
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("start Gralloc4 helper: {e}"))?;

    let deadline = Instant::now() + Duration::from_millis(GRALLOC4_HELPER_TIMEOUT_MS);
    // The retained reference and socket both outlive the NDK transfer.
    let rc = unsafe { AHardwareBuffer_sendHandleToUnixSocket(ahb.as_ptr(), socket.as_raw_fd()) };
    let reply = if rc == 0 {
        read_reply(&socket, deadline).map_err(|e| format!("read Gralloc4 reply: {e}"))
    } else {
        Err(format!("send AHardwareBuffer: rc={rc}"))
    };
    if reply.is_err() {
        let _ = child.kill();
    }
    let output = child
        .wait_with_output()
        .map_err(|e| format!("reap Gralloc4 helper: {e}"))?;
    let status = output.status;
    let exit = status
        .code()
        .or_else(|| status.signal().map(|signal| 128 + signal));
    let stderr = String::from_utf8_lossy(&output.stderr[..output.stderr.len().min(4096)]);
    let reply = reply
        .and_then(|line| HelperReply::parse_line(line.trim_end()).map_err(|e| e.to_string()))
        .map_err(|detail| format!("{detail} ({status}) {stderr}"))?;
    match reply {
        HelperReply::Ok(ok) if status.success() => Ok(ok),
        HelperReply::Ok(_) => Err(format!(
            "Gralloc4 helper failed after reply ({status}) {stderr}"
        )),
        error @ HelperReply::Err(_) => Err(error
            .with_process_status(stderr.into_owned(), exit)
            .format_error()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn helper_replies_are_bounded_by_size_and_time() {
        let (socket, mut peer) = UnixStream::pair().unwrap();
        peer.write_all(b"partial").unwrap();
        let deadline = Instant::now() + Duration::from_millis(10);
        assert_eq!(
            read_reply(&socket, deadline).unwrap_err().kind(),
            io::ErrorKind::TimedOut
        );

        peer.write_all(&[b'x'; MAX_REPLY + 1]).unwrap();
        drop(peer);
        let deadline = Instant::now() + Duration::from_secs(1);
        assert_eq!(
            read_reply(&socket, deadline).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
    }
}
