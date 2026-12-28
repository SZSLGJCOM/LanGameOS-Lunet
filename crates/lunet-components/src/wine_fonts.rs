//! CJK font-name replacements in the guest's Wine prefix (name mapping only, no font files).
//!
//! Windows programs ask GDI for fonts by family name: `SimSun`, `MS Gothic`, `Gulim`, … and,
//! in a CJK locale, Wine itself resolves `MS Shell Dlg` to `SimSun` / `MS UI Gothic` / `Gulim` /
//! `PMingLiU` (win32u `nls_update_font_list`). None of those families exist in the guest, so
//! CJK text drew as boxes. [`sync_replacements`] adds `HKCU\Software\Wine\Fonts\Replacements`
//! values to the prefix's `user.reg` that alias each missing family to fonts the guest has:
//! WenQuanYi Micro Hei from the rootfs (Arch `wqy-microhei`,
//! `usr/share/fonts/wenquanyi/wqy-microhei/wqy-microhei.ttc`) and Noto Sans CJK from the device
//! fonts the session binds under `/usr/share/fonts/lunet-android/` (`guest_locale`).
//!
//! Why `Replacements`, not `FontSubstitutes`: win32u (`load_gdi_font_replacements`, Wine 11)
//! applies a replacement only when the requested family is really missing, and tries the
//! `REG_MULTI_SZ` targets in order, skipping targets that are not installed, so a real font a
//! game ships always wins and a device without Noto falls through to WenQuanYi. HKLM
//! `FontSubstitutes` is rewritten by `wine.inf` and by win32u on every codepage change, and
//! substituting `MS Shell Dlg` itself would put a CJK face on every Latin dialog.
//!
//! - Host-side, before the guest starts (Wine is not running, so nothing rewrites `user.reg`
//!   under us): no Wine process is started and no time is added to later launches. A fresh
//!   prefix gets a `user.reg` holding only this key; wineboot keeps it and adds the rest.
//! - Idempotent, once per prefix: [`RECORD`] notes the mapping version and the names Lunet
//!   wrote; with the current version recorded `user.reg` is not even read. A name that already
//!   has a value (the user's, a tool's) is never overwritten, and a name Lunet wrote once and the
//!   user deleted is not written again.
//! - A `user.reg` that is not a Wine registry file (or not UTF-8) is left alone.

use std::fs;
use std::io;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::error::Result;
use crate::store::write_atomic;

/// Record of what [`sync_replacements`] wrote, in the prefix root.
pub const RECORD: &str = ".lunet-fonts.json";
/// Version of [`REPLACEMENTS`]; bump it when names are added so existing prefixes get them.
pub const VERSION: u32 = 1;
/// Registry key (relative to HKCU) win32u reads the replacements from.
pub const KEY: &str = r"Software\Wine\Fonts\Replacements";
/// Wine's per-user registry file in the prefix root.
pub const USER_REG: &str = "user.reg";
const REG_HEADER: &str = "WINE REGISTRY Version 2";

/// Family names of `wqy-microhei.ttc` (regular face and its monospaced face).
pub const WQY: &str = "WenQuanYi Micro Hei";
pub const WQY_MONO: &str = "WenQuanYi Micro Hei Mono";
/// Rootfs-relative font file of the Arch `wqy-microhei` package (rootfs b0b0760d).
pub const WQY_FILE: &str = "usr/share/fonts/wenquanyi/wqy-microhei/wqy-microhei.ttc";
/// AOSP's CJK collection (faces `Noto Sans CJK SC/TC/JP/KR/HK`); not every vendor ships it.
pub const ANDROID_NOTO_CJK_FILE: &str = "NotoSansCJK-Regular.ttc";
/// Device font directories the session binds into the guest (same list as `guest_locale`).
pub const ANDROID_FONT_DIRS: [&str; 3] = ["/system/fonts", "/product/fonts", "/system_ext/fonts"];

const NOTO_SC: &str = "Noto Sans CJK SC";
const NOTO_TC: &str = "Noto Sans CJK TC";
const NOTO_JP: &str = "Noto Sans CJK JP";
const NOTO_KR: &str = "Noto Sans CJK KR";

/// Every family a replacement may point at; all are redistributable (GPL-3 with font embedding
/// exception / Apache-2.0 for WenQuanYi, OFL-1.1 for Noto).
pub const TARGET_FAMILIES: [&str; 6] = [WQY, WQY_MONO, NOTO_SC, NOTO_TC, NOTO_JP, NOTO_KR];

