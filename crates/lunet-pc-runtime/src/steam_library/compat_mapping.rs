//! Opt-in Steam `CompatToolMapping` writer / restorer for `<Steam>/config/config.vdf`.
//!
//! [`apply_game`] applies a single game choice immediately. [`apply_intents`] handles pending
//! choices queued by [`record_intent`]. Each operation refuses while Steam runs (Steam
//! rewrites the whole file on exit), validates the file with
//! [`Vdf::parse`] plus a span scanner, edits only the matching entry inside
//! `InstallConfigStore/Software/Valve/Steam/CompatToolMapping` (keys matched case-insensitively,
//! every other byte kept), re-parses the result, backs the original up into Lunet's state
//! directory, writes atomically (temp file, fsync, rename) and journals each key's previous bytes.
//! [`restore`] rolls back only keys that still hold the value Lunet wrote; a key the user changed
//! afterwards in Steam is left alone, and its intent is dropped so it is not written again.
//! Nothing here logs or returns file contents (config.vdf also holds account data); errors name
//! only the failing step. Callers must serialize changes to the same Steam library.

use std::fmt;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use super::Vdf;

/// Directory / tool name of Lunet's Steam compatibility tool (`compatibilitytools.d/lunet-wine`).
pub const LUNET_TOOL: &str = "lunet-wine";
/// Priority Steam itself writes for a per-game user choice.
pub const DEFAULT_PRIORITY: u32 = 250;
/// config.vdf backups kept in the state directory.
pub const BACKUPS_KEPT: usize = 3;
const STEAM_PATH: [&str; 4] = ["InstallConfigStore", "Software", "Valve", "Steam"];
const MAPPING_KEY: &str = "CompatToolMapping";
const INTENTS_FILE: &str = "compat-intent.tsv";
const JOURNAL_FILE: &str = "compat-journal.tsv";
const BACKUP_PREFIX: &str = "config.vdf.lunet-";
const BACKUP_SUFFIX: &str = ".bak";

/// A user-confirmed mapping of one app id (`0` = Steam's default for all other titles) to a tool.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompatIntent {
    pub app_id: u32,
    pub tool: String,
    pub priority: u32,
}

impl CompatIntent {
    pub fn lunet_wine(app_id: u32) -> Self {
        Self {
            app_id,
            tool: LUNET_TOOL.to_owned(),
            priority: DEFAULT_PRIORITY,
        }
    }

    fn value(&self) -> MappingValue {
        MappingValue {
            name: self.tool.clone(),
            config: String::new(),
            priority: self.priority.to_string(),
        }
    }

    fn valid(&self) -> bool {
        valid_tool(&self.tool)
    }
}

fn valid_tool(tool: &str) -> bool {
    !tool.is_empty()
        && tool.len() <= 64
        && tool
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_' | b'.'))
}

/// The three fields of one `CompatToolMapping/<appid>` entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MappingValue {
    pub name: String,
    pub config: String,
    pub priority: String,
}

#[derive(Debug)]
pub enum CompatError {
    /// Steam is running; it would overwrite the file on exit.
    SteamRunning,
    /// config.vdf (or the edited result) is not valid KeyValues text.
    Parse,
    /// The file parses but lacks the expected node, or has a duplicate key on the path.
    Structure(&'static str),
    InvalidIntent,
    /// The file changed before writing, or a read-back check failed and the edit was undone.
    Verify,
    /// Lunet's own intent / journal file is malformed.
    State,
    Io(io::Error),
}

impl fmt::Display for CompatError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::SteamRunning => f.write_str("steam is running"),
            Self::Parse => f.write_str("config.vdf does not parse"),
            Self::Structure(what) => write!(f, "config.vdf structure: {what}"),
            Self::InvalidIntent => f.write_str("invalid compat intent"),
            Self::Verify => f.write_str("config.vdf verification after write failed"),
            Self::State => f.write_str("compat state file is malformed"),
            Self::Io(e) => write!(f, "io: {}", e.kind()),
        }
    }
}

impl std::error::Error for CompatError {}

impl From<io::Error> for CompatError {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApplyOutcome {
    Written,
    AlreadyApplied,
    /// The user's existing choice stands.
    UserChanged,
}

/// Per-game selection relative to a specific tool. A Steam default never counts as a selection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GameMapping {
    Missing,
    /// Steam already selects this tool independently of Lunet.
    Selected,
    /// The selection still matches Lunet's journal and can be restored.
    Managed,
    /// The game uses another tool.
    Other,
    /// A choice journaled by Lunet was subsequently edited or cleared outside Lunet.
    Changed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RestoreOutcome {
    /// The previous entry bytes are back.
    Restored,
    /// There was no entry before Lunet's; it was removed.
    Removed,
    /// The key no longer holds Lunet's value; left as the user set it.
    UserChanged,
}

/// Where the Steam config and Lunet's own state (intents, journal, backups) live.
#[derive(Debug, Clone)]
pub struct CompatPaths {
    pub config: PathBuf,
    pub state_dir: PathBuf,
}

impl CompatPaths {
    pub fn new(steam_dir: &Path, state_dir: &Path) -> Self {
        Self {
            config: steam_dir.join("config").join("config.vdf"),
            state_dir: state_dir.to_path_buf(),
        }
    }

    fn intents(&self) -> PathBuf {
        self.state_dir.join(INTENTS_FILE)
    }

    fn journal(&self) -> PathBuf {
        self.state_dir.join(JOURNAL_FILE)
    }
}

/// Replaces a file's contents in one step (injectable so tests can fail mid-write).
pub trait ConfigWriter {
    fn write_atomic(&self, path: &Path, bytes: &[u8]) -> io::Result<()>;
}

/// Temp file in the same directory, fsync, rename over the target, fsync the directory (unix).
/// Keeps the target's permissions; removes the temp file on failure.
pub struct FsWriter;

impl ConfigWriter for FsWriter {
    fn write_atomic(&self, path: &Path, bytes: &[u8]) -> io::Result<()> {
        let tmp = tmp_path(path);
        let result = (|| {
            let mut f = fs::File::create(&tmp)?;
            f.write_all(bytes)?;
            f.sync_all()?;
            drop(f);
            if let Ok(meta) = fs::metadata(path) {
                fs::set_permissions(&tmp, meta.permissions())?;
            }
            fs::rename(&tmp, path)?;
            #[cfg(unix)]
            if let Some(dir) = path.parent() {
                let _ = fs::File::open(dir).and_then(|d| d.sync_all());
            }
            Ok(())
        })();
        if result.is_err() {
            let _ = fs::remove_file(&tmp);
        }
        result
    }
}

fn tmp_path(path: &Path) -> PathBuf {
    let mut name = path
        .file_name()
        .map(|n| n.to_os_string())
        .unwrap_or_default();
    name.push(".lunet-tmp");
    path.with_file_name(name)
}

/// Whether the pid in `pid_file` (Steam writes `~/.steam/steam.pid`) is a live Steam process
/// under `proc_root` (`/proc`). A missing/garbage pid file, a dead pid, or a reused pid whose
/// cmdline does not mention steam all count as not running.
pub fn steam_pid_running(pid_file: &Path, proc_root: &Path) -> bool {
    let Ok(text) = fs::read_to_string(pid_file) else {
        return false;
    };
    let Ok(pid) = text.trim().parse::<u32>() else {
        return false;
    };
    let dir = proc_root.join(pid.to_string());
    if pid == 0 || !dir.is_dir() {
        return false;
    }
    match fs::read(dir.join("cmdline")) {
        Ok(cmd) => String::from_utf8_lossy(&cmd)
            .to_ascii_lowercase()
            .contains("steam"),
        Err(_) => true,
    }
}

// ---- intents ----

/// Persist a user-confirmed intent (replacing an earlier one for the same app id).
pub fn record_intent(paths: &CompatPaths, intent: &CompatIntent) -> Result<(), CompatError> {
    if !intent.valid() {
        return Err(CompatError::InvalidIntent);
    }
    let mut all = load_intents(paths)?;
    all.retain(|i| i.app_id != intent.app_id);
    all.push(intent.clone());
    save_intents(paths, &all)
}

/// Drop an intent without touching config.vdf (use [`restore`] to undo a written mapping).
pub fn forget_intent(paths: &CompatPaths, app_id: u32) -> Result<(), CompatError> {
    let mut all = load_intents(paths)?;
    all.retain(|i| i.app_id != app_id);
    save_intents(paths, &all)
}

pub fn load_intents(paths: &CompatPaths) -> Result<Vec<CompatIntent>, CompatError> {
    let Some(text) = read_state(&paths.intents())? else {
        return Ok(Vec::new());
    };
    text.lines()
        .filter(|l| !l.is_empty())
        .map(|line| {
            let f: Vec<&str> = line.split('\t').collect();
            let [app, tool, priority] = f.as_slice() else {
                return Err(CompatError::State);
            };
            let intent = CompatIntent {
                app_id: app.parse().map_err(|_| CompatError::State)?,
                tool: (*tool).to_owned(),
                priority: priority.parse().map_err(|_| CompatError::State)?,
            };
            if intent.valid() {
                Ok(intent)
            } else {
                Err(CompatError::State)
            }
        })
        .collect()
}

fn save_intents(paths: &CompatPaths, all: &[CompatIntent]) -> Result<(), CompatError> {
    let body: String = all
        .iter()
        .map(|i| format!("{}\t{}\t{}\n", i.app_id, i.tool, i.priority))
        .collect();
    write_state(&paths.intents(), &body)
}

fn read_state(path: &Path) -> Result<Option<String>, CompatError> {
    match fs::read_to_string(path) {
        Ok(t) => Ok(Some(t)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}

/// Write a state file; an empty body removes it.
fn write_state(path: &Path, body: &str) -> Result<(), CompatError> {
    if body.is_empty() {
        return match fs::remove_file(path) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e.into()),
            _ => Ok(()),
        };
    }
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    FsWriter.write_atomic(path, body.as_bytes())?;
    Ok(())
}

// ---- journal ----

/// What Lunet changed for one key: the exact previous entry bytes (whole lines) or none, whether
/// Lunet created the `CompatToolMapping` block for it, and the value written.
#[derive(Debug, Clone, PartialEq, Eq)]
struct JournalEntry {
    app_id: u32,
    created_block: bool,
    previous: Option<Vec<u8>>,
    written: MappingValue,
}

fn load_journal(paths: &CompatPaths) -> Result<Vec<JournalEntry>, CompatError> {
    let Some(text) = read_state(&paths.journal())? else {
        return Ok(Vec::new());
    };
    text.lines()
        .filter(|l| !l.is_empty())
        .map(|line| {
            let f: Vec<&str> = line.split('\t').collect();
            let [app, created, previous, name, config, priority] = f.as_slice() else {
                return Err(CompatError::State);
            };
            Ok(JournalEntry {
                app_id: app.parse().map_err(|_| CompatError::State)?,
                created_block: *created == "1",
                previous: match *previous {
                    "-" => None,
                    hex => Some(unhex(hex).ok_or(CompatError::State)?),
                },
                written: MappingValue {
                    name: (*name).to_owned(),
                    config: (*config).to_owned(),
                    priority: (*priority).to_owned(),
                },
            })
        })
        .collect()
}

fn save_journal(paths: &CompatPaths, journal: &[JournalEntry]) -> Result<(), CompatError> {
    let body: String = journal
        .iter()
        .map(|j| {
            format!(
                "{}\t{}\t{}\t{}\t{}\t{}\n",
                j.app_id,
                u8::from(j.created_block),
                j.previous.as_deref().map_or_else(|| "-".to_owned(), hex),
                j.written.name,
                j.written.config,
                j.written.priority,
            )
        })
        .collect();
    write_state(&paths.journal(), &body)
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|c| format!("{c:02x}")).collect()
}

