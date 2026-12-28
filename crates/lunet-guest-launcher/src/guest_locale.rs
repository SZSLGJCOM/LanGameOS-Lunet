//! Guest language, time zone and CJK font fallback that follow the Android device.
//!
//! The app publishes the device language tag ([`LOCALE_ENV`], BCP 47), its time zone
//! ([`TZ_ENV`], IANA id) and the current UTC offset ([`TZ_OFFSET_ENV`], seconds east) in its own
//! process environment before a session starts (`GuestLocaleEnv.kt`). [`guest_env`] turns them
//! into the guest `LANG` / `TZ`, using only what the imported rootfs can actually serve:
//!
//! - `LANG` is the device locale with UTF-8 (`zh-Hans-CN` → `zh_CN.UTF-8`) when the rootfs has
//!   that compiled locale (a `usr/lib/locale/<name>` directory or an entry in
//!   `usr/lib/locale/locale-archive`); otherwise `C.UTF-8` as before, because an uncompiled
//!   locale makes glibc fall back to the ASCII "C" locale.
//! - `TZ` is the IANA id when the rootfs has `usr/share/zoneinfo/<id>`; otherwise the POSIX rule
//!   the app derived from the device's zone rules ([`TZ_RULE_ENV`], e.g.
//!   `<+01>-1<+02>-2,M3.5.0/2,M10.5.0/3`), so daylight saving time still switches during a long
//!   session; otherwise a fixed POSIX offset (`<+08>-8`) from the device's current offset; with
//!   none of them, nothing is set.
//!
//! [`android_font_binds`] binds the device font directories (`/system/fonts`, …) under
//! `/usr/share/fonts`, which the default fontconfig configuration scans, so Steam/CEF and Wine find
//! CJK glyphs even though the rootfs package set does not pin any CJK font yet.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use crate::Bind;

/// Device language tag (BCP 47, e.g. `zh-Hans-CN`), set by the app.
pub const LOCALE_ENV: &str = "LUNET_GUEST_LOCALE";
/// Device time zone (IANA id, e.g. `Asia/Shanghai`), set by the app.
pub const TZ_ENV: &str = "LUNET_GUEST_TZ";
/// Device UTC offset in seconds east of UTC at session start, set by the app.
pub const TZ_OFFSET_ENV: &str = "LUNET_GUEST_TZ_OFFSET";
/// POSIX `TZ` rule of the device zone (standard and daylight offsets with their switch dates),
/// set by the app when the zone's current rules can be written that way.
pub const TZ_RULE_ENV: &str = "LUNET_GUEST_TZ_RULE";
/// Longest accepted [`TZ_RULE_ENV`] value (real rules are under 50 bytes).
const MAX_RULE_LEN: usize = 64;
/// Guest `LANG` when the device locale is unknown or not compiled in the rootfs.
pub const FALLBACK_LANG: &str = "C.UTF-8";
/// Android font directories (host) and where they appear in the guest, under the default
/// fontconfig font root. Only existing host directories are bound.
pub const ANDROID_FONT_DIRS: [(&str, &str); 3] = [
    ("/system/fonts", "/usr/share/fonts/lunet-android/system"),
    ("/product/fonts", "/usr/share/fonts/lunet-android/product"),
    (
        "/system_ext/fonts",
        "/usr/share/fonts/lunet-android/system_ext",
    ),
];

const LOCALE_DIR: &str = "usr/lib/locale";
const LOCALE_ARCHIVE: &str = "usr/lib/locale/locale-archive";
const ZONEINFO_DIR: &str = "usr/share/zoneinfo";
/// glibc `locale/locarchive.h` `AR_MAGIC`.
const AR_MAGIC: u32 = 0xde02_0109;
/// Bounds for reading the archive name tables (a full glibc archive has well under 2k names).
const MAX_NAMEHASH_ENTRIES: u32 = 1 << 16;
const MAX_STRING_TABLE: u32 = 1 << 22;
/// Upper bound for a single extracted category blob (UTF-8 `LC_COLLATE` is ~2.5 MiB).
const MAX_ARCHIVE_CATEGORY_LEN: u32 = 32 * 1024 * 1024;
/// `struct locrecent` byte size: `uint32_t refs` + `record[13]` of `(uint32_t offset, uint32_t len)`.
const LOCRECENT_SIZE: usize = 4 + 13 * 8;
/// Stamp file inside an extracted locale directory recording source archive size and mtime.
const ARCHIVE_EXTRACT_STAMP: &str = ".lunet-archive.stamp";
/// Standard Linux glibc `bits/locale.h` category indices (`__LC_CTYPE=0`..`__LC_IDENTIFICATION=12`,
/// skipping `__LC_ALL=6`) mapped to their `LOCPATH` relative file paths.
const ARCHIVE_CATEGORIES: [(usize, &str); 12] = [
    (0, "LC_CTYPE"),
    (1, "LC_NUMERIC"),
    (2, "LC_TIME"),
    (3, "LC_COLLATE"),
    (4, "LC_MONETARY"),
    (5, "LC_MESSAGES/SYS_LC_MESSAGES"),
    // 6 is __LC_ALL (aggregate record; not an individual LOCPATH file).
    (7, "LC_PAPER"),
    (8, "LC_NAME"),
    (9, "LC_ADDRESS"),
    (10, "LC_TELEPHONE"),
    (11, "LC_MEASUREMENT"),
    (12, "LC_IDENTIFICATION"),
];
/// Largest real-world UTC offset is +14:00; refuse anything past ±18:00 as malformed.
const MAX_OFFSET_SECS: i32 = 18 * 3600;

