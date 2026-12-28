//! The host polls a single seat until both players opt in. No emulator
//! frame, file or snapshot is sent during the lobby or the countdown.

use super::{CONNECTED, Config, Endpoint, PEER_PAUSED, PEER_TIMEOUT};
use crate::arcade::{STOPPED, Shared};
use std::{
    io,
    sync::atomic::{AtomicU8, Ordering::Relaxed},
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
    time::{sleep, timeout},
};
use tokio_util::sync::CancellationToken;

// Public lanStatus values in addition to CONNECTED and PEER_PAUSED.
pub(super) const WAITING: u8 = 3;
pub(super) const READY: u8 = 4;
pub(super) const THREE: u8 = 5;
pub(super) const TWO: u8 = 6;
pub(super) const ONE: u8 = 7;

// Internal requests. A new guest confirmation can only be published in a
// fresh poll, so cancelling and re-readying cannot accept a stale start.
const PREPARING: u8 = 8;
const START_REQUESTED: u8 = 9;
const POLL: u8 = 0x10;
const BEGIN: u8 = 0x11;
const RESET: u8 = 0x12;
const PLAY: u8 = 0x13;

pub(in crate::arcade) struct Status {
    hosting: bool,
    phase: AtomicU8,
    pub(in crate::arcade) metrics: super::metrics::Metrics,
    pub stop: CancellationToken,
}

impl Status {
    pub fn new(config: &Config) -> Self {
        Self {
            hosting: matches!(config.endpoint, Endpoint::Host(_)),
            phase: AtomicU8::new(0),
            metrics: Default::default(),
            stop: CancellationToken::new(),
        }
    }

    pub fn phase(&self) -> u8 {
        match self.phase.load(Relaxed) {
            PREPARING | START_REQUESTED => READY,
            phase => phase,
        }
    }

    pub fn action(&self, action: i32) {
        // Apply only to the current phase and seat, never queue an intent
        // for a later guest. A cancellation races the start in one atomic.
        let _ = self.phase.try_update(Relaxed, Relaxed, |phase| {
            match (self.hosting, phase, action) {
                (false, WAITING, 1) => Some(PREPARING),
                (false, PREPARING | READY, 2) => Some(WAITING),
                (true, READY, 3) => Some(START_REQUESTED),
                _ => None,
            }
        });
    }

    pub(super) fn disconnected(&self) {
        self.phase.store(0, Relaxed);
    }

    pub(super) fn playing(&self, peer_paused: bool) {
        let previous = self
            .phase
            .swap(if peer_paused { PEER_PAUSED } else { CONNECTED }, Relaxed);
        if previous == super::WAITING_FOR_FRAME {
            self.metrics.recovered();
        }
    }

    pub(super) fn waiting_for_frame(&self) {
        self.phase.store(super::WAITING_FOR_FRAME, Relaxed);
    }
}

fn active(shared: &Shared) -> Result<bool, String> {
    Ok(shared.gate.lock().map_err(|_| STOPPED)?.running())
}

/// A guest that leaves before the final acknowledgement releases their
/// seat. The caller still owns the invitation and the original listener.
pub(super) async fn host(
    socket: &mut TcpStream,
    status: &Status,
    shared: &Shared,
) -> Result<bool, String> {
    status.phase.store(WAITING, Relaxed);
    let mut started: Option<Instant> = None;
    loop {
        let command = if let Some(at) = started {
            if !active(shared)? {
                RESET
            } else {
                match at.elapsed().as_secs() {
                    0 => THREE,
                    1 => TWO,
                    2 => ONE,
                    _ => PLAY,
                }
            }
        } else if status.phase.load(Relaxed) == START_REQUESTED {
            if active(shared)? { BEGIN } else { RESET }
        } else {
            POLL
        };
        let exchange = async {
            socket.write_u8(command).await?;
            socket.read_u8().await
        };
        let Ok(Ok(reply)) = timeout(PEER_TIMEOUT, exchange).await else {
            return Ok(false);
        };
        match (command, reply) {
            (_, WAITING) => {
                started = None;
                status.phase.store(WAITING, Relaxed);
            }
            (POLL, READY) => {
                // Preserve a start tapped while this poll was in flight.
                let _ = status
                    .phase
                    .compare_exchange(WAITING, READY, Relaxed, Relaxed);
            }
            (BEGIN, THREE) => {
                started = Some(Instant::now());
                status.phase.store(THREE, Relaxed);
            }
            (THREE..=ONE, phase) if phase == command => status.phase.store(phase, Relaxed),
            (PLAY, PLAY) => return Ok(true),
            _ => return Ok(false),
        }
        sleep(Duration::from_millis(75)).await;
    }
}

pub(super) async fn guest(
    socket: &mut TcpStream,
    status: &Status,
    shared: &Shared,
) -> Result<(), String> {
    status.phase.store(WAITING, Relaxed);
    let mut started: Option<Instant> = None;
    loop {
        let exchange = async {
            let command = socket.read_u8().await?;
            let reply = if command == RESET || !active(shared).map_err(io::Error::other)? {
                started = None;
                status.phase.store(WAITING, Relaxed);
                WAITING
            } else {
                match (command, started) {
                    (POLL, None) => {
                        match status
                            .phase
                            .compare_exchange(PREPARING, READY, Relaxed, Relaxed)
                        {
                            Ok(_) | Err(READY) => READY,
                            _ => WAITING,
                        }
                    }
                    (BEGIN, None) => {
                        if status
                            .phase
                            .compare_exchange(READY, THREE, Relaxed, Relaxed)
                            .is_ok()
                        {
                            started = Some(Instant::now());
                            THREE
                        } else {
                            WAITING
                        }
                    }
                    (THREE..=ONE, Some(_)) => {
                        status.phase.store(command, Relaxed);
                        command
                    }
                    (PLAY, Some(at)) if at.elapsed() >= Duration::from_secs(3) => PLAY,
                    _ => return Err(io::Error::other("invalid lobby transition")),
                }
            };
            socket.write_u8(reply).await?;
            Ok(reply)
        };
        match timeout(PEER_TIMEOUT, exchange).await {
            Ok(Ok(PLAY)) => return Ok(()),
            Ok(Ok(_)) => (),
            Ok(Err(_)) => return Err("房主已离开或房间连接异常".into()),
            Err(_) => return Err("房主长时间没有响应，请重新加入房间".into()),
        }
    }
}
