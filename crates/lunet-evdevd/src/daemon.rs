use std::io::{self, ErrorKind, Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::time::Duration;

use lunet_input_ring::evdev_model::{
    AXES, EV_ABS, EV_KEY, EV_SYN, EVENT_LEN, GUEST_SOCKET_DIR, KEYS, MAX_SLOTS, MODE_OPEN,
    MODE_QUERY, PadState, STATE_LEN, SYN_DROPPED, SYN_REPORT, axis_index, encode_event, key_index,
};
use lunet_input_ring::pad_diag::Listener;
use lunet_input_ring::{Frame, INPUT_FRAME_VERSION, InputReader, Kind, split_attach_arg};
use lunet_ipc_ring::RingRegion;

const DEFAULT_RING: &str = "/run/lunet/input.ring";
const SOCKET_DIR_ENV: &str = "LUNET_EVDEV_SOCKET_DIR";

fn resolve_socket_dir() -> PathBuf {
    std::env::var(SOCKET_DIR_ENV)
        .ok()
        .map(|v| v.trim().to_owned())
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(GUEST_SOCKET_DIR))
}
/// Wakeup wait budget when no socket write is pending. Input frames arrive via cross-process
/// futex wake in sub-millisecond time; this ceiling only bounds new socket `accept()` latency.
const IDLE_WAIT: Duration = Duration::from_millis(40);
/// Short wait when a client socket backpressured and needs another flush pass.
const FLUSH_WAIT: Duration = Duration::from_millis(1);
const CHILD_POLL_IDLE_INTERVAL: Duration = Duration::from_millis(100);
const HANDSHAKE_TIMEOUT: Duration = Duration::from_millis(50);
/// Unread bytes kept per client before its queue is replaced by `SYN_DROPPED`.
const MAX_PENDING: usize = 64 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ClientRole {
    /// Background Steam client UI (`steam` / `steamwebhelper`). Automatically muted while a
    /// foreground game or Wine/FEX client owns the same evdev slot so in-game button presses
    /// cannot navigate Steam Big Picture or trigger its Stop Game button behind the game.
    SteamUi,
    /// Foreground game, Wine/FEX `winedevice`, or any non-Steam client.
    App,
}

fn is_steam_ui_process(comm: &str, cmdline: &str) -> bool {
    let comm = comm.trim();
    if comm == "steam" || comm == "steamwebhelper" || comm.starts_with("CSteam") {
        return true;
    }
    if let Some(argv0) = cmdline.split('\0').find(|s| !s.is_empty()) {
        let base = argv0.rsplit('/').next().unwrap_or(argv0);
        if base == "steam" || base == "steamwebhelper" {
            return true;
        }
    }
    false
}

fn broadcast_all_enabled() -> bool {
    std::env::var("LUNET_EVDEVD_BROADCAST_ALL")
        .ok()
        .is_some_and(|v| {
            let v = v.trim();
            v == "1" || v.eq_ignore_ascii_case("true") || v.eq_ignore_ascii_case("yes")
        })
}

fn classify_peer(stream: &UnixStream) -> ClientRole {
    if broadcast_all_enabled() {
        return ClientRole::App;
    }
    #[cfg(any(target_os = "linux", target_os = "android"))]
    if let Some(pid) = lunet_ipc_ring::unix_peer_pid(stream) {
        let comm = std::fs::read_to_string(format!("/proc/{pid}/comm")).unwrap_or_default();
        let cmdline = std::fs::read(format!("/proc/{pid}/cmdline"))
            .map(|b| String::from_utf8_lossy(&b).into_owned())
            .unwrap_or_default();
        if is_steam_ui_process(&comm, &cmdline) {
            return ClientRole::SteamUi;
        }
    }
    #[cfg(not(any(target_os = "linux", target_os = "android")))]
    let _ = stream;
    ClientRole::App
}

struct Client {
    stream: UnixStream,
    pending: Vec<u8>,
    /// Bytes of the event stream already written, to keep queue cuts on event boundaries.
    written: u64,
    role: ClientRole,
    /// True while a foreground `App` client holds focus on this slot.
    muted: bool,
}