/// What the device reported; every field is optional (engineering starts, host tests).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DeviceLocale {
    pub language_tag: Option<String>,
    pub time_zone: Option<String>,
    pub utc_offset_secs: Option<i32>,
    /// POSIX rule from [`TZ_RULE_ENV`]; checked with [`valid_posix_rule`] before use.
    pub posix_rule: Option<String>,
}

impl DeviceLocale {
    /// Reads [`LOCALE_ENV`], [`TZ_ENV`] and [`TZ_OFFSET_ENV`] from this process.
    pub fn from_process_env() -> Self {
        let get = |key: &str| {
            std::env::var(key)
                .ok()
                .map(|v| v.trim().to_string())
                .filter(|v| !v.is_empty())
        };
        Self {
            language_tag: get(LOCALE_ENV),
            time_zone: get(TZ_ENV),
            utc_offset_secs: get(TZ_OFFSET_ENV).and_then(|v| v.parse().ok()),
            posix_rule: get(TZ_RULE_ENV),
        }
    }
}

/// What the rootfs can serve for locales and zones.
pub trait RootfsLocaleData {
    /// `name` is a glibc locale without codeset, e.g. `zh_CN`; true when its UTF-8 variant is
    /// compiled.
    fn has_utf8_locale(&self, name: &str) -> bool;
    /// `id` is an already validated IANA id.
    fn has_zoneinfo(&self, id: &str) -> bool;
}

/// [`RootfsLocaleData`] of an unpacked rootfs on the host.
pub struct HostRootfs {
    root: PathBuf,
}

impl HostRootfs {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }
}

impl RootfsLocaleData for HostRootfs {
    fn has_utf8_locale(&self, name: &str) -> bool {
        let names = utf8_locale_names(name);
        let dir = self.root.join(LOCALE_DIR);
        if names.iter().any(|n| dir.join(n).join("LC_CTYPE").is_file()) {
            return true;
        }
        match archive_locale_names(&self.root.join(LOCALE_ARCHIVE)) {
            Ok(found) => names.iter().any(|n| found.iter().any(|f| f == n)),
            Err(_) => false,
        }
    }

    fn has_zoneinfo(&self, id: &str) -> bool {
        self.root.join(ZONEINFO_DIR).join(id).is_file()
    }
}

/// The spellings glibc stores for the UTF-8 variant of `name` (normalized `utf8` first).
fn utf8_locale_names(name: &str) -> [String; 2] {
    [format!("{name}.utf8"), format!("{name}.UTF-8")]
}

/// Parse live `(name, locrec_offset)` entries from a glibc `locale-archive`.
fn read_archive_entries(file: &mut File) -> std::io::Result<Vec<(String, u32)>> {
    use std::io::{Error, ErrorKind};
    let bad = |what: &str| Error::new(ErrorKind::InvalidData, format!("locale-archive: {what}"));
    let mut head = [0u8; 32];
    file.read_exact(&mut head)?;
    let word = |i: usize| {
        u32::from_le_bytes([
            head[i * 4],
            head[i * 4 + 1],
            head[i * 4 + 2],
            head[i * 4 + 3],
        ])
    };
    if word(0) != AR_MAGIC {
        return Err(bad("magic"));
    }
    let (namehash_offset, namehash_size) = (word(2), word(4));
    let (string_offset, string_used) = (word(5), word(6));
    if namehash_size > MAX_NAMEHASH_ENTRIES || string_used > MAX_STRING_TABLE {
        return Err(bad("table size"));
    }
    let mut namehash = vec![0u8; namehash_size as usize * 12];
    file.seek(SeekFrom::Start(u64::from(namehash_offset)))?;
    file.read_exact(&mut namehash)?;
    let mut strings = vec![0u8; string_used as usize];
    file.seek(SeekFrom::Start(u64::from(string_offset)))?;
    file.read_exact(&mut strings)?;
    let mut entries = Vec::new();
    for entry in namehash.as_chunks::<12>().0 {
        let field =
            |i: usize| u32::from_le_bytes([entry[i], entry[i + 1], entry[i + 2], entry[i + 3]]);
        let (name_offset, locrec_offset) = (field(4), field(8));
        if name_offset == 0 || locrec_offset == 0 {
            continue;
        }
        let Some(start) = name_offset.checked_sub(string_offset) else {
            continue;
        };
        let Some(rest) = strings.get(start as usize..) else {
            continue;
        };
        let end = rest.iter().position(|b| *b == 0).unwrap_or(rest.len());
        if let Ok(name) = std::str::from_utf8(&rest[..end]) {
            entries.push((name.to_string(), locrec_offset));
        }
    }
    Ok(entries)
}

/// Names in a glibc `locale-archive` (live name-hash entries only).
pub fn archive_locale_names(path: &Path) -> std::io::Result<Vec<String>> {
    let mut file = File::open(path)?;
    Ok(read_archive_entries(&mut file)?
        .into_iter()
        .map(|(name, _)| name)
        .collect())
}

fn valid_locale_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && !name.starts_with('.')
        && !name.contains("..")
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-' | b'@'))
}

/// Normalize a glibc locale name to its `LOCPATH` directory name (e.g. `zh_CN.UTF-8` ->
/// `zh_CN.utf8`, `sr_RS.UTF-8@latin` -> `sr_RS.utf8@latin`). Returns `None` for invalid names.
pub(crate) fn normalized_locale_dir(locale_name: &str) -> Option<String> {
    if !valid_locale_name(locale_name) {
        return None;
    }
    let (main, modifier) = match locale_name.split_once('@') {
        Some((m, md)) => (m, format!("@{md}")),
        None => (locale_name, String::new()),
    };
    if let Some((base, codeset)) = main.split_once('.') {
        let norm: String = codeset
            .bytes()
            .filter(u8::is_ascii_alphanumeric)
            .map(|b| b.to_ascii_lowercase() as char)
            .collect();
        if norm.is_empty() {
            Some(format!("{base}{modifier}"))
        } else {
            Some(format!("{base}.{norm}{modifier}"))
        }
    } else {
        Some(format!("{main}{modifier}"))
    }
}

