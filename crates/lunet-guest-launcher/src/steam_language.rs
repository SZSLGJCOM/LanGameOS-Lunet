//! Steam client language that follows the Android device until the user picks one in Steam.
//!
//! Rule: `-language <name>` ([`LANGUAGE_ARG`]) is added to the client argv only when
//! 1. the device language maps to a Steam UI language ([`steam_language`]), and
//! 2. Steam's own per-user registry ([`REGISTRY_FILE`], `$HOME/.steam/registry.vdf` of the
//!    native Linux client) has no `Registry/HKCU/Software/Valve/Steam/language` value
//!    ([`registry_language_set`]): the client writes that key when a language is chosen in its
//!    settings, so a set key means "the user (or an earlier start) already picked one" and is never
//!    overridden. A registry file that exists but cannot be read or parsed counts as set, and
//! 3. the user args file does not already carry `-language`.
//!
//! Lunet's own value is not a choice: whenever `-language` is passed, the name is recorded in
//! [`PASSED_FILE`] (Lunet-owned, atomic write). When Steam writes that same value back into
//! `registry.vdf`, the key counts as unset, so a later device language change is still followed;
//! any other value is the user's choice and is kept. A missing or invalid state file means no
//! recorded value, and a set key then counts as chosen (never overriding is the safe side).
//! Limit: a user who picks exactly the value Lunet passed cannot be told apart from the write-back.
//!
//! Privacy: only the language key decides. The file's tokens live in memory only while it is
//! parsed; section names are compared against [`LANGUAGE_PATH`] and dropped, no other key or value
//! is kept, returned or logged, and `loginusers.vdf`, `ssfn*` and `config.vdf` are never opened. Sources: public descriptions of `registry.vdf` (Linux/macOS replacement of
//! `HKCU\Software\Valve\Steam\Language`) and of Steam's `-language` client option and API language
//! names (Steamworks "Languages Supported on Steam"); no Valve code. 待上机核实: that the ARM64
//! client honours `-language` in `-gamepadui`, and whether it persists the passed language into
//! `registry.vdf` (if it does, the device language is followed once, at the first start).

use std::io::Write;
use std::path::Path;

/// Client option that sets the Steam UI language.
pub const LANGUAGE_ARG: &str = "-language";
/// Guest path of the client's per-user registry (`$HOME/.steam/registry.vdf`, `HOME` = `STEAM_HOME`).
pub const REGISTRY_FILE: &str = "/home/lunet/.steam/registry.vdf";
/// Largest registry file read (real ones are a few KiB).
const MAX_REGISTRY: u64 = 1024 * 1024;
/// Key path of the language value, compared without case.
const LANGUAGE_PATH: [&str; 5] = ["registry", "hkcu", "software", "valve", "steam"];
/// Lunet-owned guest file with the Steam language name Lunet last passed (`schinese` + newline).
pub const PASSED_FILE: &str = "/var/lib/lunet/steam_language_passed";
/// Longest name accepted in [`PASSED_FILE`] (Steam API names are short lowercase words).
const MAX_PASSED: usize = 32;

/// Steam API language name of a BCP 47 device tag (`zh-Hans-CN`, `pt_BR`, `es-419`), or `None`
/// when Steam has no UI in that language (then nothing is passed and Steam keeps its default).
pub fn steam_language(tag: &str) -> Option<&'static str> {
    let mut parts = tag.split(['-', '_']).filter(|p| !p.is_empty());
    let lang = parts.next()?.to_ascii_lowercase();
    let (mut script, mut region) = (String::new(), String::new());
    for part in parts {
        match part.len() {
            4 if script.is_empty() && region.is_empty() => script = part.to_ascii_lowercase(),
            2 | 3 if region.is_empty() => region = part.to_ascii_uppercase(),
            _ => {}
        }
    }
    Some(match lang.as_str() {
        "zh" => match (script.as_str(), region.as_str()) {
            ("hant", _) | ("", "TW" | "HK" | "MO") => "tchinese",
            _ => "schinese",
        },
        "pt" if region == "BR" => "brazilian",
        "pt" => "portuguese",
        "es" if region == "419" || LATAM.contains(&region.as_str()) => "latam",
        "es" => "spanish",
        "en" => "english",
        "ja" => "japanese",
        "ko" => "koreana",
        "th" => "thai",
        "fr" => "french",
        "de" => "german",
        "it" => "italian",
        "ru" => "russian",
        "pl" => "polish",
        "tr" => "turkish",
        "uk" => "ukrainian",
        "vi" => "vietnamese",
        "id" | "in" => "indonesian",
        "ms" => "malay",
        "nb" | "nn" | "no" => "norwegian",
        "bg" => "bulgarian",
        "cs" => "czech",
        "da" => "danish",
        "nl" => "dutch",
        "fi" => "finnish",
        "el" => "greek",
        "hu" => "hungarian",
        "ro" => "romanian",
        "sv" => "swedish",
        // Arabic is a game language on Steam, not a client UI language.
        _ => return None,
    })
}

