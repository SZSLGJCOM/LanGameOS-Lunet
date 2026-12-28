//! x11rb `Stream` using POSIX `read`/`write` instead of `recvmsg`/`sendmsg`.
//!
//! x11rb 0.13 `DefaultStream::read` (linux/android) always calls rustix
//! `recvmsg(fd, iov, cmsg, RecvFlags::CMSG_CLOEXEC)`. `poll_for_event` is
//! non-blocking: it does **not** call `Stream::poll`; it calls
//! `read_packet_and_enqueue(NonBlocking)` → `stream.read` → `recvmsg`.
//! `Stream::poll` (rustix `poll`) is used only for blocking waits such as
//! `wait_for_reply`. `flush` uses `sendmsg`/`write` of the outbound buffer and
//! can return `Ok(())` when that buffer is empty even if `recvmsg` just failed.
//!
//! This ximecho client does not consume SCM_RIGHTS / reply FDs, so a `read`
//! that keeps EAGAIN and zero-byte EOF preserves event framing without
//! swallowing ENOSYS as an empty event or spinning.

use std::io::{Error, ErrorKind, Result};
use std::os::unix::io::{AsRawFd, RawFd};

use x11rb::reexports::x11rb_protocol::parse_display::parse_display;
use x11rb::reexports::x11rb_protocol::xauth::get_auth;
use x11rb::rust_connection::{DefaultStream, PollMode, RustConnection, Stream};
use x11rb::utils::RawFdContainer;
use xim::x11rb::HasConnection;

pub struct XConn(pub RustConnection<PlainIoStream>);

impl std::ops::Deref for XConn {
    type Target = RustConnection<PlainIoStream>;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

pub struct PlainIoStream {
    inner: DefaultStream,
}

impl AsRawFd for PlainIoStream {
    fn as_raw_fd(&self) -> RawFd {
        self.inner.as_raw_fd()
    }
}

impl PlainIoStream {
    pub fn fd_note(&self) -> String {
        describe_raw_fd(self.inner.as_raw_fd())
    }
}

pub fn describe_raw_fd(fd: RawFd) -> String {
    if fd < 0 {
        return format!("fd={fd} flags=unavailable");
    }
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    if flags < 0 {
        let err = Error::last_os_error();
        return format!(
            "fd={fd} flags=unavailable raw_os={}",
            err.raw_os_error().unwrap_or(-1)
        );
    }
    let mut names = Vec::new();
    match flags & libc::O_ACCMODE {
        libc::O_RDONLY => names.push("O_RDONLY"),
        libc::O_WRONLY => names.push("O_WRONLY"),
        libc::O_RDWR => names.push("O_RDWR"),
        _ => {}
    }
    if flags & libc::O_NONBLOCK != 0 {
        names.push("O_NONBLOCK");
    }
    format!("fd={fd} flags={flags:#x} ({})", names.join("|"))
}

pub fn connect_display() -> std::result::Result<(XConn, usize), String> {
    let parsed = parse_display(None).map_err(|err| format!("parse DISPLAY: {err}"))?;
    let screen = usize::from(parsed.screen);
    let mut last_err = None;
    for addr in parsed.connect_instruction() {
        match DefaultStream::connect(&addr) {
            Ok((stream, (family, address))) => {
                let (auth_name, auth_data) = get_auth(family, &address, parsed.display)
                    .unwrap_or(None)
                    .unwrap_or_else(|| (Vec::new(), Vec::new()));
                let stream = PlainIoStream { inner: stream };
                let conn = RustConnection::connect_to_stream_with_auth_info(
                    stream,
                    screen,
                    auth_name,
                    auth_data,
                )
                .map_err(|err| format!("X11 setup: {err}"))?;
                return Ok((XConn(conn), screen));
            }
            Err(err) => last_err = Some(err.to_string()),
        }
    }
    Err(last_err.unwrap_or_else(|| "no X11 connect addresses".into()))
}

impl Stream for PlainIoStream {
    fn poll(&self, mode: PollMode) -> Result<()> {
        // Blocking reply waits keep the already-working rustix poll path.
        self.inner.poll(mode)
    }

    fn read(&self, buf: &mut [u8], fd_storage: &mut Vec<RawFdContainer>) -> Result<usize> {
        let _ = fd_storage;
        unix_read(self.inner.as_raw_fd(), buf)
    }

    fn write(&self, buf: &[u8], fds: &mut Vec<RawFdContainer>) -> Result<usize> {
        if !fds.is_empty() {
            return Err(Error::new(
                ErrorKind::Unsupported,
                format!(
                    "syscall=write-fds count={} ximecho client uses read/write without FD passing",
                    fds.len()
                ),
            ));
        }
        unix_write(self.inner.as_raw_fd(), buf)
    }
}

fn unix_read(fd: RawFd, buf: &mut [u8]) -> Result<usize> {
    let n = unsafe { libc::read(fd, buf.as_mut_ptr().cast(), buf.len()) };
    if n < 0 {
        Err(Error::last_os_error())
    } else {
        Ok(n as usize)
    }
}

fn unix_write(fd: RawFd, buf: &[u8]) -> Result<usize> {
    let n = unsafe { libc::write(fd, buf.as_ptr().cast(), buf.len()) };
    if n < 0 {
        Err(Error::last_os_error())
    } else {
        Ok(n as usize)
    }
}

impl HasConnection for XConn {
    type Connection = RustConnection<PlainIoStream>;

    #[inline]
    fn conn(&self) -> &Self::Connection {
        &self.0
    }
}
