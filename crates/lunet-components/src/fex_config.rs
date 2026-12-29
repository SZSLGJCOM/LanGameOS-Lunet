//! FEX configuration of a session, generated from the pinned snapshot.
//!
//! FEX reads `Config.json` (`{"Config": {...}}`) and per-application files under
//! `AppConfig/<executable>.json` from its configuration directory; `FEX_APP_CONFIG_LOCATION`
//! points it at another directory. Lunet writes that directory on the host per session type
//! (or per game), binds it read-only at [`GUEST_FEX_CONFIG_DIR`] and sets the variable, so the
//! guest's `$HOME/.fex-emu` is never touched and every option comes from one place: `RootFS`
//! from the pinned FEX rootfs component ([`fex_rootfs`]: the root its manifest entry names inside
//! the bound tree) and the preset/game `FEX_<OPTION>` values translated to
//! their config names. Only options in [`FEX_OPTIONS`] are written; other `FEX_*` variables stay
//! in the environment. FEX runs as its own process inside the guest; nothing here links it.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value, json};
use sha2_compat::{Digest, Sha256};

use crate::error::{ComponentError, Result};
use crate::manifest::{Slot, safe_name};
use crate::session::{GuestProfile, SessionSnapshot, fex_rootfs};
use crate::store::write_guest_file;

/// Guest directory the generated FEX configuration is bound to.
pub const GUEST_FEX_CONFIG_DIR: &str = "/opt/lunet/fex-config";
/// Environment variable naming FEX's configuration directory.
pub const FEX_CONFIG_ENV: &str = "FEX_APP_CONFIG_LOCATION";

/// `FEX_<OPTION>` environment key → FEX config option name (verified against FEX 2610).
pub const FEX_OPTIONS: &[(&str, &str)] = &[
    ("FEX_TSOENABLED", "TSOEnabled"),
    ("FEX_MULTIBLOCK", "Multiblock"),
    ("FEX_X87REDUCEDPRECISION", "X87ReducedPrecision"),
    ("FEX_DISKCACHE", "DiskCache"),
    ("FEX_DISKCACHEANONCACHING", "DiskCacheAnonCaching"),
    ("FEX_DISKCACHEMAXFILESIZE", "DiskCacheMaxFileSize"),
    ("FEX_DISKCACHEMEMORYSIZE", "DiskCacheMemorySize"),
    ("FEX_DISKCACHEPATH", "DiskCachePath"),
    ("FEX_DISKCACHEPRUNESTALEENTRIES", "DiskCachePruneStaleEntries"),
    ("FEX_HALFBARRIERTSOENABLED", "HalfBarrierTSOEnabled"),
    ("FEX_VECTORTSOENABLED", "VectorTSOEnabled"),
    ("FEX_MEMCPYSETTSOENABLED", "MemcpySetTSOEnabled"),
    ("FEX_SMALLTSCSCALE", "SmallTSCScale"),
    ("FEX_MAXINST", "MaxInst"),
    ("FEX_VOLATILEMETADATA", "VolatileMetadata"),
    ("FEX_MONOHACKS", "MonoHacks"),
    ("FEX_DYNAMICL1CACHE", "DynamicL1Cache"),
    ("FEX_HIDEHYBRID", "HideHybrid"),
    ("FEX_DISABLEL2CACHE", "DisableL2Cache"),
    ("FEX_DISABLETELEMETRY", "DisableTelemetry"),
    ("FEX_SMCCHECKS", "SMCChecks"),
    ("FEX_SILENTLOG", "SilentLog"),
];

/// Host directory of the FEX configuration of a session type or a game.
pub fn fex_config_dir(store_root: &Path, profile: GuestProfile, game: Option<&str>) -> PathBuf {
    let base = store_root.join("fex-config");
    match game {
        Some(id) => base.join(format!("{}.games", profile.name())).join(id),
        None => base.join(profile.name()),
    }
}