/// Primary cache directory name and ordered archive-lookup spellings for `locale_name`.
fn archive_lookup_candidates(locale_name: &str) -> Option<(String, Vec<String>)> {
    if !valid_locale_name(locale_name) {
        return None;
    }
    let (main, modifier) = match locale_name.split_once('@') {
        Some((m, md)) => (m, format!("@{md}")),
        None => (locale_name, String::new()),
    };
    if let Some((base, _codeset)) = main.split_once('.') {
        let dir_name = normalized_locale_dir(locale_name)?;
        let mut candidates = vec![dir_name.clone()];
        let utf8_upper = format!("{base}.UTF-8{modifier}");
        if dir_name == format!("{base}.utf8{modifier}") && !candidates.contains(&utf8_upper) {
            candidates.push(utf8_upper);
        }
        if !candidates.iter().any(|c| c == locale_name) {
            candidates.push(locale_name.to_string());
        }
        Some((dir_name, candidates))
    } else {
        let dir_name = format!("{main}.utf8{modifier}");
        let candidates = vec![
            dir_name.clone(),
            format!("{main}.UTF-8{modifier}"),
            locale_name.to_string(),
        ];
        Some((dir_name, candidates))
    }
}

fn archive_stamp(meta: &std::fs::Metadata) -> String {
    let (secs, nanos) = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| (d.as_secs(), d.subsec_nanos()))
        .unwrap_or((0, 0));
    format!("len={}\nmtime_s={secs}\nmtime_ns={nanos}\n", meta.len())
}

fn write_file_atomic(dest: &Path, data: &[u8]) -> std::io::Result<()> {
    let file_name = dest
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("locale");
    let tmp = dest.with_file_name(format!(".{file_name}.tmp"));
    let _ = std::fs::remove_file(&tmp);
    let written = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&tmp)
        .and_then(|mut file| std::io::Write::write_all(&mut file, data));
    if let Err(err) = written {
        let _ = std::fs::remove_file(&tmp);
        return Err(err);
    }
    std::fs::rename(&tmp, dest).inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })
}

#[cfg(unix)]
fn ensure_locale_alias(out_dir: &Path, dir_name: &str, locale_name: &str) {
    if locale_name == dir_name || !valid_locale_name(locale_name) {
        return;
    }
    let alias = out_dir.join(locale_name);
    match std::fs::symlink_metadata(&alias) {
        Ok(meta) if meta.file_type().is_symlink() => {
            if std::fs::read_link(&alias).ok().as_deref() == Some(Path::new(dir_name)) {
                return;
            }
            let _ = std::fs::remove_file(&alias);
        }
        Ok(_) => return,
        Err(_) => {}
    }
    let _ = std::os::unix::fs::symlink(dir_name, &alias);
}

fn is_extracted_cached(locale_dir: &Path, expected_stamp: &str) -> bool {
    locale_dir.join("LC_CTYPE").is_file()
        && locale_dir.join("LC_IDENTIFICATION").is_file()
        && std::fs::read_to_string(locale_dir.join(ARCHIVE_EXTRACT_STAMP))
            .ok()
            .is_some_and(|s| s == expected_stamp)
}

/// Extract one locale's compiled category files from a glibc `locale-archive` into
/// `<out_dir>/<normalized_name>/...` so glibc can load it via `LOCPATH` without accessing the
/// hardcoded `/usr/lib/locale/locale-archive` path (which bypasses `LD_PRELOAD` in native mode).
///
/// Matches normalized `<base>.utf8` and `<base>.UTF-8` spellings (e.g. `"zh_CN.UTF-8"` matches
/// `"zh_CN.utf8"` or `"zh_CN.UTF-8"`), writes each non-empty glibc category blob atomically
/// (including `LC_MESSAGES/SYS_LC_MESSAGES`), and caches extractions by archive size + mtime.
/// Returns `Ok(true)` when extracted (or already cached), `Ok(false)` when `locale_name` is
/// absent from the archive.
pub fn extract_archive_locale(
    archive_path: &Path,
    locale_name: &str,
    out_dir: &Path,
) -> std::io::Result<bool> {
    use std::io::{Error, ErrorKind};
    let bad = |what: &str| Error::new(ErrorKind::InvalidData, format!("locale-archive: {what}"));
    let Some((primary_dir_name, candidates)) = archive_lookup_candidates(locale_name) else {
        return Err(Error::new(
            ErrorKind::InvalidInput,
            format!("invalid locale name: {locale_name:?}"),
        ));
    };

    let meta = std::fs::metadata(archive_path)?;
    let file_len = meta.len();
    let stamp = archive_stamp(&meta);

    if is_extracted_cached(&out_dir.join(&primary_dir_name), &stamp) {
        #[cfg(unix)]
        ensure_locale_alias(out_dir, &primary_dir_name, locale_name);
        return Ok(true);
    }

    let mut file = File::open(archive_path)?;
    let entries = read_archive_entries(&mut file)?;
    let matched = candidates.iter().find_map(|cand| {
        entries
            .iter()
            .find(|(name, _)| name == cand)
            .map(|(name, off)| (name.as_str(), *off))
    });
    let Some((matched_name, locrec_offset)) = matched else {
        return Ok(false);
    };

    let dir_name = normalized_locale_dir(matched_name).unwrap_or(primary_dir_name);
    let dest_dir = out_dir.join(&dir_name);
    if is_extracted_cached(&dest_dir, &stamp) {
        #[cfg(unix)]
        ensure_locale_alias(out_dir, &dir_name, locale_name);
        return Ok(true);
    }

    if u64::from(locrec_offset)
        .checked_add(LOCRECENT_SIZE as u64)
        .is_none_or(|end| end > file_len)
    {
        return Err(bad("locrecent bounds"));
    }
    let mut locrec = [0u8; LOCRECENT_SIZE];
    file.seek(SeekFrom::Start(u64::from(locrec_offset)))?;
    file.read_exact(&mut locrec)?;

    let mut spans: Vec<(&str, u32, u32)> = Vec::with_capacity(ARCHIVE_CATEGORIES.len());
    for (idx, rel_path) in ARCHIVE_CATEGORIES {
        let base = 4 + idx * 8;
        let offset = u32::from_le_bytes([
            locrec[base],
            locrec[base + 1],
            locrec[base + 2],
            locrec[base + 3],
        ]);
        let len = u32::from_le_bytes([
            locrec[base + 4],
            locrec[base + 5],
            locrec[base + 6],
            locrec[base + 7],
        ]);
        if len == 0 {
            continue;
        }
        if len > MAX_ARCHIVE_CATEGORY_LEN
            || u64::from(offset)
                .checked_add(u64::from(len))
                .is_none_or(|end| end > file_len)
        {
            return Err(bad("category bounds"));
        }
        spans.push((rel_path, offset, len));
    }
    if spans.is_empty() {
        return Err(bad("empty locale record"));
    }

    std::fs::create_dir_all(&dest_dir)?;
    let stamp_path = dest_dir.join(ARCHIVE_EXTRACT_STAMP);
    let _ = std::fs::remove_file(&stamp_path);

    let mut buf = Vec::new();
    for (rel_path, offset, len) in spans {
        let dest = dest_dir.join(rel_path);
        if let Some(parent) = dest.parent() {
            std::fs::create_dir_all(parent)?;
        }
        buf.resize(len as usize, 0);
        file.seek(SeekFrom::Start(u64::from(offset)))?;
        file.read_exact(&mut buf)?;
        write_file_atomic(&dest, &buf)?;
    }
    write_file_atomic(&stamp_path, stamp.as_bytes())?;
    #[cfg(unix)]
    ensure_locale_alias(out_dir, &dir_name, locale_name);
    Ok(true)
}

