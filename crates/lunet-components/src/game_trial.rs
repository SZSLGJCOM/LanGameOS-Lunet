//! What actually launched for one title. Content presentation is evidence for a
//! trial only. A player still has to confirm playability before using it as a rollback.
use std::{collections::BTreeMap, fs, path::{Path, PathBuf}};

use serde::{Deserialize, Serialize};

use crate::{
    error::{ComponentError, Result},
    game_config::GameConfig,
    manifest::{Slot, safe_name},
    session::{GuestProfile, SessionSnapshot},
    store::{State, write_atomic},
};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct GameTrial {
    pub game: String,
    /// Wall time is only a label for the player. Older recovery points have no date.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_at_ms: Option<u64>,
    pub driver: String,
    pub config: GameConfig,
    pub digests: BTreeMap<Slot, String>,
    pub versions: BTreeMap<Slot, String>,
}

fn path(root: &Path, game: &str) -> Result<PathBuf> {
    if !safe_name(game, 64) {
        return Err(ComponentError::InvalidGameConfig("游戏标识无效".into()));
    }
    Ok(root.join("game-trials").join(format!("{game}.json")))
}

impl GameTrial {
    pub fn from_launch(snapshot: &SessionSnapshot, effective: &GameConfig, driver: String) -> Option<Self> {
        let game = snapshot.game.clone()?;
        if !safe_name(&game, 64) || snapshot.profile == GuestProfile::Desktop {
            return None;
        }
        let mut config = effective.clone();
        let mut digests = BTreeMap::new();
        let mut versions = BTreeMap::new();
        // A Steam AppID may have legacy records in both profile directories.
        // Restore per-title runtime pins only, never the global boot environment.
        config.components.retain(|slot, _| !slot.is_rootfs());
        for pin in snapshot.components.iter().filter(|pin| !pin.slot.is_rootfs()) {
            config.components.insert(pin.slot, pin.id.clone());
            digests.insert(pin.slot, pin.sha256.clone());
            versions.insert(pin.slot, pin.version.clone());
        }
        config.validate(snapshot.profile).ok()?;
        let started_at_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH).ok()
            .and_then(|elapsed| u64::try_from(elapsed.as_millis()).ok());
        Some(Self { game, started_at_ms, driver, config, digests, versions })
    }

    /// The bridge bound bundled Sarek over the default DXVK tree. Pinning
    /// that hidden tree on restore would suppress Sarek on the next launch.
    pub fn used_sarek_overlay(&mut self) {
        self.config.components.remove(&Slot::Dxvk);
        self.digests.remove(&Slot::Dxvk);
        self.versions.remove(&Slot::Dxvk);
        self.driver.push_str(" | DXVK-Sarek（自动）");
    }

    pub fn record(&self, root: &Path) -> Result<()> {
        let file = path(root, &self.game)?;
        fs::create_dir_all(file.parent().unwrap())?;
        write_atomic(&file, &serde_json::to_vec(self)?)?;
        Ok(())
    }

    pub fn read(root: &Path, game: &str) -> Result<Option<Self>> {
        let file = path(root, game)?;
        let bytes = match fs::read(file) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            other => other?,
        };
        let trial: Self = serde_json::from_slice(&bytes)?;
        if trial.game != game {
            return Err(ComponentError::InvalidGameConfig("实玩记录不属于此游戏".into()));
        }
        Ok(Some(trial))
    }

    pub fn verify(&self, state: &State) -> Result<()> {
        self.config.validate(GuestProfile::Vkcube)?;
        if self.digests.len() != self.config.components.len() {
            return Err(ComponentError::InvalidGameConfig("组件记录不完整".into()));
        }
        for (slot, id) in &self.config.components {
            if !state.installed.get(id).is_some_and(|installed| {
                installed.slot == *slot && Some(&installed.sha256) == self.digests.get(slot)
            }) {
                return Err(ComponentError::InvalidGameConfig(format!(
                    "请先恢复实玩时的组件 {id}，当前未安装或内容已更改"
                )));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{session::Pinned, store::Installed};

    #[test]
    fn exact_title_and_payload_required_even_if_component_id_is_reused() {
        let root = crate::tests::scratch();
        let mut snapshot = SessionSnapshot {
            session: "s".into(),
            profile: GuestProfile::Vkcube,
            game: Some("570".into()),
            components: vec![Pinned {
                slot: Slot::Dxvk, id: "dxvk-1".into(), version: "1".into(),
                sha256: "a".repeat(64), entry: None, payload: root.join("file"), tree: root.join("tree"),
            }],
        };
        let trial = GameTrial::from_launch(&snapshot, &GameConfig::default(), "mali|panvk".into()).unwrap();
        trial.record(&root).unwrap();
        assert_eq!(GameTrial::read(&root, "570").unwrap(), Some(trial.clone()));
        let mut legacy = serde_json::to_value(&trial).unwrap();
        legacy.as_object_mut().unwrap().remove("startedAtMs");
        let restored: GameTrial = serde_json::from_value(legacy).unwrap();
        assert_eq!(restored.started_at_ms, None);
        assert_eq!(restored.config, trial.config);
        assert_eq!(restored.digests, trial.digests);
        assert!(GameTrial::read(&root, "571").unwrap().is_none());
        assert!(GameTrial::read(&root, "../570").is_err());
        let mut state = State::default();
        assert!(trial.verify(&state).is_err());
        state.installed.insert("dxvk-1".into(), Installed {
            slot: Slot::Dxvk, version: "1".into(), sha256: "a".repeat(64), size: 1,
        });
        trial.verify(&state).unwrap();
        state.installed.get_mut("dxvk-1").unwrap().sha256 = "b".repeat(64);
        assert!(trial.verify(&state).is_err());
        let mut overlaid = trial.clone();
        overlaid.used_sarek_overlay();
        assert!(!overlaid.config.components.contains_key(&Slot::Dxvk));
        assert!(!overlaid.versions.contains_key(&Slot::Dxvk));
        assert!(overlaid.driver.contains("Sarek"));
        overlaid.verify(&state).unwrap();
        snapshot.profile = GuestProfile::Steam;
        assert!(GameTrial::from_launch(&snapshot, &GameConfig::default(), "steam".into()).is_some());
        snapshot.profile = GuestProfile::Desktop;
        assert!(GameTrial::from_launch(&snapshot, &GameConfig::default(), "desktop".into()).is_none());
        fs::remove_dir_all(root).unwrap();
    }
}
