//! `ProductName` / `FileDescription` of a Windows executable's `VERSIONINFO` resource, for the
//! title of a locally imported game ([`crate::title_library`]). Pure Rust, no dependency: a
//! minimal reader of the PE resource tree written from the public PE/COFF and `VS_VERSIONINFO`
//! layouts (no third-party code).
//!
//! Every offset read from the file is bounds-checked; the file is never read whole (headers, the
//! three resource directory levels and the version block are read with small seeks), the version
//! block is capped at [`MAX_VERSION_BLOCK`] and the tree walk has a fixed depth, so a damaged or
//! hostile file yields `None`, never a panic, a hang or a large allocation.
//!
//! Title rule ([`title_of`], [`display_name`]): `ProductName`, else `FileDescription`, each only
//! when [`display_name`] accepts it; the caller then falls back to its old rule (folder name).

use std::fs;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

/// Largest `VS_VERSIONINFO` block read (real ones are 1-4 KiB).
pub const MAX_VERSION_BLOCK: usize = 64 * 1024;
/// Most section headers accepted (the PE limit is 96).
const MAX_SECTIONS: u16 = 96;
/// Most entries looked at per resource directory.
const MAX_DIR_ENTRIES: u32 = 256;
/// Longest title kept, in characters.
const MAX_TITLE_CHARS: usize = 128;
/// `RT_VERSION`.
const RT_VERSION: u32 = 16;

/// Strings a title or a game version may come from (first `StringTable` that has each, file order).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct VersionStrings {
    pub product_name: Option<String>,
    pub file_description: Option<String>,
    pub product_version: Option<String>,
    pub file_version: Option<String>,
}

impl VersionStrings {
    /// `ProductVersion`, or `FileVersion` when the product version is missing or blank.
    /// Never uses [`Self::product_name`].
    pub fn product_or_file_version(&self) -> Option<&str> {
        [self.product_version.as_deref(), self.file_version.as_deref()]
            .into_iter()
            .find_map(|value| value.map(str::trim).filter(|value| !value.is_empty()))
    }
}

/// Random access to the image bytes.
pub trait ReadAt {
    /// Exactly `len` bytes at `offset`, or `None` when out of range or unreadable.
    fn read_at(&mut self, offset: u64, len: usize) -> Option<Vec<u8>>;
}

impl ReadAt for &[u8] {
    fn read_at(&mut self, offset: u64, len: usize) -> Option<Vec<u8>> {
        let start = usize::try_from(offset).ok()?;
        self.get(start..start.checked_add(len)?).map(<[u8]>::to_vec)
    }
}

impl ReadAt for fs::File {
    fn read_at(&mut self, offset: u64, len: usize) -> Option<Vec<u8>> {
        let size = self.metadata().ok()?.len();
        if offset.checked_add(len as u64)? > size {
            return None;
        }
        self.seek(SeekFrom::Start(offset)).ok()?;
        let mut buf = vec![0; len];
        self.read_exact(&mut buf).ok()?;
        Some(buf)
    }
}

fn u16_at(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(b.get(at..at.checked_add(2)?)?.try_into().ok()?))
}

fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(at..at.checked_add(4)?)?.try_into().ok()?))
}

struct Section {
    va: u32,
    raw_size: u32,
    raw_ptr: u32,
}

/// File offset of `len` bytes at `rva`, when they lie inside one section's raw data.
fn rva_to_offset(sections: &[Section], rva: u32, len: u32) -> Option<u64> {
    sections.iter().find_map(|s| {
        let delta = rva.checked_sub(s.va)?;
        (delta.checked_add(len)? <= s.raw_size).then(|| u64::from(s.raw_ptr) + u64::from(delta))
    })
}

/// The leaf data entry of `RT_VERSION` (first name, first language): `(rva, size)`.
fn version_leaf<R: ReadAt>(src: &mut R, rsrc: u64, rsrc_size: u32) -> Option<(u32, u32)> {
    let mut dir = 0u32;
    for level in 0..3 {
        let header = src.read_at(rsrc + u64::from(dir), 16)?;
        let count = u32::from(u16_at(&header, 12)?) + u32::from(u16_at(&header, 14)?);
        let count = count.min(MAX_DIR_ENTRIES);
        let entries = src.read_at(rsrc + u64::from(dir) + 16, (count * 8) as usize)?;
        let pick = (0..count as usize).map(|i| i * 8).find(|&at| {
            let name = u32_at(&entries, at).unwrap_or(u32::MAX);
            // Level 0: the RT_VERSION id. Below: the first entry (one version resource per file).
            level != 0 || name == RT_VERSION
        })?;
        let target = u32_at(&entries, pick + 4)?;
        let is_dir = target & 0x8000_0000 != 0;
        let offset = target & 0x7fff_ffff;
        if offset >= rsrc_size {
            return None;
        }
        match (level, is_dir) {
            (0 | 1, true) => dir = offset,
            (2, false) => {
                let leaf = src.read_at(rsrc + u64::from(offset), 8)?;
                return Some((u32_at(&leaf, 0)?, u32_at(&leaf, 4)?));
            }
            _ => return None,
        }
    }
    None
}

