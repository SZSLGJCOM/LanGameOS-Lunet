//! Editable host settings: `<state dir>\settings.json`, the `settings …` control commands and the
//! user-confirmed move of sign-in autostart options into that file (`migrate-autostart`).
//!
//! Precedence is **explicit CLI option > settings.json > built-in default**. Video defaults are
//! ceilings. The receiver supplies the target for each session.
//! Writes are atomic (`state_store::write_atomic`), single-writer
//! (the running host's control thread, or an offline CLI holding `host.lock`) and
//! compare-and-swap on `revision`.
//!
//! [`Key::effect`] determines whether a saved setting applies at the next session or restart.
//! Sign-in autostart has a separate command and takes effect immediately.
//!
//! Platform-independent: the `HKCU` Run value is reached through [`Autostart`], so validation,
//! revisions, migration, rollback and crash recovery are unit-tested with a fake.

use std::{
    collections::BTreeMap,
    net::SocketAddr,
    path::{Path, PathBuf},
    sync::Mutex,
    time::{SystemTime, UNIX_EPOCH},
};

use crate::command_line::{join_command_line, options, split_command_line};
use serde::Serialize;
use serde_json::{Map, Value, json};

pub const SETTINGS_FILE: &str = "settings.json";
// The receiver protocol admits up to 4K. Existing larger stored limits remain readable.
pub const STREAM_SIZE_LIMIT: (u32, u32) = (3840, 2160);
const STREAM_FPS_MIN: u32 = lunet_stream_protocol::SofaVideoMode::MIN_FPS as u32;
pub const STREAM_FPS_LIMIT: u32 = 240;
const STORED_BITRATE_LIMIT: u32 = 150_000_000;
/// Written before a migration changes anything; present only while one is unfinished.
pub const MIGRATION_FILE: &str = "settings-migration.json";
pub const SETTINGS_VERSION: u64 = 1;
const MIGRATION_VERSION: u64 = 1;
/// One control request is at most 4 KiB (`control::MAX_REQUEST_BYTES`); the CLI path is held to
/// the same limit so both behave alike.
const MAX_COMMAND_BYTES: usize = 4 * 1024;

/// One editable setting; the JSON name is the CLI option in camelCase.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Key {
    Bind,
    Advertise,
    Fps,
    MaxWidth,
    MaxHeight,
    BitrateBps,
    FecParityPercent,
    Encoder,
    Audio,
    RenderSilence,
    Gamepad,
    Discovery,
    Codec,
    Hdr,
    Clipboard,
    Display,
    MatchClientMode,
    EncoderQuality,
}

/// When a stored change takes effect in a running host.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Effect {
    NextSession,
    Restart,
}

/// Where the value the next start uses comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Source {
    Cli,
    File,
    Default,
}

/// How a CLI option sets a key.
enum OptionForm {
    Value,
    /// A flag that sets the key to this boolean.
    Flag(bool),
}

pub const ENCODERS: [&str; 3] = ["auto", "hardware", "software"];
pub const CODECS: [&str; 4] = ["auto", "h264", "h265", "av1"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionSettings {
    pub encoder: String,
    pub encoder_quality: String,
    pub render_silence: bool,
    pub codec: String,
    pub hdr: bool,
    pub clipboard: bool,
    pub match_client_mode: bool,
}

impl Key {
    pub const ALL: [Key; 18] = [
        Key::Bind,
        Key::Advertise,
        Key::Fps,
        Key::MaxWidth,
        Key::MaxHeight,
        Key::BitrateBps,
        Key::FecParityPercent,
        Key::Encoder,
        Key::Audio,
        Key::RenderSilence,
        Key::Gamepad,
        Key::Discovery,
        Key::Codec,
        Key::Hdr,
        Key::Clipboard,
        Key::Display,
        Key::MatchClientMode,
        Key::EncoderQuality,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Key::Bind => "bind",
            Key::Advertise => "advertise",
            Key::Fps => "fps",
            Key::MaxWidth => "maxWidth",
            Key::MaxHeight => "maxHeight",
            Key::BitrateBps => "bitrateBps",
            Key::FecParityPercent => "fecParityPercent",
            Key::Encoder => "encoder",
            Key::EncoderQuality => "encoderQuality",
            Key::Audio => "audio",
            Key::RenderSilence => "renderSilence",
            Key::Gamepad => "gamepad",
            Key::Discovery => "discovery",
            Key::Codec => "codec",
            Key::Hdr => "hdr",
            Key::Clipboard => "clipboard",
            Key::Display => "display",
            Key::MatchClientMode => "matchClientMode",
        }
    }

    pub fn from_name(name: &str) -> Option<Key> {
        Key::ALL.into_iter().find(|key| key.name() == name)
    }

    pub fn effect(self) -> Effect {
        match self {
            Key::Encoder
            | Key::EncoderQuality
            | Key::RenderSilence
            | Key::Codec
            | Key::Hdr
            | Key::Clipboard
            | Key::MatchClientMode => Effect::NextSession,
            _ => Effect::Restart,
        }
    }

    /// Used when both the command line and the file omit this key.
    pub fn default_value(self) -> Value {
        match self {
            Key::Bind => json!("0.0.0.0:47990"),
            Key::Advertise => Value::Null,
            Key::Fps => json!(STREAM_FPS_LIMIT),
            Key::MaxWidth => json!(STREAM_SIZE_LIMIT.0),
            Key::MaxHeight => json!(STREAM_SIZE_LIMIT.1),
            Key::BitrateBps => json!(STORED_BITRATE_LIMIT),
            Key::FecParityPercent => json!(20),
            Key::Encoder => json!("auto"),
            Key::EncoderQuality => json!("balanced"),
            Key::Audio | Key::Gamepad | Key::Discovery => json!(true),
            Key::RenderSilence => json!(false),
            Key::Codec => json!("auto"),
            Key::Hdr | Key::Clipboard | Key::MatchClientMode => json!(false),
            Key::Display => json!("primary"),
        }
    }

    /// Integer range enforced for the file (the CLI keeps its own, looser parsing).
    fn range(self) -> Option<(u64, u64)> {
        match self {
            Key::Fps => Some((u64::from(STREAM_FPS_MIN), u64::from(STREAM_FPS_LIMIT))),
            Key::MaxWidth => Some((2, 7680)),
            Key::MaxHeight => Some((2, 4320)),
            Key::BitrateBps => Some((500_000, u64::from(STORED_BITRATE_LIMIT))),
            Key::FecParityPercent => Some((0, 100)),
            _ => None,
        }
    }

    /// The `serve` option (without `--`) that sets this key.
    fn from_option(option: &str) -> Option<(Key, OptionForm)> {
        Some(match option {
            "bind" => (Key::Bind, OptionForm::Value),
            "advertise" => (Key::Advertise, OptionForm::Value),
            "fps" => (Key::Fps, OptionForm::Value),
            "max-width" => (Key::MaxWidth, OptionForm::Value),
            "max-height" => (Key::MaxHeight, OptionForm::Value),
            "bitrate" => (Key::BitrateBps, OptionForm::Value),
            "fec-parity" => (Key::FecParityPercent, OptionForm::Value),
            "encoder" => (Key::Encoder, OptionForm::Value),
            "encoder-quality" => (Key::EncoderQuality, OptionForm::Value),
            "no-audio" => (Key::Audio, OptionForm::Flag(false)),
            "render-silence" => (Key::RenderSilence, OptionForm::Flag(true)),
            "no-gamepad" => (Key::Gamepad, OptionForm::Flag(false)),
            "codec" => (Key::Codec, OptionForm::Value),
            "hdr" => (Key::Hdr, OptionForm::Flag(true)),
            "allow-clipboard" => (Key::Clipboard, OptionForm::Flag(true)),
            "display" => (Key::Display, OptionForm::Value),
            "match-client-mode" => (Key::MatchClientMode, OptionForm::Flag(true)),
            _ => return None,
        })
    }
}