fn unhex(s: &str) -> Option<Vec<u8>> {
    if !s.len().is_multiple_of(2) {
        return None;
    }
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(s.get(i..i + 2)?, 16).ok())
        .collect()
}

// ---- backups ----

/// Lunet's config.vdf backups in the state directory, oldest first.
pub fn backups(paths: &CompatPaths) -> io::Result<Vec<PathBuf>> {
    let mut found: Vec<(u64, PathBuf)> = match fs::read_dir(&paths.state_dir) {
        Ok(rd) => rd
            .filter_map(Result::ok)
            .filter_map(|e| {
                let name = e.file_name().to_string_lossy().into_owned();
                let ts = name
                    .strip_prefix(BACKUP_PREFIX)?
                    .strip_suffix(BACKUP_SUFFIX)?
                    .parse()
                    .ok()?;
                Some((ts, e.path()))
            })
            .collect(),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Vec::new(),
        Err(e) => return Err(e),
    };
    found.sort();
    Ok(found.into_iter().map(|(_, p)| p).collect())
}

fn backup(paths: &CompatPaths, now_unix: u64, original: &[u8]) -> Result<(), CompatError> {
    fs::create_dir_all(&paths.state_dir)?;
    let mut ts = now_unix;
    let name = |ts: u64| {
        paths
            .state_dir
            .join(format!("{BACKUP_PREFIX}{ts}{BACKUP_SUFFIX}"))
    };
    while name(ts).exists() {
        ts += 1;
    }
    FsWriter.write_atomic(&name(ts), original)?;
    let all = backups(paths)?;
    for old in all.iter().take(all.len().saturating_sub(BACKUPS_KEPT)) {
        let _ = fs::remove_file(old);
    }
    Ok(())
}

/// Back up, write, read back and check; on a failed check put the original back.
fn write_checked(
    paths: &CompatPaths,
    now_unix: u64,
    original: &[u8],
    text: &[u8],
    writer: &dyn ConfigWriter,
    check: impl Fn(&[u8]) -> Result<(), CompatError>,
) -> Result<(), CompatError> {
    backup(paths, now_unix, original)?;
    if fs::read(&paths.config)? != original {
        return Err(CompatError::Verify);
    }
    writer.write_atomic(&paths.config, text)?;
    let back = fs::read(&paths.config)?;
    if back != text || check(&back).is_err() {
        writer.write_atomic(&paths.config, original)?;
        return Err(CompatError::Verify);
    }
    Ok(())
}

// ---- span scanner (same token rules as `Vdf::parse`, with byte positions) ----

#[derive(Debug)]
struct Node {
    key: String,
    /// Opening quote of the key.
    start: usize,
    /// One past the value (closing quote or `}`).
    end: usize,
    value: NodeValue,
}

#[derive(Debug)]
enum NodeValue {
    Str(String),
    Map { close: usize, children: Vec<Node> },
}

struct Scan<'a> {
    b: &'a [u8],
    pos: usize,
}

impl Scan<'_> {
    fn skip_ws(&mut self) {
        loop {
            match self.b.get(self.pos) {
                Some(b' ' | b'\t' | b'\r' | b'\n') => self.pos += 1,
                Some(b'/') if self.b.get(self.pos + 1) == Some(&b'/') => {
                    while let Some(&c) = self.b.get(self.pos) {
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

    fn string(&mut self) -> Result<String, CompatError> {
        if self.b.get(self.pos) != Some(&b'"') {
            return Err(CompatError::Parse);
        }
        self.pos += 1;
        let mut out = Vec::new();
        loop {
            match self.b.get(self.pos).copied() {
                None => return Err(CompatError::Parse),
                Some(b'"') => {
                    self.pos += 1;
                    return Ok(String::from_utf8_lossy(&out).into_owned());
                }
                Some(b'\\') => {
                    let c = *self.b.get(self.pos + 1).ok_or(CompatError::Parse)?;
                    out.push(match c {
                        b'n' => b'\n',
                        b't' => b'\t',
                        other => other,
                    });
                    self.pos += 2;
                }
                Some(c) => {
                    out.push(c);
                    self.pos += 1;
                }
            }
        }
    }

    fn node(&mut self) -> Result<Node, CompatError> {
        let start = self.pos;
        let key = self.string()?;
        self.skip_ws();
        let value = match self.b.get(self.pos) {
            Some(b'{') => {
                self.pos += 1;
                let (children, close) = self.entries(false)?;
                NodeValue::Map { close, children }
            }
            Some(b'"') => NodeValue::Str(self.string()?),
            _ => return Err(CompatError::Parse),
        };
        Ok(Node {
            key,
            start,
            end: self.pos,
            value,
        })
    }

    /// Entries up to `}` (returning its index) or, at top level, the end of input.
    fn entries(&mut self, top: bool) -> Result<(Vec<Node>, usize), CompatError> {
        let mut out = Vec::new();
        loop {
            self.skip_ws();
            match self.b.get(self.pos) {
                None if top => return Ok((out, self.pos)),
                Some(b'}') if !top => {
                    let close = self.pos;
                    self.pos += 1;
                    return Ok((out, close));
                }
                Some(b'"') => out.push(self.node()?),
                _ => return Err(CompatError::Parse),
            }
        }
    }
}

/// Both parsers must accept the text (UTF-8, balanced, terminated strings).
fn validate(b: &[u8]) -> Result<Vec<Node>, CompatError> {
    let text = std::str::from_utf8(b).map_err(|_| CompatError::Parse)?;
    Vdf::parse(text).map_err(|_| CompatError::Parse)?;
    Scan { b, pos: 0 }.entries(true).map(|(nodes, _)| nodes)
}

fn find<'n>(nodes: &'n [Node], key: &str) -> Result<Option<&'n Node>, CompatError> {
    let mut hits = nodes.iter().filter(|n| n.key.eq_ignore_ascii_case(key));
    let first = hits.next();
    if hits.next().is_some() {
        return Err(CompatError::Structure("duplicate key"));
    }
    Ok(first)
}

fn map_of(n: &Node) -> Option<(&[Node], usize)> {
    match &n.value {
        NodeValue::Map { close, children } => Some((children, *close)),
        NodeValue::Str(_) => None,
    }
}

struct Site<'n> {
    steam_close: usize,
    mapping: Option<&'n Node>,
    entry: Option<&'n Node>,
}

fn site(nodes: &[Node], app_id: u32) -> Result<Site<'_>, CompatError> {
    let mut level = nodes;
    let mut steam_close = 0;
    for key in STEAM_PATH {
        let node = find(level, key)?.ok_or(CompatError::Structure("steam node"))?;
        (level, steam_close) = map_of(node).ok_or(CompatError::Structure("steam node"))?;
    }
    let Some(mapping) = find(level, MAPPING_KEY)? else {
        return Ok(Site {
            steam_close,
            mapping: None,
            entry: None,
        });
    };
    let (entries, _) = map_of(mapping).ok_or(CompatError::Structure("mapping"))?;
    let entry = find(entries, &app_id.to_string())?;
    if let Some(entry) = entry {
        let (fields, _) = map_of(entry).ok_or(CompatError::Structure("game entry"))?;
        for field in ["name", "config", "priority"] {
            if let Some(node) = find(fields, field)?
                && !matches!(node.value, NodeValue::Str(_))
            {
                return Err(CompatError::Structure("game field"));
            }
        }
    }
    Ok(Site {
        steam_close,
        mapping: Some(mapping),
        entry,
    })
}