/// The raw `VS_VERSIONINFO` block of a PE image, when it has one.
pub fn version_block<R: ReadAt>(src: &mut R) -> Option<Vec<u8>> {
    let dos = src.read_at(0, 0x40)?;
    if dos.get(..2)? != b"MZ" {
        return None;
    }
    let pe = u64::from(u32_at(&dos, 0x3c)?);
    let coff = src.read_at(pe, 24)?;
    if coff.get(..4)? != b"PE\0\0" {
        return None;
    }
    let sections = u16_at(&coff, 6)?;
    let opt_size = u16_at(&coff, 20)?;
    if sections == 0 || sections > MAX_SECTIONS {
        return None;
    }
    let opt = src.read_at(pe + 24, usize::from(opt_size))?;
    let (count_at, dirs_at) = match u16_at(&opt, 0)? {
        0x10b => (92, 96),
        0x20b => (108, 112),
        _ => return None,
    };
    if u32_at(&opt, count_at)? <= 2 {
        return None;
    }
    let rsrc_rva = u32_at(&opt, dirs_at + 16)?;
    let rsrc_size = u32_at(&opt, dirs_at + 20)?;
    if rsrc_rva == 0 || rsrc_size < 16 {
        return None;
    }
    let table = src.read_at(pe + 24 + u64::from(opt_size), usize::from(sections) * 40)?;
    let (headers, _) = table.as_chunks::<40>();
    let sections: Vec<Section> = headers
        .iter()
        .filter_map(|s| Some(Section { va: u32_at(s, 12)?, raw_size: u32_at(s, 16)?, raw_ptr: u32_at(s, 20)? }))
        .collect();
    let rsrc = rva_to_offset(&sections, rsrc_rva, rsrc_size)?;
    let (rva, size) = version_leaf(src, rsrc, rsrc_size)?;
    if size == 0 || size as usize > MAX_VERSION_BLOCK {
        return None;
    }
    src.read_at(rva_to_offset(&sections, rva, size)?, size as usize)
}

/// One `VS_VERSIONINFO`-style node: `wLength`, `wValueLength`, `wType`, `szKey`, value, children.
struct Node {
    key: String,
    value: std::ops::Range<usize>,
    children: std::ops::Range<usize>,
}

fn align4(at: usize) -> Option<usize> {
    at.checked_add(3).map(|a| a & !3)
}

/// The node starting at `at`, inside `parent_end`.
fn node(b: &[u8], at: usize, parent_end: usize) -> Option<Node> {
    let len = usize::from(u16_at(b, at)?);
    let value_len = usize::from(u16_at(b, at + 2)?);
    let text = u16_at(b, at + 4)? == 1;
    let end = at.checked_add(len)?;
    if len < 6 || end > parent_end || end > b.len() {
        return None;
    }
    let mut key = Vec::new();
    let mut p = at + 6;
    loop {
        let c = u16_at(b, p).filter(|_| p + 2 <= end)?;
        p += 2;
        if c == 0 {
            break;
        }
        key.push(c);
    }
    let value_start = align4(p)?.min(end);
    // A text value's wValueLength counts UTF-16 units, but some writers store bytes: clamp to the node.
    let value_bytes = if text { value_len.checked_mul(2)? } else { value_len };
    let value_end = value_start.checked_add(value_bytes)?.min(end);
    Some(Node {
        key: String::from_utf16_lossy(&key),
        value: value_start..value_end,
        children: align4(value_end)?.min(end)..end,
    })
}

/// The child nodes of `range` (stops at the first malformed or zero-length child).
fn children(b: &[u8], range: std::ops::Range<usize>) -> Vec<Node> {
    let mut out = Vec::new();
    let mut at = range.start;
    while at + 6 <= range.end && out.len() < MAX_DIR_ENTRIES as usize {
        let Some(child) = node(b, at, range.end) else { break };
        let next = align4(child.children.end);
        out.push(child);
        match next {
            Some(n) if n > at => at = n,
            _ => break,
        }
    }
    out
}

fn utf16_text(b: &[u8]) -> String {
    let (words, _) = b.as_chunks::<2>();
    let units = words.iter().copied().map(u16::from_le_bytes).take_while(|&c| c != 0);
    char::decode_utf16(units).map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER)).collect()
}

