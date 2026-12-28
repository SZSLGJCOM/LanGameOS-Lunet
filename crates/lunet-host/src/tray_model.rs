//! What the background host's notification-area icon shows and offers, kept free of Win32 so
//! it can be tested without a desktop session. `win/tray.rs` draws it.

use std::collections::HashSet;

use crate::{
    host_state::PendingPairingView,
    host_status::HostErrorCode,
    settings_model::{StartSettings, TrustedDevice},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    /// Probing the display, loading the identity and binding the listener.
    Starting,
    /// Listening; pairing information is published.
    Serving,
    /// Startup failed; the icon stays so the operator sees why, and can stop the host.
    Failed(HostErrorCode),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Snapshot {
    pub phase: Phase,
    pub pairing_uri: Option<String>,
    /// Names of receivers with a live session.
    pub receivers: Vec<String>,
    pub pending: Vec<PendingPairingView>,
}

impl Snapshot {
    pub fn starting() -> Self {
        Self {
            phase: Phase::Starting,
            pairing_uri: None,
            receivers: Vec::new(),
            pending: Vec::new(),
        }
    }

    fn waiting(&self) -> impl Iterator<Item = &PendingPairingView> {
        self.pending.iter().filter(|request| !request.approved)
    }

    pub fn first_waiting(&self) -> Option<&PendingPairingView> {
        self.waiting().next()
    }
}

/// The host the tray and its settings window report on and act for. Approval goes through the
/// same full-code check as `approve CODE`; the tray only supplies the code the operator
/// compared. Revocation is the same `HostState::revoke` as the console `revoke`.
pub trait TrayHost: Send + Sync + 'static {
    fn snapshot(&self) -> Snapshot;
    fn approve(&self, code: &str) -> usize;
    fn reject(&self, code: &str) -> usize;
    fn stop(&self);
    /// Trusted receivers; empty while starting.
    fn devices(&self) -> Result<Vec<TrustedDevice>, String>;
    fn revoke(&self, fingerprint: &str) -> Result<bool, String>;
    /// Options the listener started with; `None` while starting.
    fn start_settings(&self) -> Option<StartSettings>;
    /// Ends every live session; the receivers stay trusted. `0` if none were live.
    fn disconnect_current(&self) -> usize {
        0
    }
}

/// Icon variant; the dot in the icon's corner shows it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Starting,
    Idle,
    Streaming,
    PairingRequest,
    Failed,
}

impl Status {
    pub const ALL: [Status; 5] = [
        Status::Starting,
        Status::Idle,
        Status::Streaming,
        Status::PairingRequest,
        Status::Failed,
    ];

    pub fn of(snapshot: &Snapshot) -> Self {
        if matches!(snapshot.phase, Phase::Failed(_)) {
            Status::Failed
        } else if snapshot.first_waiting().is_some() {
            Status::PairingRequest
        } else if snapshot.phase == Phase::Starting {
            Status::Starting
        } else if snapshot.receivers.is_empty() {
            Status::Idle
        } else {
            Status::Streaming
        }
    }

    pub fn index(self) -> usize {
        self as usize
    }
}

pub fn display_name(name: &str) -> &str {
    if name.trim().is_empty() {
        "未命名设备"
    } else {
        name
    }
}

pub fn status_text(snapshot: &Snapshot) -> String {
    match snapshot.phase {
        Phase::Starting => "LanGameOS Lunet：正在启动…".to_owned(),
        Phase::Failed(HostErrorCode::StartupFailed) => "LanGameOS Lunet：启动失败".to_owned(),
        Phase::Failed(code) => format!("LanGameOS Lunet：启动失败（{}）", code.label()),
        Phase::Serving if snapshot.receivers.is_empty() => {
            "LanGameOS Lunet：运行中，等待手机连接".to_owned()
        }
        Phase::Serving => format!(
            "LanGameOS Lunet：正在串流到 {}",
            snapshot
                .receivers
                .iter()
                .map(|name| display_name(name))
                .collect::<Vec<_>>()
                .join("、")
        ),
    }
}