fn entry_value(n: &Node) -> Option<MappingValue> {
    let (fields, _) = map_of(n)?;
    let get = |k: &str| {
        fields
            .iter()
            .find(|f| f.key.eq_ignore_ascii_case(k))
            .and_then(|f| match &f.value {
                NodeValue::Str(s) => Some(s.clone()),
                NodeValue::Map { .. } => None,
            })
            .unwrap_or_default()
    };
    Some(MappingValue {
        name: get("name"),
        config: get("config"),
        priority: get("priority"),
    })
}

fn line_start(b: &[u8], pos: usize) -> usize {
    b[..pos]
        .iter()
        .rposition(|&c| c == b'\n')
        .map_or(0, |i| i + 1)
}

fn only_blank(b: &[u8]) -> bool {
    b.iter().all(|c| matches!(c, b' ' | b'\t'))
}

fn newline(b: &[u8]) -> &'static str {
    if b.windows(2).any(|w| w == b"\r\n") {
        "\r\n"
    } else {
        "\n"
    }
}

/// A node's whole lines (indent through line break) when it sits on lines of its own, else its
/// exact span. The bool says which.
fn node_span(b: &[u8], n: &Node) -> (usize, usize, bool) {
    let ls = line_start(b, n.start);
    if only_blank(&b[ls..n.start]) {
        let mut e = n.end;
        while matches!(b.get(e), Some(b' ' | b'\t')) {
            e += 1;
        }
        if b.get(e) == Some(&b'\r') && b.get(e + 1) == Some(&b'\n') {
            return (ls, e + 2, true);
        }
        if b.get(e) == Some(&b'\n') {
            return (ls, e + 1, true);
        }
    }
    (n.start, n.end, false)
}

fn esc(s: &str) -> String {
    s.replace('\\', "\\\\").replace('"', "\\\"")
}

fn render_entry(ind: &str, nl: &str, app_id: u32, v: &MappingValue) -> String {
    format!(
        "{ind}\"{app_id}\"{nl}{ind}{{{nl}{ind}\t\"name\"\t\t\"{}\"{nl}{ind}\t\"config\"\t\t\"{}\"{nl}{ind}\t\"priority\"\t\t\"{}\"{nl}{ind}}}{nl}",
        esc(&v.name),
        esc(&v.config),
        esc(&v.priority),
    )
}

fn splice(b: &[u8], start: usize, end: usize, with: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(b.len() + with.len());
    out.extend_from_slice(&b[..start]);
    out.extend_from_slice(with);
    out.extend_from_slice(&b[end..]);
    out
}

/// Insert one child before the `}` at `close`, keeping every added byte in its `node_span`.
fn insert_before_close(b: &[u8], close: usize, lines: impl Fn(&str) -> String) -> Vec<u8> {
    let ls = line_start(b, close);
    if only_blank(&b[ls..close]) {
        let ind = format!("{}\t", String::from_utf8_lossy(&b[ls..close]));
        splice(b, ls, ls, lines(&ind).as_bytes())
    } else {
        // Inline spans run from the key's opening quote to the child's closing brace.
        // Adding a leading or trailing newline here would strand it after restoration.
        splice(b, close, close, lines("").trim_end().as_bytes())
    }
}

enum Plan {
    Keep(ApplyOutcome),
    Edit {
        text: Vec<u8>,
        previous: Option<Vec<u8>>,
        created_block: bool,
    },
}

fn plan_apply(b: &[u8], intent: &CompatIntent, journaled: bool) -> Result<Plan, CompatError> {
    let nodes = validate(b)?;
    let site = site(&nodes, intent.app_id)?;
    plan_at(b, site, intent, journaled)
}

fn plan_at(
    b: &[u8],
    site: Site<'_>,
    intent: &CompatIntent,
    journaled: bool,
) -> Result<Plan, CompatError> {
    let want = intent.value();
    if site.entry.and_then(entry_value).as_ref() == Some(&want) {
        return Ok(Plan::Keep(ApplyOutcome::AlreadyApplied));
    }
    if journaled {
        return Ok(Plan::Keep(ApplyOutcome::UserChanged));
    }
    let nl = newline(b);
    let app = intent.app_id;
    let (text, previous, created_block) = match (site.entry, site.mapping) {
        (Some(entry), _) => {
            let (s, e, lines) = node_span(b, entry);
            let with = if lines {
                render_entry(&String::from_utf8_lossy(&b[s..entry.start]), nl, app, &want)
            } else {
                render_entry("", nl, app, &want).trim_end().to_owned()
            };
            (
                splice(b, s, e, with.as_bytes()),
                Some(b[s..e].to_vec()),
                false,
            )
        }
        (None, Some(mapping)) => {
            let (_, close) = map_of(mapping).ok_or(CompatError::Structure("mapping"))?;
            let text = insert_before_close(b, close, |ind| render_entry(ind, nl, app, &want));
            (text, None, false)
        }
        (None, None) => {
            let text = insert_before_close(b, site.steam_close, |ind| {
                format!(
                    "{ind}\"{MAPPING_KEY}\"{nl}{ind}{{{nl}{}{ind}}}{nl}",
                    render_entry(&format!("{ind}\t"), nl, app, &want)
                )
            });
            (text, None, true)
        }
    };
    check_value(&text, app, Some(&want))?;
    Ok(Plan::Edit {
        text,
        previous,
        created_block,
    })
}

fn check_value(b: &[u8], app_id: u32, want: Option<&MappingValue>) -> Result<(), CompatError> {
    let nodes = validate(b).map_err(|_| CompatError::Verify)?;
    let site = site(&nodes, app_id).map_err(|_| CompatError::Verify)?;
    if site.entry.and_then(entry_value).as_ref() == want {
        Ok(())
    } else {
        Err(CompatError::Verify)
    }
}

fn selection(
    current: Option<&MappingValue>,
    previous: Option<&JournalEntry>,
    tool: &str,
) -> GameMapping {
    match current {
        _ if previous.is_some_and(|j| Some(&j.written) != current) => GameMapping::Changed,
        None => GameMapping::Missing,
        Some(value) if value.name != tool => GameMapping::Other,
        Some(_) if previous.is_some() => GameMapping::Managed,
        Some(_) => GameMapping::Selected,
    }
}

fn read_game(
    paths: &CompatPaths,
    app_id: u32,
) -> Result<Option<MappingValue>, CompatError> {
    if app_id == 0 {
        return Err(CompatError::InvalidIntent);
    }
    let nodes = validate(&fs::read(&paths.config)?)?;
    Ok(site(&nodes, app_id)?.entry.and_then(entry_value))
}

/// Resolve an explicit game choice before the default, including unknown tools.
pub fn effective_tool(paths: &CompatPaths, app_id: u32) -> Result<Option<String>, CompatError> {
    let nodes = validate(&fs::read(&paths.config)?)?;
    let entry = site(&nodes, app_id)?.entry.or(site(&nodes, 0)?.entry);
    Ok(entry.and_then(entry_value).map(|value| value.name))
}

/// A first-time Steam Play download may resume only for a game that actually
/// inherits our untouched default. Do not infer ownership from a tool name.
pub fn inherits_managed_default(paths: &CompatPaths, app_id: u32, tool: &str) -> Result<bool, CompatError> {
    if app_id == 0 || !valid_tool(tool) {
        return Err(CompatError::InvalidIntent);
    }
    let nodes = validate(&fs::read(&paths.config)?)?;
    if site(&nodes, app_id)?.entry.is_some() {
        return Ok(false);
    }
    let current = site(&nodes, 0)?.entry.and_then(entry_value);
    let journal = load_journal(paths)?;
    let previous = journal.iter().find(|j| j.app_id == 0);
    Ok(selection(current.as_ref(), previous, tool) == GameMapping::Managed
        && previous.is_some_and(|j| j.previous.is_none()))
}

