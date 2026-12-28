use ed25519_dalek::Signature;
use semver::Version;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{cmp::Ordering, fs, io::Write, path::Path};

use crate::update_config::{Config, MAX_DOCUMENT, decode};

pub const MAX_ZIP: u64 = 512 * 1024 * 1024;
pub const CURRENT: &str = env!("CARGO_PKG_VERSION");
const CONTEXT: &[u8] = b"lunet-update-v1\0";

#[derive(Clone, Copy, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Channel {
    Stable,
    Beta,
}

impl Channel {
    pub fn feeds(self, config: &Config) -> Result<&[String], String> {
        match self {
            Self::Stable => Ok(&config.feeds.stable),
            Self::Beta => config
                .feeds
                .beta
                .as_deref()
                .ok_or_else(|| "此版本未启用测试通道".into()),
        }
    }

    pub fn id(self) -> &'static str {
        match self {
            Self::Stable => "stable",
            Self::Beta => "beta",
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Envelope {
    manifest: String,
    signature: String,
}

#[derive(Deserialize, Debug)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    schema: u8,
    target: String,
    pub channel: Channel,
    pub revision: i64,
    pub notes: String,
    pub app: Package,
}

#[derive(Deserialize, Debug)]
#[serde(deny_unknown_fields)]
pub struct Package {
    pub version: String,
    pub size: u64,
    pub sha256: String,
    pub urls: Vec<String>,
}

/// The exact signed bytes are passed to the independent installer for verification.
#[derive(Debug)]
pub struct Release {
    pub doc: Manifest,
    pub envelope: Vec<u8>,
    pub id: String,
    version: Version,
}

impl Release {
    pub fn verify(config: &Config, channel: Channel, bytes: Vec<u8>) -> Result<Self, String> {
        let release = Self::authenticate(config, channel, bytes)?;
        if config.sources(&release.doc.app.urls)? != config.sources(channel.feeds(config)?)? {
            return Err("更新包的来源顺序与通道配置不同".into());
        }
        Ok(release)
    }

    fn authenticate(config: &Config, channel: Channel, bytes: Vec<u8>) -> Result<Self, String> {
        if bytes.len() > MAX_DOCUMENT as usize {
            return Err("更新清单超过 64 KiB".into());
        }
        channel.feeds(config)?;
        let wire: Envelope = serde_json::from_slice(&bytes).map_err(|_| "更新清单封装无效")?;
        let message = [CONTEXT, wire.manifest.as_bytes()].concat();
        config
            .key()?
            .verify_strict(&message, &Signature::from_bytes(&decode(&wire.signature)?))
            .map_err(|_| "更新清单签名不匹配")?;
        let doc: Manifest = serde_json::from_str(&wire.manifest).map_err(|_| "更新清单内容无效")?;
        if doc.schema != 1
            || doc.target != "windows-x64"
            || doc.channel != channel
            || doc.revision <= 0
            || doc.notes.len() > 4096
            || !(1..=MAX_ZIP).contains(&doc.app.size)
            || doc.app.version.len() > 128
        {
            return Err("清单版本、平台、更新通道或包大小不符".into());
        }
        let version = Version::parse(&doc.app.version).map_err(|_| "更新版本号无效")?;
        if channel == Channel::Stable && !version.pre.is_empty() {
            return Err("稳定通道不能安装预发布版".into());
        }
        decode::<32>(&doc.app.sha256)?;
        Ok(Self {
            doc,
            envelope: bytes,
            id: hex::encode(Sha256::digest(&message)),
            version,
        })
    }

    pub fn newer(&self) -> bool {
        self.version
            .cmp_precedence(&Version::parse(CURRENT).expect("Cargo version"))
            .is_gt()
    }

    /// Same-revision conflicts and higher revisions that point to older packages are rejected
    /// even when both manifests have valid signatures.
    pub fn compare(&self, other: &Self) -> Result<Ordering, String> {
        let order = self.doc.revision.cmp(&other.doc.revision);
        let versions = self.version.cmp_precedence(&other.version);
        if order == Ordering::Equal && self.id != other.id {
            return Err("相同修订号的更新清单不一致".into());
        }
        if versions != Ordering::Equal && order != versions {
            return Err("更新清单的版本倒退".into());
        }
        if versions == Ordering::Equal && self.doc.app.sha256 != other.doc.app.sha256 {
            return Err("相同版本的安装包摘要不一致".into());
        }
        Ok(order)
    }

    /// The floor is shared across state directories. Hold the update cache lock during this call.
    pub fn remember(&self, config: &Config, cache: &Path) -> Result<(), String> {
        let channel = self.doc.channel;
        // A separately signed distribution has a different root of trust.
        let key = hex::encode(config.key()?.as_bytes());
        let path = cache.join(format!("{key}-{}.json", channel.id()));
        if path.try_exists().map_err(|e| e.to_string())? {
            // A newer build may have retired a mirror. Authenticate the old
            // revision without ever using its URLs to start a download.
            let previous = Self::authenticate(
                config,
                channel,
                crate::control::read_bounded(&path, MAX_DOCUMENT)?,
            )?;
            match self.compare(&previous)? {
                Ordering::Less => return Err("更新来源落后于已验证的清单，请稍后重试".into()),
                Ordering::Equal => return Ok(()),
                Ordering::Greater => {}
            }
        }
        atomic_write(&path, &self.envelope)
    }
}

pub fn atomic_write(path: &Path, data: &[u8]) -> Result<(), String> {
    let temp = path.with_extension(format!("{}.tmp", uuid::Uuid::new_v4()));
    let mut file = fs::File::create_new(&temp).map_err(|e| e.to_string())?;
    let result = file.write_all(data).and_then(|()| file.sync_all());
    drop(file);
    result
        .and_then(|()| fs::rename(&temp, path))
        .map_err(|error| {
            let _ = fs::remove_file(&temp);
            format!("更新记录无法保存（{error}）")
        })
}