/// Spanish-speaking regions Steam serves with `latam` (Latin America and the US).
const LATAM: &[&str] = &[
    "AR", "BO", "CL", "CO", "CR", "CU", "DO", "EC", "GT", "HN", "MX", "NI", "PA", "PE", "PR", "PY", "SV", "US",
    "UY", "VE",
];

enum Token<'a> {
    Open,
    Close,
    Text(std::borrow::Cow<'a, str>),
}

/// VDF (KeyValues text) tokens: quoted strings with `\"` `\\` `\n` `\t` escapes, bare words,
/// braces, `//` comments. `None` on an unterminated string.
fn tokens(text: &str) -> Option<Vec<Token<'_>>> {
    let mut out = Vec::new();
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b if b.is_ascii_whitespace() => i += 1,
            b'{' => {
                out.push(Token::Open);
                i += 1;
            }
            b'}' => {
                out.push(Token::Close);
                i += 1;
            }
            b'/' if bytes.get(i + 1) == Some(&b'/') => {
                while i < bytes.len() && bytes[i] != b'\n' {
                    i += 1;
                }
            }
            b'"' => {
                let start = i + 1;
                let mut j = start;
                let mut escaped = false;
                loop {
                    match *bytes.get(j)? {
                        b'\\' => {
                            escaped = true;
                            j += 2;
                        }
                        b'"' => break,
                        _ => j += 1,
                    }
                }
                let raw = text.get(start..j)?;
                out.push(Token::Text(if escaped {
                    raw.replace("\\\"", "\"").replace("\\n", "\n").replace("\\t", "\t").replace("\\\\", "\\").into()
                } else {
                    raw.into()
                }));
                i = j + 1;
            }
            _ => {
                let start = i;
                while i < bytes.len() && !bytes[i].is_ascii_whitespace() && !matches!(bytes[i], b'{' | b'}' | b'"') {
                    i += 1;
                }
                out.push(Token::Text(text.get(start..i)?.into()));
            }
        }
    }
    Some(out)
}

/// The non-empty `Registry/HKCU/Software/Valve/Steam/language` value (`Some(None)`: unset); `None` when the
/// text is not valid VDF (unbalanced braces, unterminated string, a key without value).
pub fn registry_language(text: &str) -> Option<Option<String>> {
    let tokens = tokens(text.trim_start_matches('\u{feff}'))?;
    // Per open section: whether it lies on LANGUAGE_PATH. Names are compared, never kept.
    let mut on_path: Vec<bool> = Vec::new();
    let mut set: Option<String> = None;
    let mut iter = tokens.into_iter();
    while let Some(token) = iter.next() {
        match token {
            Token::Close => {
                on_path.pop()?;
            }
            Token::Open => return None,
            Token::Text(key) => match iter.next()? {
                Token::Open => {
                    let depth = on_path.len();
                    let parent = on_path.last().copied().unwrap_or(true);
                    on_path.push(parent && LANGUAGE_PATH.get(depth).is_some_and(|p| key.eq_ignore_ascii_case(p)));
                }
                Token::Text(value) => {
                    if on_path.len() == LANGUAGE_PATH.len()
                        && on_path.last() == Some(&true)
                        && key.eq_ignore_ascii_case("language")
                        && !value.trim().is_empty()
                    {
                        set = Some(value.trim().to_owned());
                    }
                }
                Token::Close => return None,
            },
        }
    }
    on_path.is_empty().then_some(set)
}

/// Whether [`registry_language`] finds a value; `None` when the text is not valid VDF.
pub fn registry_language_set(text: &str) -> Option<bool> {
    registry_language(text).map(|v| v.is_some())
}

