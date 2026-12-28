//! Keep /proc walks, page advice and diagnostic I/O off the compositor thread.
use crate::memory_guard::{
    self, GuestProc, MemGuardAction, MemGuardOp, MemoryGuard, TICK_INTERVAL_MS,
};
use std::path::Path;
use std::sync::{Arc, Weak, mpsc};
use std::thread::JoinHandle;
use std::time::Instant;

pub(super) struct Monitor {
    tick: Option<mpsc::SyncSender<()>>,
    thread: Option<JoinHandle<()>>,
    last_ms: u64,
}

impl Monitor {
    pub(super) fn start(runtime: &Path, shared: &Arc<super::Shared>) -> Option<Self> {
        unsafe extern "C" {
            fn getpagesize() -> std::ffi::c_int;
        }
        // SAFETY: libc takes no arguments and returns this kernel's page size.
        let page_bytes = unsafe { getpagesize() };
        let mut guard = MemoryGuard::with_page_bytes(page_bytes as u64)?;
        let (tx, rx) = mpsc::sync_channel(0);
        let runtime = runtime.to_owned();
        let owner = Arc::downgrade(shared);
        let thread = std::thread::Builder::new()
            .name("lunet-memguard".into())
            .spawn(move || {
                let start = Instant::now();
                let mut pending = Vec::new();
                while rx.recv().is_ok() {
                    let Some(snap) = memory_guard::read_system_snapshot() else { continue };
                    let procs = memory_guard::scan_guest_procs();
                    if !active(&owner) {
                        continue;
                    }
                    for action in pending.drain(..) {
                        report(&runtime, &mut guard, action, &procs, snap.avail_kib);
                    }
                    let now_ms = start.elapsed().as_millis() as u64;
                    for action in guard.tick(now_ms, &snap, &procs) {
                        if !active(&owner) {
                            break;
                        }
                        let sent = super::dispatch_memguard(&runtime, &action);
                        crate::android_diagnostics::record_application(serde_json::json!({
                            "event": "memguard_signal",
                            "op": action.op.as_str(),
                            "pid": action.pid,
                            "rss_kib": action.rss_kib,
                            "budget_kib": action.budget_kib,
                            "page_bytes": page_bytes,
                            "swap_free_kib": snap.swap_free_kib,
                            "sent": sent,
                        }));
                        if sent {
                            pending.push(action);
                        } else {
                            guard.dispatch_failed(&action);
                        }
                    }
                }
            });
        match thread {
            Ok(thread) => Some(Self { tick: Some(tx), thread: Some(thread), last_ms: 0 }),
            Err(err) => {
                eprintln!("lunet-memguard: unable to start monitor: {err}");
                None
            }
        }
    }

    pub(super) fn sample(&mut self, now_ms: u64) {
        if now_ms.saturating_sub(self.last_ms) < TICK_INTERVAL_MS {
            return;
        }
        self.last_ms = now_ms;
        if let Some(tx) = &self.tick {
            // No backlog. A slow procfs read must never block presentation.
            if let Err(mpsc::TrySendError::Disconnected(())) = tx.try_send(()) {
                self.tick = None;
                eprintln!("lunet-memguard: monitor stopped");
            }
        }
    }
}

impl Drop for Monitor {
    fn drop(&mut self) {
        drop(self.tick.take());
        if self.thread.take().is_some_and(|worker| worker.join().is_err()) {
            eprintln!("lunet-memguard: monitor panicked");
        }
    }
}

fn active(owner: &Weak<super::Shared>) -> bool {
    owner.upgrade().is_some_and(|shared| {
        !shared.stop.load(super::Ordering::Acquire) && !shared.suspended.load(super::Ordering::Acquire)
    })
}

fn report(
    runtime: &Path,
    guard: &mut MemoryGuard,
    action: MemGuardAction,
    procs: &[GuestProc],
    avail_kib: u64,
) {
    let after = procs.iter().find(|p| {
        p.pid == action.pid && p.start_ticks == action.start_ticks && p.is_reclaimable_ui
    });
    let ack = memory_guard::read_and_clear_ack(runtime, action.pid);
    let advised = ack.as_deref().and_then(|s| memory_guard::advised_kib(s, action.op));
    if let Some(proc) = after
        && action.op == MemGuardOp::PageOut
        && advised.is_some()
    {
        guard.observe_pageout(&action, proc);
    }
    crate::android_diagnostics::record_application(serde_json::json!({
        "event": "memguard_ack",
        "op": action.op.as_str(),
        "pid": action.pid,
        "comm": action.comm,
        "advised_kib": advised,
        "rss_before_kib": action.rss_kib,
        "rss_after_kib": after.map(|p| p.rss_kib),
        "avail_mb": avail_kib / 1024,
    }));
}
