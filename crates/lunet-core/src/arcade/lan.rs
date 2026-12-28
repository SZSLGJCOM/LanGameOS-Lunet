//! Direct two-device play. The board worker owns the socket and never
//! holds a window or input lock across I/O. There is no background lobby.

mod handshake;
mod input;
mod lobby;
mod metrics;
#[cfg(test)]
mod tests;

use input::{Cabinet, INPUT_BYTES};
use lgemu_arcade::{ArcadeBoardId, ArcadeCabinetFrameInput, ArcadeMachine};
pub(super) use lobby::Status;
use sha2::{Digest, Sha256};
use std::{
    net::{Ipv4Addr, SocketAddrV4, TcpListener},
    sync::Arc,
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
    runtime::{Builder, Runtime},
    time::{sleep, timeout},
};
use zeroize::Zeroizing;

const PORT: u16 = 37623;
// After admission, allow TCP to recover a lost segment during readiness,
// countdown and play. The unauthenticated join has its own shorter limit.
const PEER_TIMEOUT: Duration = Duration::from_secs(35);
const WAIT_NOTICE: Duration = Duration::from_millis(1200);
const CHECK_INTERVAL: u64 = 600;
const CONNECTED: u8 = 1;
const PEER_PAUSED: u8 = 2;
const WAITING_FOR_FRAME: u8 = 10;

enum Endpoint {
    Host(TcpListener),
    Guest(SocketAddrV4),
}

pub(crate) struct Config {
    endpoint: Endpoint,
    code: Zeroizing<String>,
}

fn is_local(ip: Ipv4Addr) -> bool {
    ip.is_private() || ip.is_link_local()
}

impl Config {
    pub fn new(hosting: bool, address: &str, code: String) -> Result<Self, String> {
        let code = Zeroizing::new(code);
        if code.len() != 6 || !code.bytes().all(|b| b.is_ascii_digit()) {
            return Err("请输入六位数字房间码".into());
        }
        let ip = address
            .parse::<Ipv4Addr>()
            .ok()
            .filter(|ip| is_local(*ip))
            .ok_or("请使用局域网 IPv4 地址")?;
        let address = SocketAddrV4::new(ip, PORT);
        let endpoint = if hosting {
            let listener = TcpListener::bind(address)
                .map_err(|_| "无法创建房间，请检查本机局域网地址及端口占用")?;
            listener.set_nonblocking(true).map_err(|e| e.to_string())?;
            Endpoint::Host(listener)
        } else {
            Endpoint::Guest(address)
        };
        Ok(Self { endpoint, code })
    }
}

fn state_digest(machine: &ArcadeMachine) -> Result<[u8; 32], String> {
    let image = match machine.board_id() {
        ArcadeBoardId::CapcomCps2
        | ArcadeBoardId::CapcomCps3
        | ArcadeBoardId::SnkNeoGeoMvs
        | ArcadeBoardId::Cave
        | ArcadeBoardId::Toaplan2
        | ArcadeBoardId::KonamiTmnt
        | ArcadeBoardId::TaitoF3
        | ArcadeBoardId::NamcoPacman
        | ArcadeBoardId::ToaplanSnowBros
        | ArcadeBoardId::VideoSystemAeroFighters
        | ArcadeBoardId::Psikyo68020
        | ArcadeBoardId::KonamiContra
        | ArcadeBoardId::Capcom1943
        | ArcadeBoardId::TechnosDoubleDragon
        | ArcadeBoardId::TaitoBubbleBobble
        | ArcadeBoardId::SeibuRaiden
        | ArcadeBoardId::NamcoSystem12
        | ArcadeBoardId::IremM92
        | ArcadeBoardId::SegaSystem18
        | ArcadeBoardId::IgsPgm => machine.room_state_image()?,
        _ => machine.save_state()?,
    };
    Ok(Sha256::digest(image).into())
}

pub(super) struct Invitation {
    config: Config,
    cabinet: Cabinet,
    identity: Identity,
}

struct Identity {
    layout: [u8; 32],
    firmware: [u8; 32],
    state: [u8; 32],
    window: u8,
}

impl Invitation {
    pub fn prepare(config: Config, machine: &ArcadeMachine) -> Result<Self, String> {
        let input = machine.board_descriptor().input;
        if input.local_player_count < 2 || machine.frame() != 0 {
            return Err("这款游戏无法从初始状态开始双人联机".into());
        }
        let layout = machine.media_layout_id().unwrap_or_default();
        let actions = if machine.board_id() == ArcadeBoardId::CapcomCps1 {
            super::cps1_panel(layout)?.1
        } else {
            input.action_button_count
        };
        let cabinet = Cabinet {
            hosting: matches!(config.endpoint, Endpoint::Host(_)),
            actions,
        };
        // Board snapshots carry the verified media identity. Compare the
        // selected layout and the independently resolved firmware as well.
        let identity = Identity {
            layout: Sha256::new()
                .chain_update(machine.board_id().as_str())
                .chain_update([0, actions])
                .chain_update(layout)
                .finalize()
                .into(),
            firmware: machine.system_firmware_identity().unwrap_or_default(),
            state: state_digest(machine)?,
            window: 0,
        };
        Ok(Self {
            config,
            cabinet,
            identity,
        })
    }

