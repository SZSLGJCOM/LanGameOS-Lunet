//! Unit tests for `settings.rs`. The registry is a fake: no test touches the real Run key.

use std::{
    cell::{Cell, RefCell},
    fs,
};

use super::*;

const HOST: &str = r"C:\Lunet Host\lunet-hostw.exe";

/// An in-memory `HKCU` Run value with failure injection.
#[derive(Default)]
struct FakeRun {
    value: RefCell<Option<String>>,
    writes: Cell<usize>,
    /// 1-based write numbers that fail.
    failing: RefCell<Vec<usize>>,
    /// Writes "succeed" but leave the value unchanged (read-back mismatch).
    ignore_writes: Cell<bool>,
}

impl FakeRun {
    fn with(line: &str) -> Self {
        let fake = Self::default();
        *fake.value.borrow_mut() = Some(line.to_owned());
        fake
    }
    fn get(&self) -> Option<String> {
        self.value.borrow().clone()
    }
}

impl Autostart for FakeRun {
    fn read(&self) -> Result<Option<String>, String> {
        Ok(self.get())
    }
    fn write(&self, line: &str) -> Result<(), String> {
        let count = self.writes.get() + 1;
        self.writes.set(count);
        if self.failing.borrow().contains(&count) {
            return Err(format!("injected failure on write {count}"));
        }
        if !self.ignore_writes.get() {
            *self.value.borrow_mut() = Some(line.to_owned());
        }
        Ok(())
    }
    fn points_to_current(&self, line: &str) -> bool {
        let (program, _) = split_command_line(line);
        program.eq_ignore_ascii_case(HOST)
            || program.eq_ignore_ascii_case(r"C:\Lunet Host\lunet-host.exe")
    }
    fn details(&self) -> Value {
        let mut entries = vec![];
        if let Some(line) = self.get() {
            entries.push(json!({"kind": "hkcu-run", "command": line}));
        }
        entries.push(json!({"kind": "scheduled-task", "command": "x"}));
        json!({"enabled": self.get().is_some(), "entries": entries})
    }
}

fn temp_dir() -> PathBuf {
    let directory = std::env::temp_dir().join(format!("lunet-settings-{}", uuid::Uuid::new_v4()));
    crate::state_store::private_directory(&directory).unwrap();
    directory
}

fn ctx<'a>(
    dir: &'a Path,
    run: &'a FakeRun,
    cli: &'a Values,
    live: Option<&'a LiveSettings>,
) -> Context<'a> {
    Context {
        state_dir: dir,
        live,
        cli,
        autostart: run,
    }
}

fn run_cmd(context: &Context, line: &str) -> (bool, Value) {
    let (ok, text) = command(context, line);
    (
        ok,
        serde_json::from_str(&text).unwrap_or_else(|error| panic!("{error}: {text}")),
    )
}

fn codes(reply: &Value) -> Vec<String> {
    reply["errors"]
        .as_array()
        .unwrap()
        .iter()
        .map(|error| error["code"].as_str().unwrap().to_owned())
        .collect()
}

fn field<'a>(view: &'a Value, key: &str) -> &'a Value {
    view["fields"]
        .as_array()
        .unwrap()
        .iter()
        .find(|field| field["key"] == key)
        .unwrap()
}

#[test]
fn every_error_code_has_its_kebab_case_id() {
    let ids: Vec<Value> = [
        ErrorCode::InvalidRequest,
        ErrorCode::UnsupportedVersion,
        ErrorCode::UnknownKey,
        ErrorCode::InvalidValue,
        ErrorCode::OutOfRange,
        ErrorCode::RevisionConflict,
        ErrorCode::ReadOnly,
        ErrorCode::StateInUse,
        ErrorCode::WriteFailed,
        ErrorCode::SettingsUnreadable,
        ErrorCode::AutostartChanged,
        ErrorCode::NothingToMigrate,
        ErrorCode::MigrationRolledBack,
        ErrorCode::MigrationRollbackFailed,
        ErrorCode::MigrationIncomplete,
    ]
    .into_iter()
    .map(|code| serde_json::to_value(code).unwrap())
    .collect();
    assert_eq!(
        ids,
        [
            "invalid-request",
            "unsupported-version",
            "unknown-key",
            "invalid-value",
            "out-of-range",
            "revision-conflict",
            "read-only",
            "state-in-use",
            "write-failed",
            "settings-unreadable",
            "autostart-changed",
            "nothing-to-migrate",
            "migration-rolled-back",
            "migration-rollback-failed",
            "migration-incomplete",
        ]
        .map(Value::from)
    );
    let error = SettingsError::conflict(7);
    let value = serde_json::to_value(&error).unwrap();
    assert_eq!(value["currentRevision"], 7);
    assert_eq!(value["key"], Value::Null);
    assert!(
        value.get("min").is_none(),
        "absent optional fields are omitted"
    );
}

#[test]
fn keys_effects_and_defaults_match_the_cli() {
    assert_eq!(Key::ALL.len(), 18);
    for key in Key::ALL {
        assert_eq!(Key::from_name(key.name()), Some(key));
        assert_eq!(serde_json::to_value(key).unwrap(), key.name());
        assert_eq!(
            check(key, &key.default_value()).ok().or(Some(Value::Null)),
            Some(key.default_value()),
            "{key:?}"
        );
    }
    let next: Vec<Key> = Key::ALL
        .into_iter()
        .filter(|key| key.effect() == Effect::NextSession)
        .collect();
    assert_eq!(
        next,
        [
            Key::Encoder,
            Key::RenderSilence,
            Key::Codec,
            Key::Hdr,
            Key::Clipboard,
            Key::MatchClientMode,
            Key::EncoderQuality,
        ],
        "only these apply to the next session"
    );
    assert_eq!(
        serde_json::to_value(Effect::NextSession).unwrap(),
        "next-session"
    );
    assert_eq!(serde_json::to_value(Effect::Restart).unwrap(), "restart");
    assert_eq!(Key::Fps.default_value(), json!(240));
    assert_eq!(Key::MaxWidth.default_value(), json!(3840));
    assert_eq!(Key::MaxHeight.default_value(), json!(2160));
    assert_eq!(Key::BitrateBps.default_value(), json!(150_000_000));
    assert_eq!(Key::EncoderQuality.default_value(), json!("balanced"));
    assert_eq!(Key::FecParityPercent.default_value(), json!(20));
    assert_eq!(Key::Codec.default_value(), json!("auto"));
    assert_eq!(Key::Hdr.default_value(), json!(false));
    assert_eq!(Key::Clipboard.default_value(), json!(false));
    assert_eq!(Key::Display.default_value(), json!("primary"));
    assert_eq!(Key::MatchClientMode.default_value(), json!(false));
}