/// Notification-area tooltip; Windows keeps at most 127 UTF-16 units.
pub fn tooltip(snapshot: &Snapshot) -> String {
    let mut text = status_text(snapshot);
    let waiting = snapshot.waiting().count();
    if waiting > 0 {
        text.push_str(&format!("\n{waiting} 个配对请求待确认"));
    }
    truncate_utf16(&text, 127)
}

pub fn truncate_utf16(text: &str, limit: usize) -> String {
    let mut used = 0;
    text.chars()
        .take_while(|character| {
            used += character.len_utf16();
            used <= limit
        })
        .collect()
}

/// `0123456789abcdef…` as `0123 4567 89ab cdef …` for comparison by eye.
pub fn group_code(code: &str) -> String {
    code.chars()
        .collect::<Vec<_>>()
        .chunks(4)
        .map(|group| group.iter().collect::<String>())
        .collect::<Vec<_>>()
        .join(" ")
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    Review(String),
    /// Opens or focuses `lunet-host-ui`; without WebView2 (or if it cannot start) the Win32
    /// settings window is the fallback.
    OpenWindow,
    ShowPairing,
    DisconnectCurrent,
    CopyPairing,
    OpenFolder,
    Stop,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MenuEntry {
    Label(String),
    Separator,
    Item {
        label: String,
        command: Command,
        enabled: bool,
        default: bool,
    },
}

/// `&` marks a mnemonic in Win32 menus; device names are shown literally.
fn menu_text(text: &str) -> String {
    text.replace('&', "&&")
}

const MAX_MENU_REQUESTS: usize = 8;

pub fn menu_entries(snapshot: &Snapshot) -> Vec<MenuEntry> {
    let mut entries = vec![
        MenuEntry::Label(menu_text(&status_text(snapshot))),
        MenuEntry::Separator,
    ];
    let mut first = true;
    for request in snapshot.pending.iter().take(MAX_MENU_REQUESTS) {
        let name = menu_text(display_name(&request.client_name));
        if request.approved {
            entries.push(MenuEntry::Label(format!(
                "已批准「{name}」，等待手机完成配对"
            )));
        } else {
            entries.push(MenuEntry::Item {
                label: format!("确认配对请求：「{name}」…"),
                command: Command::Review(request.request_id.clone()),
                enabled: true,
                default: first,
            });
            first = false;
        }
    }
    if !snapshot.pending.is_empty() {
        entries.push(MenuEntry::Separator);
    }
    let pairing = snapshot.pairing_uri.is_some();
    let streaming = !snapshot.receivers.is_empty();
    entries.extend([
        MenuEntry::Item {
            label: "打开 LanGameOS Lunet".to_owned(),
            command: Command::OpenWindow,
            enabled: true,
            default: first,
        },
        MenuEntry::Item {
            label: "断开当前会话".to_owned(),
            command: Command::DisconnectCurrent,
            enabled: streaming,
            default: false,
        },
        MenuEntry::Item {
            label: "显示配对二维码".to_owned(),
            command: Command::ShowPairing,
            enabled: pairing,
            default: false,
        },
        MenuEntry::Item {
            label: "复制配对串".to_owned(),
            command: Command::CopyPairing,
            enabled: pairing,
            default: false,
        },
        MenuEntry::Item {
            label: "打开主机文件夹（日志）".to_owned(),
            command: Command::OpenFolder,
            enabled: true,
            default: false,
        },
        MenuEntry::Separator,
        MenuEntry::Item {
            label: "停止主机…".to_owned(),
            command: Command::Stop,
            enabled: true,
            default: false,
        },
    ]);
    entries
}

/// What "open the host window" ended in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowOpen {
    /// `lunet-host-ui` was started or brought forward.
    Window,
    /// No WebView2 / no `lunet-host-ui.exe`, or it could not start: use the Win32 settings window.
    SettingsFallback,
}

/// The tray's "open the host window" decision. `launch` runs only when the window process is
/// available (executable present and WebView2 installed) and reports whether it started.
pub fn open_window_or_settings(ui_available: bool, launch: impl FnOnce() -> bool) -> WindowOpen {
    if ui_available && launch() {
        WindowOpen::Window
    } else {
        WindowOpen::SettingsFallback
    }
}

