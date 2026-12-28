//! What the background host's settings window shows and which of its buttons work, kept free
//! of Win32 so it can be tested without a desktop session. `win/settings.rs` draws it.
//!
//! The window is a view over the same `TrayHost` the tray reads; it holds no state of its own.

use crate::tray_model::{self, Phase, Snapshot};

/// A trusted receiver, as `lunet-host clients` lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrustedDevice {
    pub name: String,
    /// `sha256:<hex>`, the value `revoke` takes.
    pub fingerprint: String,
}

/// Values fixed when the host started listening; changing them needs a restart.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StartSettings {
    pub address: String,
    pub width: u32,
    pub height: u32,
    pub fps: u16,
    pub bitrate_bps: u32,
    pub fec_parity_percent: Option<u8>,
    pub audio: bool,
    pub gamepad: bool,
}

/// Sign-in autostart (`HKCU\...\Run\LunetHost`) as read when the window refreshed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Autostart {
    Registered,
    NotRegistered,
    Unreadable(String),
}

impl Autostart {
    pub fn from_value(value: Result<Option<String>, String>) -> Self {
        match value {
            Ok(Some(_)) => Autostart::Registered,
            Ok(None) => Autostart::NotRegistered,
            Err(error) => Autostart::Unreadable(error),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SettingsView {
    pub status: String,
    pub request: String,
    /// The waiting request the review button opens, in the tray's full-code dialog.
    pub review: Option<String>,
    pub pairing: String,
    pub pairing_available: bool,
    pub devices: Vec<TrustedDevice>,
    pub device_labels: Vec<String>,
    pub devices_note: String,
    pub can_revoke: bool,
    pub start_settings: String,
}

pub const WINDOW_TITLE: &str = "LanGameOS Lunet · 主机设置";

pub fn view(
    snapshot: &Snapshot,
    devices: Result<Vec<TrustedDevice>, String>,
    settings: Option<&StartSettings>,
    autostart: &Autostart,
) -> SettingsView {
    let serving = snapshot.phase == Phase::Serving;
    let (devices, devices_note) = match devices {
        _ if !serving => (Vec::new(), "主机启动后显示。".to_owned()),
        Ok(devices) if devices.is_empty() => (devices, "还没有已配对的设备。".to_owned()),
        Ok(devices) => {
            let note = format!(
                "共 {} 台。撤销后该设备立即断开，需要重新配对才能连接。",
                devices.len()
            );
            (devices, note)
        }
        Err(error) => (Vec::new(), format!("无法读取已配对设备：{error}")),
    };
    SettingsView {
        status: tray_model::status_text(snapshot),
        request: request_text(snapshot),
        review: snapshot
            .first_waiting()
            .map(|request| request.request_id.clone()),
        pairing: match &snapshot.pairing_uri {
            Some(uri) => uri.clone(),
            None if serving => "没有可用的配对串，详见 host.log。".to_owned(),
            None => "主机启动后显示。".to_owned(),
        },
        pairing_available: snapshot.pairing_uri.is_some(),
        device_labels: devices.iter().map(device_label).collect(),
        can_revoke: serving && !devices.is_empty(),
        devices,
        devices_note,
        start_settings: start_settings_text(settings, autostart),
    }
}

fn request_text(snapshot: &Snapshot) -> String {
    let waiting: Vec<_> = snapshot
        .pending
        .iter()
        .filter(|request| !request.approved)
        .collect();
    if let Some(first) = waiting.first() {
        let mut text = format!(
            "「{}」请求与这台电脑配对。点「核对配对请求…」，与手机上的核验码完全一致才批准。",
            tray_model::display_name(&first.client_name)
        );
        if waiting.len() > 1 {
            text.push_str(&format!("另有 {} 个请求等待确认。", waiting.len() - 1));
        }
        return text;
    }
    match snapshot.pending.first() {
        Some(approved) => format!(
            "已批准「{}」，等待手机完成配对。",
            tray_model::display_name(&approved.client_name)
        ),
        None => "没有待确认的配对请求。".to_owned(),
    }
}

/// `sha256:0123456789ab…` keeps the list readable; the revoke prompt shows the full value.
fn short_fingerprint(fingerprint: &str) -> String {
    const SHOWN: usize = "sha256:".len() + 12;
    if fingerprint.chars().count() > SHOWN {
        format!("{}…", fingerprint.chars().take(SHOWN).collect::<String>())
    } else {
        fingerprint.to_owned()
    }
}

fn device_label(device: &TrustedDevice) -> String {
    format!(
        "{}　{}",
        tray_model::display_name(&device.name),
        short_fingerprint(&device.fingerprint)
    )
}

fn megabits(bps: u32) -> String {
    let tenths = (u64::from(bps) + 50_000) / 100_000;
    if tenths % 10 == 0 {
        format!("{} Mbps", tenths / 10)
    } else {
        format!("{}.{} Mbps", tenths / 10, tenths % 10)
    }
}

fn start_settings_text(settings: Option<&StartSettings>, autostart: &Autostart) -> String {
    let autostart = match autostart {
        Autostart::Registered => "已登记（lunet-host uninstall 可删除）".to_owned(),
        Autostart::NotRegistered => "未登记（lunet-host install 可登记）".to_owned(),
        Autostart::Unreadable(error) => format!("无法读取：{error}"),
    };
    let Some(settings) = settings else {
        return format!("主机启动后显示监听地址、画面和码率。\n登录自启动：{autostart}");
    };
    let on_off = |on: bool| if on { "开启" } else { "关闭" };
    format!(
        "监听地址：{}\n画面上限：{}×{}，{} fps\n码率上限：{}\n前向纠错（FEC）：{}\n音频：{}\n手柄：{}\n\
         登录自启动：{autostart}\n\
         以上参数在主机启动时确定。可在接收端调整串流画质，实际档位受采集桌面和双方编解码能力限制。",
        settings.address,
        settings.width,
        settings.height,
        settings.fps,
        megabits(settings.bitrate_bps),
        match settings.fec_parity_percent {
            Some(percent) => format!("{percent}% 校验"),
            None => "关闭（每帧走可靠流）".to_owned(),
        },
        on_off(settings.audio),
        if settings.gamepad {
            "可用"
        } else {
            "不可用"
        },
    )
}

pub fn revoke_prompt(device: &TrustedDevice) -> String {
    format!(
        "撤销「{}」的配对？\n\n证书指纹：\n{}\n\n\
         这台设备会立即断开，之后要重新配对（并再次核对核验码）才能连接。",
        tray_model::display_name(&device.name),
        device.fingerprint
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host_state::PendingPairingView;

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

    fn device(name: &str) -> TrustedDevice {
        TrustedDevice {
            name: name.to_owned(),
            fingerprint: format!("sha256:{}", "ab".repeat(32)),
        }
    }

    fn settings(fec: Option<u8>) -> StartSettings {
        StartSettings {
            address: "0.0.0.0:47990".to_owned(),
            width: 1920,
            height: 1080,
            fps: 60,
            bitrate_bps: 12_500_000,
            fec_parity_percent: fec,
            audio: true,
            gamepad: false,
        }
    }

    #[test]
    fn starting_host_shows_status_and_disables_what_needs_a_listener() {
        let view = view(
            &Snapshot::starting(),
            Ok(vec![device("Pixel")]),
            None,
            &Autostart::NotRegistered,
        );
        assert_eq!(view.status, "LanGameOS Lunet：正在启动…");
        assert_eq!(view.request, "没有待确认的配对请求。");
        assert_eq!(view.review, None);
        assert!(!view.pairing_available);
        assert!(!view.can_revoke, "revoke needs the running host state");
        assert!(view.devices.is_empty());
        assert_eq!(view.devices_note, "主机启动后显示。");
        assert!(view.start_settings.contains("登录自启动：未登记"));
    }

    #[test]
    fn status_and_review_follow_the_tray() {
        let snapshot = serving(
            vec![
                request("r2", "Old", true),
                request("r1", "A&B", false),
                request("r3", "", false),
            ],
            vec!["Pixel".into()],
        );
        let view = view(&snapshot, Ok(Vec::new()), None, &Autostart::Registered);
        assert_eq!(view.status, tray_model::status_text(&snapshot));
        assert_eq!(view.status, "LanGameOS Lunet：正在串流到 Pixel");
        // Only a waiting request can be reviewed; an approved one is never offered again.
        assert_eq!(view.review.as_deref(), Some("r1"));
        assert!(view.request.starts_with("「A&B」请求与这台电脑配对。"));
        assert!(view.request.ends_with("另有 1 个请求等待确认。"));
        let approved_only = serving(vec![request("r2", "Old", true)], Vec::new());
        let view = super::view(&approved_only, Ok(Vec::new()), None, &Autostart::Registered);
        assert_eq!(view.review, None);
        assert_eq!(view.request, "已批准「Old」，等待手机完成配对。");
        assert!(view.pairing_available);
        assert_eq!(view.pairing, "lunet://pair?x");
    }

    #[test]
    fn devices_list_revoke_and_errors() {
        let snapshot = serving(Vec::new(), Vec::new());
        let view = view(
            &snapshot,
            Ok(vec![device("Pixel"), device(" ")]),
            None,
            &Autostart::Registered,
        );
        assert!(view.can_revoke);
        assert_eq!(view.devices.len(), 2);
        assert_eq!(view.device_labels[0], "Pixel　sha256:abababababab…");
        assert!(view.device_labels[1].starts_with("未命名设备"));
        assert!(view.devices_note.starts_with("共 2 台。"));
        let prompt = revoke_prompt(&view.devices[0]);
        assert!(
            prompt.contains(&view.devices[0].fingerprint),
            "full fingerprint"
        );

        let empty = super::view(&snapshot, Ok(Vec::new()), None, &Autostart::Registered);
        assert!(!empty.can_revoke);
        assert_eq!(empty.devices_note, "还没有已配对的设备。");
        let broken = super::view(
            &snapshot,
            Err("Host trust state is unavailable".into()),
            None,
            &Autostart::Registered,
        );
        assert!(!broken.can_revoke);
        assert_eq!(
            broken.devices_note,
            "无法读取已配对设备：Host trust state is unavailable"
        );
    }

    #[test]
    fn start_settings_are_read_only_and_say_when_they_apply() {
        let text = start_settings_text(Some(&settings(Some(20))), &Autostart::Registered);
        for line in [
            "监听地址：0.0.0.0:47990",
            "画面上限：1920×1080，60 fps",
            "码率上限：12.5 Mbps",
            "前向纠错（FEC）：20% 校验",
            "音频：开启",
            "手柄：不可用",
            "登录自启动：已登记",
            "以上参数在主机启动时确定。",
        ] {
            assert!(text.contains(line), "missing {line:?} in {text}");
        }
        let text = start_settings_text(
            Some(&settings(None)),
            &Autostart::Unreadable("access denied".into()),
        );
        assert!(text.contains("前向纠错（FEC）：关闭（每帧走可靠流）"));
        assert!(text.contains("登录自启动：无法读取：access denied"));
        assert_eq!(megabits(8_000_000), "8 Mbps");
        assert_eq!(
            Autostart::from_value(Ok(Some("x".into()))),
            Autostart::Registered
        );
        assert_eq!(Autostart::from_value(Ok(None)), Autostart::NotRegistered);
    }
}
