//! A single worker owns the board, its frame clock and optional LAN link.
//! No desktop process or guest runtime is involved.

mod av;
mod lan;
mod state;
#[cfg(test)]
mod tests;

pub(super) use av::Frame;
use av::{Audio, Gate};
pub(super) use lan::Config as LanConfig;
use lgemu_arcade::{
    ArcadeBoardDescriptor, ArcadeBoardId, ArcadeLocalFirmware, ArcadeMachine, ArcadeMedia,
    product_board_descriptor, require_cps1_local_launch_support,
};
use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex, OnceLock, mpsc},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

/// Inspect through the same strict loader used at launch. A cartridge can be
/// imported before the user supplies its separate motherboard firmware.
pub(super) fn inspect(path: &Path) -> Result<String, String> {
    let media = ArcadeMedia::from_path(path).map_err(media_error)?;
    let board = product_board_descriptor(media.board_id()).ok_or("这块街机主板暂不支持运行")?;
    let players = panel_players(board, media.layout_id());
    let mut buttons = board.input.action_button_count;
    let title = match media.board_id() {
        ArcadeBoardId::LgarcM68kV1 => media.into_machine()?.game_title().to_owned(),
        id => {
            let layout = media.layout_id().ok_or("无法确认街机游戏版本")?;
            if id == ArcadeBoardId::CapcomCps1 {
                let (title, actions) = cps1_panel(layout)?;
                buttons = actions;
                title.to_owned()
            } else {
                layout.to_owned()
            }
        }
    };
    Ok(serde_json::json!({
        "title": title,
        "board": board.display_name,
        "buttons": buttons,
        "players": players,
    })
    .to_string())
}

// The PGM motherboard has four wired seats, including on games with a
// two-player panel. Use the verified layout for both import and launch.
fn panel_players(board: &ArcadeBoardDescriptor, layout: Option<&str>) -> u8 {
    let seats = match (board.id, layout) {
        (ArcadeBoardId::IgsPgm, Some("kovsh" | "kov2" | "orlegend" | "olds103t")) => 4,
        _ => 2,
    };
    board.input.local_player_count.min(seats)
}

/// Use the same technical check as the CPS-1 adapter, including QSound.
/// A cabinet's actual button count can be smaller than the board maximum.
fn cps1_panel(layout: &str) -> Result<(&'static str, u8), String> {
    let set = require_cps1_local_launch_support(layout).map_err(|e| {
        format!(
            "暂不支持这款 CPS-1 游戏的机板配置（{layout}，{}）",
            e.code()
        )
    })?;
    Ok((
        set.title,
        set.runtime_profile.input.action_buttons_per_player(),
    ))
}

// Localize only a board's own diagnosis, never the file name alone. In
// particular a malformed ZIP named kov.zip must keep its real parse error.
fn media_error(message: String) -> String {
    if message == "PGM: ZIP contains no files" {
        "ZIP 中没有文件，请检查压缩包内容。".into()
    } else if message.starts_with("PGM: ZIP filename suggests ") {
        "仅凭文件名无法确认游戏。ZIP 中未识别到 PGM 卡带的图形或声音文件名，请核对压缩包。".into()
    } else if message.starts_with("PGM: kov requires ") {
        "当前核心尚不支持《三国战纪》初代（kov）的原版 IGS027A 卡带。单独导入主板固件无法启动此版本。".into()
    } else if message.starts_with("PGM motherboard firmware pgm.zip:")
        || (message.starts_with("PGM: PGM media for '")
            && message.contains("': PGM motherboard firmware pgm.zip:"))
    {
        "未找到可用的 PGM 主板固件。请导入完整的 pgm.zip。".into()
    } else {
        message
    }
}

pub(super) fn validate_firmware(path: &Path) -> Result<(), String> {
    let candidate = [
        ArcadeBoardId::CapcomCps2,
        ArcadeBoardId::SnkNeoGeoMvs,
        ArcadeBoardId::IgsPgm,
    ]
    .into_iter()
    .flat_map(ArcadeLocalFirmware::candidates)
    .find(|f| path.file_name().and_then(|n| n.to_str()) == Some(f.file_name()))
    .ok_or("无法识别街机固件文件名")?;
    let len = path.metadata().map_err(|e| e.to_string())?.len();
    if len == 0 || len > candidate.max_bytes() {
        return Err("街机固件大小不符合要求".into());
    }
    candidate.validate(path).map_err(media_error)
}