impl Client {
    fn push(&mut self, event: &[u8; EVENT_LEN], time_ns: u64) {
        if self.pending.len() + EVENT_LEN > MAX_PENDING {
            // Keep only the unwritten tail of a partially written event, then report the loss.
            let partial = (EVENT_LEN - (self.written % EVENT_LEN as u64) as usize) % EVENT_LEN;
            self.pending.truncate(partial.min(self.pending.len()));
            self.pending
                .extend_from_slice(&encode_event(time_ns, EV_SYN, SYN_DROPPED, 0));
        }
        self.pending.extend_from_slice(event);
    }

    /// Release any held buttons/axes on this client so muting never leaves stuck inputs.
    fn release_all(&mut self, state: &PadState, time_ns: u64) {
        let mut emitted = false;
        for (i, &code) in KEYS.iter().enumerate() {
            if state.keys & (1u32 << i) != 0 {
                self.push(&encode_event(time_ns, EV_KEY, code, 0), time_ns);
                emitted = true;
            }
        }
        for (i, axis) in AXES.iter().enumerate() {
            if state.abs[i] != 0 {
                self.push(&encode_event(time_ns, EV_ABS, axis.code, 0), time_ns);
                emitted = true;
            }
        }
        if emitted {
            self.push(&encode_event(time_ns, EV_SYN, SYN_REPORT, 0), time_ns);
        }
    }

    /// False when the client is gone.
    fn flush(&mut self) -> bool {
        while !self.pending.is_empty() {
            match self.stream.write(&self.pending) {
                Ok(0) => return false,
                Ok(n) => {
                    self.pending.drain(..n);
                    self.written += n as u64;
                }
                Err(e) if e.kind() == ErrorKind::WouldBlock => return true,
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                Err(_) => return false,
            }
        }
        true
    }

    /// Drain and drop whatever the client wrote; false on EOF or error.
    fn discard_input(&mut self) -> bool {
        let mut scratch = [0u8; 256];
        loop {
            match self.stream.read(&mut scratch) {
                Ok(0) => return false,
                Ok(_) => {}
                Err(e) if e.kind() == ErrorKind::WouldBlock => return true,
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                Err(_) => return false,
            }
        }
    }
}

struct Slot {
    listener: UnixListener,
    path: PathBuf,
    state: PadState,
    next_seq: u32,
    clients: Vec<Client>,
    /// An event went out since the last `SYN_REPORT`.
    unsynced: bool,
    /// Last monotonic timestamp observed from the input ring, used for synthesized releases.
    last_time_ns: u64,
}

impl Slot {
    fn has_app_client(&self) -> bool {
        self.clients.iter().any(|c| c.role == ClientRole::App)
    }

    /// Enforce foreground focus: whenever any non-Steam `App` client is connected, mute all
    /// `SteamUi` clients (releasing any held keys/axes first); when the last `App` disconnects,
    /// unmute `SteamUi` immediately.
    fn update_focus(&mut self) {
        let app_active = self.has_app_client();
        let mut newly_muted = 0usize;
        let mut newly_unmuted = 0usize;
        for client in &mut self.clients {
            if client.role != ClientRole::SteamUi {
                continue;
            }
            if app_active && !client.muted {
                client.release_all(&self.state, self.last_time_ns);
                client.muted = true;
                newly_muted += 1;
            } else if !app_active && client.muted {
                client.muted = false;
                newly_unmuted += 1;
            }
        }
        if newly_muted > 0 {
            eprintln!(
                "lunet-evdevd: slot {} focus -> app (muted {newly_muted} steam client(s))",
                self.state.slot
            );
        } else if newly_unmuted > 0 {
            eprintln!(
                "lunet-evdevd: slot {} focus -> steam (unmuted {newly_unmuted} steam client(s))",
                self.state.slot
            );
        }
    }

    fn broadcast(&mut self, time_ns: u64, kind: u16, code: u16, value: i32) {
        let event = encode_event(time_ns, kind, code, value);
        for client in &mut self.clients {
            if client.muted {
                continue;
            }
            client.push(&event, time_ns);
        }
    }