/// Only parse Steam's config if we have a matching write to compare against.
/// A user choosing the same tool outside Lunet does not give us ownership.
pub fn has_managed_game(paths: &CompatPaths, app_id: u32, tool: &str) -> Result<bool, CompatError> {
    if app_id == 0 || !valid_tool(tool) {
        return Err(CompatError::InvalidIntent);
    }
    let journal = load_journal(paths)?;
    let Some(entry) = journal.iter().find(|j| j.app_id == app_id && j.written.name == tool) else {
        return Ok(false);
    };
    Ok(read_game(paths, app_id)?.as_ref() == Some(&entry.written))
}

/// Compare all candidate tools against one config read and one journal read.
pub fn game_mappings<const N: usize>(
    paths: &CompatPaths,
    app_id: u32,
    tools: [&str; N],
) -> Result<[GameMapping; N], CompatError> {
    if !tools.iter().all(|tool| valid_tool(tool)) {
        return Err(CompatError::InvalidIntent);
    }
    let current = read_game(paths, app_id)?;
    let journal = load_journal(paths)?;
    let previous = journal.iter().find(|j| j.app_id == app_id);
    Ok(tools.map(|tool| selection(current.as_ref(), previous, tool)))
}

/// Which existing selection can be replaced when applying a game's tool.
#[derive(Clone, Copy)]
pub enum GameReplacement<'a> {
    Never,
    /// A confirmed install may temporarily replace this specific tool.
    TemporaryFrom(&'a str),
    /// A staged installation may switch only from its own unmodified tool.
    ManagedFrom(&'a str),
    UserConfirmed,
}

/// Select a tool for just this game. Never queue an intent, apply pending ones, or seed the
/// global default. Set `replace` only for a user-confirmed change to an existing choice.
pub fn apply_game(
    paths: &CompatPaths,
    intent: &CompatIntent,
    replace: bool,
    now_unix: u64,
    steam_running: &dyn Fn() -> bool,
    writer: &dyn ConfigWriter,
) -> Result<ApplyOutcome, CompatError> {
    let policy = if replace {
        GameReplacement::UserConfirmed
    } else {
        GameReplacement::Never
    };
    apply_game_with_policy(paths, intent, policy, now_unix, steam_running, writer)
}

/// Check ownership against the same config and journal that back the checked write.
pub fn apply_game_with_policy(
    paths: &CompatPaths,
    intent: &CompatIntent,
    policy: GameReplacement<'_>,
    now_unix: u64,
    steam_running: &dyn Fn() -> bool,
    writer: &dyn ConfigWriter,
) -> Result<ApplyOutcome, CompatError> {
    let app_id = intent.app_id;
    if app_id == 0
        || !intent.valid()
        || matches!(policy,
            GameReplacement::ManagedFrom(tool) | GameReplacement::TemporaryFrom(tool)
            if !valid_tool(tool))
    {
        return Err(CompatError::InvalidIntent);
    }
    if steam_running() {
        return Err(CompatError::SteamRunning);
    }
    let original = fs::read(&paths.config)?;
    let nodes = validate(&original)?;
    let site = site(&nodes, app_id)?;
    let mut journal = load_journal(paths)?;
    let prior = journal.iter().find(|j| j.app_id == app_id);
    let current = site.entry.and_then(entry_value);
    let state = selection(current.as_ref(), prior, &intent.tool);
    let conflicting = load_intents(paths)?
        .iter()
        .any(|i| i.app_id == app_id && i != intent);
    let can_switch = match policy {
        GameReplacement::ManagedFrom(tool) => {
            selection(current.as_ref(), prior, tool) == GameMapping::Managed
        }
        GameReplacement::TemporaryFrom(tool) => current.as_ref().is_some_and(|v| v.name == tool),
        _ => false,
    };
    if !matches!(policy, GameReplacement::UserConfirmed)
        && (conflicting
            || state == GameMapping::Changed
            || state == GameMapping::Other && !can_switch)
    {
        return Ok(ApplyOutcome::UserChanged);
    }
    if current.as_ref().is_some_and(|v| v.name == intent.tool) {
        // Steam may have changed just the options or the priority. Even when the user
        // confirms this tool again, retain those settings and relinquish the stale backup.
        if state == GameMapping::Changed {
            journal.retain(|j| j.app_id != app_id);
            save_journal(paths, &journal)?;
        }
        if conflicting {
            forget_intent(paths, app_id)?;
        }
        return Ok(ApplyOutcome::AlreadyApplied);
    }
    // A temporary install may have borrowed a Steam-owned selection. Return
    // the original entry, including its options and priority, without claiming it.
    if can_switch
        && matches!(policy, GameReplacement::ManagedFrom(_))
        && let Some(previous) = prior.and_then(|j| j.previous.as_deref())
        && find(&validate(previous)?, &app_id.to_string())?
            .and_then(entry_value)
            .is_some_and(|v| v.name == intent.tool)
    {
        let outcomes = restore(paths, Some(&[app_id]), now_unix, steam_running, writer)?;
        return match outcomes.as_slice() {
            [(_, RestoreOutcome::Restored)] => Ok(ApplyOutcome::Written),
            _ => Ok(ApplyOutcome::UserChanged),
        };
    }
    // Preserve the initial rollback point when switching between two Lunet-managed tools.
    // After an external change, the user's latest choice is the new rollback point.
    let (text, mut entry) = match plan_at(&original, site, intent, false)? {
        Plan::Keep(outcome) => return Ok(outcome),
        Plan::Edit {
            text,
            previous,
            created_block,
        } => (
            text,
            JournalEntry {
                app_id,
                previous,
                created_block,
                written: intent.value(),
            },
        ),
    };
    if let Some(old) = prior
        && state != GameMapping::Changed
    {
        entry.previous.clone_from(&old.previous);
        entry.created_block = old.created_block;
    }
    journal.retain(|j| j.app_id != app_id);
    journal.push(entry);
    if steam_running() {
        return Err(CompatError::SteamRunning);
    }
    write_checked(paths, now_unix, &original, &text, writer, |b| {
        check_value(b, app_id, Some(&intent.value()))
    })?;
    if let Err(e) = save_journal(paths, &journal) {
        writer.write_atomic(&paths.config, &original)?;
        return Err(e);
    }
    if conflicting {
        forget_intent(paths, app_id)?;
    }
    Ok(ApplyOutcome::Written)
}

/// Apply every recorded intent to config.vdf. Call only before Steam starts; `steam_running` is
/// checked first and again right before writing (e.g. [`steam_pid_running`]). Already-applied
/// intents write nothing (no backup, journal unchanged). An intent whose key Lunet wrote before
/// and the user has since changed is reported as [`ApplyOutcome::UserChanged`] and dropped.
pub fn apply_intents(
    paths: &CompatPaths,
    now_unix: u64,
    steam_running: &dyn Fn() -> bool,
    writer: &dyn ConfigWriter,
) -> Result<Vec<(u32, ApplyOutcome)>, CompatError> {
    apply_intents_with_default(paths, now_unix, steam_running, writer, None)
}

pub struct DefaultTool<'a> {
    pub name: &'a str,
    /// Last automatic choice. Only the first launch can seed an absent entry.
    pub previous: Option<&'a str>,
}