/// glibc locale name (no codeset) for a BCP 47 tag, or `None` when it has no sensible one.
///
/// Chinese follows the script first (`Hans` → `zh_CN`, or `zh_SG` in Singapore; `Hant` → `zh_TW`,
/// or `zh_HK` in Hong Kong / Macau), then the region; plain `zh` is `zh_CN`. Other languages use
/// their region (`en-GB` → `en_GB`), or a common default region when the tag has none.
pub fn posix_locale_name(tag: &str) -> Option<String> {
    let mut parts = tag.split(['-', '_']).filter(|p| !p.is_empty());
    let lang = parts.next()?.to_ascii_lowercase();
    if !(2..=3).contains(&lang.len())
        || !lang.bytes().all(|b| b.is_ascii_lowercase())
        || lang == "und"
    {
        return None;
    }
    let mut script: Option<String> = None;
    let mut region: Option<String> = None;
    for part in parts {
        let alpha = part.bytes().all(|b| b.is_ascii_alphabetic());
        if part.len() == 4 && alpha && script.is_none() && region.is_none() {
            script = Some(part.to_ascii_lowercase());
        } else if part.len() == 2 && alpha && region.is_none() {
            region = Some(part.to_ascii_uppercase());
        } else if part.len() == 3 && part.bytes().all(|b| b.is_ascii_digit()) && region.is_none() {
            // UN M.49 area (e.g. `es-419`): no glibc locale; fall back to the language default.
            region = Some(String::new());
        } else {
            break; // variants, extensions (`-u-…`) and private use do not change the locale.
        }
    }
    let region = region.filter(|r| !r.is_empty());
    if lang == "zh" {
        let name = match (script.as_deref(), region.as_deref()) {
            (Some("hans"), Some("SG")) => "zh_SG",
            (Some("hans"), _) => "zh_CN",
            (Some("hant"), Some("HK" | "MO")) => "zh_HK",
            (Some("hant"), _) => "zh_TW",
            (_, Some("TW")) => "zh_TW",
            (_, Some("HK" | "MO")) => "zh_HK",
            (_, Some("SG")) => "zh_SG",
            _ => "zh_CN",
        };
        return Some(name.to_string());
    }
    let region = match region {
        Some(r) => r,
        None => default_region(&lang)?.to_string(),
    };
    Some(format!("{lang}_{region}"))
}

fn default_region(lang: &str) -> Option<&'static str> {
    Some(match lang {
        "en" => "US",
        "ja" => "JP",
        "ko" => "KR",
        "de" => "DE",
        "fr" => "FR",
        "es" => "ES",
        "it" => "IT",
        "pt" => "BR",
        "ru" => "RU",
        "th" => "TH",
        "vi" => "VN",
        _ => return None,
    })
}

/// True for an IANA zone id that is safe to resolve under `usr/share/zoneinfo`.
pub fn valid_zone_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'+' | b'-' | b'/'))
        && id
            .split('/')
            .all(|seg| !seg.is_empty() && seg != "." && seg != "..")
}

/// Placeholder ids that pass [`valid_zone_id`] and may exist as `zoneinfo` files, but must not
/// become the guest `TZ`. SteamUI rejects `Etc/Unknown` (`Invalid time zone specified`).
pub fn is_placeholder_zone(id: &str) -> bool {
    id.eq_ignore_ascii_case("Etc/Unknown") || id.eq_ignore_ascii_case("Factory")
}

/// True when `id` is path-safe and is not a known unusable placeholder.
pub fn usable_iana_zone_id(id: &str) -> bool {
    valid_zone_id(id) && !is_placeholder_zone(id)
}