    fn accept(&mut self) {
        let mut added = false;
        loop {
            match self.listener.accept() {
                Ok((stream, _)) => {
                    let role = classify_peer(&stream);
                    let start_muted = role == ClientRole::SteamUi && self.has_app_client();
                    let initial_state = if start_muted {
                        PadState {
                            keys: 0,
                            abs: [0; 8],
                            ..self.state
                        }
                    } else {
                        self.state
                    };
                    if let Some(client) = handshake(stream, &initial_state, role, start_muted) {
                        self.clients.push(client);
                        added = true;
                    }
                }
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                Err(_) => break,
            }
        }
        if added {
            self.update_focus();
        }
    }

    fn pump(&mut self) {
        let before = self.clients.len();
        self.clients.retain_mut(|c| c.discard_input() && c.flush());
        if self.clients.len() != before {
            self.update_focus();
        }
    }

    fn close(self) {
        for client in &self.clients {
            let _ = client.stream.shutdown(std::net::Shutdown::Both);
        }
        let _ = std::fs::remove_file(&self.path);
    }
}

/// Read the mode byte, send the state packet; `Some` only for an open (`O`) connection.
fn handshake(
    mut stream: UnixStream,
    state: &PadState,
    role: ClientRole,
    muted: bool,
) -> Option<Client> {
    stream.set_nonblocking(false).ok()?;
    stream.set_read_timeout(Some(HANDSHAKE_TIMEOUT)).ok()?;
    stream.set_write_timeout(Some(HANDSHAKE_TIMEOUT)).ok()?;
    let mut mode = [0u8; 1];
    stream.read_exact(&mut mode).ok()?;
    let packet: [u8; STATE_LEN] = state.encode(INPUT_FRAME_VERSION);
    match mode[0] {
        MODE_OPEN => {
            stream.write_all(&packet).ok()?;
            stream.set_nonblocking(true).ok()?;
            Some(Client {
                stream,
                pending: Vec::new(),
                written: 0,
                role,
                muted,
            })
        }
        MODE_QUERY => {
            let _ = stream.write_all(&packet);
            None
        }
        _ => None,
    }
}

struct Daemon {
    socket_dir: PathBuf,
    slots: Vec<Option<Slot>>,
    diag: Listener,
}

impl Daemon {
    fn new(socket_dir: PathBuf) -> Self {
        Self {
            socket_dir,
            slots: (0..MAX_SLOTS).map(|_| None).collect(),
            diag: Listener::from_env(),
        }
    }

