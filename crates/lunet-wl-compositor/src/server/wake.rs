//! Wake on client requests, new connections, presenter reports or the pacing deadline.

use std::os::fd::OwnedFd;
use std::sync::Arc;
use std::time::Duration;

use smithay::reexports::rustix::{
    event::{EventfdFlags, PollFd, PollFlags, Timespec, eventfd, poll},
    io::{Errno, read, retry_on_intr, write},
};

use super::Server;

/// Present completions and host input share one nonblocking wakeup. The queues
/// hold the actual work. One read acknowledges any number of notifications.
#[derive(Clone, Debug)]
pub struct CompositorWake(Arc<OwnedFd>);

impl CompositorWake {
    pub(crate) fn new() -> std::io::Result<Self> {
        Ok(Self(Arc::new(eventfd(0, EventfdFlags::NONBLOCK | EventfdFlags::CLOEXEC)?)))
    }

    pub fn notify(&self) {
        if let Err(err) = retry_on_intr(|| write(self.fd(), &1u64.to_ne_bytes()))
            && err != Errno::AGAIN
        {
            eprintln!("lunet-wl: notify compositor: {err}");
        }
    }

    pub(crate) fn fd(&self) -> &OwnedFd {
        &self.0
    }

    pub(crate) fn acknowledge(&self) {
        let mut counter = [0u8; 8];
        if let Err(err) = retry_on_intr(|| read(self.fd(), &mut counter[..]))
            && err != Errno::AGAIN
        {
            eprintln!("lunet-wl: read compositor wakeup: {err}");
        }
    }
}

impl Server {
    /// Block up to `timeout` until a client sent requests, a new client is connecting or the
    /// present thread or host input queue notified the compositor.
    /// Returns true when there is something to dispatch; poll errors count as activity so the
    /// caller's next [`Server::dispatch`] reports them.
    pub fn wait_for_activity(&mut self, timeout: Duration) -> bool {
        let timeout = match self.state.pending_pace_wait() {
            Some(wait) if wait.is_zero() => return true,
            Some(wait) => timeout.min(wait),
            None => timeout,
        };
        let timeout = Timespec {
            tv_sec: timeout.as_secs().try_into().unwrap_or(i64::MAX as _),
            tv_nsec: timeout.subsec_nanos().into(),
        };
        let socket = &self.socket;
        let backend = self.display.backend();
        let clients = backend.poll_fd();
        let wake = PollFd::new(self.state.buffer_leases.wake().fd(), PollFlags::IN);
        let mut fences = self.state.buffer_leases.fences().chain(self.state.presentation.fences());
        let clients = PollFd::new(&clients, PollFlags::IN);
        let socket = PollFd::new(socket, PollFlags::IN);
        let wait = |fds: &mut [PollFd<'_>]| loop {
            match poll(fds, Some(&timeout)) {
                Ok(ready) => break ready > 0,
                Err(smithay::reexports::rustix::io::Errno::INTR) => continue,
                Err(_) => break true,
            }
        };
        let Some(first) = fences.next() else {
            return wait(&mut [clients, socket, wake]);
        };
        let mut fds = Vec::with_capacity(4 + fences.size_hint().1.unwrap_or(0));
        fds.extend([clients, socket, wake, PollFd::new(first, PollFlags::IN)]);
        fds.extend(fences.map(|fd| PollFd::new(fd, PollFlags::IN)));
        wait(&mut fds)
    }
}

#[cfg(test)]
mod tests {
    use std::io::Write;
    use std::os::unix::net::UnixStream;
    use std::time::{Duration, Instant};

    use super::Server;
    use crate::socket::SocketPlan;

    #[test]
    fn wakes_on_connect_and_requests_and_times_out_when_idle() {
        let dir = std::env::temp_dir().join(format!("lunet-wl-wake-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("runtime dir");
        let plan = SocketPlan::new(&dir).expect("socket plan");
        let _ = std::fs::remove_file(plan.socket_path());
        let mut server = Server::bind(&plan).expect("bind");

        let start = Instant::now();
        assert!(
            !server.wait_for_activity(Duration::from_millis(30)),
            "idle server woke up"
        );
        assert!(
            start.elapsed() >= Duration::from_millis(25),
            "idle wait returned early"
        );

        let mut stream = UnixStream::connect(plan.socket_path()).expect("connect");
        let start = Instant::now();
        assert!(
            server.wait_for_activity(Duration::from_secs(2)),
            "no wakeup on connect"
        );
        assert!(start.elapsed() < Duration::from_millis(500));
        server.dispatch().expect("dispatch");
        assert!(
            !server.wait_for_activity(Duration::from_millis(20)),
            "woke with nothing pending"
        );

        // wl_display.sync(new_id 2): the request must wake the loop without a fixed tick.
        let mut sync = Vec::new();
        sync.extend_from_slice(&1u32.to_ne_bytes());
        sync.extend_from_slice(&((12u32 << 16) | 0).to_ne_bytes());
        sync.extend_from_slice(&2u32.to_ne_bytes());
        stream.write_all(&sync).expect("send sync");
        let start = Instant::now();
        assert!(
            server.wait_for_activity(Duration::from_secs(2)),
            "no wakeup on request"
        );
        assert!(start.elapsed() < Duration::from_millis(500));
        server.dispatch().expect("dispatch");

        use crate::server::{FramePresenter, PresentFrame, PresentOutcome};
        struct IdlePresenter;
        impl FramePresenter for IdlePresenter {
            fn present(&mut self, _: &mut PresentFrame) -> PresentOutcome {
                panic!("no buffer submitted")
            }
        }
        let signal = server.attach_presenter(IdlePresenter).unwrap();
        signal.notify();
        signal.notify();
        assert!(server.wait_for_activity(Duration::from_secs(1)));
        server.dispatch().unwrap();
        assert!(!server.wait_for_activity(Duration::from_millis(10)));

        // A notification after the queue drain must survive until the next poll.
        server.dispatch_with_input(|_| signal.notify()).unwrap();
        assert!(server.wait_for_activity(Duration::from_secs(1)));
        server.dispatch().unwrap();
        assert!(!server.wait_for_activity(Duration::from_millis(10)));

        drop(stream);
        drop(server);
        let _ = std::fs::remove_file(plan.socket_path());
        let _ = std::fs::remove_dir(&dir);
    }
}
