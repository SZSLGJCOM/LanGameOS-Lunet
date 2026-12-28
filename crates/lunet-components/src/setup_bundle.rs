//! A portable first-run configuration: exact catalog bytes, download sources and an optional
//! detached signature. Trust keys belong to the app configuration, never to an imported bundle.
//! A validated bundle replaces one file atomically; installed payloads and selections stay put.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use crate::error::{ComponentError, Result};
use crate::manifest::{Catalog, SourceConfig};
use crate::signature::{self, Verdict};
use crate::store::{self, Store};

mod update;
pub use update::{has_rollback, import_update, rollback};
pub(crate) use update::{SetupFiles, retained};

pub const FILE_NAME: &str = "setup.json";
pub const MAX_BYTES: usize = 1 << 20;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SetupBundle {
    schema: u32,
    /// Strings preserve the exact bytes covered by the detached catalog signature.
    catalog: String,
    sources: String,
    #[serde(default)]
    signature: Option<String>,
}

/// Review information contains hosts only, never credentials or full source URLs.
#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Preview {
    pub component_count: usize,
    /// Sum of catalog payload sizes, before installed components / tier selection are applied.
    pub download_bytes: u64,
    pub hosts: Vec<String>,
    pub signature: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub proxy_host: Option<String>,
}

/// Validate the complete configuration before presenting it for import. Existing signature
/// policy applies: configured keys require a valid signature; no keys reports `unsigned`.
pub fn preview(raw: &str, abi: &str, dev_http: bool, trusted_keys: &[String]) -> Result<Preview> {
    validated(raw, abi, dev_http, trusted_keys).map(|(preview, _)| preview)
}

fn validated(raw: &str, abi: &str, dev_http: bool, trusted_keys: &[String]) -> Result<(Preview, Catalog)> {
    if raw.len() > MAX_BYTES {
        return Err(ComponentError::InvalidInput(
            "安装配置不能超过 1 MiB".into(),
        ));
    }
    let bundle: SetupBundle = serde_json::from_str(raw)?;
    if bundle.schema != 1 {
        return Err(ComponentError::UnsupportedSchema(bundle.schema));
    }
    let verdict =
        signature::check_ed25519(&bundle.catalog, bundle.signature.as_deref(), trusted_keys)?;
    let catalog = Catalog::parse(&bundle.catalog, abi)?;
    if catalog.components.is_empty() {
        return Err(ComponentError::InvalidManifest(
            "安装配置中没有可用组件".into(),
        ));
    }
    let sources = SourceConfig::parse(&bundle.sources)?;
    if sources.offline_apk() && !matches!(verdict, Verdict::Verified(_)) {
        return Err(ComponentError::Signature("离线安装配置须通过内置公钥验签".into()));
    }
    let mut hosts = BTreeSet::new();
    let mut download_bytes = 0_u64;
    for component in &catalog.components {
        for url in sources.urls_for_with(component, dev_http)? {
            hosts.insert(download_host(&url).ok_or_else(|| {
                ComponentError::SourceNotConfigured(format!(
                    "{}（下载地址无效或含登录信息）",
                    component.source
                ))
            })?);
        }
        download_bytes = download_bytes
            .checked_add(component.size)
            .ok_or_else(|| ComponentError::InvalidManifest("组件总大小超出限制".into()))?;
    }
    let preview = Preview {
        component_count: catalog.components.len(),
        download_bytes,
        hosts: hosts.into_iter().collect(),
        signature: match verdict {
            Verdict::Unsigned => "unsigned",
            Verdict::Verified(_) => "verified",
        },
        proxy_host: sources.proxy_endpoint()?.map(|proxy| proxy.host),
    };
    Ok((preview, catalog))
}

/// Replace only the configuration after validation, refusing while any guest lease exists.
/// Caller serializes this with session creation (the JNI bridge holds `STORE_LOCK`).
pub fn import(
    store: &Store,
    raw: &str,
    abi: &str,
    dev_http: bool,
    trusted_keys: &[String],
) -> Result<Preview> {
    store.ensure_no_session()?;
    let preview = preview(raw, abi, dev_http, trusted_keys)?;
    store.recover()?;
    store::write_atomic(&store.root().join(FILE_NAME), raw.as_bytes())?;
    Ok(preview)
}

/// The existing source resolver owns scheme policy. At this import boundary, also require a
/// usable authority and reject URL userinfo, query / fragment bases and ambiguous backslashes.
fn download_host(url: &str) -> Option<String> {
    if url.contains(['?', '#', '\\']) || url.chars().any(char::is_control) {
        return None;
    }
    let (_, rest) = url.split_once("://")?;
    let authority = rest.split('/').next()?;
    if authority.contains('@') {
        return None;
    }
    let (host, port) = if let Some(rest) = authority.strip_prefix('[') {
        let (host, tail) = rest.split_once(']')?;
        host.parse::<std::net::Ipv6Addr>().ok()?;
        let port = if tail.is_empty() {
            None
        } else {
            Some(tail.strip_prefix(':')?)
        };
        (host, port)
    } else {
        let (host, port) = match authority.split_once(':') {
            Some((host, port)) => (host, Some(port)),
            None => (authority, None),
        };
        if host.is_empty()
            || !host
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-'))
        {
            return None;
        }
        (host, port)
    };
    if let Some(port) = port
        && (!port.bytes().all(|b| b.is_ascii_digit()) || port.parse::<u16>().ok()? == 0)
    {
        return None;
    }
    Some(host.to_ascii_lowercase())
}

#[cfg(test)]
#[path = "setup_bundle_tests.rs"]
mod tests;