    pub fn connect(self, status: Arc<Status>, shared: &super::Shared) -> Result<Link, String> {
        let runtime = Builder::new_current_thread()
            .enable_io()
            .enable_time()
            .build()
            .map_err(|e| e.to_string())?;
        let (socket, window) = runtime.block_on(async {
            tokio::select! {
                _ = status.stop.cancelled() => Err(super::STOPPED.to_owned()),
                result = handshake::connect(self.config, self.identity, &status, shared) => result,
            }
        })?;
        status.metrics.configure(window);
        status.playing(false);
        Ok(Link {
            socket,
            runtime,
            status,
            cabinet: self.cabinet,
            last_check: 0,
            #[cfg(all(target_os = "android", feature = "android-jni"))]
            next_rtt: std::time::Instant::now(),
        })
    }
}

pub(super) struct Link {
    socket: TcpStream,
    runtime: Runtime,
    status: Arc<Status>,
    cabinet: Cabinet,
    last_check: u64,
    #[cfg(all(target_os = "android", feature = "android-jni"))]
    next_rtt: std::time::Instant,
}

impl Link {
    pub fn completed(&self, frame: u64) {
        self.status.metrics.completed(frame);
    }

    pub fn exchange(
        &mut self,
        machine: &mut ArcadeMachine,
        local: Option<ArcadeCabinetFrameInput>,
    ) -> Result<Option<ArcadeCabinetFrameInput>, String> {
        #[cfg(all(target_os = "android", feature = "android-jni"))]
        if std::time::Instant::now() >= self.next_rtt {
            self.status.metrics.sample_rtt(&self.socket);
            self.next_rtt = std::time::Instant::now() + Duration::from_secs(1);
        }
        let frame = machine.frame();
        let packet = self.cabinet.encode(frame, local.map(|pad| pad.player1));
        let mut outgoing = [0; INPUT_BYTES + 32];
        outgoing[..INPUT_BYTES].copy_from_slice(&packet);
        // Both sides have drained the previous frame's audio. Hash once per
        // checkpoint, even if the peers remain paused on that exact frame.
        let length = if frame.is_multiple_of(CHECK_INTERVAL) && frame != self.last_check {
            outgoing[INPUT_BYTES..].copy_from_slice(&state_digest(machine)?);
            self.last_check = frame;
            outgoing.len()
        } else {
            INPUT_BYTES
        };
        let mut incoming = [0; INPUT_BYTES + 32];
        self.runtime.block_on(transfer_frame(
            &mut self.socket,
            &self.status,
            &outgoing[..length],
            &mut incoming[..length],
        ))?;
        if outgoing[INPUT_BYTES..length] != incoming[INPUT_BYTES..length] {
            return Err("双方游戏状态不同步，联机已结束".into());
        }
        if length != INPUT_BYTES {
            self.status.metrics.verified(frame);
        }
        let remote = self
            .cabinet
            .decode(frame, incoming.first_chunk().unwrap())?;
        self.status.playing(remote.is_none());
        let local = self.cabinet.decode(frame, &packet)?;
        Ok(local.zip(remote).map(|(a, b)| self.cabinet.seats(a, b)))
    }
}

async fn transfer_frame(
    socket: &mut TcpStream,
    status: &Status,
    outgoing: &[u8],
    incoming: &mut [u8],
) -> Result<(), &'static str> {
    // A delay can occur halfway through a frame or a state digest. Keep the
    // same read/write future alive so no bytes are replayed or discarded.
    guarded(status, async {
        socket.write_all(outgoing).await?;
        socket.read_exact(incoming).await?;
        Ok(())
    })
    .await
}

async fn guarded<T>(
    status: &Status,
    transfer: impl Future<Output = std::io::Result<T>>,
) -> Result<T, &'static str> {
    let transfer = timeout(PEER_TIMEOUT, transfer);
    tokio::pin!(transfer);
    let mut warned = false;
    loop {
        tokio::select! {
            _ = status.stop.cancelled() => return Err(super::STOPPED),
            result = &mut transfer => return match result {
                Ok(Ok(value)) => Ok(value),
                Ok(Err(_)) => Err("对方已退出或连接中断"),
                Err(_) => Err("网络中断超过 35 秒，联机已结束"),
            },
            _ = sleep(WAIT_NOTICE), if !warned => {
                status.waiting_for_frame();
                warned = true;
            }
        }
    }
}
