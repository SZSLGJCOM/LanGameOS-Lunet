//! Three-layer guest filesystem: a read-only, digest-addressed **base** (components), a
//! **runtime** layer (Lunet scripts and config) and a **userdata** layer (Steam data, Wine
//! prefixes, FEX config). Directory conventions agreed with Lunet 转译运行时:
//!
//! - `filesDir/components/<name>/<version>-<sha-prefix>/`, read-only once unpacked;
//! - `filesDir/userdata/wine/<prefix-id>/` and `filesDir/userdata/fex/`;
//! - each is bound into the guest at the **same absolute path** (never remapped to `~/.wine`);
//! - `WINEPREFIX` is passed explicitly and nothing relies on `HOME`.
//!
//! The prefix-id ↔ template-version mapping belongs to 转译运行时; this module only owns the
//! directories. `/opt/p26` is being retired and is only consulted by [`resolve_tool`].

use crate::Bind;
use std::path::{Path, PathBuf};

/// Length of the digest prefix in a component directory name.
pub const SHA_PREFIX_LEN: usize = 12;
/// Marker file (under `filesDir`) naming the active layout.
pub const LAYOUT_MARKER: &str = "rootfs-layout";
pub const MARKER_THREE_LAYER: &str = "three-layer-v1";
pub const MARKER_SINGLE_TREE: &str = "single-tree";
/// Guest mount points for the Steam userdata (Steam self-updates, so its install is userdata).
pub const GUEST_STEAM_DIR: &str = "/opt/steam";
pub const GUEST_HOME: &str = "/home/lunet";
/// Guest mount point of the runtime layer, and the retired location searched as a fallback.
pub const GUEST_RUNTIME: &str = "/opt/lunet";
pub const LEGACY_RUNTIME: &str = "/opt/p26";
/// Driver smoke results, relative to `filesDir`.
pub const DRIVER_SMOKE_DIR: &str = "userdata/drivers/smoke";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LayoutMode {
    SingleTree,
    ThreeLayer,
}

impl LayoutMode {
    /// A missing or unknown marker means the old single tree: never guess forward.
    pub fn from_marker(text: Option<&str>) -> Self {
        match text.map(str::trim) {
            Some(MARKER_THREE_LAYER) => Self::ThreeLayer,
            _ => Self::SingleTree,
        }
    }

