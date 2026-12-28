//! Read the Steam client's local records without treating them as login or entitlement state.

use super::{
    AppManifest, LibraryGame, Vdf, collect_games, load_recent, parse_vdf, plain_dir, read_vdf_file,
    visit_apps,
};
use serde::Serialize;
use std::collections::BTreeMap;
use std::path::Path;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ClientSnapshot {
    games: Vec<LibraryGame>,
    transfers: Vec<Transfer>,
    account: Option<Account>,
    recent_unavailable: bool,
}

#[derive(Serialize)]
enum Phase {
    Downloading,
    Staging,
    Pending,
}

#[derive(Serialize)]
struct Transfer {
    id: String,
    name: String,
    installed: bool,
    phase: Phase,
    done: Option<u64>,
    total: Option<u64>,
}

impl Transfer {
    fn active(app: &AppManifest) -> Option<Self> {
        // Required, queued, running, paused, started, preallocating, downloading, staging, committing.
        const UPDATE_BITS: u32 = 2 | 8 | 256 | 512 | 1024 | 524288 | 1048576 | 2097152 | 4194304;
        let flags = app.state_flags?;
        let updating = flags & UPDATE_BITS != 0;
        // Steam can keep counters from an older build even after a successful install.
        if flags <= 1 || (app.fully_installed && !updating) {
            return None;
        }
        let unfinished = |done: Option<u64>, total: Option<u64>| {
            total.is_some_and(|size| size > 0 && done.is_none_or(|n| n < size))
        };
        let (phase, done, total) = if unfinished(app.bytes_downloaded, app.bytes_to_download) {
            (
                Phase::Downloading,
                app.bytes_downloaded,
                app.bytes_to_download,
            )
        } else if unfinished(app.bytes_staged, app.bytes_to_stage) {
            (Phase::Staging, app.bytes_staged, app.bytes_to_stage)
        } else if updating {
            (Phase::Pending, None, None)
        } else {
            return None;
        };
        let id = app.app_id.to_string();
        Some(Self {
            name: if app.name.is_empty() {
                id.clone()
            } else {
                app.name.clone()
            },
            id,
            installed: app.fully_installed,
            phase,
            done,
            total,
        })
    }
}

// The first library wins even if its install is complete and a second volume still has an update.
#[derive(Default)]
pub(super) struct Transfers(BTreeMap<u64, Option<Transfer>>);

impl Transfers {
    pub(super) fn record(&mut self, app: &AppManifest) {
        self.0
            .entry(app.app_id)
            .or_insert_with(|| Transfer::active(app));
    }
}

// Only these two public profile fields can cross JNI. Never serialize or log the VDF.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Account {
    steam_id64: String,
    persona_name: Option<String>,
}

fn last_account(steam: &Path) -> Option<Account> {
    const PUBLIC_USER_BASE: u64 = 76_561_197_960_265_728;
    let config = steam.join("config");
    if !plain_dir(steam) || !plain_dir(&config) {
        return None;
    }
    let text = read_vdf_file(&config.join("loginusers.vdf"))?;
    let root = parse_vdf(&text).ok()?;
    let Vdf::Object(users) = root.get("users")? else {
        return None;
    };
    let mut best = None;
    let mut rank = (false, 0);
    for (id, profile) in users {
        let Ok(value) = id.parse::<u64>() else {
            continue;
        };
        if id.len() != 17
            || !(1..=u64::from(u32::MAX)).contains(&value.saturating_sub(PUBLIC_USER_BASE))
        {
            continue;
        }
        let recent = profile.str("MostRecent") == Some("1");
        let timestamp = profile
            .str("Timestamp")
            .and_then(|s| s.parse::<i64>().ok())
            .unwrap_or(0);
        if (recent, timestamp) <= rank {
            continue;
        }
        rank = (recent, timestamp);
        let name = profile.str("PersonaName").map(str::trim).filter(|s| {
            !s.is_empty() && s.encode_utf16().count() <= 128 && !s.contains(char::is_control)
        });
        best = Some(Account {
            steam_id64: id.clone(),
            persona_name: name.map(str::to_owned),
        });
    }
    best
}

/// Read all ACFs once. Transfer polling skips covers, launch history and account data.
pub fn client_snapshot(steam: &Path, store: &Path, transfers_only: bool) -> ClientSnapshot {
    let mut rows = Transfers::default();
    let (games, account, recent_unavailable) = if transfers_only {
        visit_apps(steam, |_, app| rows.record(&app));
        (Vec::new(), None, false)
    } else {
        let recent = load_recent(store);
        let unavailable = recent.is_err();
        let games = collect_games(steam, &recent.unwrap_or_default(), Some(&mut rows));
        (games, last_account(steam), unavailable)
    };
    ClientSnapshot {
        games,
        transfers: rows.0.into_values().flatten().collect(),
        account,
        recent_unavailable,
    }
}