/// What the registry says about a language choice.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RegistryState {
    /// No registry file yet (first start): no choice made.
    Missing,
    /// Readable; whether the language key is set.
    Parsed { language_set: bool },
    /// Present but unreadable, a symlink, too large or not VDF: treated as "chosen".
    Unknown,
}

/// [`RegistryState`] of the registry file under the host path of the rootfs. A value equal to
/// [`last_passed`] (Steam writing back what Lunet passed) counts as unset.
pub fn registry_state(rootfs: &Path) -> RegistryState {
    let path = rootfs.join(REGISTRY_FILE.trim_start_matches('/'));
    match std::fs::symlink_metadata(&path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return RegistryState::Missing,
        Ok(meta) if meta.file_type().is_file() && meta.len() <= MAX_REGISTRY => {}
        _ => return RegistryState::Unknown,
    }
    match std::fs::read_to_string(&path).ok().as_deref().and_then(registry_language) {
        Some(value) => {
            let passed = last_passed(rootfs);
            RegistryState::Parsed {
                language_set: value.is_some_and(|v| passed.as_deref().is_none_or(|p| !v.eq_ignore_ascii_case(p))),
            }
        }
        None => RegistryState::Unknown,
    }
}

/// The name in [`PASSED_FILE`]; `None` when missing, not a regular file, too long or not one
/// lowercase ASCII word, so a damaged file never turns a user choice into "unset".
pub fn last_passed(rootfs: &Path) -> Option<String> {
    let path = rootfs.join(PASSED_FILE.trim_start_matches('/'));
    let meta = std::fs::symlink_metadata(&path).ok()?;
    if !meta.file_type().is_file() || meta.len() > MAX_PASSED as u64 + 2 {
        return None;
    }
    let text = std::fs::read_to_string(&path).ok()?;
    let name = text.trim_end_matches(['\n', '\r']);
    passed_name_ok(name).then(|| name.to_owned())
}

fn passed_name_ok(name: &str) -> bool {
    !name.is_empty() && name.len() <= MAX_PASSED && name.bytes().all(|b| b.is_ascii_lowercase())
}

/// Records `name` in [`PASSED_FILE`]: temp file in the same directory, fsync, rename (an
/// unchanged value is not rewritten). Holds only the language name.
pub fn record_passed(rootfs: &Path, name: &str) -> std::io::Result<()> {
    if !passed_name_ok(name) {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, "not a Steam language name"));
    }
    if last_passed(rootfs).as_deref() == Some(name) {
        return Ok(());
    }
    let path = rootfs.join(PASSED_FILE.trim_start_matches('/'));
    let dir = path.parent().ok_or(std::io::ErrorKind::InvalidInput)?;
    std::fs::create_dir_all(dir)?;
    let tmp = dir.join(".steam_language_passed.tmp");
    write_then_rename(&tmp, &path, format!("{name}\n").as_bytes())
}

fn write_then_rename(tmp: &Path, path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    // A stale file, symlink or another writer's temp is a collision, not ours to remove.
    // create_new is atomic and does not follow a preexisting symlink, including a dangling one.
    let mut file = std::fs::OpenOptions::new().write(true).create_new(true).open(tmp)?;
    let written = file.write_all(bytes).and_then(|()| file.sync_all());
    drop(file);
    let result = written.and_then(|()| std::fs::rename(tmp, path));
    // Only an exclusively created temp belongs to this call. In particular, an open failure
    // returns above without unlinking another concurrent writer's file or a stale symlink.
    if result.is_err() {
        let _ = std::fs::remove_file(tmp);
    }
    result
}

/// The Steam language to pass, if any (see the module rule).
pub fn language_to_pass(device_tag: Option<&str>, registry: RegistryState, user_args: &[String]) -> Option<&'static str> {
    if user_args.iter().any(|a| a.eq_ignore_ascii_case(LANGUAGE_ARG)) {
        return None;
    }
    match registry {
        RegistryState::Missing | RegistryState::Parsed { language_set: false } => steam_language(device_tag?),
        RegistryState::Parsed { language_set: true } | RegistryState::Unknown => None,
    }
}

#[cfg(test)]
#[path = "steam_language_tests.rs"]
mod tests;
