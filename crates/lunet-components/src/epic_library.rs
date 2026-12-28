//! Epic library model for the Epic launcher backend: card data, launch mode, launcher state
//! machine and the `epic_*` error codes. Route independent: nothing here talks to Epic's
//! services or starts a launcher; it only reads the launcher's `.item` manifests that
//! [`super::scan_epic`] already lists and decides how each title can start.
//!
//! Mounted as `title_library::epic` (from `title_library.rs`), so it reuses that module's private
//! manifest helpers and the crate root stays untouched.
//!
//! Extra manifest fields read here (`CatalogNamespace`, `CatalogItemId`, `AppVersionString`,
//! `InstallSize`, `bRequiresAuth`) are names seen in the launcher's own `.item` files; every one
//! is optional. Leave a card field empty when the launcher omits or changes it.

use super::{manifest_files, resolve_epic_item, EpicItem, MAX_MANIFEST};
use crate::direct_launch::DirectLaunchErrorKind;
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::Read;
use std::path::Path;

/// Whether an Epic launcher can be started on this device (component installed and its
/// readiness profile ready). Decides what a title that needs the launcher shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LauncherPresence {
    Missing,
    Available,
}

/// How a title starts.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum EpicLaunchMode {
    /// `epicDirect`: the game's executable under the pinned Wine, no launcher.
    Direct,
    /// Through the Epic launcher (it passes the exchange code / ownership token).
    ViaLauncher,
    /// Cannot start; the card's `error` says why.
    Blocked,
}

/// Error codes of the Epic backend, in the `launch_error` style (snake_case, stable on the wire).
/// The last four are the existing direct-launch codes, kept identical so the UI maps them once.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EpicErrorKind {
    LauncherMissing,
    LauncherExited,
    LauncherPresentUnavailable,
    NotSignedIn,
    SignInFailed,
    SignInCancelled,
    TokenStoreUnavailable,
    Network,
    LibrarySyncFailed,
    InstallFailed,
    UpdateRequired,
    OfflineUnavailable,
    CloudSaveConflict,
    LauncherRequired,
    AntiCheat,
    SpaceInsufficient,
    InstallIncomplete,
}

impl EpicErrorKind {
    pub const ALL: [Self; 17] = [
        Self::LauncherMissing,
        Self::LauncherExited,
        Self::LauncherPresentUnavailable,
        Self::NotSignedIn,
        Self::SignInFailed,
        Self::SignInCancelled,
        Self::TokenStoreUnavailable,
        Self::Network,
        Self::LibrarySyncFailed,
        Self::InstallFailed,
        Self::UpdateRequired,
        Self::OfflineUnavailable,
        Self::CloudSaveConflict,
        Self::LauncherRequired,
        Self::AntiCheat,
        Self::SpaceInsufficient,
        Self::InstallIncomplete,
    ];

    pub fn code(self) -> &'static str {
        match self {
            Self::LauncherMissing => "epic_launcher_missing",
            Self::LauncherExited => "epic_launcher_exited",
            Self::LauncherPresentUnavailable => "epic_launcher_present_unavailable",
            Self::NotSignedIn => "epic_not_signed_in",
            Self::SignInFailed => "epic_sign_in_failed",
            Self::SignInCancelled => "epic_sign_in_cancelled",
            Self::TokenStoreUnavailable => "epic_token_store_unavailable",
            Self::Network => "epic_network",
            Self::LibrarySyncFailed => "epic_library_sync_failed",
            Self::InstallFailed => "epic_install_failed",
            Self::UpdateRequired => "epic_update_required",
            Self::OfflineUnavailable => "epic_offline_unavailable",
            Self::CloudSaveConflict => "epic_cloud_save_conflict",
            Self::LauncherRequired => "launcher_required",
            Self::AntiCheat => "anti_cheat",
            Self::SpaceInsufficient => "space_insufficient",
            Self::InstallIncomplete => "install_incomplete",
        }
    }

    pub fn from_code(code: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|k| k.code() == code)
    }

    /// A retry (same button) can succeed without the player changing anything on the device.
    pub fn retryable(self) -> bool {
        match self {
            Self::LauncherExited
            | Self::LauncherPresentUnavailable
            | Self::SignInFailed
            | Self::SignInCancelled
            | Self::Network
            | Self::LibrarySyncFailed
            | Self::InstallFailed => true,
            Self::LauncherMissing
            | Self::NotSignedIn
            | Self::TokenStoreUnavailable
            | Self::UpdateRequired
            | Self::OfflineUnavailable
            | Self::CloudSaveConflict
            | Self::LauncherRequired
            | Self::AntiCheat
            | Self::SpaceInsufficient
            | Self::InstallIncomplete => false,
        }
    }
}

/// Optional catalog fields of an `.item` manifest, read next to [`EpicItem`].
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
struct EpicMeta {
    catalog_namespace: Option<String>,
    catalog_item_id: Option<String>,
    app_version_string: Option<String>,
    install_size: Option<u64>,
    #[serde(rename = "bRequiresAuth")]
    requires_auth: Option<bool>,
}