    pub fn marker(self) -> &'static str {
        match self {
            Self::SingleTree => MARKER_SINGLE_TREE,
            Self::ThreeLayer => MARKER_THREE_LAYER,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LayoutError {
    BadName(String),
    BadDigest,
    BadDescriptor(&'static str),
}

/// Wine prefix id: `[a-z0-9._-]{1,64}`, not starting with `.`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrefixId(String);

impl PrefixId {
    pub fn new(id: &str) -> Result<Self, LayoutError> {
        valid_name(id).map(|()| Self(id.to_owned()))
    }
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

fn valid_name(s: &str) -> Result<(), LayoutError> {
    let ok = !s.is_empty()
        && s.len() <= 64
        && !s.starts_with('.')
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"._-".contains(&b));
    if ok {
        Ok(())
    } else {
        Err(LayoutError::BadName(s.to_owned()))
    }
}

/// How a component reaches the device. Which files must be trampolines in `nativeLibraryDir`
/// waits on 转译运行时's probe, so it is data (the descriptor), not code.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Delivery {
    /// Shipped in the APK; the named files live in `nativeLibraryDir`.
    ApkNative { files: Vec<String> },
    /// Downloaded and unpacked under `components/`.
    Downloadable,
}

/// What a component is; a Vulkan driver pair lives under `components/<name>/<version>-<sha>/`
/// like any other component.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ComponentKind {
    Generic,
    VulkanDriver,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ComponentDescriptor {
    pub kind: ComponentKind,
    pub name: String,
    pub version: String,
    /// Lower-case hex sha256 of the component archive.
    pub sha256: String,
    pub delivery: Delivery,
}

impl ComponentDescriptor {
    /// Parses `key=value` lines: `name`, `version`, `sha256`, `delivery=apk-native|download`,
    /// optional `kind=generic|vulkan-driver`,
    /// and repeated `native_file=` entries (only with `apk-native`).
    pub fn parse(text: &str) -> Result<Self, LayoutError> {
        let mut pairs = Vec::new();
        for line in text
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty() && !l.starts_with('#'))
        {
            let (k, v) = line
                .split_once('=')
                .ok_or(LayoutError::BadDescriptor("line"))?;
            pairs.push((k.trim(), v.trim().to_owned()));
        }
        let get = |key: &'static str| {
            let v = pairs
                .iter()
                .find(|(k, _)| *k == key)
                .map(|(_, v)| v.clone());
            v.ok_or(LayoutError::BadDescriptor(key))
        };
        let files: Vec<String> = pairs
            .iter()
            .filter(|(k, _)| *k == "native_file")
            .map(|(_, v)| v.clone())
            .collect();
        let bad_file = |f: &String| !f.starts_with("lib") || !f.ends_with(".so") || f.contains('/');
        let delivery = match get("delivery")?.as_str() {
            "apk-native" if !files.iter().any(bad_file) => Delivery::ApkNative { files },
            "download" if files.is_empty() => Delivery::Downloadable,
            "apk-native" | "download" => return Err(LayoutError::BadDescriptor("native_file")),
            _ => return Err(LayoutError::BadDescriptor("delivery")),
        };
        let (name, version, sha256) = (get("name")?, get("version")?, get("sha256")?);
        valid_name(&name)?;
        valid_name(&version)?;
        let hex = |b: u8| b.is_ascii_digit() || (b'a'..=b'f').contains(&b);
        if sha256.len() != 64 || !sha256.bytes().all(hex) {
            return Err(LayoutError::BadDigest);
        }
        let kind = match pairs
            .iter()
            .find(|(k, _)| *k == "kind")
            .map(|(_, v)| v.as_str())
        {
            None | Some("generic") => ComponentKind::Generic,
            Some("vulkan-driver") => ComponentKind::VulkanDriver,
            Some(_) => return Err(LayoutError::BadDescriptor("kind")),
        };
        Ok(Self {
            kind,
            name,
            version,
            sha256,
            delivery,
        })
    }

    /// `<version>-<sha-prefix>`.
    pub fn dir_name(&self) -> String {
        format!("{}-{}", self.version, &self.sha256[..SHA_PREFIX_LEN])
    }
}

/// Typed host paths, all under the app's `filesDir`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Layout {
    files_dir: PathBuf,
}

impl Layout {
    pub fn new(files_dir: impl Into<PathBuf>) -> Self {
        Self {
            files_dir: files_dir.into(),
        }
    }
    pub fn files_dir(&self) -> &Path {
        &self.files_dir
    }
    pub fn marker(&self) -> PathBuf {
        self.files_dir.join(LAYOUT_MARKER)
    }
    /// Base layer of one component; `None` for APK-native components.
    pub fn component_dir(&self, d: &ComponentDescriptor) -> Option<PathBuf> {
        let dir = self.files_dir.join("components").join(&d.name);
        matches!(d.delivery, Delivery::Downloadable).then(|| dir.join(d.dir_name()))
    }
    pub fn runtime(&self) -> PathBuf {
        self.files_dir.join("runtime")
    }
    pub fn userdata(&self) -> PathBuf {
        self.files_dir.join("userdata")
    }
    pub fn steam(&self) -> PathBuf {
        self.userdata().join("steam")
    }
    pub fn home(&self) -> PathBuf {
        self.userdata().join("home")
    }
    pub fn fex(&self) -> PathBuf {
        self.userdata().join("fex")
    }
    pub fn wine_prefix(&self, id: &PrefixId) -> PathBuf {
        self.userdata().join("wine").join(id.as_str())
    }
    /// Copy-only migration backups.
    pub fn backups(&self) -> PathBuf {
        self.files_dir.join("layout-backup")
    }

