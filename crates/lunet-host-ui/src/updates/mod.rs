//! Signed Host updates. A renderer can select a channel and mirror, but it never
//! supplies a package, key, installation directory, command or executable name.
mod download;
mod install;
mod manifest;
#[cfg(test)]
mod tests;
#[cfg(all(windows, not(lunet_ui_missing_dist)))]
pub mod windows;
#[cfg(all(windows, not(lunet_ui_missing_dist)))]
mod winhttp;

use std::{
    fs::{self, File},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use manifest::{Channel, Release};
use serde::{Deserialize, Serialize};
use url::Url;

use crate::{
    control,
    update_config::{Config, MAX_DOCUMENT},
};

fn embedded() -> Result<Option<Config>, String> {
    let bytes = include_bytes!(concat!(env!("OUT_DIR"), "/host-update.json"));
    if bytes.is_empty() {
        Ok(None)
    } else {
        Config::parse(bytes).map(Some)
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Selection {
    pub channel: Channel,
    pub source: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Check {
    id: String,
    version: String,
    size: u64,
    notes: String,
    source: String,
    newer: bool,
}

pub struct Pending {
    release: Release,
    urls: Vec<String>,
    source: String,
    offline: Option<PathBuf>,
}

impl Pending {
    fn check(&self) -> Check {
        Check {
            id: self.release.id.clone(),
            version: self.release.doc.app.version.clone(),
            size: self.release.doc.app.size,
            notes: self.release.doc.notes.clone(),
            newer: self.release.newer(),
            source: self.source.clone(),
        }
    }
}

fn filename(url: &str, extension: &str) -> Result<String, String> {
    let parsed = Url::parse(url).map_err(|_| "更新地址无效")?;
    let name = parsed.path().rsplit('/').next().unwrap_or("");
    let stem = name.split('.').next().unwrap_or("").to_ascii_uppercase();
    if !name.ends_with(extension)
        || name.len() > 160
        || !name
            .as_bytes()
            .first()
            .is_some_and(u8::is_ascii_alphanumeric)
        || !name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
        || matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || (stem.len() == 4
            && (stem.starts_with("COM") || stem.starts_with("LPT"))
            && stem.ends_with(|c: char| c.is_ascii_digit()))
    {
        return Err("离线包或镜像文件名无效".into());
    }
    Ok(name.to_owned())
}

fn cache_lock(cache: &Path) -> Result<File, String> {
    control::reject_link(cache)?;
    fs::create_dir_all(cache).map_err(|e| e.to_string())?;
    let path = cache.join("updates.lock");
    control::reject_link(&path)?;
    let lock = File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(path)
        .map_err(|e| e.to_string())?;
    lock.try_lock().map_err(|_| "另一个窗口正在更新")?;
    Ok(lock)
}

struct Candidate {
    index: usize,
    latency: Duration,
    release: Release,
}

/// Use the newest authenticated revision even when an older mirror responds first.
/// A user's preferred mirror takes priority for downloads, with fallback on failure.
fn choose(mut candidates: Vec<Candidate>, preferred: Option<usize>) -> Result<Candidate, String> {
    candidates.sort_by_key(|c| {
        (
            std::cmp::Reverse(c.release.doc.revision),
            Some(c.index) != preferred,
            c.latency,
        )
    });
    let best = candidates.first().ok_or("没有可用的更新来源")?;
    for other in candidates.iter().skip(1) {
        best.release.compare(&other.release)?;
    }
    Ok(candidates.remove(0))
}

fn check_sources(
    config: &Config,
    selection: &Selection,
    offline_dir: &Path,
    fetch: impl Fn(&str) -> Result<Vec<u8>, String> + Sync,
) -> Result<Pending, String> {
    let channel = selection.channel;
    let feeds = channel.feeds(config)?;
    if selection.source == "offline" {
        control::reject_link(offline_dir)?;
        let path = offline_dir.join(filename(&feeds[0], ".json")?);
        let bytes = control::read_bounded(&path, MAX_DOCUMENT)?;
        let release = Release::verify(config, channel, bytes)?;
        let file = offline_dir.join(filename(&release.doc.app.urls[0], ".zip")?);
        return Ok(Pending {
            release,
            urls: vec![],
            source: "离线包".into(),
            offline: Some(file),
        });
    }

    let mut sources = feeds.to_vec();
    let mut custom = None;
    let preferred = match selection.source.as_str() {
        "auto" => None,
        source if source.starts_with("https://") => {
            let url = config.url(source)?;
            if url.query().is_some() {
                return Err("自定义镜像清单地址不能带查询参数".into());
            }
            custom = Some(url);
            sources.push(source.to_owned());
            Some(feeds.len())
        }
        source => Some(
            source
                .parse::<usize>()
                .ok()
                .filter(|&i| i < feeds.len())
                .ok_or("无效的更新来源")?,
        ),
    };

    let results = std::thread::scope(|scope| {
        let workers: Vec<_> = sources
            .iter()
            .enumerate()
            .map(|(index, source)| {
                let fetch = &fetch;
                scope.spawn(move || {
                    let start = Instant::now();
                    let release = Release::verify(config, channel, fetch(source)?)?;
                    Ok::<_, String>(Candidate {
                        index,
                        latency: start.elapsed(),
                        release,
                    })
                })
            })
            .collect();
        workers
            .into_iter()
            .map(|worker| worker.join().unwrap_or_else(|_| Err("检查更新异常".into())))
            .collect::<Vec<_>>()
    });
    let mut valid = Vec::new();
    let mut errors = Vec::new();
    for result in results {
        match result {
            Ok(candidate) => valid.push(candidate),
            Err(error) => errors.push(error),
        }
    }
    if valid.is_empty() {
        errors.dedup();
        return Err(format!("检查更新失败，{}", errors.join("。")));
    }
    let best = choose(valid, preferred)?;
    let mut urls = best.release.doc.app.urls.clone();
    if best.index < urls.len() && best.index < feeds.len() {
        let first = urls.remove(best.index);
        urls.insert(0, first);
    }
    if let Some(base) = custom.filter(|_| best.index == feeds.len()) {
        let name = filename(&urls[0], ".zip")?;
        let artifact = base
            .join(&name)
            .map_err(|_| "自定义镜像地址无效")?
            .to_string();
        config.url(&artifact)?;
        urls.insert(0, artifact);
    }
    let source = config
        .url(&sources[best.index])?
        .domain()
        .unwrap_or_default()
        .to_owned();
    Ok(Pending {
        release: best.release,
        urls,
        source,
        offline: None,
    })
}