/// One Epic title as the UI's card shows it (Epic tab, home wall, 「全部游戏」).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EpicCard {
    /// `AppName`; also the `game` of an `epicDirect` launch spec.
    pub app_name: String,
    pub title: String,
    pub namespace: Option<String>,
    pub catalog_item_id: Option<String>,
    pub version: Option<String>,
    pub install_size: Option<u64>,
    /// Host path of the install folder ("" when the manifest names none that exists).
    pub install_dir: String,
    pub launch: EpicLaunchMode,
    /// The game signs in to Epic Online Services on start (manifest `bRequiresAuth`). A direct
    /// start gives it no exchange code, so it may stop before its first frame.
    pub requires_auth: bool,
    pub error: Option<&'static str>,
    pub detail: Option<String>,
}

/// Every Epic title of one library directory; `invalid` as in [`super::TitleScan`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EpicLibrary {
    pub cards: Vec<EpicCard>,
    pub invalid: Vec<String>,
}

fn read_text(path: &Path) -> Result<String, String> {
    let mut text = String::new();
    fs::File::open(path)
        .and_then(|f| f.take(MAX_MANIFEST + 1).read_to_string(&mut text))
        .map_err(|e| e.to_string())?;
    if text.len() as u64 > MAX_MANIFEST {
        return Err("清单过大".into());
    }
    Ok(text.trim_start_matches('\u{feff}').to_owned())
}

fn non_empty(value: Option<String>) -> Option<String> {
    value.map(|v| v.trim().to_owned()).filter(|v| !v.is_empty())
}

/// Resolve only the selected card using the same first-manifest rule as the library.
/// The official client handles entitlement and installation. Neither LaunchCommand nor a
/// path from the imported Windows installation is part of the activation request.
/// https://dev.epicgames.com/docs/epic-games-store/protocol-activation
pub fn activation(epic_dir: &Path, app_name: &str) -> Result<Option<String>, String> {
    if !super::real_dir(epic_dir) || !super::real_dir(&epic_dir.join(super::EPIC_MANIFESTS)) {
        return Err("Epic 清单目录不可用，请重新扫描游戏库".to_owned());
    }
    for path in manifest_files(epic_dir) {
        let Ok(text) = read_text(&path) else { continue };
        let Ok(item) = EpicItem::parse(&text) else { continue };
        if item.app_name != app_name || !item.is_title() {
            continue;
        }
        // A direct launch refuses online-only games before checking the PE. For the
        // launcher path still enforce all title, path, install and anti-cheat checks.
        super::epic_install(epic_dir, &item)
            .and_then(|install| super::checked_epic_title(install, &item))
            .map_err(|err| err.detail)?;
        let meta = serde_json::from_str::<EpicMeta>(&text).unwrap_or_default();
        let (Some(namespace), Some(catalog)) = (meta.catalog_namespace, meta.catalog_item_id) else {
            return Ok(None);
        };
        // Separators are fixed. Never accept query strings, encoded separators or switches.
        if ![namespace.as_str(), catalog.as_str(), app_name].into_iter().all(|id| {
            (1..=255).contains(&id.len()) && id.as_bytes()[0].is_ascii_alphanumeric()
                && id.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_' | b'.'))
        }) {
            return Ok(None);
        }
        return Ok(Some(format!("com.epicgames.launcher://apps/{namespace}%3A{catalog}%3A{app_name}?action=launch")));
    }
    Err("找不到对应的 Epic 游戏清单，请重新扫描游戏库".to_owned())
}

/// Launch mode and error of one resolved title. A title the launcher must start is
/// [`EpicLaunchMode::ViaLauncher`] only while a launcher is available; a direct-capable title
/// that signs in to Epic Online Services prefers the launcher when there is one.
fn decide(
    resolved: &Result<super::TitleLaunch, crate::direct_launch::DirectLaunchError>,
    requires_auth: bool,
    launcher: LauncherPresence,
) -> (EpicLaunchMode, Option<&'static str>, Option<String>) {
    match (resolved, launcher) {
        (Ok(_), LauncherPresence::Available) if requires_auth => (EpicLaunchMode::ViaLauncher, None, None),
        (Ok(_), _) => (EpicLaunchMode::Direct, None, None),
        (Err(e), LauncherPresence::Available) if e.kind == DirectLaunchErrorKind::LauncherRequired => {
            (EpicLaunchMode::ViaLauncher, None, None)
        }
        (Err(e), _) => (EpicLaunchMode::Blocked, Some(e.kind.code()), Some(e.detail.clone())),
    }
}

fn card(epic_dir: &Path, item: &EpicItem, meta: EpicMeta, launcher: LauncherPresence) -> EpicCard {
    let resolved = resolve_epic_item(epic_dir, item);
    let requires_auth = meta.requires_auth == Some(true);
    let install_dir = match &resolved {
        Ok(launch) => launch.install_dir.clone(),
        Err(_) => item
            .folders()
            .into_iter()
            .map(|f| epic_dir.join(f))
            .find(|p| super::real_dir(p))
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default(),
    };
    let (launch, error, detail) = decide(&resolved, requires_auth, launcher);
    EpicCard {
        app_name: item.app_name.clone(),
        title: item.title(),
        namespace: non_empty(meta.catalog_namespace),
        catalog_item_id: non_empty(meta.catalog_item_id),
        version: non_empty(meta.app_version_string),
        install_size: meta.install_size.filter(|s| *s > 0),
        install_dir,
        launch,
        requires_auth,
        error,
        detail,
    }
}