    /// PRoot binds for a three-layer session. Components, the Wine prefix and FEX config keep
    /// their host absolute path inside the guest; Steam and home go to their fixed guest paths.
    pub fn bind_plan(
        &self,
        components: &[ComponentDescriptor],
        prefix: Option<&PrefixId>,
    ) -> Vec<Bind> {
        let s = |p: PathBuf| guest_str(&p);
        let to = |host: String, guest: String| Bind { host, guest };
        let mut binds = vec![
            to(s(self.runtime()), GUEST_RUNTIME.into()),
            to(s(self.steam()), GUEST_STEAM_DIR.into()),
            to(s(self.home()), GUEST_HOME.into()),
        ];
        let same = components.iter().filter_map(|c| self.component_dir(c));
        let same = same
            .chain([self.fex()])
            .chain(prefix.map(|p| self.wine_prefix(p)));
        binds.extend(same.map(|p| to(s(p.clone()), s(p))));
        binds
    }

    /// Session env, all absolute host paths (bound at the same path): `WINEPREFIX` when a
    /// prefix is chosen, and the three FEX locations. FEX treats a location without a trailing
    /// `/` as a file name (Config.cpp), so the directories always end in `/`.
    pub fn env(&self, prefix: Option<&PrefixId>) -> Vec<(String, String)> {
        let dir = |p: PathBuf| format!("{}/", guest_str(&p).trim_end_matches('/'));
        let mut env = vec![
            ("FEX_APP_CONFIG_LOCATION".to_owned(), dir(self.fex())),
            ("FEX_APP_DATA_LOCATION".to_owned(), dir(self.fex())),
            (
                "FEX_APP_CACHE_LOCATION".to_owned(),
                dir(self.fex().join("cache")),
            ),
        ];
        let wine = |p| guest_str(&self.wine_prefix(p));
        env.extend(prefix.map(|p| ("WINEPREFIX".to_owned(), wine(p))));
        env
    }

    /// Driver smoke result: `userdata/drivers/smoke/<pair_id>/<gpu_id>.json`. The gate logic
    /// reading it belongs to Lunet 骁龙驱动.
    pub fn driver_smoke(&self, pair_id: &str, gpu_id: &str) -> Result<PathBuf, LayoutError> {
        valid_name(pair_id)?;
        valid_name(gpu_id)?;
        let dir = self.files_dir.join(DRIVER_SMOKE_DIR).join(pair_id);
        Ok(dir.join(format!("{gpu_id}.json")))
    }
}

/// Base-layer step for the batch-3 rootfs build (planned, not run here): Ubuntu's
/// `mesa-vulkan-drivers` ICD is not ours, so both files are diverted with
/// `dpkg-divert --local --rename --add <path>` (reversible with `--remove --rename`, no deletion).
pub const BASE_VULKAN_DIVERTS: [&str; 2] = [
    "/usr/share/vulkan/icd.d/panfrost_icd.json",
    "/usr/lib/aarch64-linux-gnu/libvulkan_panfrost.so",
];

/// Loader env every launch path sets: only the product component's ICD json, so the loader
/// never scans `icd.d`. The json must sit under `components/` (same path in the guest).
pub fn vulkan_env(layout: &Layout, icd_json: &Path) -> Result<Vec<(String, String)>, LayoutError> {
    let ok = icd_json.starts_with(layout.files_dir.join("components"))
        && icd_json.extension().is_some_and(|e| e == "json")
        && !icd_json
            .components()
            .any(|c| c == std::path::Component::ParentDir);
    if !ok {
        return Err(LayoutError::BadDescriptor("icd"));
    }
    let v = guest_str(icd_json);
    Ok(vec![
        ("VK_ICD_FILENAMES".into(), v.clone()),
        ("VK_DRIVER_FILES".into(), v),
    ])
}

/// Guest/Android path string: always `/`-separated (host test builds may join with `\\`).
pub(crate) fn guest_str(p: &Path) -> String {
    p.to_string_lossy().replace('\\', "/")
}

/// Guest path of a runtime tool: `/opt/lunet/bin/<tool>` if present in the guest view, else the
/// retired `/opt/p26/bin/<tool>` (compat lookup only, nothing new is written there).
pub fn resolve_tool(tool: &str, exists: impl Fn(&str) -> bool) -> Option<String> {
    [GUEST_RUNTIME, LEGACY_RUNTIME]
        .iter()
        .map(|root| format!("{root}/bin/{tool}"))
        .find(|p| exists(p))
}

#[cfg(test)]
#[path = "rootfs_layout_tests.rs"]
mod tests;