#[test]
fn values_are_validated_and_normalized() {
    assert_eq!(check(Key::Fps, &json!(30)).unwrap(), json!(30));
    assert_eq!(check(Key::Fps, &json!(15)).unwrap(), json!(15));
    for (key, bad, min, max) in [
        (Key::Fps, 0, 15, 240),
        (Key::Fps, 14, 15, 240),
        (Key::Fps, 241, 15, 240),
        (Key::MaxWidth, 1, 2, 7680),
        (Key::MaxHeight, 4321, 2, 4320),
        (Key::BitrateBps, 499_999, 500_000, 150_000_000),
        (Key::FecParityPercent, 101, 0, 100),
    ] {
        let error = check(key, &json!(bad)).unwrap_err();
        assert_eq!(error.code, ErrorCode::OutOfRange, "{key:?}");
        assert_eq!((error.min, error.max), (Some(min), Some(max)));
        assert_eq!(error.key, Some(key));
    }
    assert_eq!(
        check(Key::FecParityPercent, &json!(0)).unwrap(),
        json!(0),
        "0 = off"
    );
    for (key, bad) in [
        (Key::Fps, json!("30")),
        (Key::Fps, json!(30.5)),
        (Key::Fps, json!(-1)),
        (Key::Bind, json!("localhost:1")),
        (Key::Bind, json!(47990)),
        (Key::Advertise, json!("pc.local")),
        (Key::Encoder, json!("nvenc")),
        (Key::EncoderQuality, json!("auto")),
        (Key::EncoderQuality, json!(1)),
        (Key::Codec, json!("vp9")),
        (Key::Display, json!("")),
        (Key::Hdr, json!("yes")),
        (Key::Clipboard, json!(1)),
        (Key::MatchClientMode, json!(0)),
        (Key::Audio, json!("yes")),
        (Key::Discovery, json!(1)),
    ] {
        assert_eq!(
            check(key, &bad).unwrap_err().code,
            ErrorCode::InvalidValue,
            "{key:?} {bad}"
        );
    }
    assert_eq!(
        check(Key::Bind, &json!("0.0.0.0:0")).unwrap_err().code,
        ErrorCode::OutOfRange
    );
    assert_eq!(
        check(Key::Bind, &json!(" 0.0.0.0:47991 ")).unwrap(),
        json!("0.0.0.0:47991")
    );
    assert_eq!(
        check(Key::Advertise, &json!("192.168.1.5")).unwrap(),
        json!("192.168.1.5")
    );
    assert_eq!(
        check(Key::Advertise, &json!("192.168.1.5:5000")).unwrap(),
        json!("192.168.1.5:5000")
    );
    assert_eq!(
        check(Key::Encoder, &json!("software")).unwrap(),
        json!("software")
    );
}