/// Upgrade a default only if the original intent, journal and Steam still agree.
/// Never queue an automatic choice before the config write succeeds.
pub fn apply_intents_with_default(
    paths: &CompatPaths,
    now_unix: u64,
    steam_running: &dyn Fn() -> bool,
    writer: &dyn ConfigWriter,
    default: Option<DefaultTool<'_>>,
) -> Result<Vec<(u32, ApplyOutcome)>, CompatError> {
    if steam_running() {
        return Err(CompatError::SteamRunning);
    }
    let mut intents = load_intents(paths)?;
    if intents.is_empty() && default.as_ref().is_none_or(|d| d.previous.is_some()) {
        return Ok(Vec::new());
    }
    let original = fs::read(&paths.config)?;
    let mut journal = load_journal(paths)?;
    let mut update = None;
    if let Some(default) = default {
        if !valid_tool(default.name) {
            return Err(CompatError::InvalidIntent);
        }
        let nodes = validate(&original)?;
        let entry = site(&nodes, 0)?.entry;
        let old = intents.iter().find(|i| i.app_id == 0).cloned();
        let owned = journal.iter().find(|j| j.app_id == 0);
        let change = match (&old, owned, default.previous) {
            (None, None, None) => entry.is_none(),
            (Some(i), Some(j), Some(previous)) => {
                i.tool == previous && i.tool != default.name && j.written == i.value()
                    && j.previous.is_none() && entry.and_then(entry_value).as_ref() == Some(&j.written)
            }
            _ => false,
        };
        if change {
            let next = CompatIntent { app_id: 0, tool: default.name.into(), priority: DEFAULT_PRIORITY };
            intents.retain(|i| i.app_id != 0);
            intents.push(next.clone());
            update = Some((old, next));
        }
    }
    let mut text = original.clone();
    let mut outcomes = Vec::new();
    let mut added = Vec::new();
    let mut superseded = Vec::new();
    for intent in &intents {
        let replacing = intent.app_id == 0 && update.is_some();
        let journaled = !replacing && journal.iter().any(|j| j.app_id == intent.app_id);
        match plan_apply(&text, intent, journaled)? {
            Plan::Keep(outcome) => {
                if outcome == ApplyOutcome::UserChanged {
                    superseded.push(intent.app_id);
                }
                outcomes.push((intent.app_id, outcome));
            }
            Plan::Edit {
                text: edited,
                previous,
                created_block,
            } => {
                text = edited;
                let (previous, created_block) = if replacing && let Some(j) = journal.iter().find(|j| j.app_id == 0) {
                    (j.previous.clone(), j.created_block)
                } else {
                    (previous, created_block)
                };
                added.push(JournalEntry {
                    app_id: intent.app_id,
                    created_block,
                    previous,
                    written: intent.value(),
                });
                outcomes.push((intent.app_id, ApplyOutcome::Written));
            }
        }
    }
    let wrote = text != original;
    if wrote {
        if steam_running() {
            return Err(CompatError::SteamRunning);
        }
        write_checked(paths, now_unix, &original, &text, writer, |b| {
            added
                .iter()
                .try_for_each(|j| check_value(b, j.app_id, Some(&j.written)))
        })?;
        if update.is_some() {
            journal.retain(|j| j.app_id != 0);
        }
        journal.extend(added);
    }
    journal.retain(|j| !superseded.contains(&j.app_id));
    if (wrote || !superseded.is_empty())
        && let Err(e) = save_journal(paths, &journal)
    {
        if wrote {
            let _ = writer.write_atomic(&paths.config, &original);
        }
        return Err(e);
    }
    if update.is_some() || !superseded.is_empty() {
        // A user may have queued another choice while the config was being written.
        let mut left = load_intents(paths)?;
        left.retain(|i| !superseded.contains(&i.app_id) || !intents.contains(i));
        if let Some((old, next)) = update
            && left.iter().find(|i| i.app_id == 0) == old.as_ref()
        {
            left.retain(|i| i.app_id != 0);
            left.push(next);
        }
        save_intents(paths, &left)?;
    }
    Ok(outcomes)
}

