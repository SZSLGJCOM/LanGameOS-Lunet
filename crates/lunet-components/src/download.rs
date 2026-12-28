//! Resumable downloads into `<root>/downloads`.
//!
//! A `.part` file is paired with a `.part.json` sidecar naming the digest and size it belongs
//! to; a part whose sidecar is missing or names another payload is discarded instead of being
//! appended to. Range replies are accepted only when `Content-Range` starts exactly at the
//! requested offset and reports the manifest size. Integrity is checked later by the
//! transactional install, which hashes its own private copy.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::{ComponentError, Result};
use crate::manifest::ComponentManifest;
use crate::store::write_atomic;

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PartMeta {
    sha256: String,
    size: u64,
}

pub fn part_path(root: &Path, component: &ComponentManifest) -> PathBuf {
    root.join("downloads").join(format!("{}-{}.part", component.id, &component.sha256[..16]))
}

fn meta_path(part: &Path) -> PathBuf {
    let mut name = part.as_os_str().to_owned();
    name.push(".json");
    PathBuf::from(name)
}

/// Remove a part and its sidecar (after install, or when it cannot be trusted).
pub fn discard(root: &Path, component: &ComponentManifest) -> Result<()> {
    let part = part_path(root, component);
    for path in [meta_path(&part), part] {
        match fs::remove_file(&path) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e.into()),
            _ => {}
        }
    }
    Ok(())
}

/// Length of `part` when it can be resumed: its sidecar names this payload's digest and size,
/// and it is a regular file no longer than the payload.
fn trusted_part_len(part: &Path, component: &ComponentManifest) -> Option<u64> {
    let expected = PartMeta { sha256: component.sha256.clone(), size: component.size };
    let meta = fs::read(meta_path(part)).ok().and_then(|bytes| serde_json::from_slice::<PartMeta>(&bytes).ok())?;
    if meta != expected {
        return None;
    }
    let file = fs::symlink_metadata(part).ok()?;
    (file.is_file() && file.len() <= component.size).then_some(file.len())
}

/// Bytes of `component` already in a resumable part (the offset [`resume_offset`] would return),
/// 0 when there is none. Read-only: never creates or discards a part, so a status query can say
/// how much of a planned download is already on disk.
pub fn downloaded_bytes(root: &Path, component: &ComponentManifest) -> u64 {
    trusted_part_len(&part_path(root, component), component).unwrap_or(0)
}

/// Byte offset to resume from, creating a fresh part when none can be trusted.
pub fn resume_offset(root: &Path, component: &ComponentManifest) -> Result<u64> {
    let part = part_path(root, component);
    fs::create_dir_all(part.parent().expect("part has parent"))?;
    if let Some(len) = trusted_part_len(&part, component) {
        return Ok(len);
    }
    discard(root, component)?;
    let expected = PartMeta { sha256: component.sha256.clone(), size: component.size };
    write_atomic(&meta_path(&part), &serde_json::to_vec(&expected)?)?;
    File::create(&part)?.sync_all()?;
    Ok(0)
}

/// A source serves one volume per request. The part file and sidecar span the entire component.
#[derive(Debug, PartialEq, Eq)]
pub struct Volume {
    pub start: u64,
    pub size: u64,
    pub suffix: String,
}

impl Volume {
    /// Translate an absolute offset to the corresponding HTTP object (the last one at EOF).
    pub fn at(component: &ComponentManifest, offset: u64) -> Result<Self> {
        if offset > component.size {
            return Err(ComponentError::RangeMismatch("请求偏移超过组件大小".into()));
        }
        let Some(size) = component.part_size else {
            return Ok(Self { start: 0, size: component.size, suffix: String::new() });
        };
        let index = offset.min(component.size - 1) / size;
        let start = index * size;
        Ok(Self {
            start,
            size: size.min(component.size - start),
            suffix: format!(".part{:04}", index + 1),
        })
    }
}

/// What to do with the response to a request for `bytes=<requested>-`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RangeDecision {
    /// 206 continuing exactly at the requested offset: append.
    Append,
    /// 200 full body (server ignored Range): truncate and write from zero.
    Restart,
    /// 416 because the part already holds every byte.
    Complete,
}

pub fn decide(status: u16, content_range: Option<&str>, requested: u64, total: u64) -> Result<RangeDecision> {
    match status {
        200 => Ok(RangeDecision::Restart),
        206 => {
            let range = content_range.ok_or_else(|| ComponentError::RangeMismatch("206 缺少 Content-Range".into()))?;
            let (start, end, len) = parse_content_range(range)
                .ok_or_else(|| ComponentError::RangeMismatch(format!("无法解析 {range:?}")))?;
            if start != requested || len != total || end >= total || end < start {
                return Err(ComponentError::RangeMismatch(format!("请求 {requested}-，收到 {range}，期望总长 {total}")));
            }
            Ok(RangeDecision::Append)
        }
        416 if requested == total => Ok(RangeDecision::Complete),
        other => Err(ComponentError::HttpStatus(other)),
    }
}

fn parse_content_range(value: &str) -> Option<(u64, u64, u64)> {
    let rest = value.trim().strip_prefix("bytes ")?;
    let (span, len) = rest.split_once('/')?;
    let (start, end) = span.split_once('-')?;
    Some((start.trim().parse().ok()?, end.trim().parse().ok()?, len.trim().parse().ok()?))
}

/// One HTTP exchange: the caller issues `Range: bytes=<offset>-` (or no Range at 0).
pub trait RangeSource {
    fn open(&mut self, offset: u64) -> io::Result<(u16, Option<String>, Box<dyn Read + '_>)>;
}

/// Append a validated chunk stream to the part. Returns the new length. On a read error the
/// bytes already written stay in the part so the next attempt resumes there.
pub fn append(root: &Path, component: &ComponentManifest, decision: RangeDecision, body: &mut dyn Read) -> Result<u64> {
    let part = part_path(root, component);
    let mut file = match decision {
        RangeDecision::Complete => return Ok(fs::metadata(&part)?.len()),
        RangeDecision::Append => OpenOptions::new().append(true).open(&part)?,
        RangeDecision::Restart => OpenOptions::new().write(true).truncate(true).open(&part)?,
    };
    let mut written = file.metadata()?.len();
    let mut buf = vec![0u8; 64 * 1024];
    let outcome = loop {
        let n = match body.read(&mut buf) {
            Ok(0) => break Ok(()),
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => break Err(e),
        };
        if written + n as u64 > component.size {
            drop(file);
            discard(root, component)?;
            return Err(ComponentError::SizeMismatch { expected: component.size, found: written + n as u64 });
        }
        if let Err(e) = file.write_all(&buf[..n]) {
            break Err(e);
        }
        written += n as u64;
    };
    file.sync_all()?;
    outcome?;
    Ok(written)
}

/// Drive a whole download through `source`. Returns the part path once it holds `size` bytes.
pub fn download(root: &Path, component: &ComponentManifest, source: &mut dyn RangeSource) -> Result<PathBuf> {
    let offset = resume_offset(root, component)?;
    if offset < component.size {
        let (status, range, mut body) = source.open(offset)?;
        let decision = match decide(status, range.as_deref(), offset, component.size) {
            Ok(d) => d,
            Err(e @ ComponentError::RangeMismatch(_)) => {
                discard(root, component)?;
                return Err(e);
            }
            Err(e) => return Err(e),
        };
        let len = append(root, component, decision, &mut body)?;
        if len != component.size {
            return Err(ComponentError::Incomplete { have: len, total: component.size });
        }
    }
    Ok(part_path(root, component))
}
