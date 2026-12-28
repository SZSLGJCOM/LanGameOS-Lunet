//! Read-only Valve KeyValues (VDF) parsing for Steam library discovery.
//!
//! We only ever read: `libraryfolders.vdf` (where libraries live) and `appmanifest_*.acf` (what is
//! installed). No writing, no network. The parser is a small hand-written tokenizer so the crate
//! keeps zero dependencies.

use std::collections::BTreeMap;

/// Opt-in, journaled writes of Steam's `CompatToolMapping` (the only writer next to these readers).
pub mod compat_mapping;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Vdf {
    Str(String),
    Map(BTreeMap<String, Vdf>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VdfError {
    UnexpectedEnd,
    UnexpectedToken,
    Unterminated,
}

impl Vdf {
    pub fn parse(text: &str) -> Result<Vdf, VdfError> {
        let mut p = Parser {
            bytes: text.as_bytes(),
            pos: 0,
        };
        let mut root = BTreeMap::new();
        // Top level is a sequence of `key { ... }` (or `key value`) pairs.
        loop {
            p.skip_ws();
            if p.pos >= p.bytes.len() {
                break;
            }
            let key = p.read_string()?;
            p.skip_ws();
            match p.peek() {
                Some(b'{') => {
                    p.pos += 1;
                    root.insert(key, p.read_map()?);
                }
                Some(b'"') => {
                    root.insert(key, Vdf::Str(p.read_string()?));
                }
                _ => return Err(VdfError::UnexpectedToken),
            }
        }
        Ok(Vdf::Map(root))
    }

    pub fn get(&self, key: &str) -> Option<&Vdf> {
        match self {
            Vdf::Map(m) => m.get(key),
            Vdf::Str(_) => None,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Vdf::Str(s) => Some(s),
            Vdf::Map(_) => None,
        }
    }

    pub fn as_map(&self) -> Option<&BTreeMap<String, Vdf>> {
        match self {
            Vdf::Map(m) => Some(m),
            Vdf::Str(_) => None,
        }
    }
}

struct Parser<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl Parser<'_> {
    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    fn skip_ws(&mut self) {
        loop {
            match self.peek() {
                Some(b' ' | b'\t' | b'\r' | b'\n') => self.pos += 1,
                // `//` line comment
                Some(b'/') if self.bytes.get(self.pos + 1) == Some(&b'/') => {
                    while let Some(c) = self.peek() {
                        self.pos += 1;
                        if c == b'\n' {
                            break;
                        }
                    }
                }
                _ => break,
            }
        }
    }

    fn read_string(&mut self) -> Result<String, VdfError> {
        self.skip_ws();
        if self.peek() != Some(b'"') {
            return Err(VdfError::UnexpectedToken);
        }
        self.pos += 1;
        let mut out = String::new();
        loop {
            match self.peek() {
                None => return Err(VdfError::Unterminated),
                Some(b'"') => {
                    self.pos += 1;
                    return Ok(out);
                }
                Some(b'\\') => {
                    self.pos += 1;
                    match self.peek() {
                        Some(b'\\') => out.push('\\'),
                        Some(b'"') => out.push('"'),
                        Some(b'n') => out.push('\n'),
                        Some(b't') => out.push('\t'),
                        Some(other) => out.push(other as char),
                        None => return Err(VdfError::Unterminated),
                    }
                    self.pos += 1;
                }
                Some(other) => {
                    out.push(other as char);
                    self.pos += 1;
                }
            }
        }
    }

    fn read_map(&mut self) -> Result<Vdf, VdfError> {
        let mut map = BTreeMap::new();
        loop {
            self.skip_ws();
            match self.peek() {
                None => return Err(VdfError::UnexpectedEnd),
                Some(b'}') => {
                    self.pos += 1;
                    return Ok(Vdf::Map(map));
                }
                Some(b'"') => {
                    let key = self.read_string()?;
                    self.skip_ws();
                    match self.peek() {
                        Some(b'{') => {
                            self.pos += 1;
                            map.insert(key, self.read_map()?);
                        }
                        Some(b'"') => {
                            map.insert(key, Vdf::Str(self.read_string()?));
                        }
                        _ => return Err(VdfError::UnexpectedToken),
                    }
                }
                _ => return Err(VdfError::UnexpectedToken),
            }
        }
    }
}

/// One installed app, from an `appmanifest_*.acf`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SteamApp {
    pub app_id: u32,
    pub name: String,
    pub install_dir: String,
    pub state_flags: u32,
}

impl SteamApp {
    /// StateFlags == 4 means fully installed.
    pub fn is_fully_installed(&self) -> bool {
        self.state_flags & 4 != 0
    }
}

/// Library folder paths listed in `libraryfolders.vdf`.
pub fn parse_library_folders(text: &str) -> Result<Vec<String>, VdfError> {
    let root = Vdf::parse(text)?;
    let folders = root
        .get("libraryfolders")
        .and_then(Vdf::as_map)
        .ok_or(VdfError::UnexpectedToken)?;
    let mut paths = Vec::new();
    for value in folders.values() {
        if let Some(path) = value.get("path").and_then(Vdf::as_str) {
            paths.push(path.to_string());
        }
    }
    Ok(paths)
}

/// Parse one `appmanifest_*.acf` into a [`SteamApp`].
pub fn parse_app_manifest(text: &str) -> Result<SteamApp, VdfError> {
    let root = Vdf::parse(text)?;
    let state = root.get("AppState").ok_or(VdfError::UnexpectedToken)?;
    let field = |k: &str| state.get(k).and_then(Vdf::as_str).unwrap_or("");
    Ok(SteamApp {
        app_id: field("appid").parse().unwrap_or(0),
        name: field("name").to_string(),
        install_dir: field("installdir").to_string(),
        state_flags: field("StateFlags").parse().unwrap_or(0),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIBS: &str = r#"
"libraryfolders"
{
    "0"
    {
        "path"    "C:\\Program Files (x86)\\Steam"
        "label"   ""
        "apps"
        {
            "440"  "123456"
        }
    }
    "1"
    {
        // a second drive
        "path"    "D:\\SteamLibrary"
    }
}
"#;

    const ACF: &str = r#"
"AppState"
{
    "appid"       "570"
    "name"        "Dota 2"
    "installdir"  "dota 2 beta"
    "StateFlags"  "4"
    "SizeOnDisk"  "12345678"
}
"#;

    #[test]
    fn library_folders_yield_each_path() {
        let paths = parse_library_folders(LIBS).expect("parse");
        assert_eq!(
            paths,
            vec![
                "C:\\Program Files (x86)\\Steam".to_string(),
                "D:\\SteamLibrary".to_string()
            ]
        );
    }

    #[test]
    fn app_manifest_extracts_identity_and_install_state() {
        let app = parse_app_manifest(ACF).expect("parse");
        assert_eq!(app.app_id, 570);
        assert_eq!(app.name, "Dota 2");
        assert_eq!(app.install_dir, "dota 2 beta");
        assert!(app.is_fully_installed());
    }

    #[test]
    fn updating_app_is_not_fully_installed() {
        let acf = ACF.replace("\"StateFlags\"  \"4\"", "\"StateFlags\"  \"1026\"");
        let app = parse_app_manifest(&acf).expect("parse");
        assert!(!app.is_fully_installed());
    }

    #[test]
    fn malformed_vdf_is_rejected_not_panicked() {
        assert!(Vdf::parse("\"unterminated").is_err());
        assert!(Vdf::parse("\"k\" {").is_err());
    }
}
