//! One-shot engineering environment for the next guest session.
//!
//! Staged only from the explicit EngineeringTextFixtureReceiver entry (or an
//! equivalent in-process caller of [`stage_pairs`]). Keys must start with
//! `LUNET_`. The bag lives in process memory, is not written to disk, and is
//! cleared when [`take_staged`] runs at guest spawn.
//!
//! Three keys also have a value whitelist (default off; only an explicit
//! engineering stage sets them):
//! - [`KEY_STEAM_USER_ARGS`]: only the Chromium debug flags accepted by
//!   [`webhelper_debug_flag_allowed`]; lunet-steam hands them to the
//!   steamwebhelper taskset shim, which checks them again.
//! - [`KEY_DEBUG_WAYLAND_DEBUG`] (`1|client|server`) and
//!   [`KEY_DEBUG_EGL_LOG_LEVEL`] (`debug|info|warning|fatal`): the shim
//!   exports them as `WAYLAND_DEBUG` / `EGL_LOG_LEVEL` for steamwebhelper and
//!   its children only.

use std::fmt::Write as _;
use std::sync::Mutex;

const KEY_PREFIX: &str = "LUNET_";
const MAX_KEY: usize = 64;
const MAX_VALUE: usize = 256;
const MAX_PAIRS: usize = 16;

pub const KEY_STEAM_USER_ARGS: &str = "LUNET_STEAM_USER_ARGS";
pub const KEY_DEBUG_WAYLAND_DEBUG: &str = "LUNET_DEBUG_WAYLAND_DEBUG";
pub const KEY_DEBUG_EGL_LOG_LEVEL: &str = "LUNET_DEBUG_EGL_LOG_LEVEL";
const WAYLAND_DEBUG_VALUES: [&str; 3] = ["1", "client", "server"];
const EGL_LOG_LEVEL_VALUES: [&str; 4] = ["debug", "info", "warning", "fatal"];

/// Tokens of a `LUNET_STEAM_USER_ARGS` value. Whitespace separates tokens and
/// so do commas, except inside `--vmodule=`, whose list is comma separated.
/// lunet-steam splits the same way.
pub fn split_steam_user_args(value: &str) -> Vec<&str> {
    let mut out = Vec::new();
    for word in value.split_whitespace() {
        if word.starts_with("--vmodule=") {
            out.push(word);
        } else {
            out.extend(word.split(',').filter(|tok| !tok.is_empty()));
        }
    }
    out
}

/// Chromium debug flags an engineering stage may pass to steamwebhelper.
/// Same list as `lunet_wh_debug_flag_ok` in guest/lunet-steam.
pub fn webhelper_debug_flag_allowed(tok: &str) -> bool {
    match tok {
        "--in-process-gpu"
        | "--enable-logging"
        | "--enable-logging=stderr"
        | "--enable-gpu-service-logging" => true,
        _ => {
            if let Some(level) = tok.strip_prefix("--v=") {
                single_digit(level)
            } else if let Some(list) = tok.strip_prefix("--vmodule=") {
                vmodule_list_ok(list)
            } else {
                false
            }
        }
    }
}

fn single_digit(s: &str) -> bool {
    s.len() == 1 && s.as_bytes()[0].is_ascii_digit()
}

/// `pattern=N[,pattern=N...]`, pattern from `[A-Za-z0-9_*./-]`, N one digit.
fn vmodule_list_ok(list: &str) -> bool {
    !list.is_empty()
        && list.split(',').all(|entry| match entry.rsplit_once('=') {
            Some((pattern, level)) => {
                !pattern.is_empty()
                    && pattern.bytes().all(|b| {
                        b.is_ascii_alphanumeric() || matches!(b, b'_' | b'*' | b'.' | b'/' | b'-')
                    })
                    && single_digit(level)
            }
            None => false,
        })
}

/// Flag name for a rejection reason: the part before `=`, restricted to
/// `[A-Za-z0-9_-]` and 40 characters, so the log never carries a value.
fn flag_name(tok: &str) -> String {
    tok.split('=')
        .next()
        .unwrap_or("")
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .take(40)
        .collect()
}

