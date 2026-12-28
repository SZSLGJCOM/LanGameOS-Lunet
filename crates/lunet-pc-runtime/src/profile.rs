//! Per-game configuration profiles.
//!
//! A profile captures the knobs a single title needs: DXVK/VKD3D toggles, an optional driver
//! override, a local-vs-SOFA preference, and extra environment variables. Profiles never touch the
//! launcher-owned reserved keys (see [`crate::launcher::RESERVED_ENV`]); that keeps the LD_PRELOAD
//! and ICD invariants un-overridable from game config.

use std::collections::BTreeMap;

use crate::gpu::DriverCandidate;
use crate::launcher::RESERVED_ENV;
use crate::route::UserPreference;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GameProfile {
    pub app_id: u32,
    pub dxvk: bool,
    pub vkd3d: bool,
    pub driver_override: Option<DriverCandidate>,
    pub preference: UserPreference,
    pub env_overrides: Vec<(String, String)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProfileError {
    ReservedEnvKey(String),
    EmptyEnvKey,
    DuplicateEnvKey(String),
}

impl GameProfile {
    /// Sensible defaults for an unknown DX11 title: DXVK on, VKD3D off, automatic routing.
    pub fn default_for(app_id: u32) -> Self {
        Self {
            app_id,
            dxvk: true,
            vkd3d: false,
            driver_override: None,
            preference: UserPreference::Auto,
            env_overrides: Vec::new(),
        }
    }

    pub fn validate(&self) -> Result<(), ProfileError> {
        let mut seen = std::collections::BTreeSet::new();
        for (k, _) in &self.env_overrides {
            if k.trim().is_empty() {
                return Err(ProfileError::EmptyEnvKey);
            }
            if RESERVED_ENV.contains(&k.as_str()) {
                return Err(ProfileError::ReservedEnvKey(k.clone()));
            }
            if !seen.insert(k.as_str()) {
                return Err(ProfileError::DuplicateEnvKey(k.clone()));
            }
        }
        Ok(())
    }

    /// Apply the profile's DLL toggles and env overrides onto a base environment.
    pub fn apply(&self, base: &mut BTreeMap<String, String>) -> Result<(), ProfileError> {
        self.validate()?;
        let mut overrides = Vec::new();
        if self.dxvk {
            overrides.push("d3d11,dxgi=n,b");
        }
        if self.vkd3d {
            overrides.push("d3d12,d3d12core=n,b");
        }
        if !overrides.is_empty() {
            base.insert("WINEDLLOVERRIDES".into(), overrides.join(";"));
        }
        for (k, v) in &self.env_overrides {
            base.insert(k.clone(), v.clone());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_profile_enables_dxvk_only() {
        let p = GameProfile::default_for(570);
        assert!(p.dxvk && !p.vkd3d);
        let mut env = BTreeMap::new();
        p.apply(&mut env).expect("apply");
        assert_eq!(env["WINEDLLOVERRIDES"], "d3d11,dxgi=n,b");
    }

    #[test]
    fn dxvk_and_vkd3d_combine() {
        let mut p = GameProfile::default_for(1);
        p.vkd3d = true;
        let mut env = BTreeMap::new();
        p.apply(&mut env).expect("apply");
        assert_eq!(
            env["WINEDLLOVERRIDES"],
            "d3d11,dxgi=n,b;d3d12,d3d12core=n,b"
        );
    }

    #[test]
    fn env_overrides_apply_but_reserved_keys_are_rejected() {
        let mut p = GameProfile::default_for(1);
        p.env_overrides = vec![("DXVK_HUD".into(), "fps".into())];
        let mut env = BTreeMap::new();
        p.apply(&mut env).expect("apply");
        assert_eq!(env["DXVK_HUD"], "fps");

        p.env_overrides = vec![("VK_ICD_FILENAMES".into(), "/x".into())];
        assert_eq!(
            p.validate(),
            Err(ProfileError::ReservedEnvKey("VK_ICD_FILENAMES".into()))
        );
    }

    #[test]
    fn duplicate_env_keys_are_rejected() {
        let mut p = GameProfile::default_for(1);
        p.env_overrides = vec![("A".into(), "1".into()), ("A".into(), "2".into())];
        assert_eq!(p.validate(), Err(ProfileError::DuplicateEnvKey("A".into())));
    }
}