/// `ProductName` / `FileDescription` of a `VS_VERSIONINFO` block.
pub fn parse_version_block(block: &[u8]) -> Option<VersionStrings> {
    let root = node(block, 0, block.len())?;
    if root.key != "VS_VERSION_INFO" {
        return None;
    }
    let mut out = VersionStrings::default();
    for info in children(block, root.children).into_iter().filter(|n| n.key == "StringFileInfo") {
        for table in children(block, info.children) {
            for string in children(block, table.children) {
                let slot = match string.key.as_str() {
                    "ProductName" => &mut out.product_name,
                    "FileDescription" => &mut out.file_description,
                    "ProductVersion" => &mut out.product_version,
                    "FileVersion" => &mut out.file_version,
                    _ => continue,
                };
                let text = utf16_text(block.get(string.value).unwrap_or_default());
                if slot.is_none() && !text.trim().is_empty() {
                    *slot = Some(text);
                }
            }
        }
    }
    Some(out)
}

/// [`VersionStrings`] of the PE image at `path`; `None` on any I/O or format problem.
pub fn read_version_strings(path: &Path) -> Option<VersionStrings> {
    let mut file = fs::File::open(path).ok()?;
    parse_version_block(&version_block(&mut file)?)
}

/// Names that say nothing about the game: engine, template and helper defaults. Compared on
/// [`generic_key`] (lower-case letters and digits only, a trailing version number dropped).
const GENERIC: &[&str] = &[
    "app", "application", "bootstrapper", "client", "default", "directx", "electron", "exe", "game",
    "gamelauncher", "gamemaker", "gamemakerstudio", "gamemakerstudio2", "games", "godot", "godotengine",
    "installer", "launcher", "main", "microsoftwindowsoperatingsystem", "mygame", "myproduct", "myproject",
    "newunityproject", "nwjs", "product", "productname", "rpgmaker", "rpgmakermv", "rpgmakermz", "setup",
    "template", "ue4", "ue4game", "ue5", "ue5game", "unity", "unityengine", "unityplayer", "unrealengine",
    "win32", "win64", "windows", "x64", "x86",
];

/// Comparison key of a candidate title: a trailing version token (` 2021.3.5f1`, ` v1.2`, ` 4`)
/// dropped, then only lower-case ASCII letters and digits ("Unity 2021.3.5f1" -> "unity",
/// "Unreal Engine" -> "unrealengine"). Non-ASCII titles keep their letters out of the key.
fn generic_key(name: &str) -> String {
    let trimmed = match name.rsplit_once(' ') {
        Some((head, tail))
            if tail.trim_start_matches(['v', 'V']).starts_with(|c: char| c.is_ascii_digit())
                && tail.chars().all(|c| c.is_ascii_alphanumeric() || c == '.') =>
        {
            head
        }
        _ => name,
    };
    trimmed.chars().filter(char::is_ascii_alphanumeric).map(|c| c.to_ascii_lowercase()).collect()
}

/// A version string cleaned for use as a title, or `None` when it must not be used:
/// 1. control characters and `™ ® ©` are removed, runs of whitespace become one space, ends trimmed;
/// 2. refused when empty, longer than 128 characters or without any letter or digit;
/// 3. refused when it is only a generic engine / template / helper name ([`GENERIC`], compared
///    without case, punctuation, spaces or a trailing version: "Unity", "UnityPlayer",
///    "Unity 2021.3.5f1", "Game", "Launcher", "UE4Game", "Microsoft® Windows® Operating System").
///
/// A title that merely contains such a word ("Hollow Knight Game", "Portal 2") is kept as is.
pub fn display_name(raw: &str) -> Option<String> {
    let kept: String = raw.chars().filter(|c| !c.is_control() && !matches!(c, '\u{2122}' | '\u{00ae}' | '\u{00a9}')).collect();
    let name = kept.split_whitespace().collect::<Vec<_>>().join(" ");
    if name.is_empty() || name.chars().count() > MAX_TITLE_CHARS || !name.chars().any(char::is_alphanumeric) {
        return None;
    }
    let key = generic_key(&name);
    if !key.is_empty() && GENERIC.contains(&key.as_str()) && name.is_ascii() {
        return None;
    }
    Some(name)
}

/// Title from version strings: `ProductName`, else `FileDescription` (each through [`display_name`]).
pub fn title_of(strings: &VersionStrings) -> Option<String> {
    [&strings.product_name, &strings.file_description].into_iter().flatten().find_map(|s| display_name(s))
}

/// Title of the executable at `path` ([`read_version_strings`] then [`title_of`]).
pub fn exe_title(path: &Path) -> Option<String> {
    title_of(&read_version_strings(path)?)
}

/// Game version of the executable at `path`: `ProductVersion`, else `FileVersion`.
/// Missing or blank values, or a file that is not a PE with version strings, yield `None`.
pub fn exe_version(path: &Path) -> Option<String> {
    read_version_strings(path)?
        .product_or_file_version()
        .map(str::to_owned)
}

#[cfg(test)]
#[path = "pe_version_tests.rs"]
pub(crate) mod tests;