// WenQuanYi carries Han, kana and Hangul, so it backs every script; Chinese prefers it (the
// rootfs always has it), Japanese / Korean prefer the device's region-specific Noto face.
const SC: &[&str] = &[WQY, NOTO_SC];
const SC_MONO: &[&str] = &[WQY_MONO, WQY, NOTO_SC];
const TC: &[&str] = &[WQY, NOTO_TC];
const TC_MONO: &[&str] = &[WQY_MONO, WQY, NOTO_TC];
const JP: &[&str] = &[NOTO_JP, WQY];
const JP_MONO: &[&str] = &[WQY_MONO, NOTO_JP, WQY];
const KR: &[&str] = &[NOTO_KR, WQY];
const KR_MONO: &[&str] = &[WQY_MONO, NOTO_KR, WQY];

/// One missing Windows family and the installed families it is aliased to, in order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Replacement {
    pub name: &'static str,
    pub targets: &'static [&'static str],
}

const fn r(name: &'static str, targets: &'static [&'static str]) -> Replacement {
    Replacement { name, targets }
}

/// Windows CJK families (English and localized names, both are looked up by programs).
/// `MS Shell Dlg` / `MS Shell Dlg 2` are deliberately absent: Wine already substitutes them
/// per codepage to one of the names below (or Tahoma outside CJK codepages).
pub const REPLACEMENTS: &[Replacement] = &[
    // Simplified Chinese.
    r("SimSun", SC),
    r("NSimSun", SC_MONO),
    r("SimHei", SC),
    r("Microsoft YaHei", SC),
    r("Microsoft YaHei UI", SC),
    r("DengXian", SC),
    r("KaiTi", SC),
    r("FangSong", SC),
    r("宋体", SC),
    r("新宋体", SC_MONO),
    r("黑体", SC),
    r("微软雅黑", SC),
    r("等线", SC),
    r("楷体", SC),
    r("仿宋", SC),
    // Traditional Chinese.
    r("PMingLiU", TC),
    r("MingLiU", TC_MONO),
    r("Microsoft JhengHei", TC),
    r("Microsoft JhengHei UI", TC),
    r("DFKai-SB", TC),
    r("新細明體", TC),
    r("細明體", TC_MONO),
    r("微軟正黑體", TC),
    r("標楷體", TC),
    // Japanese.
    r("MS Gothic", JP_MONO),
    r("MS PGothic", JP),
    r("MS UI Gothic", JP),
    r("MS Mincho", JP_MONO),
    r("MS PMincho", JP),
    r("Meiryo", JP),
    r("Meiryo UI", JP),
    r("Yu Gothic", JP),
    r("Yu Gothic UI", JP),
    r("ＭＳ ゴシック", JP_MONO),
    r("ＭＳ Ｐゴシック", JP),
    r("ＭＳ 明朝", JP_MONO),
    r("ＭＳ Ｐ明朝", JP),
    r("メイリオ", JP),
    r("游ゴシック", JP),
    // Korean.
    r("Gulim", KR),
    r("GulimChe", KR_MONO),
    r("Dotum", KR),
    r("DotumChe", KR_MONO),
    r("Batang", KR),
    r("BatangChe", KR_MONO),
    r("Gungsuh", KR),
    r("GungsuhChe", KR_MONO),
    r("Malgun Gothic", KR),
    r("굴림", KR),
    r("굴림체", KR_MONO),
    r("돋움", KR),
    r("돋움체", KR_MONO),
    r("바탕", KR),
    r("바탕체", KR_MONO),
    r("궁서", KR),
    r("궁서체", KR_MONO),
    r("맑은 고딕", KR),
];

/// Which replacement targets the session can serve.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TargetFonts {
    /// The rootfs is not imported yet; Wine skips missing targets itself.
    Unknown,
    Present {
        /// `wqy-microhei.ttc` is in the rootfs.
        wqy: bool,
        /// The device ships AOSP's Noto Sans CJK collection.
        android_noto: bool,
    },
}

impl TargetFonts {
    /// Look at the imported rootfs tree and the device font directories (host paths).
    pub fn probe(rootfs: &Path, android_font_dirs: &[&Path]) -> Self {
        if !rootfs.join("usr").is_dir() {
            return Self::Unknown;
        }
        Self::Present {
            wqy: rootfs.join(WQY_FILE).is_file(),
            android_noto: android_font_dirs
                .iter()
                .any(|dir| dir.join(ANDROID_NOTO_CJK_FILE).is_file()),
        }
    }

