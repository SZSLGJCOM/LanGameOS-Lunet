//! Repeated zero-frame process exits of a Steam Windows title on this device. The record lives
//! outside game installations and prefixes. A frame only breaks a sequence of zero-frame exits.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha2_compat::{Digest, Sha256};

use crate::error::Result;
use crate::game_config::GameConfig;
use crate::library::AppManifest;
use crate::session::SessionSnapshot;
use crate::store::{remove_if_present, write_atomic};

const REPEAT_LIMIT: u8 = 2;

#[derive(Clone, Debug)]
pub struct DirectAttempt {
    app_id: u64,
    key: String,
}

impl DirectAttempt {
    /// An unknown build, an unversioned host, or a mismatched title cannot produce a match.
    pub fn new(
        manifest: &AppManifest,
        install: &Path,
        exe: &str,
        runtime: &str,
        driver: &str,
        snapshot: &SessionSnapshot,
        config: &GameConfig,
    ) -> Option<Self> {
        let app_id = manifest.app_id;
        let build_id = manifest.build_id.as_deref()?;
        if app_id == 0 || build_id.starts_with(['0', '+']) || build_id.parse::<u64>().is_err()
            || runtime.trim().is_empty() || driver.is_empty()
            || snapshot.game.as_deref()? != app_id.to_string()
        {
            return None;
        }
        let executable = install.join(exe);
        let metadata = fs::metadata(&executable).ok()?;
        if !metadata.is_file() {
            return None;
        }
        let modified = metadata.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?;
        let pins: Vec<_> = snapshot.components.iter().map(|p| {
            (p.slot.name(), &p.id, &p.version, &p.sha256)
        }).collect();
        let bytes = serde_json::to_vec(&(
            1, app_id, build_id, install, exe, metadata.len(), modified.as_secs(), modified.subsec_nanos(),
            runtime, driver, snapshot.profile.name(), pins, config,
        )).ok()?;
        let key = format!("{:x}", Sha256::digest(bytes));
        Some(Self { app_id, key })
    }

    pub fn repeated(&self, root: &Path, bridge_present: bool) -> Result<bool> {
        Ok(self.matching_count(root, bridge_present)? >= REPEAT_LIMIT)
    }

    /// Bind the attempt to the executable plan selected after native loader and VFS resolution.
    pub fn for_runtime(mut self, native_direct: bool) -> Self {
        self.key.push_str(if native_direct { "-native" } else { "-proot" });
        self
    }

    /// Call once after a natural process exit without any frame; user stops never reach here.
    pub fn record_zero_frame_exit(&self, root: &Path, bridge_present: bool) -> Result<()> {
        let count = self.matching_count(root, bridge_present)?.saturating_add(1).min(REPEAT_LIMIT);
        let path = record_path(root, self.app_id);
        fs::create_dir_all(path.parent().expect("Steam history directory"))?;
        let record = Record { key: self.key.clone(), bridge_present, count };
        Ok(write_atomic(&path, &serde_json::to_vec(&record)?)?)
    }

    pub fn saw_frame(&self, root: &Path, bridge_present: bool) -> Result<()> {
        if self.matching_count(root, bridge_present)? > 0 {
            forget(root, self.app_id)?;
        }
        Ok(())
    }

    fn matching_count(&self, root: &Path, bridge_present: bool) -> Result<u8> {
        Ok(read(root, self.app_id)?.filter(|r| {
            r.key == self.key && r.bridge_present == bridge_present
        }).map_or(0, |r| r.count))
    }
}

#[derive(Serialize, Deserialize)]
struct Record {
    key: String,
    bridge_present: bool,
    count: u8,
}

fn record_path(root: &Path, app_id: u64) -> PathBuf {
    root.join("launch-history").join("steam").join(format!("{app_id}.json"))
}

fn read(root: &Path, app_id: u64) -> Result<Option<Record>> {
    match fs::read(record_path(root, app_id)) {
        Ok(bytes) => Ok(Some(serde_json::from_slice(&bytes)?)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}

pub fn has_record(root: &Path, app_id: u64) -> bool {
    record_path(root, app_id).is_file()
}

pub fn forget(root: &Path, app_id: u64) -> Result<()> {
    Ok(remove_if_present(&record_path(root, app_id))?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::manifest::Slot;
    use crate::session::GuestProfile;
    use crate::session_tests::full_store;
    use crate::tier::GpuTier;

    #[test]
    fn only_the_same_two_observed_exits_affect_a_future_launch() {
        let (root, store, catalog) = full_store();
        fs::write(root.join("game.exe"), b"fixture").unwrap();
        let config = GameConfig::default();
        let snapshot = store.pin_session_for(&catalog, GpuTier::AdrenoA7xx, GuestProfile::Vkcube,
            "one", Some(("620", &config))).unwrap();
        let attempt = |id, build: &str, runtime, snapshot: &SessionSnapshot, cfg: &GameConfig| {
            let manifest = crate::library::parse_app_manifest(&format!(
                r#"AppState {{ appid {id} buildid "{build}" }}"#
            )).unwrap();
            DirectAttempt::new(&manifest, &root, "game.exe", runtime, "driver-a", snapshot, cfg)
        };
        assert!(attempt(570, "91", "os|apk", &snapshot, &config).is_none());
        for invalid_build in ["", "0", "+91", "unknown"] {
            assert!(attempt(620, invalid_build, "os|apk", &snapshot, &config).is_none());
        }
        let base = attempt(620, "91", "os|apk", &snapshot, &config).unwrap();
        let key = base.clone().for_runtime(true);
        key.record_zero_frame_exit(&root, false).unwrap();
        assert!(!key.repeated(&root, false).unwrap());
        key.saw_frame(&root, false).unwrap();
        assert!(!has_record(&root, 620));
        for _ in 0..2 { key.record_zero_frame_exit(&root, false).unwrap(); }
        assert!(key.repeated(&root, false).unwrap());
        assert!(!base.for_runtime(false).repeated(&root, false).unwrap());
        assert!(!key.repeated(&root, true).unwrap());
        assert!(!attempt(620, "92", "os|apk", &snapshot, &config).unwrap().for_runtime(true).repeated(&root, false).unwrap());
        assert!(!attempt(620, "91", "new-os|apk", &snapshot, &config).unwrap().for_runtime(true).repeated(&root, false).unwrap());
        let tuned = GameConfig { fps_limit: Some(45), ..config };
        assert!(!attempt(620, "91", "os|apk", &snapshot, &tuned).unwrap().for_runtime(true).repeated(&root, false).unwrap());
        let mut other = snapshot.clone();
        other.components.iter_mut().find(|p| p.slot == Slot::VulkanDriver).unwrap().sha256 = "aa".repeat(32);
        assert!(!attempt(620, "91", "os|apk", &other, &GameConfig::default()).unwrap().for_runtime(true).repeated(&root, false).unwrap());
        other.game = Some("570".into());
        let other_game = attempt(570, "91", "os|apk", &other, &GameConfig::default()).unwrap().for_runtime(true);
        assert!(!other_game.repeated(&root, false).unwrap());
        other_game.saw_frame(&root, false).unwrap();
        assert!(key.repeated(&root, false).unwrap());
        forget(&root, 620).unwrap();
        assert!(!key.repeated(&root, false).unwrap());
    }
}