pub fn new_requests<'a>(
    notified: &HashSet<String>,
    snapshot: &'a Snapshot,
) -> Vec<&'a PendingPairingView> {
    snapshot
        .waiting()
        .filter(|request| !notified.contains(&request.request_id))
        .collect()
}

pub fn request_notice(request: &PendingPairingView) -> (String, String) {
    (
        "LanGameOS Lunet：新的配对请求".to_owned(),
        format!(
            "「{}」请求与这台电脑配对。点击此通知或托盘图标核对核验码。",
            display_name(&request.client_name)
        ),
    )
}

pub const APPROVAL_TITLE: &str = "LanGameOS Lunet · 配对请求";

pub fn approval_prompt(request: &PendingPairingView) -> String {
    format!(
        "「{}」请求与这台电脑配对。\n\n核验码：\n{}\n\n\
         只有手机上显示的核验码与上面完全一致时，才点「是」批准。\n\
         不认识这台设备或核验码不一致，请点「否」拒绝。\n\n\
         是 = 批准　　否 = 拒绝　　取消 = 稍后再说",
        display_name(&request.client_name),
        group_code(&request.code)
    )
}

pub const STOP_PROMPT: &str = "停止 LanGameOS Lunet 串流主机？\n\n手机将无法连接这台电脑，直到运行 lunet-host start \
     或下次登录 Windows。登录自启动和已配对的设备都会保留。";

// Use the same LanGameOS artwork as the window, on graphite for light taskbars.
const BACKGROUND: [u8; 3] = [0x14; 3];

pub fn tray_symbol() -> Result<ico::IconImage, String> {
    let bytes = include_bytes!("../../lunet-host-ui/icons/icon.ico");
    let icons = ico::IconDir::read(std::io::Cursor::new(bytes))
        .map_err(|err| format!("tray icon: {err}"))?;
    icons.entries().iter()
        .max_by_key(|entry| entry.width())
        .ok_or_else(|| "tray icon: missing LanGameOS symbol".to_owned())?
        .decode()
        .map_err(|err| format!("tray icon: {err}"))
}

fn dot_color(status: Status) -> [u8; 3] {
    match status {
        Status::Starting => [0x9c, 0xa3, 0xaf],
        Status::Idle => [0x3b, 0x82, 0xf6],
        Status::Streaming => [0x22, 0xc5, 0x5e],
        Status::PairingRequest => [0xf5, 0x9e, 0x0b],
        Status::Failed => [0xef, 0x44, 0x44],
    }
}

/// Colour at a point of the unit square, if anything is drawn there.
fn sample(u: f32, v: f32, status: Status, symbol: &ico::IconImage) -> Option<[u8; 3]> {
    let inside = |cx: f32, cy: f32, r: f32| (u - cx).powi(2) + (v - cy).powi(2) <= r * r;
    if inside(0.77, 0.77, 0.17) {
        return Some(dot_color(status));
    }
    if inside(0.77, 0.77, 0.23) {
        return Some(BACKGROUND);
    }
    let (half, radius) = (0.47, 0.2);
    let dx = ((u - 0.5).abs() - (half - radius)).max(0.0);
    let dy = ((v - 0.5).abs() - (half - radius)).max(0.0);
    if (u - 0.5).abs() > half || (v - 0.5).abs() > half || dx * dx + dy * dy > radius * radius {
        return None;
    }
    let x = (u * symbol.width() as f32) as usize;
    let y = (v * symbol.height() as f32) as usize;
    let offset = (y * symbol.width() as usize + x) * 4;
    let rgba = &symbol.rgba_data()[offset..offset + 4];
    let alpha = u16::from(rgba[3]);
    Some(std::array::from_fn(|i| {
        ((u16::from(rgba[i]) * alpha + u16::from(BACKGROUND[i]) * (255 - alpha)) / 255) as u8
    }))
}