/// POSIX `TZ` for a fixed offset east of UTC, e.g. 28800 → `<+08>-8`, -16200 → `<-0430>4:30`.
/// Seconds below a minute are dropped. `None` past ±18:00.
pub fn posix_fixed_offset(east_secs: i32) -> Option<String> {
    if !(-MAX_OFFSET_SECS..=MAX_OFFSET_SECS).contains(&east_secs) {
        return None;
    }
    let abs = east_secs.unsigned_abs();
    let (hours, minutes) = (abs / 3600, abs % 3600 / 60);
    let name_sign = if east_secs < 0 { '-' } else { '+' };
    // POSIX counts west of UTC as positive.
    let posix_sign = if east_secs > 0 { "-" } else { "" };
    let (name, value) = if minutes == 0 {
        (format!("{name_sign}{hours:02}"), format!("{hours}"))
    } else {
        (
            format!("{name_sign}{hours:02}{minutes:02}"),
            format!("{hours}:{minutes:02}"),
        )
    };
    Some(format!("<{name}>{posix_sign}{value}"))
}

/// True for a POSIX `TZ` rule in the form the app writes: `std offset [dst [offset]
/// [,start[/time],end[/time]]]`, names quoted (`<+01>`) or 3+ letters, offsets `[+-]h[:mm[:ss]]`
/// up to 24 h, dates `Mm.w.d`, `Jn` or `n`, times up to ±167 h (RFC 8536). A `:file` form, a
/// path or anything else is refused, so the guest never gets a value glibc would read as a file.
pub fn valid_posix_rule(rule: &str) -> bool {
    if rule.is_empty() || rule.len() > MAX_RULE_LEN || !rule.is_ascii() {
        return false;
    }
    let mut p = RuleParser { s: rule.as_bytes(), i: 0 };
    p.rule()
}

struct RuleParser<'a> {
    s: &'a [u8],
    i: usize,
}

impl RuleParser<'_> {
    fn peek(&self) -> Option<u8> {
        self.s.get(self.i).copied()
    }

    fn eat(&mut self, b: u8) -> bool {
        let hit = self.peek() == Some(b);
        if hit {
            self.i += 1;
        }
        hit
    }

    fn number(&mut self, max_digits: usize) -> Option<u32> {
        let start = self.i;
        while self.i - start < max_digits && self.peek().is_some_and(|b| b.is_ascii_digit()) {
            self.i += 1;
        }
        if self.i == start || self.peek().is_some_and(|b| b.is_ascii_digit()) {
            return None;
        }
        std::str::from_utf8(&self.s[start..self.i]).ok()?.parse().ok()
    }

    fn name(&mut self) -> bool {
        if self.eat(b'<') {
            let start = self.i;
            while self
                .peek()
                .is_some_and(|b| b.is_ascii_alphanumeric() || b == b'+' || b == b'-')
            {
                self.i += 1;
            }
            let len = self.i - start;
            return (1..=16).contains(&len) && self.eat(b'>');
        }
        let start = self.i;
        while self.peek().is_some_and(|b| b.is_ascii_alphabetic()) {
            self.i += 1;
        }
        (3..=16).contains(&(self.i - start))
    }

    /// `[+-]h[:mm[:ss]]` with `h <= max_hours`.
    fn clock(&mut self, max_hours: u32) -> bool {
        if !self.eat(b'+') {
            self.eat(b'-');
        }
        let Some(hours) = self.number(3) else { return false };
        if hours > max_hours {
            return false;
        }
        for _ in 0..2 {
            if !self.eat(b':') {
                break;
            }
            match self.number(2) {
                Some(v) if v < 60 => {}
                _ => return false,
            }
        }
        true
    }

    fn date(&mut self) -> bool {
        let ok = if self.eat(b'M') {
            let month = self.number(2);
            let week = if self.eat(b'.') { self.number(1) } else { None };
            let day = if self.eat(b'.') { self.number(1) } else { None };
            matches!((month, week, day), (Some(1..=12), Some(1..=5), Some(0..=6)))
        } else if self.eat(b'J') {
            matches!(self.number(3), Some(1..=365))
        } else {
            matches!(self.number(3), Some(0..=365))
        };
        ok && (!self.eat(b'/') || self.clock(167))
    }

    fn rule(&mut self) -> bool {
        if !self.name() || !self.clock(24) {
            return false;
        }
        if self.peek().is_none() {
            return true;
        }
        if !self.name() {
            return false;
        }
        if self.peek().is_some_and(|b| b != b',') && !self.clock(24) {
            return false;
        }
        if self.peek().is_none() {
            return true;
        }
        self.eat(b',') && self.date() && self.eat(b',') && self.date() && self.peek().is_none()
    }
}

/// Subdirectory inside the session runtime dir (`/run/lunet/zoneinfo`) that holds a synthetic
/// RFC 8536 TZif v2 file when the rootfs lacks `usr/share/zoneinfo/<id>`.
pub const RUNTIME_ZONEINFO_DIR: &str = "zoneinfo";

/// Guest `TZDIR` corresponding to [`RUNTIME_ZONEINFO_DIR`].
pub const GUEST_RUNTIME_ZONEINFO_DIR: &str = "/run/lunet/zoneinfo";