    fn attach(&mut self, frame: &Frame) -> io::Result<()> {
        self.detach(frame.slot);
        let (vendor, product, caps) = split_attach_arg(frame.arg);
        let path = self.socket_dir.join(format!("{}.sock", frame.slot));
        match std::fs::remove_file(&path) {
            Ok(()) => {}
            Err(e) if e.kind() == ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
        let listener = UnixListener::bind(&path)?;
        listener.set_nonblocking(true)?;
        self.slots[usize::from(frame.slot)] = Some(Slot {
            listener,
            path,
            state: PadState {
                slot: frame.slot,
                vendor,
                product,
                caps,
                keys: 0,
                abs: [0; 8],
            },
            next_seq: frame.seq.wrapping_add(1),
            clients: Vec::new(),
            unsynced: false,
            last_time_ns: frame.time_ns,
        });
        Ok(())
    }

    fn detach(&mut self, slot: u8) {
        if let Some(old) = self.slots.get_mut(usize::from(slot)).and_then(Option::take) {
            old.close();
        }
    }

    fn detach_all(&mut self) {
        for slot in 0..MAX_SLOTS as u8 {
            self.detach(slot);
        }
    }

    fn apply(&mut self, frame: Frame) {
        if let Some(line) = self.diag.note_recv(&frame) {
            eprintln!("{line}");
        }
        if frame.kind == Kind::Attach {
            if let Err(e) = self.attach(&frame) {
                eprintln!("lunet-evdevd: slot {} listen failed: {e}", frame.slot);
            }
            return;
        }
        if frame.kind == Kind::Detach {
            self.detach(frame.slot);
            return;
        }
        let Some(slot) = self.slots[usize::from(frame.slot)].as_mut() else {
            return;
        };
        if frame.time_ns != 0 {
            slot.last_time_ns = frame.time_ns;
        }
        if frame.seq != slot.next_seq {
            slot.broadcast(frame.time_ns, EV_SYN, SYN_DROPPED, 0);
            if let Some(line) = self.diag.note_dispatch(
                frame.slot,
                frame.seq,
                EV_SYN,
                SYN_DROPPED,
                0,
                frame.time_ns,
                slot.clients.len(),
            ) {
                eprintln!("{line}");
            }
            slot.unsynced = false;
        }
        slot.next_seq = frame.seq.wrapping_add(1);
        let changed = match frame.kind {
            Kind::Button => key_index(frame.code).is_some_and(|i| {
                let bit = 1u32 << i;
                let keys = if frame.value != 0 {
                    slot.state.keys | bit
                } else {
                    slot.state.keys & !bit
                };
                let changed = keys != slot.state.keys;
                slot.state.keys = keys;
                changed
            }),
            Kind::Axis | Kind::Hat => axis_index(frame.code).is_some_and(|i| {
                let value = frame.value.clamp(AXES[i].min, AXES[i].max);
                let changed = value != slot.state.abs[i];
                slot.state.abs[i] = value;
                changed
            }),
            Kind::State | Kind::Attach | Kind::Detach => false,
        };
        if changed {
            let kind = if frame.kind == Kind::Button {
                EV_KEY
            } else {
                EV_ABS
            };
            let value = match axis_index(frame.code) {
                Some(i) if kind == EV_ABS => slot.state.abs[i],
                _ => i32::from(frame.value != 0),
            };
            slot.broadcast(frame.time_ns, kind, frame.code, value);
            if let Some(line) = self.diag.note_dispatch(
                frame.slot,
                frame.seq,
                kind,
                frame.code,
                value,
                frame.time_ns,
                slot.clients.len(),
            ) {
                eprintln!("{line}");
            }
            slot.unsynced = true;
        }
        if frame.syn && slot.unsynced {
            slot.broadcast(frame.time_ns, EV_SYN, SYN_REPORT, 0);
            slot.unsynced = false;
        }
    }

    /// Serve sockets: accept new connections, flush queues, drop gone clients.
    fn serve(&mut self) {
        for slot in self.slots.iter_mut().flatten() {
            slot.accept();
            slot.pump();
        }
    }
    fn has_pending_output(&self) -> bool {
        self.slots
            .iter()
            .flatten()
            .any(|s| s.clients.iter().any(|c| !c.pending.is_empty()))
    }
}

/// Apply every queued frame; returns `(stream_ok, got_any_frame)`.
fn drain(reader: &InputReader, daemon: &mut Daemon) -> (bool, bool) {
    let mut got = false;
    loop {
        match reader.recv() {
            Ok(Some(frame)) => {
                got = true;
                daemon.apply(frame);
            }
            Ok(None) => return (true, got),
            Err(e) => {
                eprintln!("lunet-evdevd: input ring rejected: {e:?}");
                daemon.detach_all();
                return (false, got);
            }
        }
    }
}

fn exit_code(child: &mut Child) -> Option<i32> {
    match child.try_wait() {
        Ok(Some(status)) => Some(
            status
                .code()
                .or_else(|| status.signal().map(|s| 128 + s))
                .unwrap_or(1),
        ),
        Ok(None) => None,
        Err(_) => Some(1),
    }
}

pub fn run(args: Vec<String>) -> i32 {
    let program: Vec<String> = match args.split_first() {
        Some((first, rest)) if first == "--" => rest.to_vec(),
        None => Vec::new(),
        Some(_) => {
            eprintln!("usage: lunet-evdevd -- <program> [args...]");
            return 2;
        }
    };
    let ring_path = std::env::var("LUNET_INPUT_RING").unwrap_or_else(|_| DEFAULT_RING.into());
    let reader = match RingRegion::attach_file(Path::new(&ring_path))
        .map_err(|e| format!("{e:?}"))
        .and_then(|r| InputReader::attach(r.into_consumer()).map_err(|e| format!("{e:?}")))
    {
        Ok(reader) => reader,
        Err(e) => {
            eprintln!("lunet-evdevd: {ring_path}: {e}");
            return 1;
        }
    };
    let socket_dir = resolve_socket_dir();
    if let Err(e) = std::fs::create_dir_all(&socket_dir) {
        eprintln!("lunet-evdevd: {}: {e}", socket_dir.display());
        return 1;
    }
    let mut daemon = Daemon::new(socket_dir);
    if let Some(line) = daemon.diag.ready_line() {
        eprintln!("{line}");
    }
    let (mut reading, _) = drain(&reader, &mut daemon);

    let mut child = match program.split_first() {
        Some((exe, rest)) => match Command::new(exe).args(rest).spawn() {
            Ok(child) => Some(child),
            Err(e) => {
                eprintln!("lunet-evdevd: spawn {exe}: {e}");
                daemon.detach_all();
                return if e.kind() == ErrorKind::NotFound {
                    127
                } else {
                    126
                };
            }
        },
        None => None,
    };

    let mut last_child_poll = std::time::Instant::now();
    loop {
        let mut active = false;
        if reading {
            let (ok, got) = drain(&reader, &mut daemon);
            reading = ok;
            active |= got;
        }
        daemon.serve();
        let pending = daemon.has_pending_output();
        active |= pending;
        if active || last_child_poll.elapsed() >= CHILD_POLL_IDLE_INTERVAL {
            last_child_poll = std::time::Instant::now();
            if let Some(code) = child.as_mut().and_then(exit_code) {
                daemon.detach_all();
                return code;
            }
        }
        if reading {
            let wait = if pending { FLUSH_WAIT } else { IDLE_WAIT };
            let _ = reader.wait(wait);
        } else {
            std::thread::sleep(IDLE_WAIT);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(kind: Kind, seq: u32, code: u16, value: i32, syn: bool) -> Frame {
        Frame {
            kind,
            slot: 0,
            syn,
            seq,
            time_ns: 1_500_000_000,
            code,
            value,
            arg: 0,
        }
    }

    fn test_daemon() -> Daemon {
        static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("lunet-pad-{}-{n}", std::process::id()));
        std::fs::create_dir(&dir).expect("create socket directory");
        Daemon::new(dir)
    }

    fn finish(mut daemon: Daemon) {
        daemon.detach_all();
        std::fs::remove_dir(daemon.socket_dir).expect("sockets removed on detach");
    }

    fn connect(daemon: &mut Daemon) -> UnixStream {
        let mut peer = UnixStream::connect(daemon.socket_dir.join("0.sock")).expect("connect");
        peer.write_all(&[MODE_OPEN]).expect("open");
        daemon.serve();
        peer.set_nonblocking(true).expect("nonblocking");
        let mut state = [0; STATE_LEN];
        peer.read_exact(&mut state).expect("initial pad state");
        assert_eq!(
            state,
            daemon.slots[0]
                .as_ref()
                .unwrap()
                .state
                .encode(INPUT_FRAME_VERSION)
        );
        peer
    }

    fn slot_with_client() -> (Daemon, UnixStream) {
        let mut daemon = test_daemon();
        daemon
            .attach(&frame(Kind::Attach, 0, 0, 0, false))
            .expect("attach");
        let peer = connect(&mut daemon);
        (daemon, peer)
    }

    fn events(stream: &mut UnixStream, daemon: &mut Daemon) -> Vec<(u16, u16, i32)> {
        daemon.serve();
        let mut raw = Vec::new();
        let pending = stream
            .read_to_end(&mut raw)
            .expect_err("connection remains open");
        assert_eq!(pending.kind(), ErrorKind::WouldBlock);
        assert_eq!(raw.len() % EVENT_LEN, 0);
        raw.chunks_exact(EVENT_LEN)
            .map(|e| {
                (
                    u16::from_le_bytes([e[16], e[17]]),
                    u16::from_le_bytes([e[18], e[19]]),
                    i32::from_le_bytes([e[20], e[21], e[22], e[23]]),
                )
            })
            .collect()
    }

    #[test]
    fn changes_become_events_and_duplicates_are_filtered() {
        let (mut daemon, mut peer) = slot_with_client();
        daemon.apply(frame(Kind::Button, 1, KEYS[0], 1, true));
        daemon.apply(frame(Kind::Button, 2, KEYS[0], 1, true));
        daemon.apply(frame(Kind::Axis, 3, AXES[0].code, -40000, true));
        assert_eq!(
            events(&mut peer, &mut daemon),
            vec![
                (EV_KEY, KEYS[0], 1),
                (EV_SYN, SYN_REPORT, 0),
                (EV_ABS, AXES[0].code, -32768),
                (EV_SYN, SYN_REPORT, 0),
            ]
        );
        finish(daemon);
    }

    #[test]
    fn a_seq_gap_reports_syn_dropped() {
        let (mut daemon, mut peer) = slot_with_client();
        daemon.apply(frame(Kind::Button, 5, KEYS[1], 1, true));
        assert_eq!(
            events(&mut peer, &mut daemon),
            vec![
                (EV_SYN, SYN_DROPPED, 0),
                (EV_KEY, KEYS[1], 1),
                (EV_SYN, SYN_REPORT, 0)
            ]
        );
        finish(daemon);
    }

    #[test]
    fn detach_closes_clients() {
        let (mut daemon, mut peer) = slot_with_client();
        daemon.apply(frame(Kind::Detach, 1, 0, 0, false));
        let mut buf = [0u8; 8];
        assert_eq!(peer.read(&mut buf).expect("eof"), 0);
        finish(daemon);
    }

    #[test]
    fn steam_ui_classifier_distinguishes_steam_from_games() {
        assert!(is_steam_ui_process("steam\n", "/opt/steam/steamrtarm64/steam\0-gamepadui\0"));
        assert!(is_steam_ui_process("steamwebhelper", "/opt/steam/steamrtarm64/steamwebhelper\0"));
        assert!(is_steam_ui_process("CSteamControlle", "/opt/steam/steamrtarm64/steam\0"));
        assert!(!is_steam_ui_process(
            "FEXInterpreter\n",
            "FEXInterpreter\0/opt/lunet/wine/bin/wine\0winedevice.exe\0"
        ));
        assert!(!is_steam_ui_process(
            "HeaveHo.exe",
            "/opt/steam/steamapps/common/Heave Ho/HeaveHo.exe\0"
        ));
    }

    #[test]
    fn app_client_mutes_steam_with_neutral_release_and_restores_on_disconnect() {
        let (mut daemon, mut steam_peer) = slot_with_client();
        // The peer runs in this test process. Only its Steam identity is simulated.
        daemon.slots[0].as_mut().unwrap().clients[0].role = ClientRole::SteamUi;

        // Steam alone receives input normally.
        daemon.apply(frame(Kind::Button, 1, KEYS[0], 1, true));
        daemon.apply(frame(Kind::Axis, 2, AXES[0].code, 16000, true));
        assert_eq!(
            events(&mut steam_peer, &mut daemon),
            vec![
                (EV_KEY, KEYS[0], 1),
                (EV_SYN, SYN_REPORT, 0),
                (EV_ABS, AXES[0].code, 16000),
                (EV_SYN, SYN_REPORT, 0),
            ]
        );

        // A game / Wine client joins: Steam receives neutral releases for held key & axis,
        // then is muted while the game owns input.
        let mut app_peer = connect(&mut daemon);
        assert_eq!(
            events(&mut steam_peer, &mut daemon),
            vec![
                (EV_KEY, KEYS[0], 0),
                (EV_ABS, AXES[0].code, 0),
                (EV_SYN, SYN_REPORT, 0),
            ]
        );

        // Subsequent inputs reach ONLY the game, never Steam.
        daemon.apply(frame(Kind::Button, 3, KEYS[1], 1, true));
        assert_eq!(events(&mut steam_peer, &mut daemon), vec![]);
        assert_eq!(
            events(&mut app_peer, &mut daemon),
            vec![(EV_KEY, KEYS[1], 1), (EV_SYN, SYN_REPORT, 0)]
        );

        // Game disconnects: Steam regains input immediately.
        drop(app_peer);
        daemon.serve();
        daemon.apply(frame(Kind::Button, 4, KEYS[1], 0, true));
        assert_eq!(
            events(&mut steam_peer, &mut daemon),
            vec![(EV_KEY, KEYS[1], 0), (EV_SYN, SYN_REPORT, 0)]
        );
        finish(daemon);
    }

    #[test]
    fn attach_binds_socket_in_configured_socket_dir() {
        let mut daemon = test_daemon();
        let path = daemon.socket_dir.join("0.sock");
        daemon.apply(frame(Kind::Attach, 0, 0, 0, false));
        assert!(path.exists());
        finish(daemon);
        assert!(!path.exists());
    }
}