/// Validated values by key (only the keys present).
pub type Values = BTreeMap<Key, Value>;

// ------------------------------------------------------------------------------- errors

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum ErrorCode {
    /// Malformed command, JSON that is not `{"values":{…}}`, or more than 4 KiB.
    InvalidRequest,
    /// settings.json has a newer `settingsVersion` than this host understands.
    UnsupportedVersion,
    UnknownKey,
    InvalidValue,
    OutOfRange,
    /// `revision` is not the current one: re-read with `settings get`.
    RevisionConflict,
    /// The file is unreadable or newer: only a full `settings reset` is accepted.
    ReadOnly,
    /// The host is not answering but its state directory is locked.
    StateInUse,
    WriteFailed,
    /// Warning: settings.json is not valid JSON; the host started with defaults.
    SettingsUnreadable,
    /// The `HKCU` Run value changed since `migrate-autostart preview`.
    AutostartChanged,
    NothingToMigrate,
    /// A migration step failed and everything was put back as it was.
    MigrationRolledBack,
    /// Putting things back failed too; the journal is kept for `undo`/`resume`.
    MigrationRollbackFailed,
    /// A journal from an interrupted migration exists; `undo` or `resume` it first.
    MigrationIncomplete,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SettingsError {
    pub code: ErrorCode,
    pub key: Option<Key>,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub min: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub current_revision: Option<u64>,
    /// `migration-rollback-failed`: what settings.json and the Run value are now.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub state: Option<Value>,
}

impl SettingsError {
    pub fn new(code: ErrorCode, key: Option<Key>, message: impl Into<String>) -> Self {
        Self {
            code,
            key,
            message: message.into(),
            min: None,
            max: None,
            current_revision: None,
            state: None,
        }
    }

    fn conflict(current: u64) -> Self {
        Self {
            current_revision: Some(current),
            ..Self::new(
                ErrorCode::RevisionConflict,
                None,
                format!("settings.json 已被改过（当前 revision {current}），请重新读取后再改"),
            )
        }
    }
}

type Outcome = Result<Value, Vec<SettingsError>>;

fn fail<T>(
    code: ErrorCode,
    key: Option<Key>,
    message: impl Into<String>,
) -> Result<T, Vec<SettingsError>> {
    Err(vec![SettingsError::new(code, key, message)])
}

// --------------------------------------------------------------------------- validation

/// Validates one value for the file; returns it normalized (e.g. `bind` as `IP:PORT`).
pub fn check(key: Key, value: &Value) -> Result<Value, SettingsError> {
    let invalid = |message: String| SettingsError::new(ErrorCode::InvalidValue, Some(key), message);
    if let Some((min, max)) = key.range() {
        let number = value
            .as_u64()
            .ok_or_else(|| invalid(format!("{} 必须是整数", key.name())))?;
        if number < min || number > max {
            return Err(SettingsError {
                min: Some(min),
                max: Some(max),
                ..SettingsError::new(
                    ErrorCode::OutOfRange,
                    Some(key),
                    if key == Key::Fps {
                        format!("帧率应在 {min} 到 {max} FPS 之间")
                    } else {
                        format!("{} 必须在 {min}..={max}", key.name())
                    },
                )
            });
        }
        return Ok(json!(number));
    }
    match key {
        Key::Bind => {
            let text = value
                .as_str()
                .ok_or_else(|| invalid("bind 必须是 IP:PORT 字符串".to_owned()))?;
            let address: SocketAddr = text
                .trim()
                .parse()
                .map_err(|_| invalid(format!("bind {text:?} 不是 IP:PORT")))?;
            if address.port() == 0 {
                return Err(SettingsError {
                    min: Some(1),
                    max: Some(65535),
                    ..SettingsError::new(
                        ErrorCode::OutOfRange,
                        Some(key),
                        "bind 端口必须在 1..=65535",
                    )
                });
            }
            Ok(json!(address.to_string()))
        }
        Key::Advertise => {
            let text = value
                .as_str()
                .ok_or_else(|| invalid("advertise 必须是 IP 或 IP:PORT 字符串".to_owned()))?;
            match crate::lan_addr::parse_advertise(text.trim()) {
                Ok((ip, Some(port))) => Ok(json!(SocketAddr::new(ip, port).to_string())),
                Ok((ip, None)) => Ok(json!(ip.to_string())),
                Err(_) => Err(invalid(format!("advertise {text:?} 不是 IP 或 IP:PORT"))),
            }
        }
        Key::Encoder => match value.as_str() {
            Some(text) if ENCODERS.contains(&text) => Ok(json!(text)),
            _ => Err(invalid(
                "encoder 只能是 auto、hardware 或 software".to_owned(),
            )),
        },
        Key::EncoderQuality => match value.as_str() {
            Some("latency" | "balanced" | "quality") => Ok(value.clone()),
            _ => Err(invalid(
                "encoderQuality 只能是 latency、balanced 或 quality".to_owned(),
            )),
        },
        Key::Codec => match value.as_str() {
            Some(text) if CODECS.contains(&text) => Ok(json!(text)),
            _ => Err(invalid("codec 只能是 auto、h264、h265 或 av1".to_owned())),
        },
        Key::Display => match value.as_str() {
            Some(text) if !text.trim().is_empty() && text.trim().len() <= 128 => {
                Ok(json!(text.trim()))
            }
            _ => Err(invalid(
                "display 必须是非空显示器名称（如 primary、virtual-preferred 或 \\\\.\\DISPLAY1）"
                    .to_owned(),
            )),
        },
        Key::Audio
        | Key::RenderSilence
        | Key::Gamepad
        | Key::Discovery
        | Key::Hdr
        | Key::Clipboard
        | Key::MatchClientMode => value
            .as_bool()
            .map(Value::Bool)
            .ok_or_else(|| invalid(format!("{} 必须是 true 或 false", key.name()))),
        Key::Fps | Key::MaxWidth | Key::MaxHeight | Key::BitrateBps | Key::FecParityPercent => {
            unreachable!("ranged keys are checked above")
        }
    }
}

/// A `SettingsPatch` (`{"values":{"fps":30,"encoder":null}}`): `Some` sets, `None` removes.
/// Every problem is reported at once; nothing is partially accepted.
pub fn parse_patch(text: &str) -> Result<BTreeMap<Key, Option<Value>>, Vec<SettingsError>> {
    let request =
        |message: &str| vec![SettingsError::new(ErrorCode::InvalidRequest, None, message)];
    let value: Value = serde_json::from_str(text.trim())
        .map_err(|error| request(&format!("请求不是有效的 JSON：{error}")))?;
    let object = value
        .as_object()
        .ok_or_else(|| request("请求必须是 JSON 对象 {\"values\":{…}}"))?;
    if let Some(other) = object.keys().find(|name| name.as_str() != "values") {
        return Err(request(&format!(
            "请求里不认识的字段 {other:?}，只接受 values"
        )));
    }
    let values = object
        .get("values")
        .and_then(Value::as_object)
        .ok_or_else(|| request("缺少 values 对象"))?;
    let mut patch = BTreeMap::new();
    let mut errors = Vec::new();
    for (name, value) in values {
        let Some(key) = Key::from_name(name) else {
            errors.push(SettingsError::new(
                ErrorCode::UnknownKey,
                None,
                format!("不认识的设置项 {name:?}"),
            ));
            continue;
        };
        if value.is_null() {
            patch.insert(key, None);
            continue;
        }
        match check(key, value) {
            Ok(value) => {
                patch.insert(key, Some(value));
            }
            Err(error) => errors.push(error),
        }
    }
    if errors.is_empty() {
        Ok(patch)
    } else {
        Err(errors)
    }
}

/// Non-blocking advice about a combination (`renderSilence` without `audio` does nothing).
fn combination_warnings(effective: impl Fn(Key) -> Value) -> Vec<SettingsError> {
    let mut warnings = Vec::new();
    if effective(Key::RenderSilence) == json!(true) && effective(Key::Audio) == json!(false) {
        warnings.push(SettingsError::new(
            ErrorCode::InvalidValue,
            Some(Key::RenderSilence),
            "开启串流声音后，静音时才能保持音频连接。",
        ));
    }
    warnings
}

// ---------------------------------------------------------------------------- CLI values

/// `serve` options as `(name, value)` pairs (`None` for flags), the way `Args` keeps them.
pub fn cli_values<'a>(options: impl IntoIterator<Item = (&'a str, Option<&'a str>)>) -> Values {
    let mut values = Values::new();
    for (name, value) in options {
        if let Some((key, value)) = cli_value(name, value) {
            values.insert(key, value);
        }
    }
    values
}

