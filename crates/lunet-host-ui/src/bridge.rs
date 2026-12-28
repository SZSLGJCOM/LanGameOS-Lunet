//! What the window shows and may ask for, free of Tauri and Win32 so it is unit-tested on any
//! machine: the snapshot the host publishes (`ui-snapshot.json`), the pairing QR modules, and
//! the checked command lines sent to the host. The WebView never builds a control line itself.

use std::{
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

use serde::Serialize;
use serde_json::{Value, json};

use crate::control;

/// Written by lunet-host (`ui_snapshot.rs`): status, pending pairings, pairing string.
pub const SNAPSHOT_FILE: &str = "ui-snapshot.json";
/// The snapshot versions this window understands.
pub const SNAPSHOT_VERSION: u64 = 1;
const MAX_SNAPSHOT_BYTES: u64 = 256 * 1024;
/// A snapshot older than this many heartbeats means the host stopped refreshing it.
const STALE_HEARTBEATS: u64 = 3;
const DEFAULT_HEARTBEAT_MS: u64 = 2_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum HostState {
    /// Holds its state lock and refreshes the snapshot.
    Running,
    /// Holds its state lock but the snapshot is missing or stale (an older host, or busy).
    Unresponsive,
    /// Nobody holds the lock of this state directory.
    Stopped,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PairingQr {
    pub side: usize,
    /// `side * side` characters, `1` for a dark module, row by row, no quiet zone.
    pub modules: String,
}

/// The `snapshot` event and `snapshot_get` result.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HostView {
    pub host: HostState,
    pub computer_name: Option<String>,
    pub state_dir: String,
    /// The host's `ui-snapshot.json` as published (camelCase, see lunet-host `ui_snapshot.rs`).
    pub snapshot: Option<Value>,
    pub snapshot_age_ms: Option<u64>,
    pub pairing_qr: Option<PairingQr>,
}

pub fn unix_ms(time: SystemTime) -> u64 {
    time.duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_millis() as u64)
}

/// Parses a published snapshot; `None` for a missing, unreadable or newer-version file.
pub fn parse_snapshot(bytes: &[u8]) -> Option<Value> {
    let value: Value = serde_json::from_slice(bytes).ok()?;
    let version = value.get("version")?.as_u64()?;
    (version == SNAPSHOT_VERSION && value.get("status")?.is_object()).then_some(value)
}

/// Evaluate the heartbeat on every read. Only a window needs a pairing QR code.
pub fn read_view(state_dir: &Path, running: bool, now: SystemTime) -> HostView {
    let snapshot = if running {
        control::read_bounded(&state_dir.join(SNAPSHOT_FILE), MAX_SNAPSHOT_BYTES)
            .ok()
            .and_then(|bytes| parse_snapshot(&bytes))
    } else {
        None
    };
    view_of(state_dir, running, snapshot, unix_ms(now))
}

pub fn view_of(state_dir: &Path, running: bool, snapshot: Option<Value>, now_ms: u64) -> HostView {
    let age = snapshot.as_ref().and_then(|snapshot| {
        let written = snapshot.get("writtenUnixMs")?.as_u64()?;
        Some(now_ms.saturating_sub(written))
    });
    let heartbeat = snapshot
        .as_ref()
        .and_then(|snapshot| snapshot.get("heartbeatMs")?.as_u64())
        .unwrap_or(DEFAULT_HEARTBEAT_MS)
        .clamp(250, 60_000);
    let fresh = age.is_some_and(|age| age <= heartbeat * STALE_HEARTBEATS);
    let host = match (running, fresh) {
        (false, _) => HostState::Stopped,
        (true, true) => HostState::Running,
        (true, false) => HostState::Unresponsive,
    };
    // A snapshot left behind by a host that is gone is not shown as live data.
    let snapshot = if host == HostState::Stopped {
        None
    } else {
        snapshot
    };
    HostView {
        host,
        computer_name: std::env::var("COMPUTERNAME").ok(),
        state_dir: state_dir.display().to_string(),
        snapshot,
        snapshot_age_ms: age,
        pairing_qr: None,
    }
}