/// Build a minimal RFC 8536 TZif version 2 binary whose footer carries `posix_rule` (e.g.
/// `<+08>-8` or `<+01>-1<+02>-2,M3.5.0/2,M10.5.0/3`).
///
/// glibc reads the footer rule when there are zero explicit transitions, so `TZ=Asia/Shanghai`
/// resolves to exact local time (and DST rules) even in a rootfs without `tzdata`, while
/// Chromium/CEF ICU resolves the IANA zone name `Asia/Shanghai` directly from its own bundled
/// `icudtl.dat` instead of crashing with `RangeError: Invalid time zone specified: Etc/Unknown`.
pub fn encode_synthetic_tzif2(posix_rule: &str) -> Option<Vec<u8>> {
    if !valid_posix_rule(posix_rule) {
        return None;
    }
    let mut out = Vec::with_capacity(44 + 7 + 44 + 7 + 2 + posix_rule.len());
    for _ in 0..2 {
        // 44-byte TZif2 header: magic "TZif", version '2', 15 reserved zero bytes,
        // tzh_ttisutcnt=0, tzh_ttisstdcnt=0, tzh_leapcnt=0, tzh_timecnt=0,
        // tzh_typecnt=1, tzh_charcnt=1.
        out.extend_from_slice(b"TZif2");
        out.extend_from_slice(&[0u8; 15]);
        out.extend_from_slice(&0u32.to_be_bytes()); // isutcnt
        out.extend_from_slice(&0u32.to_be_bytes()); // isstdcnt
        out.extend_from_slice(&0u32.to_be_bytes()); // leapcnt
        out.extend_from_slice(&0u32.to_be_bytes()); // timecnt
        out.extend_from_slice(&1u32.to_be_bytes()); // typecnt
        out.extend_from_slice(&1u32.to_be_bytes()); // charcnt
        // 1 ttinfo record (utoff=0, isdst=0, desigidx=0) + 1 NUL designation byte.
        out.extend_from_slice(&[0u8; 6]);
        out.push(0u8);
    }
    out.push(b'\n');
    out.extend_from_slice(posix_rule.as_bytes());
    out.push(b'\n');
    Some(out)
}

/// Write a synthetic TZif2 file for `iana_id` under `<runtime_dir>/zoneinfo/<iana_id>` so both
/// glibc (`TZDIR=/run/lunet/zoneinfo`) and Chromium/CEF ICU accept `TZ=<iana_id>`.
/// Returns the host file path on success. Only writes into an existing `runtime_dir`.
pub fn write_synthetic_tzif2(
    runtime_dir: &Path,
    iana_id: &str,
    posix_rule: &str,
) -> std::io::Result<PathBuf> {
    if !runtime_dir.is_dir() || !usable_iana_zone_id(iana_id) {
        return Err(std::io::ErrorKind::InvalidInput.into());
    }
    let Some(bytes) = encode_synthetic_tzif2(posix_rule) else {
        return Err(std::io::ErrorKind::InvalidInput.into());
    };
    let dest = runtime_dir.join(RUNTIME_ZONEINFO_DIR).join(iana_id);
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = dest.with_extension("tzif.tmp");
    let _ = std::fs::remove_file(&tmp);
    std::fs::write(&tmp, &bytes)?;
    std::fs::rename(&tmp, &dest).inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })?;
    Ok(dest)
}

/// Resolve the POSIX TZ rule for `device` (`posix_rule` when valid, else fixed UTC offset).
pub fn fallback_posix_rule(device: &DeviceLocale) -> Option<String> {
    device
        .posix_rule
        .as_deref()
        .filter(|rule| valid_posix_rule(rule))
        .map(str::to_string)
        .or_else(|| device.utc_offset_secs.and_then(posix_fixed_offset))
}

/// Guest `LANG` (always) and `TZ` (when it can be served) for `device` on `rootfs`.
pub fn guest_env(device: &DeviceLocale, rootfs: &impl RootfsLocaleData) -> Vec<(String, String)> {
    let lang = device
        .language_tag
        .as_deref()
        .and_then(posix_locale_name)
        .filter(|name| rootfs.has_utf8_locale(name))
        .map(|name| format!("{name}.UTF-8"))
        .unwrap_or_else(|| FALLBACK_LANG.to_string());
    let mut env = vec![("LANG".to_string(), lang)];
    let zone = device
        .time_zone
        .as_deref()
        .filter(|id| usable_iana_zone_id(id) && rootfs.has_zoneinfo(id))
        .map(str::to_string)
        .or_else(|| fallback_posix_rule(device));
    if let Some(tz) = zone {
        env.push(("TZ".to_string(), tz));
    }
    env
}

/// Binds of the Android font directories for which `host_dir_exists` is true.
pub fn android_font_binds(host_dir_exists: impl Fn(&str) -> bool) -> Vec<Bind> {
    ANDROID_FONT_DIRS
        .iter()
        .filter(|(host, _)| host_dir_exists(host))
        .map(|(host, guest)| Bind {
            host: (*host).to_string(),
            guest: (*guest).to_string(),
        })
        .collect()
}

/// File in the session runtime dir (host `files/guest/run`, the app's own directory) that tells
/// the app's diagnostics what the last session start gave the guest: `requested=<tag>` (the
/// [`LOCALE_ENV`] value, empty when unset), `lang=<LANG>` and `fallback=1` when that is
/// [`FALLBACK_LANG`]. Holds no paths or user data.
pub const RESULT_FILE: &str = "guest_locale";
/// Longest value written to [`RESULT_FILE`]; longer or odd values are cut to this safe charset.
const MAX_RESULT_VALUE: usize = 64;