pub fn stream_fps(fps: u32) -> u32 {
    fps.clamp(STREAM_FPS_MIN, STREAM_FPS_LIMIT)
}

/// The value one explicit CLI option gives a key, as `serve` applies it.
fn cli_value(option: &str, value: Option<&str>) -> Option<(Key, Value)> {
    let (key, form) = Key::from_option(option)?;
    let value = match (form, value) {
        (OptionForm::Flag(set), _) => json!(set),
        (OptionForm::Value, Some(text)) => match key {
            Key::Fps => json!(stream_fps(text.parse::<u32>().ok()?)),
            Key::MaxWidth | Key::MaxHeight | Key::BitrateBps | Key::FecParityPercent => {
                json!(text.parse::<u32>().ok()?)
            }
            Key::Bind => json!(text.parse::<SocketAddr>().ok()?.to_string()),
            Key::Codec => {
                use crate::host_state::CodecPreference;
                json!(match CodecPreference::parse(text).ok()? {
                    CodecPreference::Auto => "auto",
                    CodecPreference::H264 => "h264",
                    CodecPreference::H265 => "h265",
                    CodecPreference::Av1 => "av1",
                })
            }
            _ => check(key, &json!(text)).ok()?,
        },
        (OptionForm::Value, None) => return None,
    };
    Some((key, value))
}

// --------------------------------------------------------------------------------- file

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileState {
    Missing,
    Valid,
    /// Not valid JSON or not a settings object: defaults are used, only `reset` writes.
    Unreadable,
    /// `settingsVersion` newer than [`SETTINGS_VERSION`]: same handling as unreadable.
    Unsupported,
}

#[derive(Debug, Clone)]
pub struct Loaded {
    pub state: FileState,
    pub revision: u64,
    pub values: Values,
    /// The exact text read, restored byte for byte by a migration rollback.
    pub raw: Option<String>,
    pub warnings: Vec<SettingsError>,
}

impl Loaded {
    fn editable(&self) -> bool {
        matches!(self.state, FileState::Missing | FileState::Valid)
    }
}

pub fn settings_path(state_dir: &Path) -> PathBuf {
    state_dir.join(SETTINGS_FILE)
}

fn read_text(path: &Path) -> Result<Option<String>, String> {
    crate::state_store::reject_link(path)?;
    match std::fs::read(path) {
        Ok(bytes) => String::from_utf8(bytes)
            .map(Some)
            .map_err(|_| format!("{} 不是 UTF-8 文本", path.display())),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(format!("{}: {error}", path.display())),
    }
}

/// Reads settings.json. Never fails: problems become warnings and the defaults apply.
pub fn load(state_dir: &Path) -> Loaded {
    let path = settings_path(state_dir);
    let unreadable = |message: String| Loaded {
        state: FileState::Unreadable,
        revision: 0,
        values: Values::new(),
        raw: None,
        warnings: vec![SettingsError::new(
            ErrorCode::SettingsUnreadable,
            None,
            message,
        )],
    };
    let text = match read_text(&path) {
        Ok(Some(text)) => text,
        Ok(None) => {
            return Loaded {
                state: FileState::Missing,
                revision: 0,
                values: Values::new(),
                raw: None,
                warnings: Vec::new(),
            };
        }
        Err(error) => return unreadable(format!("无法读取 settings.json，已使用默认值：{error}")),
    };
    let mut loaded = parse_file(&text).unwrap_or_else(|message| {
        unreadable(format!(
            "settings.json 已损坏，已使用默认值；运行 settings reset 后才能再改：{message}"
        ))
    });
    loaded.raw = Some(text);
    loaded
}

// Older settings allowed 1–14 FPS. Keep that choice on disk until the player changes it.
fn below_stream_minimum(key: Key, value: &Value) -> bool {
    key == Key::Fps
        && value
            .as_u64()
            .is_some_and(|fps| (1..u64::from(STREAM_FPS_MIN)).contains(&fps))
}