/// Separate opt-in runs without moving old cache files. FEX appends its own
/// machine and process hashes (including actual guest bitness) below this path.
/// The pinned entry and digest cover both the external interpreter and Wine's
/// ARM64EC/WoW64 DLLs. A new session ID or a relocated tree is not a new ABI.
fn managed_cache_key(snapshot: &SessionSnapshot, env: &BTreeMap<&str, &str>) -> String {
    let pins: BTreeMap<_, _> = snapshot
        .components
        .iter()
        .filter(|c| c.slot.is_rootfs() || matches!(c.slot,
            Slot::X86Emulator | Slot::FexDll | Slot::FexRootfs | Slot::FexRootfsDir |
            Slot::Wine | Slot::SteamProton | Slot::Dxvk | Slot::Vkd3d
        ))
        .map(|c| (c.slot.name(), (&c.id, &c.version, &c.sha256, &c.entry)))
        .collect();
    let mut options: BTreeMap<_, _> = env
        .iter()
        .filter_map(|(&key, &value)| {
            (key.starts_with("FEX_") || matches!(key,
                "WINEARCH" | "PROTON_USE_ARM64" | "LUNET_X86_TRANSLATOR" |
                "LUNET_X86_EMULATOR" | "LUNET_FEX_DLL_DIR" | "LUNET_WINE"
            )).then_some((key, value))
        })
        .collect();
    // A reader with a zero write budget must still find the warmed cache.
    options.remove("FEX_DISKCACHEMAXFILESIZE");
    options.remove("FEX_DISKCACHEMEMORYSIZE");
    options.entry("FEX_DISKCACHEANONCACHING").or_insert("0");
    // The shim owns prefix template selection and per-title TSO/SMC changes.
    // Hash the compiled-in shim, not the user's prefix or any installed tree.
    let shim = format!("{:x}", Sha256::digest(crate::guest_scripts::WINE_SHIM.as_bytes()));
    let key = json!([snapshot.profile, snapshot.game, pins, options, shim]);
    format!("lunet-v1-{:x}", Sha256::digest(key.to_string().as_bytes()))
}

/// `Config.json` contents for `snapshot` and the session's FEX environment `env`.
pub fn config_json(snapshot: &SessionSnapshot, env: &[(String, String)]) -> Value {
    let mut config = Map::new();
    if let Some(rootfs) = fex_rootfs(snapshot) {
        config.insert("RootFS".into(), json!(rootfs));
    }
    let values: BTreeMap<&str, &str> = env.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
    let managed = values.get("LUNET_FEX_CACHE_DIR").copied().filter(|d| !d.is_empty());
    let custom = values.contains_key("FEX_DISKCACHEPATH");
    if custom || managed.is_some() {
        // The FEX 2610 writer can retain locks across Wine's fork. Enabling
        // caching remains an explicit choice, even for a custom directory.
        config.insert("DiskCache".into(), json!("0"));
        config.insert("DiskCacheAnonCaching".into(), json!("0"));
        // FEX recursively removes sibling directories with a different machine
        // hash. Only the generated directory belongs exclusively to this build.
        config.insert("DiskCachePruneStaleEntries".into(), json!(if custom { "0" } else { "1" }));
    }
    if let Some(cache_dir) = managed.filter(|_| !custom) {
        // FEX appends the machine hash without inserting a path separator.
        let mut path = format!("{}/", cache_dir.trim_end_matches('/'));
        // Keep the parent clear of FEX's pruning even when the option is
        // supplied in a different spelling by a per-game configuration.
        if values.get("FEX_DISKCACHE").is_some_and(|&v| v != "0") {
            path.push_str(&managed_cache_key(snapshot, &values));
            path.push('/');
        }
        config.insert("DiskCachePath".into(), json!(path));
    }
    for (key, option) in FEX_OPTIONS {
        if let Some(value) = values.get(key) {
            config.insert((*option).into(), json!(value));
        }
    }
    json!({ "Config": config })
}