/// Roll back Lunet's mappings (all, or only `app_ids`): a key that still holds the value Lunet
/// wrote gets its previous bytes back (or is removed, with the block Lunet created for it once
/// empty); a key the user changed since is left alone. Restored keys leave the journal and their
/// intents are dropped. Refuses while Steam runs.
pub fn restore(
    paths: &CompatPaths,
    app_ids: Option<&[u32]>,
    now_unix: u64,
    steam_running: &dyn Fn() -> bool,
    writer: &dyn ConfigWriter,
) -> Result<Vec<(u32, RestoreOutcome)>, CompatError> {
    if steam_running() {
        return Err(CompatError::SteamRunning);
    }
    let mut journal = load_journal(paths)?;
    let picked: Vec<JournalEntry> = journal
        .iter()
        .filter(|j| app_ids.is_none_or(|ids| ids.contains(&j.app_id)))
        .cloned()
        .collect();
    if picked.is_empty() {
        return Ok(Vec::new());
    }
    let original = fs::read(&paths.config)?;
    let mut text = original.clone();
    let mut outcomes = Vec::new();
    // Undo in reverse order of writing so each previous span lines up again.
    for j in picked.iter().rev() {
        let nodes = validate(&text)?;
        let found = site(&nodes, j.app_id)?;
        let entry = found
            .entry
            .filter(|e| entry_value(e).as_ref() == Some(&j.written));
        let Some(entry) = entry else {
            outcomes.push((j.app_id, RestoreOutcome::UserChanged));
            continue;
        };
        let (s, e, _) = node_span(&text, entry);
        let mut edited = splice(&text, s, e, j.previous.as_deref().unwrap_or_default());
        if j.created_block {
            let after = validate(&edited)?;
            let now_site = site(&after, j.app_id)?;
            if let Some(mapping) = now_site.mapping
                && map_of(mapping).is_some_and(|(c, _)| c.is_empty())
            {
                let (s, e, _) = node_span(&edited, mapping);
                edited = splice(&edited, s, e, b"");
            }
        }
        text = edited;
        let outcome = if j.previous.is_some() {
            RestoreOutcome::Restored
        } else {
            RestoreOutcome::Removed
        };
        outcomes.push((j.app_id, outcome));
    }
    outcomes.reverse();
    let wrote = text != original;
    if wrote {
        if steam_running() {
            return Err(CompatError::SteamRunning);
        }
        write_checked(paths, now_unix, &original, &text, writer, |b| {
            validate(b).map(|_| ())
        })?;
    }
    journal.retain(|j| !picked.iter().any(|p| p.app_id == j.app_id));
    if let Err(e) = save_journal(paths, &journal) {
        if wrote {
            let _ = writer.write_atomic(&paths.config, &original);
        }
        return Err(e);
    }
    let intents = load_intents(paths)?;
    let left: Vec<CompatIntent> = intents
        .iter()
        .filter(|i| !picked.iter().any(|p| p.app_id == i.app_id))
        .cloned()
        .collect();
    if left.len() != intents.len() {
        save_intents(paths, &left)?;
    }
    Ok(outcomes)
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    // Fake config.vdf files (4-space indents become tabs, like Steam's). No account data.
    const WITH_MAPPING: &str = r#""InstallConfigStore"
{
    "Software"
    {
        "Valve"
        {
            "Steam"
            {
                "AutoUpdateWindowEnabled"		"0"
                "CompatToolMapping"
                {
                    "0"
                    {
                        "name"		"proton_experimental"
                        "config"		""
                        "priority"		"75"
                    }
                    "413150"
                    {
                        "name"		"proton_9"
                        "config"		""
                        "priority"		"250"
                    }
                }
                "ShaderCacheManager"
                {
                    "HasCurrentBucket"		"1"
                }
            }
        }
    }
    "Music"
    {
        "CrawlSteamInstallFolders"		"1"
    }
}
"#;

    const NO_MAPPING: &str = r#""InstallConfigStore"
{
    "Software"
    {
        "Valve"
        {
            "Steam"
            {
                "AutoUpdateWindowEnabled"		"0"
                "ShaderCacheManager"
                {
                    "HasCurrentBucket"		"1"
                }
            }
        }
    }
}
"#;

    // Lower-case "valve"/"steam", a comment, escaped quotes and backslashes; used with CRLF.
    const ODD_FORMAT: &str = r#"// written by a test
"InstallConfigStore"
{
    "Software"
    {
        "valve"
        {
            "steam"
            {
                "Label"		"say \"hi\" C:\\games\\"
                "CompatToolMapping"
                {
                    "0"
                    {
                        "name"		"proton_experimental"
                        "config"		""
                        "priority"		"75"
                    }
                }
            }
        }
    }
}
"#;

    fn tabs(s: &str) -> String {
        s.lines()
            .map(|l| {
                let rest = l.trim_start_matches("    ");
                format!("{}{rest}\n", "\t".repeat((l.len() - rest.len()) / 4))
            })
            .collect()
    }

    fn crlf(s: &str) -> String {
        s.replace('\n', "\r\n")
    }

    struct Fixture {
        root: PathBuf,
        paths: CompatPaths,
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.root);
        }
    }

    fn fixture(name: &str, config: &str) -> Fixture {
        let root = std::env::temp_dir().join(format!(
            "lunet-compat-mapping-{name}-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&root);
        let steam = root.join("steam");
        fs::create_dir_all(steam.join("config")).expect("config dir");
        fs::write(steam.join("config").join("config.vdf"), config).expect("config");
        let paths = CompatPaths::new(&steam, &root.join("state"));
        Fixture { root, paths }
    }

    fn read(f: &Fixture) -> Vec<u8> {
        fs::read(&f.paths.config).expect("read config")
    }

    fn apply(f: &Fixture, now: u64) -> Result<Vec<(u32, ApplyOutcome)>, CompatError> {
        apply_intents(&f.paths, now, &|| false, &FsWriter)
    }

    fn undo(f: &Fixture, ids: Option<&[u32]>, now: u64) -> Vec<(u32, RestoreOutcome)> {
        restore(&f.paths, ids, now, &|| false, &FsWriter).expect("restore")
    }

    fn want(f: &Fixture, app: u32) {
        record_intent(&f.paths, &CompatIntent::lunet_wine(app)).expect("intent");
    }

    fn value_of(b: &[u8], app: u32) -> Option<MappingValue> {
        let nodes = validate(b).expect("valid");
        site(&nodes, app).expect("site").entry.and_then(entry_value)
    }

    fn value(name: &str, priority: &str) -> MappingValue {
        MappingValue {
            name: name.to_owned(),
            config: String::new(),
            priority: priority.to_owned(),
        }
    }

    fn pos(h: &[u8], needle: &str) -> usize {
        h.windows(needle.len())
            .position(|w| w == needle.as_bytes())
            .unwrap_or_else(|| panic!("{needle} missing"))
    }

    /// `after` is `before` with bytes inserted at one place and nothing else changed.
    fn pure_insertion(before: &[u8], after: &[u8]) -> bool {
        let p = before.iter().zip(after).take_while(|(a, b)| a == b).count();
        let max = before.len().min(after.len()) - p;
        let s = before
            .iter()
            .rev()
            .zip(after.iter().rev())
            .take(max)
            .take_while(|(a, b)| a == b)
            .count();
        after.len() > before.len() && p + s == before.len()
    }

    fn journal_bytes(f: &Fixture) -> Option<Vec<u8>> {
        fs::read(f.paths.state_dir.join(JOURNAL_FILE)).ok()
    }

    fn game_choice(app_id: u32) -> CompatIntent {
        CompatIntent {
            app_id,
            tool: "proton-lunet-arm64".to_owned(),
            priority: DEFAULT_PRIORITY,
        }
    }

    #[test]
    fn compact_game_mappings_restore_without_leaving_whitespace() {
        let original = r#""InstallConfigStore" { "Software" { "Valve" { "Steam" {
        "CompatToolMapping" { "0" { "name" "global" } "570" { "name" "other" "config" "" "priority" "250" } }
    } } } }"#;
        let f = fixture("compact-game", original);
        let select = |id, replace| {
            apply_game(&f.paths, &game_choice(id), replace, 1, &|| false, &FsWriter).unwrap()
        };
        assert_eq!(select(1384160, false), ApplyOutcome::Written);
        let after_first = read(&f);
        assert_eq!(select(570, true), ApplyOutcome::Written);
        undo(&f, Some(&[570]), 2);
        assert_eq!(read(&f), after_first);
        undo(&f, Some(&[1384160]), 3);
        assert_eq!(read(&f), original.as_bytes());

        // Creating the mapping block itself in a compact parent has the same constraint.
        let empty = r#""InstallConfigStore"{"Software"{"Valve"{"Steam"{}}}}"#;
        fs::write(&f.paths.config, empty).unwrap();
        assert_eq!(select(1384160, false), ApplyOutcome::Written);
        undo(&f, Some(&[1384160]), 4);
        assert_eq!(read(&f), empty.as_bytes());
    }

    #[test]
    fn automatic_game_selection_only_edits_this_game_and_restores_exactly() {
        let original = crlf(&tabs(ODD_FORMAT));
        let f = fixture("auto-game", &original);
        let choice = game_choice(1384160);
        let state = || game_mappings(&f.paths, choice.app_id, [&choice.tool]).unwrap()[0];
        let select = || apply_game(&f.paths, &choice, false, 1, &|| false, &FsWriter).unwrap();
        want(&f, 0);
        want(&f, 620);
        let pending = fs::read(f.paths.intents()).unwrap();
        assert_eq!(state(), GameMapping::Missing);
        assert_eq!(select(), ApplyOutcome::Written);
        let after = read(&f);
        assert!(pure_insertion(original.as_bytes(), &after));
        assert_eq!(value_of(&after, choice.app_id), Some(choice.value()));
        assert_eq!(state(), GameMapping::Managed);
        assert_eq!(select(), ApplyOutcome::AlreadyApplied);
        assert_eq!(backups(&f.paths).unwrap().len(), 1);
        assert_eq!(fs::read(f.paths.intents()).unwrap(), pending);
        assert_eq!(
            undo(&f, Some(&[choice.app_id]), 2),
            vec![(choice.app_id, RestoreOutcome::Removed)]
        );
        assert_eq!(state(), GameMapping::Missing);
        assert_eq!(read(&f), original.as_bytes());
        assert_eq!(fs::read(f.paths.intents()).unwrap(), pending);
    }

    #[test]
    fn game_replacement_requires_confirmation_and_uses_latest_steam_choice_for_undo() {
        let original = tabs(WITH_MAPPING);
        let f = fixture("replace-game", &original);
        let choice = game_choice(413150);
        let state = || game_mappings(&f.paths, choice.app_id, [&choice.tool]).unwrap()[0];
        let select =
            |replace| apply_game(&f.paths, &choice, replace, 1, &|| false, &FsWriter).unwrap();
        assert_eq!(state(), GameMapping::Other);
        assert_eq!(select(false), ApplyOutcome::UserChanged);
        assert!(backups(&f.paths).unwrap().is_empty());
        assert_eq!(read(&f), original.as_bytes());
        assert_eq!(select(true), ApplyOutcome::Written);
        // Steam changes this game's tool after Lunet initially enabled it.
        let external = original.replace("proton_9", "proton_10");
        fs::write(&f.paths.config, &external).unwrap();
        assert_eq!(state(), GameMapping::Changed);
        assert_eq!(select(false), ApplyOutcome::UserChanged);
        assert_eq!(read(&f), external.as_bytes());
        assert_eq!(select(true), ApplyOutcome::Written);
        assert_eq!(state(), GameMapping::Managed);
        undo(&f, Some(&[choice.app_id]), 2);
        assert_eq!(read(&f), external.as_bytes());
        assert!(load_intents(&f.paths).unwrap().is_empty());
        assert_eq!(select(true), ApplyOutcome::Written);
        fs::write(&f.paths.config, tabs(NO_MAPPING)).unwrap();
        assert_eq!(state(), GameMapping::Changed);
        assert_eq!(select(false), ApplyOutcome::UserChanged);
        assert_eq!(read(&f), tabs(NO_MAPPING).as_bytes());
    }

    #[test]
    fn same_tool_keeps_steam_options_and_never_claims_an_external_selection() {
        let f = fixture("steam-options", &tabs(WITH_MAPPING));
        let choice = game_choice(413150);
        let state = || game_mappings(&f.paths, choice.app_id, [&choice.tool]).unwrap()[0];
        let select =
            |replace| apply_game(&f.paths, &choice, replace, 1, &|| false, &FsWriter).unwrap();
        assert_eq!(select(true), ApplyOutcome::Written);
        let external = String::from_utf8(read(&f))
            .unwrap()
            .replace("\"250\"", "\"300\"")
            .replace("\"config\"\t\t\"\"", "\"config\"\t\t\"custom\"");
        fs::write(&f.paths.config, &external).unwrap();
        assert_eq!(state(), GameMapping::Changed);
        assert_eq!(select(false), ApplyOutcome::UserChanged);
        assert_eq!(select(true), ApplyOutcome::AlreadyApplied);
        assert_eq!(state(), GameMapping::Selected);
        assert_eq!(select(false), ApplyOutcome::AlreadyApplied);
        assert!(undo(&f, None, 2).is_empty());
        assert_eq!(read(&f), external.as_bytes());
    }

    #[test]
    fn managed_switch_requires_matching_journal_and_no_conflicting_intent() {
        let original = tabs(WITH_MAPPING);
        let f = fixture("managed-only", &original);
        let choice = game_choice(413150);
        let setup = CompatIntent {
            tool: "setup".into(),
            ..choice.clone()
        };
        let switch = |from| {
            apply_game_with_policy(
                &f.paths,
                &choice,
                GameReplacement::ManagedFrom(from),
                2,
                &|| false,
                &FsWriter,
            )
            .unwrap()
        };
        // This Steam-owned tool happens to have the requested source name.
        assert_eq!(switch("proton_9"), ApplyOutcome::UserChanged);
        assert_eq!(read(&f), original.as_bytes());
        apply_game(&f.paths, &setup, true, 1, &|| false, &FsWriter).unwrap();
        assert_eq!(switch("unrelated"), ApplyOutcome::UserChanged);
        want(&f, choice.app_id);
        assert_eq!(switch("setup"), ApplyOutcome::UserChanged);
        assert_eq!(load_intents(&f.paths).unwrap().len(), 1);
        forget_intent(&f.paths, choice.app_id).unwrap();
        assert_eq!(switch("setup"), ApplyOutcome::Written);
        assert_eq!(effective_tool(&f.paths, choice.app_id).unwrap(), Some(choice.tool.clone()));
        undo(&f, Some(&[choice.app_id]), 3);
        assert_eq!(read(&f), original.as_bytes());
    }

    #[test]
    fn switching_managed_tools_keeps_original_undo_and_drops_only_old_game_intent() {
        let original = tabs(WITH_MAPPING);
        let f = fixture("managed-switch", &original);
        let choice = game_choice(413150);
        let select =
            |replace| apply_game(&f.paths, &choice, replace, 1, &|| false, &FsWriter).unwrap();
        want(&f, choice.app_id);
        want(&f, 620);
        apply(&f, 1).unwrap();
        assert_eq!(select(false), ApplyOutcome::UserChanged);
        assert_eq!(select(true), ApplyOutcome::Written);
        assert_eq!(apply(&f, 2).unwrap(), [(620, ApplyOutcome::AlreadyApplied)]);
        assert_eq!(value_of(&read(&f), choice.app_id), Some(choice.value()));
        undo(&f, Some(&[choice.app_id]), 3);
        assert_eq!(
            value_of(&read(&f), choice.app_id),
            Some(value("proton_9", "250"))
        );
        undo(&f, None, 4);
        assert_eq!(read(&f), original.as_bytes());
    }

    #[test]
    fn game_rejects_invalid_choices_and_failures_queue_nothing() {
        let original = tabs(NO_MAPPING);
        let f = fixture("bad-game", &original);
        let choice = game_choice(1384160);
        for bad in [
            game_choice(0),
            CompatIntent {
                tool: "bad/tool".into(),
                ..choice.clone()
            },
        ] {
            assert!(matches!(
                game_mappings(&f.paths, bad.app_id, [&bad.tool]),
                Err(CompatError::InvalidIntent)
            ));
            assert!(matches!(
                apply_game(&f.paths, &bad, true, 1, &|| false, &FsWriter),
                Err(CompatError::InvalidIntent)
            ));
        }
        let called = Cell::new(false);
        assert!(matches!(
            apply_game(
                &f.paths,
                &choice,
                false,
                1,
                &|| called.replace(true),
                &FsWriter
            ),
            Err(CompatError::SteamRunning)
        ));
        assert!(matches!(
            apply_game(&f.paths, &choice, false, 1, &|| false, &BrokenWriter),
            Err(CompatError::Io(_))
        ));
        assert_eq!(read(&f), original.as_bytes());
        assert!(journal_bytes(&f).is_none());
        assert!(load_intents(&f.paths).unwrap().is_empty());
    }

    #[test]
    fn game_selection_does_not_overwrite_ambiguous_or_concurrently_edited_config() {
        let ambiguous =
            tabs(WITH_MAPPING).replace("\"proton_9\"", "\"proton_9\" \"Name\" \"other\"");
        let f = fixture("conflict-game", &ambiguous);
        let choice = game_choice(413150);
        let select =
            |running: &dyn Fn() -> bool| apply_game(&f.paths, &choice, true, 1, running, &FsWriter);
        assert!(matches!(select(&|| false), Err(CompatError::Structure(_))));
        assert_eq!(read(&f), ambiguous.as_bytes());

        fs::write(&f.paths.config, tabs(NO_MAPPING)).unwrap();
        let external = tabs(WITH_MAPPING);
        let called = Cell::new(false);
        let running = || {
            if called.replace(true) {
                fs::write(&f.paths.config, &external).unwrap();
            }
            false
        };
        assert!(matches!(select(&running), Err(CompatError::Verify)));
        assert_eq!(read(&f), external.as_bytes());
        assert!(journal_bytes(&f).is_none());
        assert!(load_intents(&f.paths).unwrap().is_empty());
    }

    #[test]
    fn apply_creates_the_mapping_block_and_restore_removes_it() {
        let before = tabs(NO_MAPPING);
        let f = fixture("create", &before);
        want(&f, 620);
        assert_eq!(
            apply(&f, 100).expect("apply"),
            vec![(620, ApplyOutcome::Written)]
        );
        let after = read(&f);
        assert!(pure_insertion(before.as_bytes(), &after));
        assert_eq!(value_of(&after, 620), Some(value("lunet-wine", "250")));
        assert!(Vdf::parse(std::str::from_utf8(&after).expect("utf8")).is_ok());
        assert!(
            String::from_utf8_lossy(&after).contains(
                "\t\t\t\t\"CompatToolMapping\"\n\t\t\t\t{\n\t\t\t\t\t\"620\"\n\t\t\t\t\t{\n\t\t\t\t\t\t\"name\"\t\t\"lunet-wine\"\n"
            ),
            "{}",
            String::from_utf8_lossy(&after)
        );
        assert_eq!(backups(&f.paths).expect("backups").len(), 1);
        assert_eq!(undo(&f, None, 101), vec![(620, RestoreOutcome::Removed)]);
        assert_eq!(read(&f), before.as_bytes());
        assert!(journal_bytes(&f).is_none());
        assert!(load_intents(&f.paths).expect("intents").is_empty());
    }

    #[test]
    fn apply_updates_an_existing_entry_and_keeps_every_other_byte() {
        let before = tabs(WITH_MAPPING);
        let f = fixture("update", &before);
        want(&f, 413150);
        assert_eq!(
            apply(&f, 100).expect("apply"),
            vec![(413150, ApplyOutcome::Written)]
        );
        let after = read(&f);
        let b = before.as_bytes();
        let head = pos(b, "\t\t\t\t\t\"413150\"");
        let tail = pos(b, "\t\t\t\t}\n\t\t\t\t\"ShaderCacheManager\"");
        assert_eq!(&after[..head], &b[..head]);
        assert!(after.ends_with(&b[tail..]));
        assert_eq!(value_of(&after, 413150), Some(value("lunet-wine", "250")));
        assert_eq!(
            value_of(&after, 0),
            Some(value("proton_experimental", "75"))
        );
        assert_eq!(
            undo(&f, None, 101),
            vec![(413150, RestoreOutcome::Restored)]
        );
        assert_eq!(read(&f), b);
    }

    #[test]
    fn apply_inserts_into_an_existing_block() {
        let before = tabs(WITH_MAPPING);
        let f = fixture("insert", &before);
        want(&f, 620);
        apply(&f, 100).expect("apply");
        let after = read(&f);
        assert!(pure_insertion(before.as_bytes(), &after));
        assert_eq!(value_of(&after, 620), Some(value("lunet-wine", "250")));
        assert_eq!(value_of(&after, 413150), Some(value("proton_9", "250")));
    }

    #[test]
    fn steam_running_refuses_without_touching_anything() {
        let before = tabs(WITH_MAPPING);
        let f = fixture("running", &before);
        want(&f, 620);
        let asked = Cell::new(0);
        let running = || {
            asked.set(asked.get() + 1);
            true
        };
        let err = apply_intents(&f.paths, 100, &running, &FsWriter).expect_err("running");
        assert!(matches!(err, CompatError::SteamRunning));
        assert_eq!(asked.get(), 1);
        assert_eq!(read(&f), before.as_bytes());
        assert!(backups(&f.paths).expect("backups").is_empty());
        assert_eq!(load_intents(&f.paths).expect("intents").len(), 1);
        let err = restore(&f.paths, None, 100, &running, &FsWriter).expect_err("running");
        assert!(matches!(err, CompatError::SteamRunning));
        // Running only by the time of the write: still refused, nothing written.
        let calls = Cell::new(0);
        let late = || {
            calls.set(calls.get() + 1);
            calls.get() > 1
        };
        let err = apply_intents(&f.paths, 100, &late, &FsWriter).expect_err("late");
        assert!(matches!(err, CompatError::SteamRunning));
        assert_eq!(read(&f), before.as_bytes());
    }

    #[test]
    fn parse_or_structure_failures_write_nothing() {
        for (name, body) in [
            ("unterminated", "\"InstallConfigStore\"\n{\n\t\"Software\"\n\t{\n".to_owned()),
            ("open-string", "\"InstallConfigStore\"\n{\n\t\"Software\n}\n".to_owned()),
            ("no-steam", "\"InstallConfigStore\"\n{\n\t\"Software\"\n\t{\n\t}\n}\n".to_owned()),
            (
                "dup-mapping",
                tabs(WITH_MAPPING).replace(
                    "\t\t\t\t\"ShaderCacheManager\"",
                    "\t\t\t\t\"compattoolmapping\"\n\t\t\t\t{\n\t\t\t\t}\n\t\t\t\t\"ShaderCacheManager\"",
                ),
            ),
        ] {
            let f = fixture(name, &body);
            want(&f, 620);
            let err = apply(&f, 100).expect_err(name);
            assert!(
                matches!(err, CompatError::Parse | CompatError::Structure(_)),
                "{name}: {err}"
            );
            assert_eq!(read(&f), body.as_bytes(), "{name}");
            assert!(backups(&f.paths).expect("backups").is_empty(), "{name}");
            assert!(journal_bytes(&f).is_none(), "{name}");
        }
    }

    struct BrokenWriter;

    impl ConfigWriter for BrokenWriter {
        fn write_atomic(&self, path: &Path, bytes: &[u8]) -> io::Result<()> {
            // Half of the temp file lands, then the disk "fills"; no rename.
            fs::write(tmp_path(path), &bytes[..bytes.len() / 2])?;
            Err(io::Error::other("disk full"))
        }
    }

    struct CorruptingWriter(Cell<u32>);

    impl ConfigWriter for CorruptingWriter {
        fn write_atomic(&self, path: &Path, bytes: &[u8]) -> io::Result<()> {
            self.0.set(self.0.get() + 1);
            if self.0.get() == 1 {
                FsWriter.write_atomic(path, &bytes[..bytes.len() - 3])
            } else {
                FsWriter.write_atomic(path, bytes)
            }
        }
    }

    #[test]
    fn failed_or_bad_writes_leave_the_original() {
        let before = tabs(WITH_MAPPING);
        let f = fixture("broken", &before);
        want(&f, 620);
        let err = apply_intents(&f.paths, 100, &|| false, &BrokenWriter).expect_err("broken");
        assert!(matches!(err, CompatError::Io(_)));
        assert_eq!(read(&f), before.as_bytes());
        assert!(journal_bytes(&f).is_none());
        // A write that lands but reads back wrong is undone.
        let err = apply_intents(&f.paths, 101, &|| false, &CorruptingWriter(Cell::new(0)))
            .expect_err("corrupt");
        assert!(matches!(err, CompatError::Verify));
        assert_eq!(read(&f), before.as_bytes());
        assert!(journal_bytes(&f).is_none());
        // FsWriter cleans its temp file when the rename target cannot be written.
        let missing = f.root.join("nope").join("config.vdf");
        assert!(FsWriter.write_atomic(&missing, b"x").is_err());
        assert!(!tmp_path(&missing).exists());
    }

    #[test]
    fn restore_skips_keys_the_user_changed() {
        let before = tabs(WITH_MAPPING);
        let f = fixture("user", &before);
        want(&f, 413150);
        want(&f, 620);
        apply(&f, 100).expect("apply");
        // The user picks another tool for 620 in Steam.
        let text = String::from_utf8(read(&f)).expect("utf8");
        let at = text.find("\"620\"").expect("620");
        let edited = format!(
            "{}{}",
            &text[..at],
            text[at..].replacen("lunet-wine", "proton_9", 1)
        );
        fs::write(&f.paths.config, &edited).expect("edit");
        assert_eq!(
            undo(&f, None, 101),
            vec![
                (413150, RestoreOutcome::Restored),
                (620, RestoreOutcome::UserChanged)
            ]
        );
        let after = read(&f);
        assert_eq!(value_of(&after, 413150), Some(value("proton_9", "250")));
        assert_eq!(value_of(&after, 620), Some(value("proton_9", "250")));
        assert!(journal_bytes(&f).is_none());
    }

    #[test]
    fn restore_one_key_keeps_the_other() {
        let before = tabs(WITH_MAPPING);
        let f = fixture("one", &before);
        want(&f, 413150);
        want(&f, 620);
        apply(&f, 100).expect("apply");
        assert_eq!(
            undo(&f, Some(&[620]), 101),
            vec![(620, RestoreOutcome::Removed)]
        );
        let after = read(&f);
        assert_eq!(value_of(&after, 620), None);
        assert_eq!(value_of(&after, 413150), Some(value("lunet-wine", "250")));
        assert_eq!(
            load_intents(&f.paths).expect("intents"),
            vec![CompatIntent::lunet_wine(413150)]
        );
        assert_eq!(
            undo(&f, None, 102),
            vec![(413150, RestoreOutcome::Restored)]
        );
        assert_eq!(read(&f), before.as_bytes());
    }

    #[test]
    fn apply_is_idempotent() {
        let before = tabs(WITH_MAPPING);
        let f = fixture("idem", &before);
        want(&f, 413150);
        want(&f, 620);
        apply(&f, 100).expect("first");
        let config = read(&f);
        let journal = journal_bytes(&f).expect("journal");
        for now in [101, 102, 103] {
            want(&f, 620);
            assert_eq!(
                apply(&f, now).expect("again"),
                vec![
                    (413150, ApplyOutcome::AlreadyApplied),
                    (620, ApplyOutcome::AlreadyApplied)
                ]
            );
        }
        assert_eq!(read(&f), config);
        assert_eq!(journal_bytes(&f).expect("journal"), journal);
        assert_eq!(backups(&f.paths).expect("backups").len(), 1);
        // The journal still holds the true previous value, so restore is exact.
        undo(&f, None, 104);
        assert_eq!(read(&f), before.as_bytes());
    }

    #[test]
    fn a_user_change_after_apply_supersedes_the_intent() {
        let before = tabs(NO_MAPPING);
        let f = fixture("supersede", &before);
        want(&f, 620);
        apply(&f, 100).expect("apply");
        let edited =
            String::from_utf8(read(&f))
                .expect("utf8")
                .replacen("lunet-wine", "proton_9", 1);
        fs::write(&f.paths.config, &edited).expect("edit");
        assert_eq!(
            apply(&f, 101).expect("apply"),
            vec![(620, ApplyOutcome::UserChanged)]
        );
        assert_eq!(read(&f), edited.as_bytes());
        assert!(load_intents(&f.paths).expect("intents").is_empty());
        assert!(journal_bytes(&f).is_none());
        assert!(undo(&f, None, 102).is_empty());
    }

    #[test]
    fn crlf_comments_case_and_escapes_survive() {
        let before = crlf(&tabs(ODD_FORMAT));
        let f = fixture("crlf", &before);
        want(&f, 620);
        want(&f, 0);
        assert_eq!(
            apply(&f, 100).expect("apply"),
            vec![(620, ApplyOutcome::Written), (0, ApplyOutcome::Written)]
        );
        let after = read(&f);
        let lf = after.iter().filter(|&&c| c == b'\n').count();
        let crlf_count = after.windows(2).filter(|w| *w == b"\r\n").count();
        assert_eq!(lf, crlf_count, "a bare LF slipped in");
        assert_eq!(value_of(&after, 620), Some(value("lunet-wine", "250")));
        assert_eq!(value_of(&after, 0), Some(value("lunet-wine", "250")));
        let text = String::from_utf8_lossy(&after);
        assert!(text.starts_with("// written by a test\r\n"));
        assert!(text.contains("\"Label\"\t\t\"say \\\"hi\\\" C:\\\\games\\\\\"\r\n"));
        undo(&f, None, 101);
        assert_eq!(read(&f), before.as_bytes());
    }

    #[test]
    fn backups_are_capped() {
        let before = tabs(NO_MAPPING);
        let f = fixture("cap", &before);
        for now in 0..5u64 {
            want(&f, 620);
            apply(&f, 1_000 + now * 2).expect("apply");
            undo(&f, None, 1_001 + now * 2);
        }
        let kept = backups(&f.paths).expect("backups");
        assert_eq!(kept.len(), BACKUPS_KEPT);
        assert!(
            kept[2]
                .to_string_lossy()
                .ends_with("config.vdf.lunet-1009.bak")
        );
        assert_eq!(read(&f), before.as_bytes());
    }

    #[test]
    fn intents_round_trip_and_reject_bad_tools() {
        let f = fixture("intents", &tabs(NO_MAPPING));
        want(&f, 620);
        record_intent(
            &f.paths,
            &CompatIntent {
                app_id: 620,
                tool: LUNET_TOOL.to_owned(),
                priority: 300,
            },
        )
        .expect("replace");
        want(&f, 0);
        assert_eq!(
            load_intents(&f.paths).expect("load"),
            vec![
                CompatIntent {
                    app_id: 620,
                    tool: LUNET_TOOL.to_owned(),
                    priority: 300
                },
                CompatIntent::lunet_wine(0)
            ]
        );
        for tool in ["", "a b", "a\tb", "x\"y", "../x/y"] {
            let bad = CompatIntent {
                app_id: 1,
                tool: tool.to_owned(),
                priority: 1,
            };
            assert!(matches!(
                record_intent(&f.paths, &bad),
                Err(CompatError::InvalidIntent)
            ));
        }
        forget_intent(&f.paths, 620).expect("forget");
        forget_intent(&f.paths, 0).expect("forget");
        assert!(!f.paths.state_dir.join(INTENTS_FILE).exists());
    }

    #[test]
    fn steam_pid_check_needs_a_live_steam_process() {
        let f = fixture("pid", &tabs(NO_MAPPING));
        let proc_root = f.root.join("proc");
        fs::create_dir_all(proc_root.join("4242")).expect("proc");
        fs::write(
            proc_root.join("4242").join("cmdline"),
            b"/opt/steam/steamrtarm64/steam\0-no-cef-sandbox\0",
        )
        .expect("cmdline");
        fs::create_dir_all(proc_root.join("77")).expect("proc");
        fs::write(proc_root.join("77").join("cmdline"), b"bash\0").expect("cmdline");
        let pid = f.root.join("steam.pid");
        assert!(!steam_pid_running(&pid, &proc_root));
        for (body, running) in [
            ("4242\n", true),
            ("77\n", false),
            ("999\n", false),
            ("0\n", false),
            ("garbage", false),
        ] {
            fs::write(&pid, body).expect("pid");
            assert_eq!(steam_pid_running(&pid, &proc_root), running, "{body:?}");
        }
    }
}