impl HostView {
    pub fn pairing_uri(&self) -> Option<&str> {
        if self.host != HostState::Running {
            return None;
        }
        self.snapshot
            .as_ref()?
            .get("pairingUri")?
            .as_str()
            .filter(|s| !s.is_empty())
    }

    // The host rewrites the timestamp once a second even while idle. A missed
    // heartbeat still changes `host`, as does recovery from a stalled process.
    pub fn changed_since(&self, previous: &HostView) -> bool {
        if self.host != previous.host {
            return true;
        }
        match (&self.snapshot, &previous.snapshot) {
            (Some(Value::Object(now)), Some(Value::Object(last))) => {
                now.len() != last.len()
                    || now
                        .iter()
                        .any(|(key, value)| key != "writtenUnixMs" && last.get(key) != Some(value))
            }
            (now, last) => now != last,
        }
    }

    pub fn for_window(mut self, previous: Option<HostView>) -> Self {
        self.pairing_qr = self.pairing_uri().and_then(|uri| match previous {
            Some(last) if last.pairing_uri() == Some(uri) => last.pairing_qr,
            _ => pairing_qr(uri).ok(),
        });
        self
    }
}

/// The same QR code as lunet-host's `pairing_qr::modules` (error correction M).
pub fn pairing_qr(uri: &str) -> Result<PairingQr, String> {
    let code = qrcode::QrCode::with_error_correction_level(uri.as_bytes(), qrcode::EcLevel::M)
        .map_err(|error| format!("配对二维码：{error}"))?;
    let modules = code
        .to_colors()
        .into_iter()
        .map(|color| if color == qrcode::Color::Dark { '1' } else { '0' })
        .collect();
    Ok(PairingQr {
        side: code.width(),
        modules,
    })
}

/// A pairing request id as the host issues it (UUID); the WebView sends only this, never a
/// confirmation code. Normalized to the host's lowercase hyphenated form.
/// Only the hyphenated form is accepted, so a 32-digit confirmation code can never pass as one.
pub fn request_id(text: &str) -> Result<String, String> {
    let text = text.trim();
    if text.len() != 36 {
        return Err("配对请求编号无效".to_owned());
    }
    uuid::Uuid::try_parse(text)
        .map(|id| id.hyphenated().to_string())
        .map_err(|_| "配对请求编号无效".to_owned())
}

/// `sha256:` plus 64 hex digits, as `clients` lists receivers.
pub fn fingerprint(text: &str) -> Result<String, String> {
    let text = text.trim().to_ascii_lowercase();
    let digest = text
        .strip_prefix("sha256:")
        .ok_or("设备指纹必须以 sha256: 开头")?;
    if digest.len() != 64 || !digest.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err("设备指纹必须是 sha256: 加 64 位十六进制".to_owned());
    }
    Ok(text)
}

pub fn approve_line(id: &str) -> Result<String, String> {
    Ok(format!("approve-request {}", request_id(id)?))
}

pub fn reject_line(id: &str) -> Result<String, String> {
    Ok(format!("reject-request {}", request_id(id)?))
}

pub fn disconnect_line(fingerprint_text: &str) -> Result<String, String> {
    Ok(format!("disconnect {}", fingerprint(fingerprint_text)?))
}

pub fn revoke_line(fingerprint_text: &str) -> Result<String, String> {
    Ok(format!("revoke {}", fingerprint(fingerprint_text)?))
}