fn parse_file(text: &str) -> Result<Loaded, String> {
    let document: Value = serde_json::from_str(text).map_err(|error| error.to_string())?;
    let object = document.as_object().ok_or("不是 JSON 对象")?;
    let version = object
        .get("settingsVersion")
        .and_then(Value::as_u64)
        .ok_or("缺少 settingsVersion")?;
    let revision = object
        .get("revision")
        .and_then(Value::as_u64)
        .ok_or("缺少 revision")?;
    if version > SETTINGS_VERSION {
        return Ok(Loaded {
            state: FileState::Unsupported,
            revision,
            values: Values::new(),
            raw: None,
            warnings: vec![SettingsError::new(
                ErrorCode::UnsupportedVersion,
                None,
                format!(
                    "settings.json 的 settingsVersion {version} 比这台主机支持的 {SETTINGS_VERSION} 新，已使用默认值"
                ),
            )],
        });
    }
    let stored = object
        .get("values")
        .and_then(Value::as_object)
        .ok_or("缺少 values 对象")?;
    let mut values = Values::new();
    let mut warnings = Vec::new();
    for (name, value) in stored {
        let Some(key) = Key::from_name(name) else {
            // Kept forward-compatible: a newer host may have added it.
            warnings.push(SettingsError::new(
                ErrorCode::UnknownKey,
                None,
                format!("settings.json 里不认识的设置项 {name:?}，已忽略"),
            ));
            continue;
        };
        match check(key, value) {
            Ok(value) => {
                values.insert(key, value);
            }
            Err(mut error) if below_stream_minimum(key, value) => {
                values.insert(key, value.clone());
                error.message = format!(
                    "已保存的 {value} FPS 低于串流下限。请在设置中选择 {STREAM_FPS_MIN} 到 {STREAM_FPS_LIMIT} FPS。"
                );
                warnings.push(error);
            }
            Err(mut error) => {
                error.message =
                    format!("settings.json 里的值被忽略、改用默认值：{}", error.message);
                warnings.push(error);
            }
        }
    }
    Ok(Loaded {
        state: FileState::Valid,
        revision,
        values,
        raw: None,
        warnings,
    })
}

fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as u64)
        .unwrap_or(0)
}

/// Only change keys named by the operation. A newer host may understand other entries.
fn file_text(
    previous: Option<&str>,
    revision: u64,
    values: &Values,
    changed: impl IntoIterator<Item = Key>,
) -> String {
    let mut document = match previous {
        Some(text) => {
            serde_json::from_str::<Value>(text).expect("settings validated by parse_file")
        }
        None => json!({ "values": {} }),
    };
    document["settingsVersion"] = json!(SETTINGS_VERSION);
    document["revision"] = json!(revision);
    document["updatedAtUnixMs"] = json!(now_unix_ms());
    let stored = document["values"]
        .as_object_mut()
        .expect("validated settings object");
    for key in changed {
        match values.get(&key) {
            Some(value) => {
                stored.insert(key.name().to_owned(), value.clone());
            }
            None => {
                stored.remove(key.name());
            }
        }
    }
    let mut text = serde_json::to_string_pretty(&document).expect("JSON values serialize");
    text.push('\n');
    text
}

fn write_text(path: &Path, text: &str) -> Result<(), String> {
    crate::state_store::write_atomic(path, text.as_bytes())
}

fn remove_file(path: &Path) -> Result<(), String> {
    match std::fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(format!("{}: {error}", path.display())),
    }
}

// ------------------------------------------------------------------------ running host

/// The settings side of one running host: its explicit CLI options, the values it started
/// with, and the stored values a next session reads (kept in memory, updated on each write by
/// this host; the file is read once at startup).
pub struct LiveSettings {
    state_dir: PathBuf,
    cli: Values,
    startup_warnings: Vec<SettingsError>,
    inner: Mutex<LiveInner>,
}

struct LiveInner {
    file: Values,
    /// What this host uses now; `None` until it serves (a failed start uses nothing).
    running: Option<Values>,
}

impl LiveSettings {
    pub fn load(state_dir: PathBuf, cli: Values) -> Self {
        let loaded = load(&state_dir);
        let mut startup_warnings = loaded.warnings;
        if migration_pending(&state_dir) {
            startup_warnings.push(incomplete_warning());
        }
        Self {
            state_dir,
            cli,
            startup_warnings,
            inner: Mutex::new(LiveInner {
                file: loaded.values,
                running: None,
            }),
        }
    }

    pub fn state_dir(&self) -> &Path {
        &self.state_dir
    }

    pub fn cli(&self) -> &Values {
        &self.cli
    }