    /// Some target may exist (unknown counts as yes).
    pub fn any(self) -> bool {
        match self {
            Self::Unknown => true,
            Self::Present { wqy, android_noto } => wqy || android_noto,
        }
    }
}

/// What [`sync_replacements`] did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FontSync {
    /// The current mapping version was already applied to this prefix.
    Unchanged,
    /// No target font is available; nothing written, retried next time.
    NoTargetFont,
    /// `user.reg` is not a Wine registry file; left alone, retried next time.
    ForeignUserReg,
    /// `added` values were written (0: every name already had a value).
    Updated { added: usize },
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Record {
    version: u32,
    /// Value names Lunet wrote into the key, in writing order.
    written: Vec<String>,
}

/// Add the missing [`REPLACEMENTS`] to `prefix`'s `user.reg` (see the module docs). Must run
/// while no Wine of this prefix runs.
pub fn sync_replacements(prefix: &Path, fonts: TargetFonts) -> Result<FontSync> {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    sync_replacements_at(prefix, fonts, now)
}

pub(crate) fn sync_replacements_at(
    prefix: &Path,
    fonts: TargetFonts,
    now: u64,
) -> Result<FontSync> {
    let old = read_record(prefix)?;
    if old.version == VERSION {
        return Ok(FontSync::Unchanged);
    }
    if !fonts.any() {
        return Ok(FontSync::NoTargetFont);
    }
    let wanted: Vec<Replacement> = REPLACEMENTS
        .iter()
        .filter(|r| !old.written.iter().any(|w| same_name(w, r.name)))
        .copied()
        .collect();
    let path = prefix.join(USER_REG);
    let text = match fs::read(&path) {
        Ok(bytes) => match String::from_utf8(bytes) {
            Ok(text) => Some(text),
            Err(_) => return Ok(FontSync::ForeignUserReg),
        },
        Err(e) if e.kind() == io::ErrorKind::NotFound => None,
        Err(e) => return Err(e.into()),
    };
    let Some((merged, added)) = merge(text.as_deref(), &wanted, now) else {
        return Ok(FontSync::ForeignUserReg);
    };
    fs::create_dir_all(prefix)?;
    if !added.is_empty() {
        write_atomic(&path, merged.as_bytes())?;
    }
    let mut written = old.written;
    written.extend(added.iter().map(|name| (*name).to_owned()));
    let record = Record {
        version: VERSION,
        written,
    };
    write_atomic(&prefix.join(RECORD), &serde_json::to_vec_pretty(&record)?)?;
    Ok(FontSync::Updated { added: added.len() })
}

fn read_record(prefix: &Path) -> Result<Record> {
    match fs::read(prefix.join(RECORD)) {
        Ok(bytes) => Ok(serde_json::from_slice(&bytes)?),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Record::default()),
        Err(e) => Err(e.into()),
    }
}

/// Registry names compare case-insensitively.
fn same_name(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}

/// `text` (a Wine `user.reg`, `None` when absent) with every `wanted` name that has no value in
/// [`KEY`] yet, and the names added; `None` when `text` is not a Wine registry file.
pub(crate) fn merge(
    text: Option<&str>,
    wanted: &[Replacement],
    now: u64,
) -> Option<(String, Vec<&'static str>)> {
    let Some(text) = text else {
        let added: Vec<&'static str> = wanted.iter().map(|r| r.name).collect();
        if added.is_empty() {
            return Some((String::new(), added));
        }
        let mut out = format!(
            "{REG_HEADER}\n;; Lunet: CJK font replacements; Wine adds the rest on first boot\n\n"
        );
        out.push_str(&section(wanted, now));
        return Some((out, added));
    };
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    if lines.first().map(|l| l.trim_end_matches(['\r', '\n'])) != Some(REG_HEADER) {
        return None;
    }
    let start = lines
        .iter()
        .position(|l| section_key(l).is_some_and(|k| same_name(&k, KEY)));
    let Some(start) = start else {
        let added: Vec<&'static str> = wanted.iter().map(|r| r.name).collect();
        if added.is_empty() {
            return Some((text.to_owned(), added));
        }
        let mut out = text.to_owned();
        if !out.ends_with('\n') {
            out.push('\n');
        }
        out.push('\n');
        out.push_str(&section(wanted, now));
        return Some((out, added));
    };
    let end = lines[start + 1..]
        .iter()
        .position(|l| l.trim_start().starts_with('['))
        .map_or(lines.len(), |n| start + 1 + n);
    let existing: Vec<String> = lines[start + 1..end]
        .iter()
        .filter_map(|l| value_name(l))
        .collect();
    let missing: Vec<Replacement> = wanted
        .iter()
        .filter(|r| !existing.iter().any(|e| same_name(e, r.name)))
        .copied()
        .collect();
    let added: Vec<&'static str> = missing.iter().map(|r| r.name).collect();
    if missing.is_empty() {
        return Some((text.to_owned(), added));
    }
    // After the section's last non-blank line (its values, `#time=` / `#class=` options).
    let at = (start..end)
        .rev()
        .find(|&i| !lines[i].trim().is_empty())
        .map_or(start + 1, |i| i + 1);
    let mut out = String::with_capacity(text.len() + missing.len() * 64);
    for line in &lines[..at] {
        out.push_str(line);
    }
    if !out.ends_with('\n') {
        out.push('\n');
    }
    for r in &missing {
        out.push_str(&value_line(r));
    }
    for line in &lines[at..] {
        out.push_str(line);
    }
    Some((out, added))
}