/// A page is byte-limited. Stop at the advertised client count, even for long device names.
pub fn read_clients(
    mut send: impl FnMut(&str) -> Result<CommandResult, String>,
) -> Result<Vec<Value>, String> {
    #[derive(serde::Deserialize)]
    struct Page {
        clients: Vec<Value>,
        offset: usize,
        next: Option<usize>,
        total: usize,
    }

    let mut clients = Vec::new();
    let mut total = None;
    loop {
        let offset = clients.len();
        let reply = send(&format!("clients page {offset}"))?;
        if !reply.ok {
            return Err(reply
                .value
                .as_str()
                .unwrap_or("读取设备列表失败")
                .to_owned());
        }
        let page: Page = serde_json::from_value(reply.value).map_err(|_| "设备列表格式无效")?;
        if page.offset != offset || page.total != *total.get_or_insert(page.total) {
            return Err("设备列表已变化，请重新读取。".to_owned());
        }
        clients.extend(page.clients);
        match page.next {
            None if clients.len() == page.total => return Ok(clients),
            Some(next) if next == clients.len() && offset < next && next < page.total => {}
            _ => return Err("设备列表不完整，请重新读取。".to_owned()),
        }
    }
}

fn settings_key(key: &str) -> Result<&str, String> {
    if key.is_empty() || key.len() > 32 || !key.bytes().all(|byte| byte.is_ascii_alphabetic()) {
        return Err(format!("设置项名称无效：{key:?}"));
    }
    Ok(key)
}

/// `{"values":{…}}` from the values the page edited; keys are checked, values are left to the
/// host, which owns every rule. Compact JSON: one line, no spaces outside strings.
fn values_patch(values: &Value) -> Result<String, String> {
    let object = values.as_object().ok_or("设置必须是对象")?;
    for key in object.keys() {
        settings_key(key)?;
    }
    let text = serde_json::to_string(&json!({ "values": object })).map_err(|e| e.to_string())?;
    if text.len() > control::MAX_REQUEST_BYTES - 64 {
        return Err("设置内容过长".to_owned());
    }
    Ok(text)
}

/// The words after `settings` (lunet-host `settings::command`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SettingsRequest {
    Get,
    Set { revision: u64, values: Value },
    MigratePreview,
    MigrateApply { revision: u64, run_value_sha256: String },
    MigrateUndo,
    MigrateResume,
}

impl SettingsRequest {
    pub fn words(&self) -> Result<String, String> {
        Ok(match self {
            Self::Get => "get".to_owned(),
            Self::Set { revision, values } => format!("set {revision} {}", values_patch(values)?),
            Self::MigratePreview => "migrate-autostart preview".to_owned(),
            Self::MigrateApply {
                revision,
                run_value_sha256,
            } => {
                let digest = run_value_sha256.trim().to_ascii_lowercase();
                if digest.len() != 64 || !digest.bytes().all(|byte| byte.is_ascii_hexdigit()) {
                    return Err("迁移校验值无效".to_owned());
                }
                format!("migrate-autostart apply {revision} {digest}")
            }
            Self::MigrateUndo => "migrate-autostart undo".to_owned(),
            Self::MigrateResume => "migrate-autostart resume".to_owned(),
        })
    }

    /// From the page's `{action, revision?, sha256?}` for the migration dialog.
    pub fn migration(action: &str, revision: Option<u64>, sha256: Option<String>) -> Result<Self, String> {
        match action {
            "preview" => Ok(Self::MigratePreview),
            "apply" => Ok(Self::MigrateApply {
                revision: revision.ok_or("缺少 revision")?,
                run_value_sha256: sha256.ok_or("缺少校验值")?,
            }),
            "undo" => Ok(Self::MigrateUndo),
            "resume" => Ok(Self::MigrateResume),
            _ => Err("未知的迁移操作".to_owned()),
        }
    }
}

/// `{ok, value}` for the page: the host's JSON reply, or its text when it is not JSON.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CommandResult {
    pub ok: bool,
    pub value: Value,
}

impl CommandResult {
    pub fn of(ok: bool, text: &str) -> Self {
        let value = serde_json::from_str(text.trim()).unwrap_or_else(|_| Value::String(text.trim().to_owned()));
        Self { ok, value }
    }
}

/// The host executable next to `lunet-host-ui.exe`.
#[derive(Debug, Clone)]
pub struct Siblings {
    pub directory: PathBuf,
}

impl Siblings {
    pub fn host(&self) -> PathBuf {
        self.directory.join(if cfg!(windows) { "lunet-host.exe" } else { "lunet-host" })
    }
}