/// Writes [`RESULT_FILE`] into `runtime_dir` (temp file, then rename). Only into a directory that
/// already exists, so plans built for tests or other hosts never create anything.
pub fn record_result(
    runtime_dir: &Path,
    requested: Option<&str>,
    lang: &str,
) -> std::io::Result<()> {
    if !runtime_dir.is_dir() {
        return Err(std::io::ErrorKind::NotFound.into());
    }
    let clean = |value: &str| -> String {
        value
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '@'))
            .take(MAX_RESULT_VALUE)
            .collect()
    };
    let body = format!(
        "requested={}\nlang={}\nfallback={}\n",
        requested.map(clean).unwrap_or_default(),
        clean(lang),
        u8::from(lang == FALLBACK_LANG)
    );
    // The runtime dir is bound into the guest (`/run/lunet`), so never write through whatever sits
    // at the temp name (a stale file or a symlink): drop it, then create a fresh file exclusively.
    let tmp = runtime_dir.join(".guest_locale.tmp");
    let _ = std::fs::remove_file(&tmp);
    let written = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&tmp)
        .and_then(|mut file| std::io::Write::write_all(&mut file, body.as_bytes()));
    if let Err(error) = written {
        let _ = std::fs::remove_file(&tmp);
        return Err(error);
    }
    std::fs::rename(&tmp, runtime_dir.join(RESULT_FILE)).inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })
}

#[cfg(test)]
#[path = "guest_locale_tests.rs"]
mod tests;

#[cfg(test)]
type LocaleFixture<'a> = (&'a str, &'a [(usize, &'a [u8])]);

#[cfg(test)]
pub(crate) fn write_synthetic_archive_for_test(
    path: &Path,
    locales: &[LocaleFixture<'_>],
) {
    let header_len = 56u32;
    let namehash_offset = header_len;
    let namehash_size = locales.len() as u32 + 1;
    let string_offset = namehash_offset + namehash_size * 12;

    let mut strings = Vec::new();
    let mut name_offsets = Vec::with_capacity(locales.len());
    for (name, _) in locales {
        name_offsets.push(string_offset + strings.len() as u32);
        strings.extend_from_slice(name.as_bytes());
        strings.push(0);
    }

    // Align locrecent table to 4 bytes after the string table.
    let mut locrec_table_offset = string_offset + strings.len() as u32;
    while !locrec_table_offset.is_multiple_of(4) {
        strings.push(0);
        locrec_table_offset += 1;
    }

    let mut locrec_bytes = Vec::new();
    let mut blobs = Vec::new();
    let mut locrec_offsets = Vec::with_capacity(locales.len());
    let data_base = locrec_table_offset + (locales.len() * LOCRECENT_SIZE) as u32;

    for (_, categories) in locales {
        if categories.is_empty() {
            // Deleted / tombstone entry.
            locrec_offsets.push(0u32);
            locrec_bytes.extend_from_slice(&[0u8; LOCRECENT_SIZE]);
            continue;
        }
        locrec_offsets.push(locrec_table_offset + locrec_bytes.len() as u32);
        let mut rec = [0u8; LOCRECENT_SIZE];
        rec[0..4].copy_from_slice(&1u32.to_le_bytes()); // refs = 1
        for &(idx, data) in *categories {
            let off = data_base + blobs.len() as u32;
            let len = data.len() as u32;
            blobs.extend_from_slice(data);
            let slot = 4 + idx * 8;
            rec[slot..slot + 4].copy_from_slice(&off.to_le_bytes());
            rec[slot + 4..slot + 8].copy_from_slice(&len.to_le_bytes());
        }
        locrec_bytes.extend_from_slice(&rec);
    }

    let mut out = Vec::new();
    for word in [
        AR_MAGIC,
        0,
        namehash_offset,
        locales.len() as u32,
        namehash_size,
        string_offset,
        strings.len() as u32,
        strings.len() as u32,
        locrec_table_offset,
        locales.len() as u32,
        locales.len() as u32,
        0,
        0,
        0,
    ] {
        out.extend_from_slice(&word.to_le_bytes());
    }
    for (&name_off, &locrec_off) in name_offsets.iter().zip(&locrec_offsets) {
        out.extend_from_slice(&0x1234_5678u32.to_le_bytes());
        out.extend_from_slice(&name_off.to_le_bytes());
        out.extend_from_slice(&locrec_off.to_le_bytes());
    }
    out.extend_from_slice(&[0u8; 12]); // empty hash slot
    out.extend_from_slice(&strings);
    out.extend_from_slice(&locrec_bytes);
    out.extend_from_slice(&blobs);

    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).expect("archive parent");
    }
    std::fs::write(path, out).expect("write synthetic archive");
}

#[cfg(test)]
mod archive_extract_tests {
    use super::*;

    fn scratch(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "lunet-locale-extract-{tag}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("scratch dir");
        dir
    }

    fn all_category_blobs(prefix: &str) -> Vec<(usize, Vec<u8>)> {
        let mut out: Vec<(usize, Vec<u8>)> = ARCHIVE_CATEGORIES
            .iter()
            .map(|&(idx, rel)| (idx, format!("{prefix}:{idx}:{rel}").into_bytes()))
            .collect();
        // Also populate index 6 (__LC_ALL) to verify extraction skips it cleanly.
        out.push((6, format!("{prefix}:6:LC_ALL_AGGREGATE").into_bytes()));
        out
    }