    pub fn startup_warnings(&self) -> &[SettingsError] {
        &self.startup_warnings
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, LiveInner> {
        self.inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// CLI > stored > default, for the next start or session.
    pub fn value(&self, key: Key) -> Value {
        effective(&self.cli, &self.lock().file, key).0
    }

    /// Records the values this host now serves with.
    pub fn mark_serving(&self) {
        let mut inner = self.lock();
        let running = Key::ALL
            .into_iter()
            .map(|key| (key, effective(&self.cli, &inner.file, key).0))
            .collect();
        inner.running = Some(running);
    }

    /// All `NextSession` settings a session starting now uses; recorded as running.
    pub fn begin_session_config(&self) -> SessionSettings {
        self.read_session_config(true)
    }

    /// Snapshot for negotiation. An offer alone does not apply pending settings.
    pub fn session_config(&self) -> SessionSettings {
        self.read_session_config(false)
    }

    fn read_session_config(&self, mark_running: bool) -> SessionSettings {
        let mut inner = self.lock();
        let mut resolve = |key| {
            let value = effective(&self.cli, &inner.file, key).0;
            if mark_running && let Some(running) = inner.running.as_mut() {
                running.insert(key, value.clone());
            }
            value
        };
        SessionSettings {
            encoder: resolve(Key::Encoder).as_str().unwrap_or("auto").to_owned(),
            encoder_quality: resolve(Key::EncoderQuality)
                .as_str()
                .unwrap_or("balanced")
                .to_owned(),
            render_silence: resolve(Key::RenderSilence).as_bool().unwrap_or(false),
            codec: resolve(Key::Codec).as_str().unwrap_or("auto").to_owned(),
            hdr: resolve(Key::Hdr).as_bool().unwrap_or(false),
            clipboard: resolve(Key::Clipboard).as_bool().unwrap_or(false),
            match_client_mode: resolve(Key::MatchClientMode).as_bool().unwrap_or(false),
        }
    }

    fn stored_changed(&self, values: &Values) {
        self.lock().file = values.clone();
    }

    fn running(&self) -> Option<Values> {
        self.lock().running.clone()
    }
}

/// The value and its source: explicit CLI, else stored, else default.
pub fn effective(cli: &Values, stored: &Values, key: Key) -> (Value, Source) {
    if let Some(value) = cli.get(&key) {
        (value.clone(), Source::Cli)
    } else if let Some(value) = stored.get(&key) {
        let effective = if below_stream_minimum(key, value) {
            json!(STREAM_FPS_MIN)
        } else {
            value.clone()
        };
        (effective, Source::File)
    } else {
        (key.default_value(), Source::Default)
    }
}

// ---------------------------------------------------------------------------- autostart

/// The sign-in autostart value (`HKCU\...\Run\LunetHost` in production).
pub trait Autostart {
    fn read(&self) -> Result<Option<String>, String>;
    fn write(&self, line: &str) -> Result<(), String>;
    /// Whether `line` starts this host binary, directly or through `lunet-hostw.exe`.
    fn points_to_current(&self, line: &str) -> bool;
    /// `autostartDetails`, read back now.
    fn details(&self) -> Value;
}

/// The explicit options of the registered autostart line when it starts this host: what the
/// next sign-in start uses, so an offline `settings get` can show `overriddenByCli`.
pub fn autostart_cli(autostart: &dyn Autostart) -> Values {
    let Ok(Some(line)) = autostart.read() else {
        return Values::new();
    };
    if !autostart.points_to_current(&line) {
        return Values::new();
    }
    let (_, arguments) = split_command_line(&line);
    if arguments.first().map(String::as_str) != Some("start") {
        return Values::new();
    }
    cli_values(
        options(&arguments[1..])
            .filter_map(|(word, value)| Some((word.strip_prefix("--")?, value))),
    )
}

/// Options that stay on the command line without a warning.
const KEPT_QUIETLY: [&str; 3] = ["state-dir", "no-wait", "tray"];

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct Kept {
    /// As on the command line (`--state-dir`, or a stray positional token).
    option: String,
    value: Option<String>,
    /// Why it stays, when the user should know (`None` for `--state-dir` and `--no-wait`).
    warning: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct Conflict {
    key: Key,
    stored: Value,
    command_line: Value,
}

/// `migrate-autostart preview`: nothing is written.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct MigrationPlan {
    needed: bool,
    revision: u64,
    run_value: String,
    run_value_sha256: String,
    /// The `SettingsPatch` apply writes: `{"values":{…}}`.
    patch: Value,
    conflicts: Vec<Conflict>,
    kept: Vec<Kept>,
    new_command_line: String,
    effects: BTreeMap<Key, Effect>,
    /// Other autostart kinds (`hklm-run`, `scheduled-task`, …): reported, never migrated.
    other_autostart: Vec<String>,
    #[serde(skip)]
    movable: Values,
}

pub fn sha256_hex(text: &str) -> String {
    lunet_stream_transport::certificate_fingerprint(text.as_bytes())
        .trim_start_matches("sha256:")
        .to_owned()
}

fn other_autostart(details: &Value) -> Vec<String> {
    details["entries"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|entry| entry["kind"].as_str())
        .filter(|kind| *kind != "hkcu-run")
        .map(str::to_owned)
        .collect()
}

fn plan(
    ctx: &Context,
    loaded: &Loaded,
    details: Option<&Value>,
) -> Result<MigrationPlan, SettingsError> {
    let nothing = |message: &str| SettingsError::new(ErrorCode::NothingToMigrate, None, message);
    let line = ctx
        .autostart
        .read()
        .map_err(|error| nothing(&format!("无法读取登录自启动项：{error}")))?
        .ok_or_else(|| nothing("没有登记登录自启动（HKCU Run）"))?;
    if !ctx.autostart.points_to_current(&line) {
        return Err(nothing("登录自启动项不是指向这台主机，不迁移，请自行处理"));
    }
    let (program, arguments) = split_command_line(&line);
    if arguments.first().map(String::as_str) != Some("start") {
        return Err(nothing("登录自启动命令不是 start，不迁移"));
    }
    let mut movable = Values::new();
    let mut kept_arguments = vec!["start".to_owned()];
    let mut kept = Vec::new();
    for (word, value) in options(&arguments[1..]) {
        let name = word.strip_prefix("--");
        if let Some((key, parsed)) = name.and_then(|name| cli_value(name, value))
            && check(key, &parsed).is_ok()
        {
            movable.insert(key, parsed);
            continue;
        }
        let warning = match name {
            None => Some("无法识别的参数，留在命令行".to_owned()),
            Some(name) if KEPT_QUIETLY.contains(&name) => None,
            Some(name) if Key::from_option(name).is_some() => {
                Some("值不在设置文件允许的范围内，留在命令行".to_owned())
            }
            Some(_) => Some("不是可编辑设置（启动方式、调试或安全选项），留在命令行".to_owned()),
        };
        kept_arguments.push(word.to_owned());
        kept_arguments.extend(value.map(str::to_owned));
        kept.push(Kept {
            option: word.to_owned(),
            value: value.map(str::to_owned),
            warning,
        });
    }
    let conflicts = movable
        .iter()
        .filter_map(|(key, value)| {
            let stored = loaded.values.get(key)?;
            (stored != value).then(|| Conflict {
                key: *key,
                stored: stored.clone(),
                command_line: value.clone(),
            })
        })
        .collect();
    let patch_values: Map<String, Value> = movable
        .iter()
        .map(|(key, value)| (key.name().to_owned(), value.clone()))
        .collect();
    Ok(MigrationPlan {
        needed: !movable.is_empty(),
        revision: loaded.revision,
        run_value_sha256: sha256_hex(&line),
        run_value: line,
        patch: json!({ "values": patch_values }),
        conflicts,
        kept,
        new_command_line: join_command_line(&program, &kept_arguments),
        effects: movable.keys().map(|key| (*key, key.effect())).collect(),
        other_autostart: match details {
            Some(details) => other_autostart(details),
            None => other_autostart(&ctx.autostart.details()),
        },
        movable,
    })
}

/// `settings-migration.json`: everything needed to put the old state back.
#[derive(Debug, Clone, Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct Journal {
    version: u64,
    run_value_before: String,
    /// settings.json before, byte for byte; `None` = there was none.
    settings_before: Option<String>,
    settings_after: String,
    revision_after: u64,
    new_command_line: String,
    created_at_unix_ms: u64,
}

fn journal_path(state_dir: &Path) -> PathBuf {
    state_dir.join(MIGRATION_FILE)
}

pub fn migration_pending(state_dir: &Path) -> bool {
    journal_path(state_dir).exists()
}

fn incomplete_warning() -> SettingsError {
    SettingsError::new(
        ErrorCode::MigrationIncomplete,
        None,
        "上次自启动参数迁移没有完成；主机照常按命令行启动。请选择 settings migrate-autostart undo（恢复原状）或 resume（继续完成）",
    )
}

fn read_journal(state_dir: &Path) -> Result<Journal, Vec<SettingsError>> {
    let text = match read_text(&journal_path(state_dir)) {
        Ok(Some(text)) => text,
        Ok(None) => {
            return fail(
                ErrorCode::NothingToMigrate,
                None,
                "没有未完成的自启动参数迁移",
            );
        }
        Err(error) => {
            return fail(
                ErrorCode::MigrationIncomplete,
                None,
                format!("迁移日志无法读取：{error}"),
            );
        }
    };
    serde_json::from_str::<Journal>(&text)
        .ok()
        .filter(|journal| journal.version == MIGRATION_VERSION)
        .ok_or_else(|| {
            vec![SettingsError::new(
                ErrorCode::MigrationIncomplete,
                None,
                "迁移日志已损坏，需要手动处理",
            )]
        })
}

/// Steps 4–5: write the new Run value, then read both back.
fn finish(ctx: &Context, journal: &Journal) -> Result<(), String> {
    ctx.autostart
        .write(&journal.new_command_line)
        .map_err(|error| format!("写入登录自启动项失败：{error}"))?;
    let run = ctx
        .autostart
        .read()
        .map_err(|error| format!("回读登录自启动项失败：{error}"))?;
    if run.as_deref() != Some(journal.new_command_line.as_str())
        || !ctx.autostart.points_to_current(&journal.new_command_line)
    {
        return Err(format!(
            "登录自启动项回读不一致：{}",
            run.unwrap_or_default()
        ));
    }
    let loaded = load(ctx.state_dir);
    if loaded.raw.as_deref() != Some(journal.settings_after.as_str())
        || loaded.state != FileState::Valid
        || loaded.revision != journal.revision_after
    {
        return Err("settings.json 回读不一致".to_owned());
    }
    Ok(())
}

/// Puts settings.json and the Run value back from the journal and checks both.
fn restore(ctx: &Context, journal: &Journal) -> Result<(), String> {
    let path = settings_path(ctx.state_dir);
    let mut problems = Vec::new();
    let settings = match &journal.settings_before {
        Some(text) => write_text(&path, text),
        None => remove_file(&path),
    };
    if let Err(error) = settings {
        problems.push(format!("settings.json 恢复失败：{error}"));
    }
    if let Err(error) = ctx.autostart.write(&journal.run_value_before) {
        problems.push(format!("登录自启动项恢复失败：{error}"));
    }
    if problems.is_empty() {
        if read_text(&path).ok() != Some(journal.settings_before.clone()) {
            problems.push("settings.json 恢复后回读不一致".to_owned());
        }
        if ctx.autostart.read().ok().flatten().as_deref() != Some(journal.run_value_before.as_str())
        {
            problems.push("登录自启动项恢复后回读不一致".to_owned());
        }
    }
    if problems.is_empty() {
        Ok(())
    } else {
        Err(problems.join("；"))
    }
}

/// After a failed step 4/5 (or `resume`): roll back, and report what happened.
fn roll_back(ctx: &Context, journal: &Journal, reason: String) -> Vec<SettingsError> {
    match restore(ctx, journal) {
        Ok(()) => {
            let removed = remove_file(&journal_path(ctx.state_dir));
            let mut message = format!("迁移失败，已恢复原状：{reason}");
            if let Err(error) = removed {
                message.push_str(&format!("（迁移日志未能删除：{error}）"));
            }
            vec![SettingsError::new(
                ErrorCode::MigrationRolledBack,
                None,
                message,
            )]
        }
        Err(error) => vec![rollback_failed(
            ctx,
            format!("迁移失败（{reason}），恢复也失败：{error}"),
        )],
    }
}

fn rollback_failed(ctx: &Context, message: String) -> SettingsError {
    SettingsError {
        state: Some(json!({
            "settingsJson": read_text(&settings_path(ctx.state_dir)).unwrap_or_else(|error| Some(format!("<{error}>"))),
            "runValue": ctx.autostart.read().unwrap_or_else(|error| Some(format!("<{error}>"))),
            "journal": journal_path(ctx.state_dir).display().to_string(),
        })),
        ..SettingsError::new(ErrorCode::MigrationRollbackFailed, None, message)
    }
}

// ----------------------------------------------------------------------------- commands

/// Who answers a `settings …` command.
pub struct Context<'a> {
    pub state_dir: &'a Path,
    /// The running host; `None` for the offline CLI (which holds `host.lock`).
    pub live: Option<&'a LiveSettings>,
    /// Explicit CLI options in force: the running host's own, or the autostart line's.
    pub cli: &'a Values,
    pub autostart: &'a dyn Autostart,
}