/// Top-down BGRA pixels (straight alpha), 4×4 supersampled.
pub fn icon_pixels(size: usize, status: Status, symbol: &ico::IconImage) -> Vec<u32> {
    const SAMPLES: usize = 4;
    let mut pixels = Vec::with_capacity(size * size);
    for y in 0..size {
        for x in 0..size {
            let (mut sum, mut covered) = ([0u32; 3], 0u32);
            for sy in 0..SAMPLES {
                for sx in 0..SAMPLES {
                    let u = (x as f32 + (sx as f32 + 0.5) / SAMPLES as f32) / size as f32;
                    let v = (y as f32 + (sy as f32 + 0.5) / SAMPLES as f32) / size as f32;
                    if let Some(color) = sample(u, v, status, symbol) {
                        for channel in 0..3 {
                            sum[channel] += u32::from(color[channel]);
                        }
                        covered += 1;
                    }
                }
            }
            pixels.push(if covered == 0 {
                0
            } else {
                let alpha = covered * 255 / (SAMPLES * SAMPLES) as u32;
                let [r, g, b] = sum.map(|channel| channel / covered);
                (alpha << 24) | (r << 16) | (g << 8) | b
            });
        }
    }
    pixels
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn without_webview2_the_tray_opens_the_old_settings_window_without_launching() {
        let mut launched = false;
        let outcome = open_window_or_settings(false, || {
            launched = true;
            true
        });
        assert_eq!(outcome, WindowOpen::SettingsFallback);
        assert!(!launched, "lunet-host-ui must not be started without WebView2");
    }

    #[test]
    fn a_window_that_fails_to_start_falls_back_to_the_old_settings_window() {
        let mut attempts = 0;
        let outcome = open_window_or_settings(true, || {
            attempts += 1;
            false
        });
        assert_eq!(outcome, WindowOpen::SettingsFallback);
        assert_eq!(attempts, 1);
    }

    #[test]
    fn a_started_window_needs_no_settings_fallback() {
        let mut attempts = 0;
        let outcome = open_window_or_settings(true, || {
            attempts += 1;
            true
        });
        assert_eq!(outcome, WindowOpen::Window);
        assert_eq!(attempts, 1);
    }

    fn request(id: &str, name: &str, approved: bool) -> PendingPairingView {
        PendingPairingView {
            request_id: id.to_owned(),
            client_name: name.to_owned(),
            code: "0123456789abcdef0123456789abcdef".to_owned(),
            approved,
        }
    }

    fn serving(pending: Vec<PendingPairingView>, receivers: Vec<String>) -> Snapshot {
        Snapshot {
            phase: Phase::Serving,
            pairing_uri: Some("lunet://pair?x".to_owned()),
            receivers,
            pending,
        }
    }

    #[test]
    fn status_follows_phase_sessions_and_waiting_requests() {
        assert_eq!(Status::of(&Snapshot::starting()), Status::Starting);
        assert_eq!(status_text(&Snapshot::starting()), "LanGameOS Lunet：正在启动…");
        let idle = serving(Vec::new(), Vec::new());
        assert_eq!(Status::of(&idle), Status::Idle);
        assert_eq!(tooltip(&idle), "LanGameOS Lunet：运行中，等待手机连接");
        let streaming = serving(vec![request("a", "Pixel", true)], vec!["Pixel".into()]);
        assert_eq!(Status::of(&streaming), Status::Streaming);
        assert_eq!(status_text(&streaming), "LanGameOS Lunet：正在串流到 Pixel");
        let asking = serving(vec![request("a", "", false)], Vec::new());
        assert_eq!(Status::of(&asking), Status::PairingRequest);
        let failed = Snapshot {
            phase: Phase::Failed(HostErrorCode::PortInUse),
            ..asking.clone()
        };
        assert_eq!(
            Status::of(&failed),
            Status::Failed,
            "failure outranks requests"
        );
        assert_eq!(status_text(&failed), "LanGameOS Lunet：启动失败（端口被占用）");
        let failed = Snapshot {
            phase: Phase::Failed(HostErrorCode::StartupFailed),
            ..failed
        };
        assert_eq!(status_text(&failed), "LanGameOS Lunet：启动失败");
        assert_eq!(Status::Failed.index(), Status::ALL.len() - 1);
        assert_eq!(
            tooltip(&asking),
            "LanGameOS Lunet：运行中，等待手机连接\n1 个配对请求待确认"
        );
        let long = serving(Vec::new(), vec!["设".repeat(200)]);
        assert_eq!(
            tooltip(&long).encode_utf16().count(),
            127,
            "tooltip fits NOTIFYICONDATAW::szTip"
        );
    }

    #[test]
    fn menu_offers_review_window_pairing_folder_and_stop() {
        let menu = menu_entries(&serving(
            vec![request("r1", "A&B", false), request("r2", "Done", true)],
            Vec::new(),
        ));
        assert_eq!(
            menu[2],
            MenuEntry::Item {
                label: "确认配对请求：「A&&B」…".to_owned(),
                command: Command::Review("r1".to_owned()),
                enabled: true,
                default: true,
            }
        );
        assert_eq!(
            menu[3],
            MenuEntry::Label("已批准「Done」，等待手机完成配对".to_owned())
        );
        let commands: Vec<(Command, bool)> = menu
            .iter()
            .filter_map(|entry| match entry {
                MenuEntry::Item {
                    command, enabled, ..
                } => Some((command.clone(), *enabled)),
                _ => None,
            })
            .collect();
        assert_eq!(
            commands,
            [
                (Command::Review("r1".to_owned()), true),
                (Command::OpenWindow, true),
                (Command::DisconnectCurrent, false),
                (Command::ShowPairing, true),
                (Command::CopyPairing, true),
                (Command::OpenFolder, true),
                (Command::Stop, true),
            ]
        );
        // Before the listener is up there is no pairing information to show.
        let starting = menu_entries(&Snapshot::starting());
        assert!(starting.iter().any(|entry| matches!(
            entry,
            MenuEntry::Item {
                command: Command::ShowPairing,
                enabled: false,
                ..
            }
        )));
        assert!(starting.iter().any(|entry| matches!(
            entry,
            MenuEntry::Item {
                command: Command::OpenWindow,
                enabled: true,
                ..
            }
        )));
        assert!(starting.iter().any(|entry| matches!(
            entry,
            MenuEntry::Item {
                command: Command::Stop,
                enabled: true,
                ..
            }
        )));
    }

    #[test]
    fn each_waiting_request_is_announced_once_and_shows_the_full_code() {
        let snapshot = serving(
            vec![request("r1", "Pixel", false), request("r2", "Old", true)],
            Vec::new(),
        );
        let mut notified = HashSet::new();
        let fresh = new_requests(&notified, &snapshot);
        assert_eq!(fresh.len(), 1);
        assert_eq!(fresh[0].request_id, "r1");
        notified.insert("r1".to_owned());
        assert!(new_requests(&notified, &snapshot).is_empty());
        let prompt = approval_prompt(&snapshot.pending[0]);
        assert!(prompt.contains("「Pixel」"));
        assert!(prompt.contains("0123 4567 89ab cdef 0123 4567 89ab cdef"));
        assert_eq!(
            group_code(&snapshot.pending[0].code).replace(' ', ""),
            snapshot.pending[0].code
        );
    }

    #[test]
    fn tray_icon_contains_the_langameos_symbol_and_status_dot() {
        let symbol = tray_symbol().unwrap();
        for size in [16, 20, 24, 32, 64] {
            for status in Status::ALL {
                let pixels = icon_pixels(size, status, &symbol);
                assert_eq!(pixels.len(), size * size);
                assert_eq!(pixels[0] >> 24, 0, "transparent corner");
                let centre = pixels[size / 2 * size + size / 2];
                assert_eq!(centre >> 24, 255);
                assert_eq!(pixels[size / 8 * size + size / 2], 0xffff_ffff, "white upper arc");
                assert_eq!(pixels[(size - 3) * size + size / 2], centre, "open lower arc");
            }
        }
        let dot = |status| icon_pixels(32, status, &symbol)[24 * 32 + 24] & 0x00ff_ffff;
        assert_eq!(dot(Status::Streaming), 0x22c55e);
        assert_eq!(dot(Status::PairingRequest), 0xf59e0b);
        assert_ne!(dot(Status::Starting), dot(Status::Idle));
    }
}