/// Cards for every Epic title in `epic_dir`, in the order and with the dedup rules of
/// [`super::scan_epic`]. A missing directory is an empty library.
pub fn library(epic_dir: &Path, launcher: LauncherPresence) -> EpicLibrary {
    let mut out = EpicLibrary::default();
    for path in manifest_files(epic_dir) {
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let parsed = read_text(&path).and_then(|text| {
            let item = EpicItem::parse(&text)?;
            // Catalog fields are best effort: a manifest whose extras do not parse still lists.
            let meta = serde_json::from_str::<EpicMeta>(&text).unwrap_or_default();
            Ok((item, meta))
        });
        let (item, meta) = match parsed {
            Ok(v) => v,
            Err(e) => {
                out.invalid.push(format!("{name}: {e}"));
                continue;
            }
        };
        if !item.is_title() || out.cards.iter().any(|c| c.app_name == item.app_name) {
            continue;
        }
        out.cards.push(card(epic_dir, &item, meta, launcher));
    }
    out
}

/// What the Epic backend is doing, as the Epic tab shows it (UI: `EpicLauncherState`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum EpicLauncherState {
    /// This device cannot run the launcher (tier / readiness).
    Unsupported,
    /// The launcher component is not installed; direct starts still work.
    LauncherMissing,
    SignedOut,
    SigningIn,
    /// Signed in, library not listed yet in this run.
    SignedIn {
        #[serde(rename = "displayName")]
        display_name: Option<String>,
    },
    Syncing,
    Installing {
        #[serde(rename = "appName")]
        app_name: String,
        percent: Option<u8>,
        #[serde(rename = "doneBytes")]
        done_bytes: Option<u64>,
        #[serde(rename = "totalBytes")]
        total_bytes: Option<u64>,
    },
    /// Signed in (or offline with a cached sign-in) and the library is listed: titles can start.
    Ready { offline: bool },
    Failed {
        error: &'static str,
        detail: Option<String>,
        retryable: bool,
    },
}

/// Inputs of the state machine (from the launcher observer, the player or the installer).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EpicEvent {
    LauncherInstalled,
    SignInStarted,
    SignedIn { display_name: Option<String> },
    SignedOut,
    SyncStarted,
    SyncDone { offline: bool },
    InstallProgress { app_name: String, percent: Option<u8>, done_bytes: Option<u64>, total_bytes: Option<u64> },
    InstallDone,
    Failure { kind: EpicErrorKind, detail: Option<String> },
    Retry,
}

impl EpicLauncherState {
    pub fn failed(kind: EpicErrorKind, detail: Option<String>) -> Self {
        Self::Failed { error: kind.code(), detail, retryable: kind.retryable() }
    }

    /// Next state, or `None` when `event` does not apply in this state (the caller keeps the
    /// current state and logs it). [`Self::Unsupported`] never changes.
    pub fn next(&self, event: EpicEvent) -> Option<Self> {
        use EpicEvent as E;
        use EpicLauncherState as S;
        Some(match (self, event) {
            (S::Unsupported, _) => return None,
            (S::LauncherMissing, E::LauncherInstalled) => S::SignedOut,
            (S::LauncherMissing, _) => return None,
            (S::SignedOut | S::Failed { .. }, E::SignInStarted) => S::SigningIn,
            (S::SigningIn, E::SignedIn { display_name }) => S::SignedIn { display_name },
            (_, E::SignedOut) => S::SignedOut,
            (S::SignedIn { .. } | S::Ready { .. }, E::SyncStarted) => S::Syncing,
            (S::Syncing, E::SyncDone { offline }) => S::Ready { offline },
            (S::Ready { .. } | S::Installing { .. }, E::InstallProgress { app_name, percent, done_bytes, total_bytes }) => {
                S::Installing { app_name, percent: percent.map(|p| p.min(100)), done_bytes, total_bytes }
            }
            (S::Installing { .. }, E::InstallDone) => S::Ready { offline: false },
            (_, E::Failure { kind, detail }) => S::failed(kind, detail),
            // A retry re-checks the sign-in first; a cached sign-in moves on by itself.
            (S::Failed { .. }, E::Retry) => S::SignedOut,
            _ => return None,
        })
    }

    /// The Epic tab's 「进入 Epic 启动器」 works: a launcher exists, whatever the sign-in state
    /// (signing in happens inside the launcher).
    pub fn launcher_enterable(&self) -> bool {
        !matches!(self, Self::Unsupported | Self::LauncherMissing)
    }
}

#[cfg(test)]
#[path = "epic_library_tests.rs"]
mod tests;