/// A PRoot bind (host, guest) and the environment entry that exposes the config.
pub type Exposure = ((String, String), (String, String));

/// Refresh `Config.json` for the session in `dir` when its contents change and
/// return the bind and environment entry that expose it. `None` when neither `X86Emulator` nor
/// `FexDll` (ARM64EC/WoW64 in-process FEX) is pinned.
pub fn write_config(
    dir: &Path,
    snapshot: &SessionSnapshot,
    env: &[(String, String)],
) -> Result<Option<Exposure>> {
    if snapshot.get(Slot::X86Emulator).is_none() && snapshot.get(Slot::FexDll).is_none() {
        return Ok(None);
    }
    if let Some(game) = snapshot.game.as_ref().filter(|g| !safe_name(g, 64)) {
        return Err(ComponentError::InvalidGameConfig(format!("游戏 id 非法：{game:?}")));
    }
    fs::create_dir_all(dir)?;
    let bytes = serde_json::to_vec_pretty(&config_json(snapshot, env))?;
    write_guest_file(&dir.join("Config.json"), &bytes, None)?;
    Ok(Some((
        (dir.to_string_lossy().into_owned(), GUEST_FEX_CONFIG_DIR.to_owned()),
        (FEX_CONFIG_ENV.to_owned(), format!("{GUEST_FEX_CONFIG_DIR}/")),
    )))
}

#[cfg(test)]
mod fex_config_option_tests {
    use super::*;
    use crate::session::Pinned;

    fn pinned_session() -> SessionSnapshot {
        let components = [Slot::X86Emulator, Slot::FexDll, Slot::Wine, Slot::FexRootfsDir]
            .into_iter()
            .map(|slot| Pinned {
                id: slot.name().to_owned(),
                slot,
                version: "1".into(),
                sha256: crate::tests::sha(slot.name().as_bytes()),
                entry: None,
                payload: "payload".into(),
                tree: "tree".into(),
            })
            .collect();
        SessionSnapshot {
            session: "s1".into(),
            profile: GuestProfile::Steam,
            game: Some("570".into()),
            components,
        }
    }