/// One `settings …` command (the text after `settings`); replies are JSON, `ok=false` with
/// `{"errors":[…]}`.
pub fn command(ctx: &Context, rest: &str) -> (bool, String) {
    let outcome = if rest.len() > MAX_COMMAND_BYTES {
        fail(ErrorCode::InvalidRequest, None, "请求超过 4 KiB")
    } else {
        dispatch(ctx, rest.trim())
    };
    match outcome {
        Ok(value) => (
            true,
            serde_json::to_string_pretty(&value).expect("JSON values serialize"),
        ),
        Err(errors) => (
            false,
            serde_json::to_string_pretty(&json!({ "errors": errors }))
                .expect("JSON values serialize"),
        ),
    }
}

const USAGE: &str = "用法：settings get | validate <json> | set <revision> <json> | reset <revision> [key…] | migrate-autostart preview | apply <revision> <runValueSha256> | undo | resume";

fn dispatch(ctx: &Context, rest: &str) -> Outcome {
    let (verb, arguments) = rest.split_once([' ', '\t']).unwrap_or((rest, ""));
    let arguments = arguments.trim();
    match verb {
        "get" if arguments.is_empty() => Ok(view(ctx)),
        "validate" => validate(ctx, arguments),
        "set" => set(ctx, arguments),
        "reset" => reset(ctx, arguments),
        "migrate-autostart" => {
            let (action, arguments) = arguments.split_once(' ').unwrap_or((arguments, ""));
            match action {
                "preview" => preview(ctx),
                "apply" => apply(ctx, arguments.trim()),
                "undo" => undo(ctx),
                "resume" => resume(ctx),
                _ => fail(ErrorCode::InvalidRequest, None, USAGE),
            }
        }
        _ => fail(ErrorCode::InvalidRequest, None, USAGE),
    }
}

fn parse_revision(text: &str) -> Result<u64, Vec<SettingsError>> {
    text.parse::<u64>().map_err(|_| {
        vec![SettingsError::new(
            ErrorCode::InvalidRequest,
            None,
            format!("revision {text:?} 必须是数字；{USAGE}"),
        )]
    })
}

/// `settings get`: a `SettingsView`.
fn view(ctx: &Context) -> Value {
    let loaded = load(ctx.state_dir);
    view_of(ctx, &loaded)
}

