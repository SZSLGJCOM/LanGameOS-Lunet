//! One explicit rollback point per signed catalog update. Store transactions include both
//! setup files, so an interrupted restore never pairs an old catalog with a new state.

use std::collections::BTreeMap;
use std::fs;
use std::io;

use serde::{Deserialize, Serialize};
use sha2_compat::{Digest, Sha256};

use super::{FILE_NAME, MAX_BYTES, Preview, validated};
use crate::error::{ComponentError, Result};
use crate::manifest::{Catalog, Slot};
use crate::store::{Fault, Installed, State, Store, remove_if_present, write_atomic};

const BACKUP: &str = "setup-rollback.json";

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Backup {
    /// Bind the snapshot to the exact new configuration. A later manual import invalidates it.
    successor: String,
    setup: String,
    installed: BTreeMap<String, String>,
    selected: BTreeMap<Slot, String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct SetupFiles {
    setup: Option<String>,
    backup: Option<String>,
}

fn optional(store: &Store, name: &str, max: usize) -> Result<Option<String>> {
    let path = store.root().join(name);
    match fs::symlink_metadata(&path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Ok(meta) if meta.is_file() && meta.len() <= max as u64 => Ok(Some(fs::read_to_string(path)?)),
        Ok(_) => Err(ComponentError::InvalidInput(format!("组件配置文件异常：{name}"))),
        Err(e) => Err(e.into()),
    }
}

impl SetupFiles {
    pub(crate) fn read(store: &Store) -> Result<Self> {
        Ok(Self {
            setup: optional(store, FILE_NAME, MAX_BYTES)?,
            backup: optional(store, BACKUP, MAX_BYTES * 4)?,
        })
    }

    pub(crate) fn write(&self, store: &Store) -> Result<()> {
        for (name, contents) in [(BACKUP, &self.backup), (FILE_NAME, &self.setup)] {
            let path = store.root().join(name);
            if let Some(raw) = contents {
                write_atomic(&path, raw.as_bytes())?;
            } else {
                remove_if_present(&path)?;
            }
        }
        Ok(())
    }
}

fn digest(raw: &str) -> String {
    format!("{:x}", Sha256::digest(raw.as_bytes()))
}

fn load_backup(store: &Store) -> Result<Option<Backup>> {
    let Some(raw) = optional(store, BACKUP, MAX_BYTES * 4)? else { return Ok(None) };
    let saved: Backup = serde_json::from_str(&raw)?;
    let active = optional(store, FILE_NAME, MAX_BYTES)?;
    Ok(active.is_some_and(|raw| digest(&raw) == saved.successor).then_some(saved))
}

/// GC protects only the last snapshot. It never derives a file path from an unsigned record.
pub(crate) fn retained(store: &Store) -> Result<BTreeMap<String, String>> {
    Ok(load_backup(store)?.map(|b| b.installed).unwrap_or_default())
}

pub fn has_rollback(store: &Store) -> Result<bool> {
    Ok(load_backup(store)?.is_some())
}

fn signed(raw: &str, abi: &str, keys: &[String]) -> Result<(Preview, Catalog)> {
    if keys.is_empty() {
        return Err(ComponentError::Signature("更新和恢复需要预置公钥".into()));
    }
    validated(raw, abi, false, keys)
}

fn current_configuration(store: &Store) -> Result<Option<String>> {
    if let Some(raw) = optional(store, FILE_NAME, MAX_BYTES)? {
        return Ok(Some(raw));
    }
    // A store provisioned before setup.json used three separate files.
    let Some(catalog) = optional(store, "catalog.json", MAX_BYTES)? else { return Ok(None) };
    let sources = optional(store, "sources.json", MAX_BYTES)?;
    let signature = optional(store, "catalog.sig", 256)?;
    Ok(Some(serde_json::json!({
        "schema": 1, "catalog": catalog, "sources": sources, "signature": signature.as_deref().map(str::trim)
    }).to_string()))
}

fn check_holds(state: &State, target: &Catalog, current: Option<&Catalog>) -> Result<()> {
    for (id, sha) in &state.held {
        match target.get(id) {
            Ok(c) if &c.sha256 == sha => {}
            Err(_) if current.is_some_and(|catalog| catalog.get(id).is_err()) => {}
            _ => return Err(ComponentError::Held(id.clone())),
        }
    }
    Ok(())
}

/// Import a trusted HTTPS catalog after explicit consent. Preserve installed payloads and the
/// preceding setup, including when the publisher keeps an id but changes its digest.
pub fn import_update(store: &Store, raw: &str, abi: &str, keys: &[String]) -> Result<Preview> {
    store.ensure_no_session()?;
    store.recover()?;
    let (preview, next) = signed(raw, abi, keys)?;
    if preview.proxy_host.is_some() {
        return Err(ComponentError::InvalidInput("在线更新不能更改下载代理".into()));
    }
    let current = current_configuration(store)?;
    if current.as_deref() == Some(raw) {
        return Ok(preview);
    }
    let mut state = store.state()?;
    let old = current.as_ref().map(|s| signed(s, abi, keys).map(|(_, c)| c)).transpose()?;
    check_holds(&state, &next, old.as_ref())?;
    let mut installed = BTreeMap::new();
    for (id, item) in &state.installed {
        if let Some(c) = old.as_ref().and_then(|catalog| catalog.get(id).ok())
            && c.sha256 == item.sha256 && c.slot == item.slot && c.size == item.size
        {
            installed.insert(id.clone(), item.sha256.clone());
        }
        if let Ok(c) = next.get(id)
            && (c.slot != item.slot || (c.sha256 != item.sha256 && !installed.contains_key(id)))
        {
            return Err(ComponentError::InvalidInput(format!("请先完成或恢复上一次组件更新：{id}")));
        }
    }
    let selected = state.selected.iter().filter(|(_, id)| installed.contains_key(*id))
        .map(|(slot, id)| (*slot, id.clone())).collect();
    let backup = current.map(|setup| serde_json::to_string(&Backup {
        successor: digest(raw), setup, installed, selected,
    })).transpose()?;
    let files = SetupFiles { setup: Some(raw.to_owned()), backup };
    let unchanged = state.clone();
    store.replace_setup(&mut state, unchanged, files, &|_| Fault::None)?;
    Ok(preview)
}

/// Restore only components in the previous signed configuration. Games, prefixes, controls,
/// saves and unrelated selections are not part of this transaction.
pub fn rollback(store: &Store, abi: &str, keys: &[String]) -> Result<()> {
    store.ensure_no_session()?;
    store.recover()?;
    let saved = load_backup(store)?.ok_or_else(|| ComponentError::InvalidInput("没有可恢复的组件更新".into()))?;
    let raw = fs::read_to_string(store.root().join(FILE_NAME))?;
    let (_, current) = signed(&raw, abi, keys)?;
    let (_, old) = signed(&saved.setup, abi, keys)?;
    let mut state = store.state()?;
    check_holds(&state, &old, Some(&current))?;
    let mut next = state.clone();
    for (id, sha) in &saved.installed {
        let c = old.get(id)?;
        if &c.sha256 != sha {
            return Err(ComponentError::InvalidInput("上次安装记录与清单不一致".into()));
        }
        let path = store.root().join(Store::payload_rel(&c.id, &c.sha256));
        let meta = fs::symlink_metadata(&path)?;
        if !meta.is_file() || meta.len() != c.size {
            return Err(ComponentError::NotInstalled(id.clone()));
        }
        if let Some(now) = state.installed.get(id)
            && (now.slot != c.slot || &now.sha256 != sha || now.size != c.size)
        {
            let updated = current.get(id)?;
            if now.slot != updated.slot || now.sha256 != updated.sha256 || now.size != updated.size {
                return Err(ComponentError::InvalidInput(format!("当前安装记录与清单不一致：{id}")));
            }
        }
        // Verify every retained payload before changing the active state, including when an
        // older driver used a different id and no longer appeared in the newer catalog.
        if crate::extract::hash_file_with_size(&path)? != (c.size, c.sha256.clone()) {
            return Err(ComponentError::InvalidInput(format!("旧版本校验失败，已保留当前配置：{id}")));
        }
        next.installed.insert(id.clone(), Installed {
            sha256: c.sha256.clone(), size: c.size, slot: c.slot, version: c.version.clone(),
        });
    }
    for (slot, id) in &saved.selected {
        if !saved.installed.contains_key(id) || old.get(id)?.slot != *slot {
            return Err(ComponentError::InvalidInput("上次选择与组件清单不一致".into()));
        }
        let choice = next.selected.get(slot);
        // A different id may have been advertised in the old catalog but first installed by
        // this update. Only keep a later choice that was already installed before the update.
        if choice.is_none_or(|choice| !saved.installed.contains_key(choice)) {
            if let Some(choice) = choice && state.held.contains_key(choice) {
                return Err(ComponentError::Held(choice.clone()));
            }
            next.selected.insert(*slot, id.clone());
        }
    }
    let files = SetupFiles { setup: Some(saved.setup), backup: None };
    store.replace_setup(&mut state, next, files, &|_| Fault::None)
}

#[cfg(test)]
#[path = "update_tests.rs"]
mod tests;