/// Value rule for keys with their own whitelist. `Err(reason)` rejects the key.
fn check_value(key: &str, value: &str) -> Result<(), String> {
    match key {
        KEY_STEAM_USER_ARGS => {
            let tokens = split_steam_user_args(value);
            if tokens.is_empty() {
                return Err("value".into());
            }
            match tokens.iter().find(|tok| !webhelper_debug_flag_allowed(tok)) {
                Some(bad) => Err(format!("arg:{}", flag_name(bad))),
                None => Ok(()),
            }
        }
        KEY_DEBUG_WAYLAND_DEBUG if !WAYLAND_DEBUG_VALUES.contains(&value) => Err("value".into()),
        KEY_DEBUG_EGL_LOG_LEVEL if !EGL_LOG_LEVEL_VALUES.contains(&value) => Err("value".into()),
        _ => Ok(()),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StagedGuestEnv {
    pub accepted: Vec<(String, String)>,
    pub rejected: Vec<(String, String)>,
}

impl StagedGuestEnv {
    pub fn is_empty(&self) -> bool {
        self.accepted.is_empty() && self.rejected.is_empty()
    }

    /// `KEY=VALUE` lines, no trailing secrets policy: values of accepted
    /// `LUNET_*` debug flags are included. Rejected keys are listed with an
    /// empty value omitted from the payload.
    pub fn encode(&self) -> String {
        encode_pairs(&self.accepted)
    }
}

fn valid_key(key: &str) -> bool {
    if !key.starts_with(KEY_PREFIX) || key.len() <= KEY_PREFIX.len() || key.len() > MAX_KEY {
        return false;
    }
    key.bytes()
        .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
}

fn valid_value(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= MAX_VALUE
        && !value.as_bytes().contains(&0)
        && !value.contains('\n')
        && !value.contains('\r')
}

/// Classify a list of candidate environment pairs. Non-`LUNET_*` keys are
/// rejected. Control keys (token/case/...) should be filtered by the caller
/// before this function sees them.
pub fn classify_pairs<'a, I>(pairs: I) -> StagedGuestEnv
where
    I: IntoIterator<Item = (&'a str, &'a str)>,
{
    let mut accepted = Vec::new();
    let mut rejected = Vec::new();
    for (key, value) in pairs {
        let key = key.trim();
        let value = value.trim();
        if key.is_empty() {
            continue;
        }
        if valid_key(key) && valid_value(value) {
            if let Err(why) = check_value(key, value) {
                rejected.push((key.to_string(), why));
                continue;
            }
            if accepted.len() >= MAX_PAIRS {
                rejected.push((key.to_string(), "too_many".to_string()));
                continue;
            }
            if let Some(existing) = accepted.iter_mut().find(|(k, _)| k == key) {
                existing.1 = value.to_string();
            } else {
                accepted.push((key.to_string(), value.to_string()));
            }
        } else {
            let why = if !key.starts_with(KEY_PREFIX) {
                "prefix"
            } else if !valid_key(key) {
                "key"
            } else {
                "value"
            };
            rejected.push((key.to_string(), why.to_string()));
        }
    }
    StagedGuestEnv { accepted, rejected }
}

pub fn encode_pairs(pairs: &[(String, String)]) -> String {
    let mut out = String::new();
    for (key, value) in pairs {
        let _ = writeln!(&mut out, "{key}={value}");
    }
    out
}

pub fn decode_payload(payload: &str) -> StagedGuestEnv {
    let mut pairs = Vec::new();
    for raw in payload.split('\n') {
        let line = raw.trim().trim_end_matches('\r');
        if line.is_empty() {
            continue;
        }
        match line.split_once('=') {
            Some((k, v)) => pairs.push((k, v)),
            None => pairs.push((line, "")),
        }
    }
    classify_pairs(pairs)
}

/// One-line host/fixture log. Does not include values for rejected keys.
pub fn describe_stage(result: &StagedGuestEnv) -> String {
    let accepted: Vec<&str> = result.accepted.iter().map(|(k, _)| k.as_str()).collect();
    let rejected: Vec<String> = result
        .rejected
        .iter()
        .map(|(k, why)| format!("{k}({why})"))
        .collect();
    format!(
        "engineering-guest-env accepted={} rejected={} accepted_keys=[{}] rejected_keys=[{}]",
        result.accepted.len(),
        result.rejected.len(),
        accepted.join(","),
        rejected.join(","),
    )
}

static STAGED: Mutex<Option<Vec<(String, String)>>> = Mutex::new(None);

/// Replace the in-memory bag. Previous unused pairs are discarded.
pub fn stage_pairs(pairs: Vec<(String, String)>) {
    if let Ok(mut slot) = STAGED.lock() {
        *slot = if pairs.is_empty() { None } else { Some(pairs) };
    }
}

fn take_memory() -> Vec<(String, String)> {
    STAGED
        .lock()
        .ok()
        .and_then(|mut slot| slot.take())
        .unwrap_or_default()
}

/// Consume the in-memory one-shot bag and clear it. Safe to call once per
/// guest spawn. The bag is never written to disk.
pub fn take_staged() -> Vec<(String, String)> {
    take_memory()
}

/// Merge a launch-spec payload with the in-memory bag and consume the bag.
/// Both sources are re-classified; later entries override the same key.
pub fn merge_for_session(from_spec: Option<&str>) -> Vec<(String, String)> {
    let mut pairs = Vec::new();
    if let Some(payload) = from_spec.filter(|payload| !payload.trim().is_empty()) {
        pairs.extend(decode_payload(payload).accepted);
    }
    pairs.extend(take_staged());
    classify_pairs(pairs.iter().map(|(k, v)| (k.as_str(), v.as_str()))).accepted
}

#[cfg(test)]
mod tests {
    use std::sync::{MutexGuard, PoisonError};

    use super::*;

    /// `STAGED` is process-wide and the test harness runs tests in parallel. Every test holds
    /// this lock for its whole body so one test cannot stage or consume another test's bag.
    static STAGED_TEST_LOCK: Mutex<()> = Mutex::new(());

    fn reset() -> MutexGuard<'static, ()> {
        let guard = STAGED_TEST_LOCK
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        stage_pairs(Vec::new());
        guard
    }

    #[test]
    fn whitelist_accepts_lunet_prefix_and_rejects_others() {
        let _staged = reset();
        let result = classify_pairs([
            ("LUNET_WSI_DMABUF_DEBUG", "1"),
            ("LUNET_HOST_EXPORT_RETRY", "1"),
            ("MESA_DEBUG", "1"),
            ("PATH", "/bin"),
            ("VK_ICD_FILENAMES", "/tmp/icd.json"),
            ("lunet_lower", "1"),
            ("LUNET_", "1"),
            ("LUNET_OK", "has\nnewline"),
            ("token", "secret"),
        ]);
        assert_eq!(
            result.accepted,
            vec![
                ("LUNET_WSI_DMABUF_DEBUG".into(), "1".into()),
                ("LUNET_HOST_EXPORT_RETRY".into(), "1".into()),
            ]
        );
        let rejected: Vec<(&str, &str)> = result
            .rejected
            .iter()
            .map(|(k, w)| (k.as_str(), w.as_str()))
            .collect();
        assert!(rejected.contains(&("MESA_DEBUG", "prefix")));
        assert!(rejected.contains(&("PATH", "prefix")));
        assert!(rejected.contains(&("VK_ICD_FILENAMES", "prefix")));
        assert!(rejected.contains(&("lunet_lower", "prefix")));
        assert!(rejected.contains(&("LUNET_", "key")));
        assert!(rejected.contains(&("LUNET_OK", "value")));
        assert!(rejected.contains(&("token", "prefix")));
        let line = describe_stage(&result);
        assert!(line.contains("accepted=2"), "{line}");
        assert!(line.contains("LUNET_WSI_DMABUF_DEBUG"), "{line}");
        assert!(line.contains("MESA_DEBUG(prefix)"), "{line}");
        assert!(!line.contains("secret"), "{line}");
    }

    #[test]
    fn take_staged_is_one_shot() {
        let _staged = reset();
        stage_pairs(vec![
            ("LUNET_WSI_DMABUF_DEBUG".into(), "1".into()),
            ("LUNET_HOST_EXPORT_RETRY".into(), "1".into()),
        ]);
        let first = take_staged();
        assert_eq!(
            first,
            vec![
                ("LUNET_WSI_DMABUF_DEBUG".into(), "1".into()),
                ("LUNET_HOST_EXPORT_RETRY".into(), "1".into()),
            ]
        );
        assert!(take_staged().is_empty());
    }

    #[test]
    fn encode_roundtrip_keeps_whitelisted_pairs_only() {
        let _staged = reset();
        let staged = classify_pairs([
            ("LUNET_WSI_DMABUF_DEBUG", "1"),
            ("MESA_DEBUG", "sigh"),
        ]);
        let again = decode_payload(&staged.encode());
        assert_eq!(again.accepted, staged.accepted);
        assert!(again.rejected.is_empty());
    }

    #[test]
    fn steam_user_args_accepts_only_whitelisted_webhelper_debug_flags() {
        let _staged = reset();
        let ok = classify_pairs([(
            KEY_STEAM_USER_ARGS,
            "--in-process-gpu --enable-logging=stderr,--v=1 --enable-gpu-service-logging \
             --vmodule=*/gpu/*=2,viz*=1 --enable-logging",
        )]);
        assert_eq!(ok.accepted.len(), 1, "{ok:?}");
        assert!(ok.rejected.is_empty(), "{ok:?}");
        assert_eq!(
            split_steam_user_args(&ok.accepted[0].1),
            vec![
                "--in-process-gpu",
                "--enable-logging=stderr",
                "--v=1",
                "--enable-gpu-service-logging",
                "--vmodule=*/gpu/*=2,viz*=1",
                "--enable-logging",
            ]
        );

        for (value, why) in [
            ("--in-process-gpu --no-sandbox", "arg:--no-sandbox"),
            ("--remote-debugging-port=9222", "arg:--remote-debugging-port"),
            ("--v=10", "arg:--v"),
            ("--vmodule=a=1,", "arg:--vmodule"),
            ("--vmodule=a;b=1", "arg:--vmodule"),
            ("--vmodule=", "arg:--vmodule"),
            ("-gamepadui", "arg:-gamepadui"),
            ("--enable-logging=/tmp/x", "arg:--enable-logging"),
            (" , ", "value"),
        ] {
            let res = classify_pairs([(KEY_STEAM_USER_ARGS, value)]);
            assert!(res.accepted.is_empty(), "{value:?} must be rejected: {res:?}");
            assert_eq!(
                res.rejected,
                vec![(KEY_STEAM_USER_ARGS.to_string(), why.to_string())],
                "{value:?}"
            );
            assert!(!describe_stage(&res).contains("9222"));
        }
    }

    #[test]
    fn debug_env_keys_accept_only_listed_values() {
        let _staged = reset();
        for value in ["1", "client", "server"] {
            let res = classify_pairs([(KEY_DEBUG_WAYLAND_DEBUG, value)]);
            assert_eq!(res.accepted, vec![(KEY_DEBUG_WAYLAND_DEBUG.into(), value.into())]);
        }
        for value in ["debug", "info", "warning", "fatal"] {
            let res = classify_pairs([(KEY_DEBUG_EGL_LOG_LEVEL, value)]);
            assert_eq!(res.accepted, vec![(KEY_DEBUG_EGL_LOG_LEVEL.into(), value.into())]);
        }
        let bad = classify_pairs([
            (KEY_DEBUG_WAYLAND_DEBUG, "all"),
            (KEY_DEBUG_WAYLAND_DEBUG, "2"),
            (KEY_DEBUG_EGL_LOG_LEVEL, "DEBUG"),
            (KEY_DEBUG_EGL_LOG_LEVEL, "verbose"),
            ("WAYLAND_DEBUG", "1"),
            ("EGL_LOG_LEVEL", "debug"),
        ]);
        assert!(bad.accepted.is_empty(), "{bad:?}");
        let reasons: Vec<(&str, &str)> =
            bad.rejected.iter().map(|(k, w)| (k.as_str(), w.as_str())).collect();
        assert_eq!(
            reasons,
            vec![
                (KEY_DEBUG_WAYLAND_DEBUG, "value"),
                (KEY_DEBUG_WAYLAND_DEBUG, "value"),
                (KEY_DEBUG_EGL_LOG_LEVEL, "value"),
                (KEY_DEBUG_EGL_LOG_LEVEL, "value"),
                ("WAYLAND_DEBUG", "prefix"),
                ("EGL_LOG_LEVEL", "prefix"),
            ]
        );
    }

    #[test]
    fn debug_channel_is_off_without_an_explicit_stage() {
        let _staged = reset();
        assert!(merge_for_session(None).is_empty());
        let merged = merge_for_session(Some(
            "LUNET_STEAM_USER_ARGS=--in-process-gpu --no-sandbox\nLUNET_DEBUG_WAYLAND_DEBUG=all\n",
        ));
        assert!(merged.is_empty(), "rejected debug values must not reach the guest: {merged:?}");
        let merged = merge_for_session(Some(
            "LUNET_STEAM_USER_ARGS=--in-process-gpu\nLUNET_DEBUG_EGL_LOG_LEVEL=debug\n",
        ));
        assert_eq!(
            merged,
            vec![
                (KEY_STEAM_USER_ARGS.into(), "--in-process-gpu".into()),
                (KEY_DEBUG_EGL_LOG_LEVEL.into(), "debug".into()),
            ]
        );
    }

    #[test]
    fn merge_for_session_consumes_bag_and_spec() {
        let _staged = reset();
        stage_pairs(vec![("LUNET_FROM_BAG".into(), "1".into())]);
        let merged = merge_for_session(Some("LUNET_WSI_DMABUF_DEBUG=1\nMESA_DEBUG=1\n"));
        assert_eq!(
            merged,
            vec![
                ("LUNET_WSI_DMABUF_DEBUG".into(), "1".into()),
                ("LUNET_FROM_BAG".into(), "1".into()),
            ]
        );
        assert!(take_staged().is_empty());
        assert!(merge_for_session(None).is_empty());
    }
}