    #[test]
    fn extract_archive_locale_writes_all_12_categories_and_sys_lc_messages() {
        let root = scratch("all12");
        let archive = root.join("locale-archive");
        let out_dir = root.join("out");

        let zh_owned = all_category_blobs("zh");
        let zh_refs: Vec<(usize, &[u8])> = zh_owned
            .iter()
            .map(|(i, b)| (*i, b.as_slice()))
            .collect();
        let en_owned = all_category_blobs("en");
        let en_refs: Vec<(usize, &[u8])> = en_owned
            .iter()
            .map(|(i, b)| (*i, b.as_slice()))
            .collect();
        write_synthetic_archive_for_test(
            &archive,
            &[
                ("zh_CN.utf8", &zh_refs),
                ("en_US.UTF-8", &en_refs),
                ("ja_JP.utf8", &[]), // deleted tombstone
            ],
        );

        // Requesting zh_CN.UTF-8 matches zh_CN.utf8 in the archive and extracts into zh_CN.utf8.
        assert!(extract_archive_locale(&archive, "zh_CN.UTF-8", &out_dir).expect("extract zh"));
        let zh_dir = out_dir.join("zh_CN.utf8");
        for (idx, rel) in ARCHIVE_CATEGORIES {
            let expected = format!("zh:{idx}:{rel}").into_bytes();
            assert_eq!(
                std::fs::read(zh_dir.join(rel)).expect(rel),
                expected,
                "category {idx} ({rel})"
            );
        }
        assert!(zh_dir.join("LC_MESSAGES/SYS_LC_MESSAGES").is_file());
        assert!(!zh_dir.join("LC_ALL").exists(), "index 6 (__LC_ALL) must be skipped");
        #[cfg(unix)]
        assert_eq!(
            std::fs::read_link(out_dir.join("zh_CN.UTF-8")).expect("alias symlink"),
            Path::new("zh_CN.utf8")
        );

        // Requesting en_US.UTF-8 when archive stores en_US.UTF-8 still normalizes directory to en_US.utf8.
        assert!(extract_archive_locale(&archive, "en_US.UTF-8", &out_dir).expect("extract en"));
        let en_dir = out_dir.join("en_US.utf8");
        assert_eq!(
            std::fs::read(en_dir.join("LC_MESSAGES/SYS_LC_MESSAGES")).expect("en msg"),
            b"en:5:LC_MESSAGES/SYS_LC_MESSAGES"
        );

        // Missing or deleted locale returns Ok(false) without creating directories.
        assert!(!extract_archive_locale(&archive, "fr_FR.UTF-8", &out_dir).expect("missing"));
        assert!(!out_dir.join("fr_FR.utf8").exists());
        assert!(!extract_archive_locale(&archive, "ja_JP.UTF-8", &out_dir).expect("deleted"));
        assert!(!out_dir.join("ja_JP.utf8").exists());

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn extract_archive_locale_caches_until_archive_or_files_change() {
        let root = scratch("cache");
        let archive = root.join("locale-archive");
        let out_dir = root.join("out");

        let v1 = all_category_blobs("v1");
        let v1_refs: Vec<(usize, &[u8])> = v1.iter().map(|(i, b)| (*i, b.as_slice())).collect();
        write_synthetic_archive_for_test(&archive, &[("zh_CN.utf8", &v1_refs)]);

        assert!(extract_archive_locale(&archive, "zh_CN.UTF-8", &out_dir).expect("first"));
        let ctype = out_dir.join("zh_CN.utf8/LC_CTYPE");
        let ident = out_dir.join("zh_CN.utf8/LC_IDENTIFICATION");
        assert_eq!(std::fs::read(&ctype).unwrap(), b"v1:0:LC_CTYPE");

        // Sentinel overwrite proves the cached fast-path returns Ok(true) without rewriting.
        std::fs::write(&ctype, b"cached-sentinel").unwrap();
        assert!(extract_archive_locale(&archive, "zh_CN.UTF-8", &out_dir).expect("cached"));
        assert_eq!(std::fs::read(&ctype).unwrap(), b"cached-sentinel");

        // Removing LC_IDENTIFICATION invalidates cache and re-extracts cleanly.
        std::fs::remove_file(&ident).unwrap();
        assert!(extract_archive_locale(&archive, "zh_CN.UTF-8", &out_dir).expect("re-extract"));
        assert_eq!(std::fs::read(&ctype).unwrap(), b"v1:0:LC_CTYPE");
        assert_eq!(std::fs::read(&ident).unwrap(), b"v1:12:LC_IDENTIFICATION");

        // Replacing the archive with a different size invalidates the stamp and refreshes files.
        let v2 = all_category_blobs("version2-longer");
        let v2_refs: Vec<(usize, &[u8])> = v2.iter().map(|(i, b)| (*i, b.as_slice())).collect();
        write_synthetic_archive_for_test(&archive, &[("zh_CN.utf8", &v2_refs)]);
        assert!(extract_archive_locale(&archive, "zh_CN.UTF-8", &out_dir).expect("refresh"));
        assert_eq!(std::fs::read(&ctype).unwrap(), b"version2-longer:0:LC_CTYPE");

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn extract_archive_locale_rejects_invalid_names_and_corrupted_bounds() {
        let root = scratch("invalid");
        let archive = root.join("locale-archive");
        let out_dir = root.join("out");

        let v1 = all_category_blobs("ok");
        let v1_refs: Vec<(usize, &[u8])> = v1.iter().map(|(i, b)| (*i, b.as_slice())).collect();
        write_synthetic_archive_for_test(&archive, &[("zh_CN.utf8", &v1_refs)]);

        for bad in ["", "../etc", "zh/CN", ".hidden", "zh..CN"] {
            let err = extract_archive_locale(&archive, bad, &out_dir).unwrap_err();
            assert_eq!(err.kind(), std::io::ErrorKind::InvalidInput, "{bad:?}");
        }

        // Corrupt the LC_CTYPE length inside locrecent to point past EOF.
        let mut raw = std::fs::read(&archive).unwrap();
        let locrec_off = u32::from_le_bytes(raw[32..36].try_into().unwrap()) as usize;
        // slot 0 len is at locrec_off + 4 + 4
        raw[locrec_off + 8..locrec_off + 12].copy_from_slice(&0x00ff_ffffu32.to_le_bytes());
        std::fs::write(&archive, raw).unwrap();

        let err = extract_archive_locale(&archive, "zh_CN.UTF-8", &out_dir).unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::InvalidData);
        assert!(
            !out_dir.join("zh_CN.utf8").exists(),
            "corrupted archive must not leave partial output"
        );

        let _ = std::fs::remove_dir_all(&root);
    }
}