/// The loader can also report an Edge preview channel. Require the four-part
/// Evergreen runtime version accepted by the tray.
pub fn webview_version_usable(version: &str) -> bool {
    let version = version.trim();
    !version.is_empty()
        && version != "0.0.0.0"
        && version.split('.').count() == 4
        && version.split('.').all(|part| part.parse::<u32>().is_ok())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn device_list_reads_every_page_and_rejects_partial_results() {
        let mut index = 0;
        let clients = read_clients(|line| {
            assert_eq!(line, format!("clients page {index}"));
            let offset = index;
            index += 1;
            Ok(CommandResult {
                ok: true,
                value: json!({
                    "offset": offset, "clients": [{"name": format!("Phone {index}")}],
                    "next": (index < 65).then_some(index), "total": 65,
                }),
            })
        })
        .unwrap();
        assert_eq!(clients.len(), 65);
        assert_eq!(clients[64]["name"], "Phone 65");
        for next in [None, Some(0), Some(2)] {
            let result = read_clients(|_| {
                Ok(CommandResult {
                    ok: true,
                    value: json!({
                        "offset": 0, "clients": [{"name": "Phone"}], "next": next, "total": 2,
                    }),
                })
            });
            assert!(result.is_err());
        }
    }

    const ID: &str = "9F1C2D3E-0000-4000-8000-000000000001";

    fn snapshot(written: u64) -> Value {
        json!({
            "version": 1,
            "writtenUnixMs": written,
            "heartbeatMs": 2000,
            "status": {"version": 2, "phase": "serving", "failure": null, "warnings": [], "sessions": [], "encoder": null},
            "pairingUri": "lunet://pair?v=1&a=192.168.1.2:47990",
            "pendingPairings": [{"requestId": ID.to_lowercase(), "clientName": "Phone", "code": "0".repeat(32), "approved": false}],
            "activeReceivers": []
        })
    }

    #[test]
    fn fresh_snapshot_of_a_locked_state_is_running() {
        let view = view_of(Path::new("S"), true, Some(snapshot(10_000)), 11_000).for_window(None);
        assert_eq!(view.host, HostState::Running);
        assert_eq!(view.snapshot_age_ms, Some(1_000));
        let qr = view.pairing_qr.unwrap();
        assert_eq!(qr.modules.len(), qr.side * qr.side);
    }

    #[test]
    fn heartbeats_do_not_redraw_a_window_but_state_and_pairing_changes_do() {
        let read = |snapshot, now| view_of(Path::new("S"), true, Some(snapshot), now);
        let first = read(snapshot(10_000), 11_000).for_window(None);
        let storage = first.pairing_qr.as_ref().unwrap().modules.as_ptr();
        let mut data = snapshot(12_000);
        assert!(!read(data.clone(), 13_000).changed_since(&first));
        data["pendingPairings"][0]["approved"] = json!(true);
        let update = read(data.clone(), 13_000);
        assert!(update.changed_since(&first));
        let update = update.for_window(Some(first));
        assert_eq!(
            update.pairing_qr.as_ref().unwrap().modules.as_ptr(),
            storage
        );
        let previous = update.pairing_qr.clone();
        data["pairingUri"] = json!("lunet://pair?v=1&a=192.168.1.3:47990");
        let other = read(data.clone(), 13_000);
        assert!(other.changed_since(&update));
        let other = other.for_window(Some(update));
        assert_ne!(other.pairing_qr, previous);
        let stale = read(data.clone(), 18_001);
        assert!(stale.changed_since(&other));
        let stale = stale.for_window(Some(other));
        assert!(stale.pairing_qr.is_none());
        assert!(stale.pairing_uri().is_none());
        data["writtenUnixMs"] = json!(19_000);
        assert!(read(data, 19_001).changed_since(&stale));
    }

    #[test]
    fn stale_or_missing_snapshot_is_unresponsive_and_unlocked_is_stopped() {
        assert_eq!(
            view_of(Path::new("S"), true, Some(snapshot(0)), 60_000).host,
            HostState::Unresponsive
        );
        assert_eq!(view_of(Path::new("S"), true, None, 0).host, HostState::Unresponsive);
        let stopped = view_of(Path::new("S"), false, Some(snapshot(10_000)), 10_001);
        assert_eq!(stopped.host, HostState::Stopped);
        assert!(stopped.snapshot.is_none(), "a leftover file is not live data");
        assert!(stopped.pairing_qr.is_none());
    }

    #[test]
    fn only_known_snapshot_versions_are_read() {
        let mut newer = snapshot(1);
        newer["version"] = json!(2);
        assert!(parse_snapshot(newer.to_string().as_bytes()).is_none());
        assert!(parse_snapshot(b"not json").is_none());
        assert!(parse_snapshot(snapshot(1).to_string().as_bytes()).is_some());
    }

    #[test]
    fn pairing_commands_carry_only_a_request_id() {
        assert_eq!(
            approve_line(ID).unwrap(),
            "approve-request 9f1c2d3e-0000-4000-8000-000000000001"
        );
        assert_eq!(
            reject_line(ID).unwrap(),
            "reject-request 9f1c2d3e-0000-4000-8000-000000000001"
        );
        // A confirmation code, or anything that would smuggle a second command, is refused.
        assert!(approve_line(&"0123456789abcdef".repeat(2)).is_err());
        assert!(approve_line(&format!("{ID}\nquit")).is_err());
        assert!(approve_line("").is_err());
    }

    #[test]
    fn fingerprints_are_checked_before_disconnect_or_revoke() {
        let good = format!("SHA256:{}", "A".repeat(64));
        assert_eq!(disconnect_line(&good).unwrap(), format!("disconnect sha256:{}", "a".repeat(64)));
        assert_eq!(revoke_line(&good).unwrap(), format!("revoke sha256:{}", "a".repeat(64)));
        assert!(revoke_line("sha256:abc").is_err());
        assert!(revoke_line(&format!("sha256:{} quit", "a".repeat(64))).is_err());
    }

    #[test]
    fn settings_words_match_the_host_grammar() {
        assert_eq!(SettingsRequest::Get.words().unwrap(), "get");
        let set = SettingsRequest::Set { revision: 3, values: json!({"fps": 30, "encoder": null}) }
            .words()
            .unwrap();
        let patch = set.strip_prefix("set 3 ").unwrap();
        assert!(!patch.contains(' '), "one compact JSON word: {patch}");
        assert_eq!(
            serde_json::from_str::<Value>(patch).unwrap(),
            json!({"values": {"fps": 30, "encoder": null}})
        );
        assert!(SettingsRequest::Set { revision: 1, values: json!([1]) }.words().is_err());
        assert!(SettingsRequest::Set { revision: 1, values: json!({"a b": 1}) }.words().is_err());
        let apply = SettingsRequest::migration("apply", Some(5), Some("AB".repeat(32))).unwrap();
        assert_eq!(
            apply.words().unwrap(),
            format!("migrate-autostart apply 5 {}", "ab".repeat(32))
        );
        assert!(SettingsRequest::migration("apply", Some(5), Some("zz".into())).unwrap().words().is_err());
        assert!(SettingsRequest::migration("rm", None, None).is_err());
    }

    #[test]
    fn json_replies_are_passed_through_and_text_is_kept() {
        assert_eq!(CommandResult::of(true, "{\"revision\":3}").value["revision"], 3);
        assert_eq!(
            CommandResult::of(false, "lunet-host: no").value,
            Value::String("lunet-host: no".into())
        );
    }

    #[test]
    fn webview2_loader_must_find_a_runtime_not_a_preview_browser() {
        assert!(webview_version_usable("142.0.3595.80"));
        assert!(!webview_version_usable(""));
        assert!(!webview_version_usable("0.0.0.0"));
        assert!(!webview_version_usable("garbage"));
        assert!(!webview_version_usable("142.0.3595.80 beta"));
        assert!(!webview_version_usable("142.0.3595.80 dev"));
        assert!(!webview_version_usable("142.0.3595.80 canary"));
    }
}