// The UI transfers a window, never a live EGL context. The factory and the
// resulting presenter are both invoked (and the latter dropped) on the board thread.
pub(super) type Presenter = Box<dyn FnMut(&Frame<'_>) -> Result<(), String>>;
pub(super) type Surface = Box<dyn FnOnce() -> Presenter + Send>;
const STOPPED: &str = "街机会话已结束";

#[derive(Default)]
enum SurfaceUpdate {
    #[default]
    Unchanged,
    Replace(Option<Surface>),
}

#[derive(Default)]
struct Shared {
    // Held only while touching the native window, never while stepping a board
    // or doing file I/O. Returning from surfaceDestroyed must end all writes.
    surface: Mutex<SurfaceUpdate>,
    gate: Mutex<Gate>,
    failure: OnceLock<String>,
}

enum Command {
    Refresh,
    Save(PathBuf, mpsc::Sender<Result<(), String>>),
    Load(PathBuf, mpsc::Sender<Result<(), String>>),
    Stop,
}

#[derive(Clone)]
pub(super) struct Controller {
    shared: Arc<Shared>,
    commands: mpsc::Sender<Command>,
    lan: Option<Arc<lan::Status>>,
    pub local_players: u8,
}

impl Controller {
    fn send(&self, command: Command) -> Result<(), String> {
        self.commands.send(command).map_err(|_| STOPPED.to_owned())
    }

    pub(super) fn set_surface(&self, window: Option<Surface>) -> Result<(), String> {
        let mut current = self.shared.surface.lock().map_err(|_| STOPPED)?;
        let attached = window.is_some();
        *current = SurfaceUpdate::Replace(window);
        self.shared
            .gate
            .lock()
            .map_err(|_| STOPPED)?
            .attach(attached);
        self.send(Command::Refresh)
    }

    pub(super) fn set_paused(&self, paused: bool) -> Result<(), String> {
        self.shared.gate.lock().map_err(|_| STOPPED)?.pause(paused);
        self.send(Command::Refresh)
    }

    pub(super) fn set_pad(&self, p1: u32, p2: u32) -> Result<(), String> {
        self.set_pads([p1, p2, 0, 0])
    }

    pub(super) fn set_pads(&self, mut pads: [u32; 4]) -> Result<(), String> {
        pads[usize::from(self.local_players)..].fill(0);
        let mut gate = self.shared.gate.lock().map_err(|_| STOPPED)?;
        if self.local_players > 2 {
            gate.buttons4(pads);
        } else {
            gate.buttons([pads[0], pads[1]]);
        }
        Ok(())
    }

    pub(super) fn poll_audio(&self) -> Result<Vec<i16>, String> {
        Ok(self.shared.gate.lock().map_err(|_| STOPPED)?.take())
    }

    pub(super) fn lan_status(&self) -> Result<u8, String> {
        self.lan
            .as_ref()
            .map(|status| status.phase())
            .ok_or_else(|| "当前不是联机游戏".into())
    }

    pub(super) fn lan_metrics(&self) -> Result<[i64; 8], String> {
        self.lan
            .as_ref()
            .map(|status| status.metrics.snapshot())
            .ok_or_else(|| "当前不是联机游戏".into())
    }

    pub(super) fn lan_room_action(&self, action: i32) -> Result<(), String> {
        if let Some(lan) = &self.lan
            && (action == 2 || self.shared.gate.lock().map_err(|_| STOPPED)?.running())
        {
            lan.action(action);
        }
        Ok(())
    }

    /// Called on the Activity's serial I/O executor, never the UI or audio
    /// thread. Dropping the worker also disconnects all outstanding replies.
    pub(super) fn state(&self, path: PathBuf, save: bool) -> Result<(), String> {
        if self.lan.is_some() {
            return Err("联机时无法存档或读档".into());
        }
        let (reply, answer) = mpsc::channel();
        self.send(if save {
            Command::Save(path, reply)
        } else {
            Command::Load(path, reply)
        })?;
        answer.recv().map_err(|_| STOPPED)?
    }
}

pub(super) struct Session {
    pub controller: Controller,
    worker: JoinHandle<()>,
}

impl Session {
    #[cfg(test)]
    pub(super) fn start(path: PathBuf) -> Result<Self, String> {
        Self::open(path, None)
    }

    pub(super) fn open(path: PathBuf, config: Option<LanConfig>) -> Result<Self, String> {
        let mut shared = Shared::default();
        if config.is_some() {
            shared.gate.get_mut().map_err(|_| STOPPED)?.enable_lan();
        }
        let shared = Arc::new(shared);
        let (commands, incoming) = mpsc::channel();
        let lan = config.as_ref().map(|cfg| Arc::new(lan::Status::new(cfg)));
        let control_shared = Arc::clone(&shared);
        let control_lan = lan.clone();
        let (ready, result) = mpsc::channel();
        // Construct on the native worker too. Board initialization and state
        // codecs must not consume the much smaller Android Java thread stack.
        let worker = thread::Builder::new()
            .name("lunet-arcade".into())
            .stack_size(16 * 1024 * 1024)
            .spawn(move || {
                let machine = match ArcadeMachine::from_path(&path) {
                    Ok(machine) => machine,
                    Err(message) if message.starts_with("NeoGeo MVS system firmware is required") => {
                        let _ = ready.send(Err(
                            "未找到可用的 Neo Geo 主板固件。请先导入匹配的 neogeo.zip 或 aes.zip，然后重试。".into(),
                        ));
                        return;
                    }
                    Err(message) => {
                        let _ = ready.send(Err(media_error(message)));
                        return;
                    }
                };
                let invitation = match config.map(|cfg| lan::Invitation::prepare(cfg, &machine)).transpose() {
                    Ok(value) => value,
                    Err(message) => {
                        let _ = ready.send(Err(message));
                        return;
                    }
                };
                let players = if invitation.is_some() {
                    1 // Each peer supplies only its own pad to the two-seat link.
                } else {
                    panel_players(machine.board_descriptor(), machine.media_layout_id())
                };
                if ready.send(Ok(players)).is_err() {
                    return;
                }
                let link = invitation
                    .zip(lan)
                    .map(|(room, status)| room.connect(status, &shared))
                    .transpose();
                if let Err(message) = link.and_then(|peer| drive(machine, &shared, incoming, peer)) {
                    let _ = shared.failure.set(message);
                }
            })
            .map_err(|e| e.to_string())?;
        let local_players = result.recv().map_err(|_| "街机引擎启动失败")??;
        let controller = Controller {
            shared: control_shared,
            commands,
            lan: control_lan,
            local_players,
        };
        Ok(Self { controller, worker })
    }

    pub(super) fn status(&self) -> String {
        if let Some(message) = self.controller.shared.failure.get() {
            message.clone()
        } else if self.worker.is_finished() {
            STOPPED.into()
        } else {
            String::new()
        }
    }

    pub(super) fn stop(self) -> Result<(), String> {
        if let Some(status) = &self.controller.lan {
            status.stop.cancel();
        }
        // An already failed worker may have dropped the receiver.
        let _ = self.controller.send(Command::Stop);
        self.worker
            .join()
            .map_err(|_| "街机引擎异常退出".to_owned())
    }
}

fn present(
    shared: &Shared,
    display: &mut Option<Presenter>,
    machine: Option<&ArcadeMachine>,
) -> Result<(), String> {
    // Hold through submission so a detach can never race a swap. A slow save
    // or load on this thread need not block surfaceDestroyed on the UI thread.
    let mut update = shared.surface.lock().map_err(|_| STOPPED)?;
    if let SurfaceUpdate::Replace(next) = std::mem::take(&mut *update) {
        *display = None;
        *display = next.map(|open| open());
    }
    if let (Some(display), Some(machine)) = (display, machine) {
        display(&Frame::from_machine(machine)?)?;
    }
    Ok(())
}

fn drive(
    mut machine: ArcadeMachine,
    shared: &Shared,
    commands: mpsc::Receiver<Command>,
    mut peer: Option<lan::Link>,
) -> Result<(), String> {
    let timing = machine.board_descriptor().timing;
    let period = Duration::from_secs_f64(
        f64::from(timing.frame_rate_denominator) / f64::from(timing.frame_rate_numerator),
    );
    let mut audio = Audio::new(machine.audio_spec());
    let mut display = None;
    let mut deadline = Instant::now();
    loop {
        // While detached/paused, sleep until a change or a snapshot request.
        // Commands also wake the paced wait, including stop on Activity exit.
        let running = shared.gate.lock().map_err(|_| STOPPED)?.running();
        let command = if running || peer.is_some() {
            match commands.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
                Ok(command) => Some(command),
                Err(mpsc::RecvTimeoutError::Timeout) => None,
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
        } else {
            match commands.recv() {
                Ok(command) => Some(command),
                Err(_) => break,
            }
        };
        match command {
            Some(Command::Stop) => break,
            Some(Command::Save(path, reply)) => {
                let _ = reply.send(state::save(&machine, &path));
                continue;
            }
            Some(Command::Load(path, reply)) => {
                let result = state::load(&mut machine, &path);
                if result.is_ok() {
                    audio = Audio::new(machine.audio_spec());
                    shared.gate.lock().map_err(|_| STOPPED)?.reset();
                    deadline = Instant::now();
                    present(shared, &mut display, Some(&machine))?;
                }
                let _ = reply.send(result);
                continue;
            }
            Some(Command::Refresh) => {
                deadline = Instant::now();
                let redraw =
                    machine.frame() != 0 && !shared.gate.lock().map_err(|_| STOPPED)?.running();
                present(shared, &mut display, redraw.then_some(&machine))?;
                continue;
            }
            None => {}
        }
        let sample = shared.gate.lock().map_err(|_| STOPPED)?.sample();
        let input = if let Some(link) = &mut peer {
            // Keep exchanging pause markers without advancing the board
            // until both players have a foreground surface.
            let Some(input) = link.exchange(&mut machine, sample)? else {
                deadline = Instant::now() + Duration::from_millis(100);
                continue;
            };
            input
        } else {
            let Some(input) = sample else { continue };
            input
        };
        machine.run_frame(input)?;
        if let Some(link) = &peer {
            link.completed(machine.frame());
        }
        let pcm = audio.process(&machine.drain_audio_samples());
        {
            let mut gate = shared.gate.lock().map_err(|_| STOPPED)?;
            if peer.is_some() {
                gate.commit_lan_frame();
            }
            gate.push(pcm);
        }
        present(shared, &mut display, Some(&machine))?;
        deadline += period;
        let now = Instant::now();
        if now.saturating_duration_since(deadline) > 3 * period {
            deadline = now;
        }
    }
    Ok(())
}