fn view_of(ctx: &Context, loaded: &Loaded) -> Value {
    let running = ctx.live.and_then(LiveSettings::running);
    let fields: Vec<Value> = Key::ALL
        .into_iter()
        .map(|key| {
            let stored = loaded.values.get(&key).cloned();
            let (effective_value, source) = effective(ctx.cli, &loaded.values, key);
            let running_value = running
                .as_ref()
                .and_then(|running| running.get(&key).cloned());
            let pending = running_value
                .as_ref()
                .is_some_and(|value| *value != effective_value);
            json!({
                "key": key,
                "stored": stored,
                "running": running_value,
                "effective": effective_value,
                "source": source,
                "effect": key.effect(),
                "pending": pending,
                "overriddenByCli": source == Source::Cli && stored.is_some(),
            })
        })
        .collect();
    let mut warnings = loaded.warnings.clone();
    if migration_pending(ctx.state_dir) {
        warnings.push(incomplete_warning());
    }
    warnings.extend(combination_warnings(|key| {
        effective(ctx.cli, &loaded.values, key).0
    }));
    let details = ctx.autostart.details();
    let migration = plan(ctx, loaded, Some(&details)).ok();
    json!({
        "settingsVersion": SETTINGS_VERSION,
        "supportsReceiverQuality": true,
        "mode": if loaded.editable() { "editable" } else { "read-only" },
        "file": settings_path(ctx.state_dir).display().to_string(),
        "revision": loaded.revision,
        "fields": fields,
        "autostartDetails": details,
        "autostartMigration": migration,
        "warnings": warnings,
    })
}

fn effects_of<'a>(keys: impl IntoIterator<Item = &'a Key>) -> BTreeMap<Key, Effect> {
    keys.into_iter().map(|key| (*key, key.effect())).collect()
}

/// `settings validate <json>`: the same checks as `set`, nothing written.
fn validate(ctx: &Context, json_text: &str) -> Outcome {
    let patch = parse_patch(json_text)?;
    let stored = load(ctx.state_dir).values;
    let after = patched(&stored, &patch);
    Ok(json!({
        "errors": [],
        "effects": effects_of(patch.keys()),
        "warnings": combination_warnings(|key| effective(ctx.cli, &after, key).0),
    }))
}

fn patched(stored: &Values, patch: &BTreeMap<Key, Option<Value>>) -> Values {
    let mut values = stored.clone();
    for (key, value) in patch {
        match value {
            Some(value) => values.insert(*key, value.clone()),
            None => values.remove(key),
        };
    }
    values
}

fn refuse_while_migrating(ctx: &Context) -> Result<(), Vec<SettingsError>> {
    if migration_pending(ctx.state_dir) {
        return Err(vec![incomplete_warning()]);
    }
    Ok(())
}

/// The editable file at `revision`, or why it cannot be written.
fn writable(ctx: &Context, revision: u64) -> Result<Loaded, Vec<SettingsError>> {
    refuse_while_migrating(ctx)?;
    let loaded = load(ctx.state_dir);
    if !loaded.editable() {
        return fail(
            ErrorCode::ReadOnly,
            None,
            "settings.json 无法读取或版本更新，只接受不带键的 settings reset",
        );
    }
    if revision != loaded.revision {
        return Err(vec![SettingsError::conflict(loaded.revision)]);
    }
    Ok(loaded)
}

/// Writes `values` as the next revision and reports the effect of `keys`.
fn commit(ctx: &Context, loaded: &Loaded, values: Values, keys: Vec<Key>) -> Outcome {
    let revision = loaded.revision + 1;
    let text = file_text(
        loaded.raw.as_deref(),
        revision,
        &values,
        keys.iter().copied(),
    );
    write_text(&settings_path(ctx.state_dir), &text).map_err(|error| {
        vec![SettingsError::new(
            ErrorCode::WriteFailed,
            None,
            format!("写入 settings.json 失败：{error}"),
        )]
    })?;
    if let Some(live) = ctx.live {
        live.stored_changed(&values);
    }
    let mut result = set_result(ctx, revision, &keys);
    result["warnings"] = json!(combination_warnings(
        |key| effective(ctx.cli, &values, key).0
    ));
    Ok(result)
}

fn set_result(ctx: &Context, revision: u64, keys: &[Key]) -> Value {
    let overridden: Vec<Key> = keys
        .iter()
        .copied()
        .filter(|key| ctx.cli.contains_key(key))
        .collect();
    let by_effect = |effect: Effect| -> Vec<Key> {
        keys.iter()
            .copied()
            .filter(|key| key.effect() == effect && !overridden.contains(key))
            .collect()
    };
    json!({
        "revision": revision,
        // Only sign-in autostart is hot, and it is not a settings.json key.
        "applied": Vec::<Key>::new(),
        "nextSession": by_effect(Effect::NextSession),
        "restartRequired": by_effect(Effect::Restart),
        "overriddenByCli": overridden,
        "view": view(ctx),
    })
}

/// `settings set <revision> <json>`.
fn set(ctx: &Context, arguments: &str) -> Outcome {
    let (revision, json_text) = arguments
        .split_once(' ')
        .ok_or_else(|| vec![SettingsError::new(ErrorCode::InvalidRequest, None, USAGE)])?;
    let revision = parse_revision(revision)?;
    let patch = parse_patch(json_text)?;
    let loaded = writable(ctx, revision)?;
    let values = patched(&loaded.values, &patch);
    commit(ctx, &loaded, values, patch.keys().copied().collect())
}

/// `settings reset <revision> [key…]`: removes the keys (all without keys). The only write an
/// unreadable or newer file accepts, and then only for all keys; that file is kept aside as
/// `settings.json.unreadable-<unix ms>`, never silently overwritten.
fn reset(ctx: &Context, arguments: &str) -> Outcome {
    let mut words = arguments.split_whitespace();
    let revision = parse_revision(words.next().unwrap_or(""))?;
    let mut keys = Vec::new();
    for word in words {
        match Key::from_name(word) {
            Some(key) => keys.push(key),
            None => {
                return fail(
                    ErrorCode::UnknownKey,
                    None,
                    format!("不认识的设置项 {word:?}"),
                );
            }
        }
    }
    refuse_while_migrating(ctx)?;
    let mut loaded = load(ctx.state_dir);
    if !loaded.editable() {
        if !keys.is_empty() {
            return fail(
                ErrorCode::ReadOnly,
                None,
                "settings.json 无法读取或版本更新，只能整体 reset（不带键）",
            );
        }
        if revision != loaded.revision {
            return Err(vec![SettingsError::conflict(loaded.revision)]);
        }
        let path = settings_path(ctx.state_dir);
        let aside = ctx
            .state_dir
            .join(format!("{SETTINGS_FILE}.unreadable-{}", now_unix_ms()));
        if path.exists() {
            std::fs::rename(&path, &aside).map_err(|error| {
                vec![SettingsError::new(
                    ErrorCode::WriteFailed,
                    None,
                    format!("无法保留原 settings.json：{error}"),
                )]
            })?;
        }
        loaded.raw = None;
        return commit(ctx, &loaded, Values::new(), Key::ALL.to_vec());
    }
    if revision != loaded.revision {
        return Err(vec![SettingsError::conflict(loaded.revision)]);
    }
    if keys.is_empty() {
        // Only an explicit full reset discards fields from another host version.
        loaded.raw = None;
        keys = loaded.values.keys().copied().collect();
    }
    let mut values = loaded.values.clone();
    for key in &keys {
        values.remove(key);
    }
    commit(ctx, &loaded, values, keys)
}