fn section(values: &[Replacement], now: u64) -> String {
    let mut out = format!("[{}] {now}\n", escape(KEY));
    for r in values {
        out.push_str(&value_line(r));
    }
    out
}

/// `"name"=str(7):"t1\0t2\0"`: a `REG_MULTI_SZ` in wineserver's file syntax.
pub(crate) fn value_line(r: &Replacement) -> String {
    let mut targets = String::new();
    for t in r.targets {
        targets.push_str(&escape(t));
        targets.push_str("\\0");
    }
    format!("\"{}\"=str(7):\"{targets}\"\n", escape(r.name))
}

/// wineserver string escaping, ASCII-only output: `\\`, `\"`, and every other character outside
/// printable ASCII as `\x` with exactly four hex digits (the parser reads at most four, so a
/// following hex digit is never swallowed). All names here are in the BMP.
pub(crate) fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            ' '..='~' => out.push(c),
            _ => out.push_str(&format!("\\x{:04x}", u32::from(c))),
        }
    }
    out
}

/// wineserver `parse_strW`: decode `s` up to the unescaped `end` character; the decoded text and
/// the byte offset just past `end`, `None` when `end` never comes.
pub(crate) fn unescape(s: &str, end: char) -> Option<(String, usize)> {
    let mut out = String::new();
    let mut chars = s.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        if c == end {
            return Some((out, i + c.len_utf8()));
        }
        if c != '\\' {
            out.push(c);
            continue;
        }
        let Some((_, e)) = chars.next() else { break };
        match e {
            'a' => out.push('\x07'),
            'b' => out.push('\x08'),
            'e' => out.push('\x1b'),
            'f' => out.push('\x0c'),
            'n' => out.push('\n'),
            'r' => out.push('\r'),
            't' => out.push('\t'),
            'v' => out.push('\x0b'),
            'x' => {
                let mut v = 0u32;
                let mut n = 0;
                while n < 4 {
                    let Some(d) = chars.peek().and_then(|(_, d)| d.to_digit(16)) else {
                        break;
                    };
                    v = v * 16 + d;
                    chars.next();
                    n += 1;
                }
                if n == 0 {
                    out.push('x');
                } else {
                    out.push(char::from_u32(v).unwrap_or(char::REPLACEMENT_CHARACTER));
                }
            }
            '0'..='7' => {
                let mut v = e.to_digit(8).unwrap_or(0);
                for _ in 0..2 {
                    let Some(d) = chars.peek().and_then(|(_, d)| d.to_digit(8)) else {
                        break;
                    };
                    v = v * 8 + d;
                    chars.next();
                }
                out.push(char::from_u32(v).unwrap_or(char::REPLACEMENT_CHARACTER));
            }
            other => out.push(other),
        }
    }
    None
}

/// Key path of a `[key] time` section line.
fn section_key(line: &str) -> Option<String> {
    let rest = line.trim_start().strip_prefix('[')?;
    unescape(rest, ']').map(|(key, _)| key)
}

/// Name of a `"name"=...` value line.
fn value_name(line: &str) -> Option<String> {
    let rest = line.trim_start().strip_prefix('"')?;
    unescape(rest, '"').map(|(name, _)| name)
}

#[cfg(test)]
#[path = "wine_fonts_tests.rs"]
mod tests;