    #[test]
    fn repeated_launch_reuses_config_until_an_option_changes() {
        use std::time::{Duration, UNIX_EPOCH};

        let dir = crate::tests::scratch();
        let path = dir.join("Config.json");
        let snapshot = pinned_session();
        let launch = |tso: &str| {
            write_config(&dir, &snapshot, &[("FEX_TSOENABLED".into(), tso.into())]).unwrap().unwrap()
        };
        let first = launch("1");
        let stamp = UNIX_EPOCH + Duration::from_secs(1_000_000_000);
        fs::File::options().write(true).open(&path).unwrap().set_modified(stamp).unwrap();
        assert_eq!(launch("1"), first);
        assert_eq!(path.metadata().unwrap().modified().unwrap(), stamp);

        launch("0");
        let updated: Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
        assert_eq!(updated["Config"]["TSOEnabled"], "0");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn opt_in_is_scoped_to_the_pinned_runtime_and_effective_translator_options() {
        let snapshot = pinned_session();
        let mut env = vec![
            ("LUNET_FEX_CACHE_DIR".into(), "/opt/lunet/cache/fex/game-570//".into()),
            ("FEX_DISKCACHE".into(), "1".into()),
            ("FEX_TSOENABLED".into(), "0".into()),
        ];
        fn path(snapshot: &SessionSnapshot, env: &[(String, String)]) -> String {
            config_json(snapshot, env)["Config"]["DiskCachePath"].as_str().unwrap().to_owned()
        }
        let original = path(&snapshot, &env);
        assert!(original.starts_with("/opt/lunet/cache/fex/game-570/lunet-v1-"));
        assert!(original.ends_with('/'));
        for (disk, memory) in [("0", "0"), ("10485760", "524288")] {
            let mut budget = env.clone();
            budget.push(("FEX_DISKCACHEMAXFILESIZE".into(), disk.into()));
            budget.push(("FEX_DISKCACHEMEMORYSIZE".into(), memory.into()));
            assert_eq!(path(&snapshot, &budget), original);
            let cfg = &config_json(&snapshot, &budget)["Config"];
            assert_eq!(cfg["DiskCacheMaxFileSize"], disk);
            assert_eq!(cfg["DiskCacheMemorySize"], memory);
        }
        let mut alternate = env.clone();
        alternate.push(("FEX_DISKCACHE".into(), "true".into()));
        assert!(path(&snapshot, &alternate).starts_with("/opt/lunet/cache/fex/game-570/lunet-v1-"));
        let mut next = snapshot.clone();
        next.session = "new-session".into();
        next.components.reverse();
        env.reverse();
        env.push(("DISPLAY".into(), ":2".into()));
        assert_eq!(path(&next, &env), original);
        for component in 0..next.components.len() {
            let mut upgraded = next.clone();
            upgraded.components[component].sha256 = crate::tests::sha(b"replacement");
            assert_ne!(path(&upgraded, &env), original);
        }
        assert_eq!(path(&next, &env), original);
        for (k, v) in [
            ("FEX_TSOENABLED", "1"),
            ("FEX_SMCCHECKS", "0"),
            ("FEX_DISKCACHEANONCACHING", "1"),
            ("PROTON_USE_ARM64", "1"),
            ("WINEARCH", "win32"),
        ] {
            let mut changed = env.clone();
            changed.push((k.into(), v.into()));
            assert_ne!(path(&snapshot, &changed), original, "{k}");
        }
    }

    #[test]
    fn fork_sensitive_cache_is_disabled_by_default_and_keeps_explicit_overrides() {
        let snapshot = pinned_session();
        let mut env = vec![("LUNET_FEX_CACHE_DIR".into(), "/opt/lunet/cache/fex/game-570".into())];
        assert_eq!(config_json(&snapshot, &env)["Config"]["DiskCache"], "0");
        env.push(("FEX_DISKCACHE".into(), "1".into()));
        assert_eq!(config_json(&snapshot, &env)["Config"]["DiskCacheAnonCaching"], "0");
        env.push(("FEX_DISKCACHEANONCACHING".into(), "1".into()));
        env.push(("FEX_DISKCACHEPATH".into(), "/my/cache/".into()));
        let cfg = &config_json(&snapshot, &env)["Config"];
        assert_eq!(cfg["DiskCache"], "1");
        assert_eq!(cfg["DiskCacheAnonCaching"], "1");
        assert_eq!(cfg["DiskCachePath"], "/my/cache/");
        assert_eq!(cfg["DiskCachePruneStaleEntries"], "0");
        env.retain(|(key, _)| key != "LUNET_FEX_CACHE_DIR");
        assert_eq!(config_json(&snapshot, &env)["Config"]["DiskCachePruneStaleEntries"], "0");
        for explicit in ["0", "1"] {
            env.push(("FEX_DISKCACHEPRUNESTALEENTRIES".into(), explicit.into()));
            assert_eq!(config_json(&snapshot, &env)["Config"]["DiskCachePruneStaleEntries"], explicit);
        }
    }

    #[test]
    fn hide_hybrid_and_disable_l2_cache_translate_to_fex_config_json() {
        let snapshot = SessionSnapshot {
            session: "s1".into(),
            profile: GuestProfile::Steam,
            game: Some("905340".into()),
            components: Vec::new(),
        };
        let env = vec![
            ("FEX_HIDEHYBRID".into(), "1".into()),
            ("FEX_DISABLEL2CACHE".into(), "0".into()),
        ];
        let json = config_json(&snapshot, &env);
        assert_eq!(json["Config"]["HideHybrid"], "1");
        assert_eq!(json["Config"]["DisableL2Cache"], "0");
    }
}