fn preview(ctx: &Context) -> Outcome {
    let loaded = load(ctx.state_dir);
    let plan = plan(ctx, &loaded, None).map_err(|error| vec![error])?;
    Ok(serde_json::to_value(plan).expect("plan serializes"))
}

/// `migrate-autostart apply <revision> <runValueSha256>`.
fn apply(ctx: &Context, arguments: &str) -> Outcome {
    let (revision, sha) = arguments
        .split_once(' ')
        .ok_or_else(|| vec![SettingsError::new(ErrorCode::InvalidRequest, None, USAGE)])?;
    let revision = parse_revision(revision)?;
    let loaded = writable(ctx, revision)?;
    // 4.1 compare-and-swap on the Run value too: someone may have changed autostart.
    let current = ctx.autostart.read().unwrap_or(None);
    if current.as_deref().map(sha256_hex).as_deref()
        != Some(sha.trim().to_ascii_lowercase().as_str())
    {
        return fail(
            ErrorCode::AutostartChanged,
            None,
            "登录自启动项在预览之后被改过，请重新 preview",
        );
    }
    let plan = plan(ctx, &loaded, None).map_err(|error| vec![error])?;
    if !plan.needed {
        return fail(
            ErrorCode::NothingToMigrate,
            None,
            "自启动命令行里没有可迁移的设置",
        );
    }
    let values = patched(
        &loaded.values,
        &plan
            .movable
            .iter()
            .map(|(key, value)| (*key, Some(value.clone())))
            .collect(),
    );
    let journal = Journal {
        version: MIGRATION_VERSION,
        run_value_before: plan.run_value.clone(),
        settings_before: loaded.raw.clone(),
        settings_after: file_text(
            loaded.raw.as_deref(),
            loaded.revision + 1,
            &values,
            plan.movable.keys().copied(),
        ),
        revision_after: loaded.revision + 1,
        new_command_line: plan.new_command_line.clone(),
        created_at_unix_ms: now_unix_ms(),
    };
    let write_failed = |step: &str, error: String| {
        vec![SettingsError::new(
            ErrorCode::WriteFailed,
            None,
            format!("{step}：{error}（没有做任何改动）"),
        )]
    };
    // 4.2 journal first, so a crash after this point can always be undone.
    let journal_text = serde_json::to_string_pretty(&journal).expect("journal serializes");
    write_text(&journal_path(ctx.state_dir), &journal_text)
        .map_err(|error| write_failed("写入迁移日志失败", error))?;
    // 4.3 settings.json (atomic: either replaced or unchanged).
    if let Err(error) = write_text(&settings_path(ctx.state_dir), &journal.settings_after) {
        let _ = remove_file(&journal_path(ctx.state_dir));
        return Err(write_failed("写入 settings.json 失败", error));
    }
    complete(ctx, &journal, &plan.movable)
}

// Changing sign-in options leaves a running process's arguments intact. Offline replies
// must use the updated Run entry, just as the next `settings get` will.
fn after_autostart_change(ctx: &Context, reply: impl FnOnce(&Context) -> Value) -> Value {
    if let Some(live) = ctx.live {
        live.stored_changed(&load(ctx.state_dir).values);
        return reply(ctx);
    }
    let cli = autostart_cli(ctx.autostart);
    reply(&Context { cli: &cli, ..*ctx })
}

/// Finish a migration whose settings file has already been written.
fn complete(ctx: &Context, journal: &Journal, migrated: &Values) -> Outcome {
    if let Err(reason) = finish(ctx, journal) {
        return Err(roll_back(ctx, journal, reason));
    }
    let mut warnings = Vec::new();
    if let Err(error) = remove_file(&journal_path(ctx.state_dir)) {
        warnings.push(SettingsError::new(
            ErrorCode::WriteFailed,
            None,
            format!("迁移已完成，但迁移日志未能删除：{error}"),
        ));
    }
    let keys: Vec<Key> = migrated.keys().copied().collect();
    let mut result = after_autostart_change(ctx, |current| {
        set_result(current, journal.revision_after, &keys)
    });
    result["migrated"] = json!(keys);
    result["registered"] = json!(journal.new_command_line);
    result["autostartDetails"] = result["view"]["autostartDetails"].clone();
    result["warnings"] = json!(warnings);
    Ok(result)
}

/// `migrate-autostart undo`: back to the state before an interrupted migration.
fn undo(ctx: &Context) -> Outcome {
    let journal = read_journal(ctx.state_dir)?;
    restore(ctx, &journal)
        .map_err(|error| vec![rollback_failed(ctx, format!("恢复失败：{error}"))])?;
    remove_file(&journal_path(ctx.state_dir)).map_err(|error| {
        vec![SettingsError::new(
            ErrorCode::WriteFailed,
            None,
            format!("已恢复原状，但迁移日志未能删除：{error}"),
        )]
    })?;
    Ok(json!({ "undone": true, "view": after_autostart_change(ctx, view) }))
}

/// `migrate-autostart resume`: redo steps 4.3–4.6 of an interrupted migration, provided
/// nobody changed settings.json or the Run value to something else meanwhile.
fn resume(ctx: &Context) -> Outcome {
    let journal = read_journal(ctx.state_dir)?;
    let run = ctx.autostart.read().unwrap_or(None);
    if run.as_deref() != Some(journal.run_value_before.as_str())
        && run.as_deref() != Some(journal.new_command_line.as_str())
    {
        return fail(
            ErrorCode::AutostartChanged,
            None,
            "登录自启动项已被改成别的命令，不能继续；请用 undo 或手动处理",
        );
    }
    let path = settings_path(ctx.state_dir);
    let settings = read_text(&path).map_err(|error| {
        vec![SettingsError::new(
            ErrorCode::WriteFailed,
            None,
            format!("无法读取 settings.json：{error}"),
        )]
    })?;
    if settings.as_deref() != Some(journal.settings_after.as_str()) {
        if settings != journal.settings_before {
            return Err(vec![SettingsError::conflict(load(ctx.state_dir).revision)]);
        }
        if let Err(error) = write_text(&path, &journal.settings_after) {
            return Err(roll_back(
                ctx,
                &journal,
                format!("写入 settings.json 失败：{error}"),
            ));
        }
    }
    let migrated = parse_file(&journal.settings_after)
        .map(|after| {
            let before = journal
                .settings_before
                .as_deref()
                .and_then(|text| parse_file(text).ok())
                .map(|loaded| loaded.values)
                .unwrap_or_default();
            after
                .values
                .into_iter()
                .filter(|(key, value)| before.get(key) != Some(value))
                .collect()
        })
        .unwrap_or_default();
    complete(ctx, &journal, &migrated)
}

#[cfg(test)]
#[path = "settings_tests.rs"]
mod tests;