#[test]
fn a_patch_is_all_or_nothing_and_lists_every_problem() {
    let patch = parse_patch(r#"{"values":{"fps":30,"encoder":null}}"#).unwrap();
    assert_eq!(patch[&Key::Fps], Some(json!(30)));
    assert_eq!(patch[&Key::Encoder], None, "null removes the key");
    let errors = parse_patch(r#"{"values":{"fps":999,"colour":1,"encoder":"x","audio":false}}"#)
        .unwrap_err();
    let mut found: Vec<ErrorCode> = errors.iter().map(|error| error.code).collect();
    found.sort_by_key(|code| format!("{code:?}"));
    assert_eq!(
        found,
        [
            ErrorCode::InvalidValue,
            ErrorCode::OutOfRange,
            ErrorCode::UnknownKey
        ]
    );
    for bad in [
        "",
        "[]",
        "{\"fps\":30}",
        "{\"values\":3}",
        "{\"values\":{},\"x\":1}",
        "{",
    ] {
        let errors = parse_patch(bad).unwrap_err();
        assert_eq!(errors[0].code, ErrorCode::InvalidRequest, "{bad}");
    }
}

#[test]
fn cli_codec_aliases_survive_next_session_settings() {
    for (alias, canonical) in [("avc", "h264"), ("HEVC", "h265"), (" av01 ", "av1")] {
        assert_eq!(
            cli_values([("codec", Some(alias))])[&Key::Codec],
            json!(canonical)
        );
    }
}

#[test]
fn cli_values_follow_serve_parsing() {
    let values = cli_values([
        ("fps", Some("500")),
        ("bitrate", Some("8000000")),
        ("no-audio", None),
        ("render-silence", None),
        ("bind", Some("0.0.0.0:5000")),
        ("state-dir", Some(r"D:\s")),
        ("auto-approve", None),
        ("max-width", Some("wide")),
    ]);
    assert_eq!(values[&Key::Fps], json!(240), "serve clamps --fps");
    assert_eq!(cli_values([("fps", Some("1"))])[&Key::Fps], json!(15));
    assert_eq!(values[&Key::BitrateBps], json!(8_000_000));
    assert_eq!(values[&Key::Audio], json!(false));
    assert_eq!(values[&Key::RenderSilence], json!(true));
    assert_eq!(values[&Key::Bind], json!("0.0.0.0:5000"));
    assert_eq!(
        values.len(),
        5,
        "non-settings options and unparsable text are not settings"
    );
}

#[test]
fn command_lines_split_and_quote_like_windows() {
    let arguments: Vec<String> = [
        "start",
        "--state-dir",
        r"D:\Lunet State\",
        r#"a"b"#,
        "",
        r"C:\x\y",
    ]
    .map(str::to_owned)
    .to_vec();
    let line = join_command_line(HOST, &arguments);
    assert_eq!(
        line,
        r#""C:\Lunet Host\lunet-hostw.exe" start --state-dir "D:\Lunet State\\" "a\"b" "" C:\x\y"#
    );
    assert_eq!(split_command_line(&line), (HOST.to_owned(), arguments));
    assert_eq!(
        split_command_line(r"C:\h\lunet-host.exe  start --no-wait   --fps 30"),
        (
            r"C:\h\lunet-host.exe".to_owned(),
            ["start", "--no-wait", "--fps", "30"]
                .map(str::to_owned)
                .to_vec()
        )
    );
    assert_eq!(
        split_command_line(r#""C:\h x\a.exe""#),
        (r"C:\h x\a.exe".to_owned(), vec![])
    );
}

#[test]
fn a_missing_file_is_revision_zero_with_defaults_and_cli_wins() {
    let dir = temp_dir();
    let run = FakeRun::default();
    let cli = cli_values([("fps", Some("30"))]);
    let context = ctx(&dir, &run, &cli, None);
    let (ok, view) = run_cmd(&context, "get");
    assert!(ok);
    assert_eq!(view["revision"], 0);
    assert_eq!(view["mode"], "editable");
    assert_eq!(view["settingsVersion"], 1);
    assert_eq!(view["supportsReceiverQuality"], true);
    assert_eq!(view["fields"].as_array().unwrap().len(), Key::ALL.len());
    let fps = field(&view, "fps");
    assert_eq!(
        (fps["effective"].clone(), fps["source"].clone()),
        (json!(30), json!("cli"))
    );
    assert_eq!(fps["overriddenByCli"], false, "nothing stored to override");
    assert_eq!(fps["running"], Value::Null, "offline: no running values");
    let bitrate = field(&view, "bitrateBps");
    assert_eq!(
        (bitrate["effective"].clone(), bitrate["source"].clone()),
        (json!(150_000_000), json!("default"))
    );
    assert_eq!(field(&view, "encoder")["effect"], "next-session");
    assert_eq!(
        view["autostartMigration"],
        Value::Null,
        "no autostart registered"
    );
    assert!(!settings_path(&dir).exists(), "get writes nothing");
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn set_is_compare_and_swap_and_reports_effects() {
    let dir = temp_dir();
    let run = FakeRun::default();
    let cli = cli_values([("bitrate", Some("9000000"))]);
    let context = ctx(&dir, &run, &cli, None);

    let (ok, reply) = run_cmd(&context, r#"validate {"values":{"fps":30}}"#);
    assert!(ok);
    assert_eq!(reply["effects"]["fps"], "restart");
    assert!(!settings_path(&dir).exists(), "validate writes nothing");

    let (ok, reply) = run_cmd(&context, r#"set 1 {"values":{"fps":30}}"#);
    assert!(!ok);
    assert_eq!(codes(&reply), ["revision-conflict"]);
    assert_eq!(reply["errors"][0]["currentRevision"], 0);

    let (ok, reply) = run_cmd(
        &context,
        r#"set 0 {"values":{"fps":30,"encoder":"software","bitrateBps":8000000}}"#,
    );
    assert!(ok, "{reply}");
    assert_eq!(reply["revision"], 1);
    assert_eq!(reply["applied"], json!([]), "no settings.json key is hot");
    assert_eq!(reply["nextSession"], json!(["encoder"]));
    assert_eq!(reply["restartRequired"], json!(["fps"]));
    assert_eq!(reply["overriddenByCli"], json!(["bitrateBps"]));
    let bitrate = field(&reply["view"], "bitrateBps");
    assert_eq!(bitrate["overriddenByCli"], true);
    assert_eq!(bitrate["stored"], 8_000_000);
    assert_eq!(bitrate["effective"], 9_000_000);

    let stored: Value =
        serde_json::from_str(&fs::read_to_string(settings_path(&dir)).unwrap()).unwrap();
    assert_eq!(stored["settingsVersion"], 1);
    assert_eq!(stored["revision"], 1);
    assert!(stored["updatedAtUnixMs"].as_u64().unwrap() > 0);
    assert_eq!(
        stored["values"],
        json!({"fps": 30, "bitrateBps": 8_000_000, "encoder": "software"})
    );

    // The stale revision is refused and the file stays as it was.
    let before = fs::read(settings_path(&dir)).unwrap();
    let (ok, reply) = run_cmd(&context, r#"set 0 {"values":{"fps":50}}"#);
    assert!(!ok && codes(&reply) == ["revision-conflict"]);
    assert_eq!(reply["errors"][0]["currentRevision"], 1);
    // An invalid patch is refused before the revision check and writes nothing.
    let (ok, reply) = run_cmd(&context, r#"set 1 {"values":{"fps":0,"nope":1}}"#);
    assert!(!ok);
    assert_eq!(codes(&reply).len(), 2);
    assert_eq!(fs::read(settings_path(&dir)).unwrap(), before);

    // null deletes one key.
    let (ok, reply) = run_cmd(&context, r#"set 1 {"values":{"encoder":null}}"#);
    assert!(ok, "{reply}");
    assert_eq!(field(&reply["view"], "encoder")["source"], "default");

    // renderSilence without audio is accepted with a warning.
    let (ok, reply) = run_cmd(
        &context,
        r#"set 2 {"values":{"renderSilence":true,"audio":false}}"#,
    );
    assert!(ok);
    assert_eq!(reply["warnings"][0]["key"], "renderSilence");
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn reset_removes_keys_or_everything() {
    let dir = temp_dir();
    let run = FakeRun::default();
    let cli = Values::new();
    let context = ctx(&dir, &run, &cli, None);
    assert!(
        run_cmd(
            &context,
            r#"set 0 {"values":{"fps":30,"gamepad":false,"discovery":false}}"#
        )
        .0
    );
    let (ok, reply) = run_cmd(&context, "reset 1 fps");
    assert!(ok, "{reply}");
    assert_eq!(reply["revision"], 2);
    assert_eq!(reply["restartRequired"], json!(["fps"]));
    assert_eq!(
        load(&dir).values.keys().copied().collect::<Vec<_>>(),
        [Key::Gamepad, Key::Discovery]
    );
    let (ok, reply) = run_cmd(&context, "reset 2 colour");
    assert!(!ok && codes(&reply) == ["unknown-key"]);
    let (ok, reply) = run_cmd(&context, "reset 1");
    assert!(!ok && codes(&reply) == ["revision-conflict"]);
    let (ok, reply) = run_cmd(&context, "reset 2");
    assert!(ok, "{reply}");
    assert_eq!(reply["restartRequired"], json!(["gamepad", "discovery"]));
    let loaded = load(&dir);
    assert_eq!(
        (loaded.state, loaded.revision, loaded.values.len()),
        (FileState::Valid, 3, 0)
    );
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn an_unreadable_or_newer_file_is_read_only_until_a_full_reset() {
    let dir = temp_dir();
    let run = FakeRun::default();
    let cli = Values::new();
    let context = ctx(&dir, &run, &cli, None);
    fs::write(settings_path(&dir), b"{ broken").unwrap();
    let loaded = load(&dir);
    assert_eq!(loaded.state, FileState::Unreadable);
    assert_eq!(loaded.warnings[0].code, ErrorCode::SettingsUnreadable);
    let (ok, view) = run_cmd(&context, "get");
    assert!(ok);
    assert_eq!(view["mode"], "read-only");
    assert_eq!(view["warnings"][0]["code"], "settings-unreadable");
    assert_eq!(field(&view, "fps")["effective"], 240, "defaults apply");
    let (ok, reply) = run_cmd(&context, r#"set 0 {"values":{"fps":30}}"#);
    assert!(!ok && codes(&reply) == ["read-only"]);
    let (ok, reply) = run_cmd(&context, "reset 0 fps");
    assert!(!ok && codes(&reply) == ["read-only"]);
    assert_eq!(
        fs::read(settings_path(&dir)).unwrap(),
        b"{ broken",
        "never silently overwritten"
    );
    let (ok, reply) = run_cmd(&context, "reset 0");
    assert!(ok, "{reply}");
    assert_eq!(load(&dir).state, FileState::Valid);
    let aside: Vec<_> = fs::read_dir(&dir)
        .unwrap()
        .filter_map(|entry| entry.ok())
        .filter(|entry| {
            entry
                .file_name()
                .to_string_lossy()
                .starts_with("settings.json.unreadable-")
        })
        .collect();
    assert_eq!(aside.len(), 1, "the broken file is kept aside");
    assert_eq!(fs::read(aside[0].path()).unwrap(), b"{ broken");

    fs::write(
        settings_path(&dir),
        br#"{"settingsVersion":2,"revision":9,"values":{"fps":30}}"#,
    )
    .unwrap();
    let loaded = load(&dir);
    assert_eq!((loaded.state, loaded.revision), (FileState::Unsupported, 9));
    assert_eq!(loaded.warnings[0].code, ErrorCode::UnsupportedVersion);
    assert!(
        loaded.values.is_empty(),
        "a newer file's values are not guessed at"
    );
    let (ok, reply) = run_cmd(&context, r#"set 9 {"values":{"fps":30}}"#);
    assert!(!ok && codes(&reply) == ["read-only"]);
    let (ok, reply) = run_cmd(&context, "reset 9");
    assert!(ok, "{reply}");
    assert_eq!(reply["revision"], 10);

    // Unknown keys and bad values in the file are ignored with warnings, the rest is used.
    fs::write(
        settings_path(&dir),
        br#"{"settingsVersion":1,"revision":4,"values":{"fps":30,"future":1,"bitrateBps":5}}"#,
    )
    .unwrap();
    let loaded = load(&dir);
    assert_eq!(loaded.state, FileState::Valid);
    assert_eq!(loaded.values.len(), 1);
    let mut warned: Vec<ErrorCode> = loaded.warnings.iter().map(|warning| warning.code).collect();
    warned.sort_by_key(|code| format!("{code:?}"));
    assert_eq!(warned, [ErrorCode::OutOfRange, ErrorCode::UnknownKey]);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn partial_writes_and_autostart_migration_keep_unrelated_file_fields() {
    let dir = temp_dir();
    let run = FakeRun::with(&old_line());
    let cli = Values::new();
    let context = ctx(&dir, &run, &cli, None);
    let path = settings_path(&dir);
    let original = json!({
        "settingsVersion": 1, "revision": 4, "futureMetadata": {"profile": "tv"},
        "values": {"future": [7, {"a": true}], "bitrateBps": 5, "fps": 60}
    });
    fs::write(&path, original.to_string()).unwrap();
    let read = || serde_json::from_slice::<Value>(&fs::read(&path).unwrap()).unwrap();
    let unchanged = |file: &Value| {
        assert_eq!(file["futureMetadata"], original["futureMetadata"]);
        assert_eq!(file["values"]["future"], original["values"]["future"]);
    };

    let (ok, reply) = run_cmd(&context, r#"set 4 {"values":{"fps":90}}"#);
    assert!(ok, "{reply}");
    let file = read();
    unchanged(&file);
    assert_eq!(file["values"]["fps"], 90);
    assert_eq!(file["values"]["bitrateBps"], 5);
    assert!(!load(&dir).values.contains_key(&Key::BitrateBps));

    let (ok, reply) = run_cmd(&context, "reset 5 bitrateBps");
    assert!(ok, "{reply}");
    let file = read();
    unchanged(&file);
    assert!(file["values"].get("bitrateBps").is_none());

    let (_, plan) = run_cmd(&context, "migrate-autostart preview");
    let sha = plan["runValueSha256"].as_str().unwrap();
    let (ok, reply) = run_cmd(&context, &format!("migrate-autostart apply 6 {sha}"));
    assert!(ok, "{reply}");
    unchanged(&read());
    let (ok, reply) = run_cmd(&context, "reset 7");
    assert!(ok, "{reply}");
    assert_eq!(read()["values"], json!({}));
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn low_stored_fps_is_reported_and_preserved_until_explicitly_changed() {
    let dir = temp_dir();
    let run = FakeRun::default();
    let cli = Values::new();
    let context = ctx(&dir, &run, &cli, None);
    let original = br#"{"settingsVersion":1,"revision":4,"values":{"fps":10}}"#;
    fs::write(settings_path(&dir), original).unwrap();

    let (ok, view) = run_cmd(&context, "get");
    assert!(ok, "{view}");
    assert_eq!(field(&view, "fps")["stored"], 10);
    assert_eq!(field(&view, "fps")["effective"], 15);
    assert_eq!(view["warnings"][0]["code"], "out-of-range");
    assert_eq!(view["warnings"][0]["key"], "fps");
    assert_eq!(fs::read(settings_path(&dir)).unwrap(), original.as_slice());

    let (ok, reply) = run_cmd(&context, r#"set 4 {"values":{"audio":false}}"#);
    assert!(ok, "{reply}");
    assert_eq!(load(&dir).values[&Key::Fps], 10);
    let (ok, reply) = run_cmd(&context, r#"set 5 {"values":{"fps":30}}"#);
    assert!(ok, "{reply}");
    let loaded = load(&dir);
    assert!(loaded.warnings.is_empty());
    assert_eq!(loaded.values[&Key::Fps], 30);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn receiver_quality_reset_preserves_cli_and_other_settings_until_and_after_restart() {
    let dir = temp_dir();
    fs::write(
        settings_path(&dir),
        br#"{"settingsVersion":1,"revision":3,"values":{"maxWidth":1920,"maxHeight":1080,"fps":60,"bitrateBps":24000000,"audio":false}}"#,
    )
    .unwrap();
    let cli = cli_values([("fps", Some("120"))]);
    let live = LiveSettings::load(dir.clone(), cli.clone());
    live.mark_serving();
    let run = FakeRun::default();
    let context = ctx(&dir, &run, &cli, Some(&live));
    let (ok, before) = run_cmd(&context, "get");
    assert!(ok);
    assert_eq!(before["supportsReceiverQuality"], true);
    assert_eq!(field(&before, "maxWidth")["running"], 1920);
    assert_eq!(field(&before, "fps")["running"], 120);
    let (ok, reply) = run_cmd(
        &context,
        r#"set 3 {"values":{"maxWidth":null,"maxHeight":null,"fps":null,"bitrateBps":null}}"#,
    );
    assert!(ok, "{reply}");
    assert_eq!(reply["overriddenByCli"], json!(["fps"]));
    let width = field(&reply["view"], "maxWidth");
    assert_eq!(width["source"], "default");
    assert_eq!(width["effective"], 3840);
    assert_eq!(width["running"], 1920);
    assert_eq!(width["pending"], true);
    let restarted = LiveSettings::load(dir.clone(), cli);
    assert_eq!(restarted.value(Key::MaxWidth), 3840);
    assert_eq!(restarted.value(Key::MaxHeight), 2160);
    assert_eq!(restarted.value(Key::BitrateBps), 150_000_000);
    assert_eq!(restarted.value(Key::Fps), 120);
    assert_eq!(restarted.value(Key::Audio), false);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn encoder_quality_updates_on_next_session_and_respects_existing_caps_and_cli() {
    let dir = temp_dir();
    fs::write(
        settings_path(&dir),
        br#"{"settingsVersion":1,"revision":1,"values":{"maxWidth":1920,"maxHeight":1080,"bitrateBps":12000000}}"#,
    )
    .unwrap();
    let live = LiveSettings::load(dir.clone(), Values::new());
    live.mark_serving();
    assert_eq!(live.begin_session_config().encoder_quality, "balanced");
    let run = FakeRun::default();
    let context = ctx(&dir, &run, live.cli(), Some(&live));
    let (ok, reply) = run_cmd(&context, r#"set 1 {"values":{"encoderQuality":"quality"}}"#);
    assert!(ok, "{reply}");
    assert_eq!(reply["nextSession"], json!(["encoderQuality"]));
    let quality = field(&reply["view"], "encoderQuality");
    assert_eq!(quality["running"], "balanced");
    assert_eq!(quality["pending"], true);
    assert_eq!(live.session_config().encoder_quality, "quality");
    let (_, view) = run_cmd(&context, "get");
    assert_eq!(field(&view, "encoderQuality")["running"], "balanced");
    assert_eq!(field(&view, "encoderQuality")["pending"], true);
    assert_eq!(live.begin_session_config().encoder_quality, "quality");
    let (_, view) = run_cmd(&context, "get");
    assert_eq!(field(&view, "encoderQuality")["pending"], false);

    let cli = cli_values([("encoder-quality", Some("latency"))]);
    let restarted = LiveSettings::load(dir.clone(), cli);
    assert_eq!(restarted.begin_session_config().encoder_quality, "latency");
    assert_eq!(restarted.value(Key::MaxWidth), 1920);
    assert_eq!(restarted.value(Key::MaxHeight), 1080);
    assert_eq!(restarted.value(Key::BitrateBps), 12_000_000);
    assert_eq!(load(&dir).values[&Key::EncoderQuality], "quality");
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_running_host_reports_running_values_and_next_session_changes() {
    let dir = temp_dir();
    fs::write(
        settings_path(&dir),
        br#"{"settingsVersion":1,"revision":1,"values":{"encoder":"hardware","fps":50}}"#,
    )
    .unwrap();
    let live = LiveSettings::load(dir.clone(), cli_values([("render-silence", None)]));
    assert!(live.startup_warnings().is_empty());
    assert_eq!(live.value(Key::Encoder), json!("hardware"));
    assert_eq!(live.value(Key::Fps), json!(50));
    assert_eq!(live.value(Key::RenderSilence), json!(true));
    live.mark_serving();
    let initial = live.begin_session_config();
    assert_eq!(initial.encoder, "hardware");
    assert!(initial.render_silence);

    let run = FakeRun::default();
    let context = ctx(&dir, &run, live.cli(), Some(&live));
    let (ok, reply) = run_cmd(
        &context,
        r#"set 1 {"values":{"encoder":"software","fps":30,"renderSilence":false}}"#,
    );
    assert!(ok, "{reply}");
    assert_eq!(reply["overriddenByCli"], json!(["renderSilence"]));
    let encoder = field(&reply["view"], "encoder");
    assert_eq!(
        (encoder["running"].clone(), encoder["effective"].clone()),
        (json!("hardware"), json!("software"))
    );
    assert_eq!(encoder["pending"], true);
    let fps = field(&reply["view"], "fps");
    assert_eq!(
        (fps["running"].clone(), fps["pending"].clone()),
        (json!(50), json!(true))
    );
    // The next session picks up the new encoder; the CLI still decides renderSilence.
    let next = live.begin_session_config();
    assert_eq!(next.encoder, "software");
    assert!(next.render_silence);
    let (_, view) = run_cmd(&context, "get");
    assert_eq!(field(&view, "encoder")["pending"], false);
    assert_eq!(
        field(&view, "fps")["pending"],
        true,
        "fps waits for a restart"
    );
    assert_eq!(field(&view, "renderSilence")["overriddenByCli"], true);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn malformed_commands_are_invalid_requests() {
    let dir = temp_dir();
    let run = FakeRun::default();
    let cli = Values::new();
    let context = ctx(&dir, &run, &cli, None);
    for line in [
        "",
        "frob",
        "get extra",
        "set",
        "set x {}",
        "reset",
        "migrate-autostart",
        "migrate-autostart apply 0",
    ] {
        let (ok, reply) = run_cmd(&context, line);
        assert!(!ok, "{line}");
        assert_eq!(codes(&reply), ["invalid-request"], "{line}");
    }
    let huge = format!(r#"validate {{"values":{{"bind":"{}"}}}}"#, "1".repeat(5000));
    let (ok, reply) = run_cmd(&context, &huge);
    assert!(!ok && codes(&reply) == ["invalid-request"]);
    fs::remove_dir_all(dir).unwrap();
}

fn old_line() -> String {
    format!(
        r#""{HOST}" start --fps 30 --state-dir "D:\Lunet State" --bitrate 100 --auto-approve --encoder software --no-audio"#
    )
}

#[test]
fn migration_respects_adjacent_flags_and_values_that_look_like_flags() {
    let dir = temp_dir();
    let run = FakeRun::with(&format!(
        r#""{HOST}" start --hdr --allow-clipboard --match-client-mode --codec hevc --no-audio --display --no-wait --report --tray"#
    ));
    let cli = autostart_cli(&run);
    assert_eq!(cli[&Key::Display], "--no-wait");
    assert_eq!(cli[&Key::Codec], "h265");
    let context = ctx(&dir, &run, &cli, None);
    let (ok, plan) = run_cmd(&context, "migrate-autostart preview");
    assert!(ok, "{plan}");
    assert_eq!(
        plan["patch"]["values"],
        json!({
            "hdr": true, "clipboard": true, "matchClientMode": true,
            "codec": "h265", "audio": false, "display": "--no-wait"
        })
    );
    assert_eq!(
        plan["newCommandLine"],
        format!(r#""{HOST}" start --report --tray"#)
    );
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn migration_preview_classifies_options_and_writes_nothing() {
    let dir = temp_dir();
    let run = FakeRun::with(&old_line());
    let cli = autostart_cli(&run);
    assert_eq!(
        cli.keys().copied().collect::<Vec<_>>(),
        [Key::Fps, Key::BitrateBps, Key::Encoder, Key::Audio]
    );
    let context = ctx(&dir, &run, &cli, None);
    assert!(
        run_cmd(
            &context,
            r#"set 0 {"values":{"fps":60,"encoder":"software"}}"#
        )
        .0
    );
    let (ok, plan) = run_cmd(&context, "migrate-autostart preview");
    assert!(ok, "{plan}");
    assert_eq!(plan["needed"], true);
    assert_eq!(plan["revision"], 1);
    assert_eq!(plan["runValue"], old_line());
    assert_eq!(plan["runValueSha256"], sha256_hex(&old_line()));
    assert_eq!(plan["runValueSha256"].as_str().unwrap().len(), 64);
    assert_eq!(
        plan["patch"],
        json!({"values": {"fps": 30, "encoder": "software", "audio": false}})
    );
    assert_eq!(
        plan["conflicts"],
        json!([{"key": "fps", "stored": 60, "commandLine": 30}])
    );
    let kept: Vec<&str> = plan["kept"]
        .as_array()
        .unwrap()
        .iter()
        .map(|kept| kept["option"].as_str().unwrap())
        .collect();
    assert_eq!(kept, ["--state-dir", "--bitrate", "--auto-approve"]);
    assert_eq!(
        plan["kept"][0]["warning"],
        Value::Null,
        "--state-dir stays without a warning"
    );
    assert!(
        plan["kept"][1]["warning"].is_string(),
        "out-of-range value stays, flagged"
    );
    assert!(
        plan["kept"][2]["warning"].is_string(),
        "security option stays, flagged"
    );
    assert_eq!(
        plan["newCommandLine"],
        format!(r#""{HOST}" start --state-dir "D:\Lunet State" --bitrate 100 --auto-approve"#)
    );
    assert_eq!(
        plan["effects"],
        json!({"fps": "restart", "encoder": "next-session", "audio": "restart"})
    );
    assert_eq!(plan["otherAutostart"], json!(["scheduled-task"]));
    assert_eq!(run.writes.get(), 0);
    assert_eq!(load(&dir).revision, 1, "preview writes nothing");
    // `settings get` carries the same plan.
    let (_, view) = run_cmd(&context, "get");
    assert_eq!(
        view["autostartMigration"]["runValueSha256"],
        plan["runValueSha256"]
    );
    assert_eq!(field(&view, "fps")["overriddenByCli"], true);

    // Nothing to move: plan says so, apply refuses.
    let plain = FakeRun::with(&format!(r#""{HOST}" start"#));
    let context = ctx(&dir, &plain, &cli, None);
    let (ok, plan) = run_cmd(&context, "migrate-autostart preview");
    assert!(ok && plan["needed"] == false);
    let (ok, reply) = run_cmd(
        &context,
        &format!(
            "migrate-autostart apply 1 {}",
            plan["runValueSha256"].as_str().unwrap()
        ),
    );
    assert!(!ok && codes(&reply) == ["nothing-to-migrate"]);
    // Not ours, or none at all.
    let other = FakeRun::with(r#""C:\Other\tool.exe" start --fps 30"#);
    let (ok, reply) = run_cmd(&ctx(&dir, &other, &cli, None), "migrate-autostart preview");
    assert!(!ok && codes(&reply) == ["nothing-to-migrate"]);
    let none = FakeRun::default();
    let (ok, reply) = run_cmd(&ctx(&dir, &none, &cli, None), "migrate-autostart preview");
    assert!(!ok && codes(&reply) == ["nothing-to-migrate"]);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn migration_apply_moves_options_after_confirmation() {
    let dir = temp_dir();
    let run = FakeRun::with(&old_line());
    let cli = autostart_cli(&run);
    let context = ctx(&dir, &run, &cli, None);
    let (_, plan) = run_cmd(&context, "migrate-autostart preview");
    let sha = plan["runValueSha256"].as_str().unwrap().to_owned();

    // Compare-and-swap on both revision and Run value; nothing written on mismatch.
    let (ok, reply) = run_cmd(&context, &format!("migrate-autostart apply 3 {sha}"));
    assert!(!ok && codes(&reply) == ["revision-conflict"]);
    let (ok, reply) = run_cmd(
        &context,
        &format!("migrate-autostart apply 0 {}", "0".repeat(64)),
    );
    assert!(!ok && codes(&reply) == ["autostart-changed"]);
    assert_eq!((run.writes.get(), settings_path(&dir).exists()), (0, false));

    let (ok, reply) = run_cmd(
        &context,
        &format!("migrate-autostart apply 0 {}", sha.to_uppercase()),
    );
    assert!(ok, "{reply}");
    assert_eq!(reply["revision"], 1);
    assert_eq!(reply["migrated"], json!(["fps", "encoder", "audio"]));
    assert_eq!(reply["overriddenByCli"], json!([]));
    assert_eq!(reply["nextSession"], json!(["encoder"]));
    assert_eq!(reply["restartRequired"], json!(["fps", "audio"]));
    assert_eq!(reply["registered"], plan["newCommandLine"]);
    assert_eq!(run.get().as_deref(), plan["newCommandLine"].as_str());
    assert_eq!(
        reply["autostartDetails"]["entries"][0]["command"],
        plan["newCommandLine"]
    );
    let loaded = load(&dir);
    assert_eq!(loaded.revision, 1);
    assert_eq!(loaded.values[&Key::Fps], json!(30));
    assert_eq!(loaded.values[&Key::Audio], json!(false));
    assert!(!migration_pending(&dir), "journal removed");
    // Afterwards the autostart line no longer overrides the file.
    let cli = autostart_cli(&run);
    assert!(!cli.contains_key(&Key::Fps));
    let (_, view) = run_cmd(&ctx(&dir, &run, &cli, None), "get");
    assert_eq!(field(&view, "fps")["source"], "file");
    assert_eq!(view["autostartMigration"]["needed"], false);
    assert_eq!(reply["view"], view);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn migrating_sign_in_options_keeps_the_running_hosts_arguments() {
    let dir = temp_dir();
    let run = FakeRun::with(&old_line());
    let live = LiveSettings::load(dir.clone(), cli_values([("fps", Some("120"))]));
    live.mark_serving();
    let context = ctx(&dir, &run, live.cli(), Some(&live));
    let command = format!("migrate-autostart apply 0 {}", sha256_hex(&old_line()));
    let (ok, reply) = run_cmd(&context, &command);
    assert!(ok, "{reply}");
    assert_eq!(reply["overriddenByCli"], json!(["fps"]));
    assert_eq!(reply["restartRequired"], json!(["audio"]));
    assert_eq!(reply["nextSession"], json!(["encoder"]));
    let fps = field(&reply["view"], "fps");
    assert_eq!(fps["stored"], 30);
    assert_eq!(fps["running"], 120);
    assert_eq!(fps["effective"], 120);
    assert_eq!(live.begin_session_config().encoder, "software");
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn migration_failures_roll_back_from_the_journal() {
    for case in ["write-fails", "read-back-differs"] {
        let dir = temp_dir();
        fs::write(
            settings_path(&dir),
            "{\"settingsVersion\":1,\"revision\":2,\"values\":{\"gamepad\":false}}",
        )
        .unwrap();
        let before = fs::read(settings_path(&dir)).unwrap();
        let run = FakeRun::with(&old_line());
        match case {
            "write-fails" => run.failing.borrow_mut().push(1),
            _ => run.ignore_writes.set(true),
        }
        let cli = Values::new();
        let context = ctx(&dir, &run, &cli, None);
        let (_, plan) = run_cmd(&context, "migrate-autostart preview");
        let (ok, reply) = run_cmd(
            &context,
            &format!(
                "migrate-autostart apply 2 {}",
                plan["runValueSha256"].as_str().unwrap()
            ),
        );
        assert!(!ok, "{case}");
        assert_eq!(codes(&reply), ["migration-rolled-back"], "{case}: {reply}");
        assert_eq!(
            fs::read(settings_path(&dir)).unwrap(),
            before,
            "{case}: settings.json byte for byte"
        );
        assert_eq!(run.get(), Some(old_line()), "{case}: Run value restored");
        assert!(
            !migration_pending(&dir),
            "{case}: journal removed after a good rollback"
        );
        fs::remove_dir_all(dir).unwrap();
    }

    // No settings.json before: the rollback deletes the one it wrote.
    let dir = temp_dir();
    let run = FakeRun::with(&old_line());
    run.failing.borrow_mut().push(1);
    let cli = Values::new();
    let context = ctx(&dir, &run, &cli, None);
    let (_, plan) = run_cmd(&context, "migrate-autostart preview");
    let (ok, reply) = run_cmd(
        &context,
        &format!(
            "migrate-autostart apply 0 {}",
            plan["runValueSha256"].as_str().unwrap()
        ),
    );
    assert!(!ok && codes(&reply) == ["migration-rolled-back"]);
    assert!(!settings_path(&dir).exists());
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_failed_rollback_keeps_the_journal_and_reports_the_state() {
    let dir = temp_dir();
    let run = FakeRun::with(&old_line());
    run.failing.borrow_mut().extend([1, 2]); // the new line, then the restore
    let cli = Values::new();
    let context = ctx(&dir, &run, &cli, None);
    let (_, plan) = run_cmd(&context, "migrate-autostart preview");
    let (ok, reply) = run_cmd(
        &context,
        &format!(
            "migrate-autostart apply 0 {}",
            plan["runValueSha256"].as_str().unwrap()
        ),
    );
    assert!(!ok);
    assert_eq!(codes(&reply), ["migration-rollback-failed"]);
    let state = &reply["errors"][0]["state"];
    assert_eq!(state["runValue"], old_line());
    assert_eq!(
        state["settingsJson"],
        Value::Null,
        "settings.json was restored (deleted)"
    );
    assert!(migration_pending(&dir), "journal kept for undo/resume");
    let (_, view) = run_cmd(&context, "get");
    assert!(
        view["warnings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|warning| warning["code"] == "migration-incomplete")
    );
    // Retry later succeeds.
    let (ok, reply) = run_cmd(&context, "migrate-autostart undo");
    assert!(ok, "{reply}");
    assert!(!migration_pending(&dir));
    fs::remove_dir_all(dir).unwrap();
}

/// A crash after the journal and settings.json were written but before the Run value.
fn crashed_midway(dir: &Path, run: &FakeRun) -> String {
    let cli = Values::new();
    let context = ctx(dir, run, &cli, None);
    let (_, plan) = run_cmd(&context, "migrate-autostart preview");
    let loaded = load(dir);
    let mut values = loaded.values.clone();
    values.insert(Key::Fps, json!(30));
    let journal = Journal {
        version: MIGRATION_VERSION,
        run_value_before: old_line(),
        settings_before: loaded.raw.clone(),
        settings_after: file_text(
            loaded.raw.as_deref(),
            loaded.revision + 1,
            &values,
            [Key::Fps],
        ),
        revision_after: loaded.revision + 1,
        new_command_line: plan["newCommandLine"].as_str().unwrap().to_owned(),
        created_at_unix_ms: 1,
    };
    write_text(
        &journal_path(dir),
        &serde_json::to_string(&journal).unwrap(),
    )
    .unwrap();
    write_text(&settings_path(dir), &journal.settings_after).unwrap();
    journal.new_command_line
}

#[test]
fn an_interrupted_migration_blocks_writes_until_undo_or_resume() {
    let dir = temp_dir();
    let run = FakeRun::with(&old_line());
    let cli = Values::new();
    let context = ctx(&dir, &run, &cli, None);
    crashed_midway(&dir, &run);
    let live = LiveSettings::load(dir.clone(), Values::new());
    assert_eq!(
        live.startup_warnings()[0].code,
        ErrorCode::MigrationIncomplete,
        "host starts, with a warning"
    );
    let (ok, view) = run_cmd(&context, "get");
    assert!(ok);
    assert!(
        view["warnings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|warning| warning["code"] == "migration-incomplete")
    );
    let (ok, reply) = run_cmd(&context, r#"set 1 {"values":{"fps":40}}"#);
    assert!(!ok && codes(&reply) == ["migration-incomplete"]);
    let (ok, reply) = run_cmd(&context, "reset 1");
    assert!(!ok && codes(&reply) == ["migration-incomplete"]);
    let (ok, reply) = run_cmd(
        &context,
        &format!("migrate-autostart apply 1 {}", sha256_hex(&old_line())),
    );
    assert!(!ok && codes(&reply) == ["migration-incomplete"]);

    let (ok, reply) = run_cmd(&context, "migrate-autostart undo");
    assert!(ok, "{reply}");
    assert_eq!(reply["undone"], true);
    assert_eq!(field(&reply["view"], "fps")["source"], "cli");
    assert!(
        !settings_path(&dir).exists(),
        "there was no settings.json before"
    );
    assert_eq!(run.get(), Some(old_line()));
    assert!(!migration_pending(&dir));
    let (ok, reply) = run_cmd(&context, "migrate-autostart undo");
    assert!(!ok && codes(&reply) == ["nothing-to-migrate"]);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn resume_finishes_an_interrupted_migration_with_read_back() {
    let dir = temp_dir();
    let run = FakeRun::with(&old_line());
    let cli = Values::new();
    let context = ctx(&dir, &run, &cli, None);
    let new_line = crashed_midway(&dir, &run);
    let (ok, reply) = run_cmd(&context, "migrate-autostart resume");
    assert!(ok, "{reply}");
    assert_eq!(reply["migrated"], json!(["fps"]));
    assert_eq!(run.get(), Some(new_line));
    assert_eq!(load(&dir).values[&Key::Fps], json!(30));
    assert!(!migration_pending(&dir));

    // Someone changed autostart meanwhile: resume refuses, undo is still possible.
    let dir2 = temp_dir();
    let run2 = FakeRun::with(&old_line());
    crashed_midway(&dir2, &run2);
    *run2.value.borrow_mut() = Some(r#""C:\Other\x.exe""#.to_owned());
    let context2 = ctx(&dir2, &run2, &cli, None);
    let (ok, reply) = run_cmd(&context2, "migrate-autostart resume");
    assert!(!ok && codes(&reply) == ["autostart-changed"]);
    assert!(migration_pending(&dir2));
    // A resume whose own write fails rolls back.
    *run2.value.borrow_mut() = Some(old_line());
    run2.failing.borrow_mut().push(run2.writes.get() + 1);
    let (ok, reply) = run_cmd(&context2, "migrate-autostart resume");
    assert!(!ok && codes(&reply) == ["migration-rolled-back"], "{reply}");
    assert_eq!(run2.get(), Some(old_line()));
    assert!(!settings_path(&dir2).exists());
    fs::remove_dir_all(dir).unwrap();
    fs::remove_dir_all(dir2).unwrap();
}
