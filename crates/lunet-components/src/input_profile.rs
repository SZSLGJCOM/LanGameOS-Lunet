//! Controller mapping and on-screen virtual controls.
//!
//! A profile remaps physical gamepad buttons (by name) to other buttons and lays out on-screen
//! controls: buttons, a D-pad's four directions and two analog sticks, each at a normalized
//! centre (`0..=1` of the view) with a size relative to the view's short side. The Kotlin
//! overlay draws the controls and feeds them through the same `linuxPadKey` / `linuxPadMotion`
//! path a physical pad uses, after applying the remap. Profiles are stored per game in
//! `<store>/input/<game>.json`, with `<store>/input/default.json` and then the built-in layout
//! as fallbacks. Button names and Android key codes are the platform's public `KeyEvent`
//! constants (the codes `linux_guest` maps to the guest pad). No third-party code.
//!
//! Every control has a stable `id` the UI keys its layout by: older profiles used the button /
//! stick name, which stays the id; a control without one gets a generated id (its binding, then
//! `_2`, `_3`, ... when taken) that is stored at the next save. A control sends its `bind`
//! (default: the id), or nothing when it is Lunet's own 「菜单」 key (`kind = "menu"`, id
//! [`MENU_ID`]); the D-pad is four direction buttons of the profile (group [`DPAD_GROUP`]).
//! Missing fields of an older profile are filled on load ([`InputProfile::normalize`]), and the
//! UI writes a moved / resized layout back with [`save_layout`].

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::{ComponentError, Result};
use crate::manifest::safe_name;
use crate::store::{remove_if_present, write_atomic};

/// Gamepad buttons by name with their Android `KeyEvent.KEYCODE_*` value.
pub const BUTTONS: &[(&str, i32)] = &[
    ("A", 96),
    ("B", 97),
    ("X", 99),
    ("Y", 100),
    ("L1", 102),
    ("R1", 103),
    ("L2", 104),
    ("R2", 105),
    ("THUMBL", 106),
    ("THUMBR", 107),
    ("START", 108),
    ("SELECT", 109),
    ("DPAD_UP", 19),
    ("DPAD_DOWN", 20),
    ("DPAD_LEFT", 21),
    ("DPAD_RIGHT", 22),
];
/// On-screen analog sticks (Android `MotionEvent.AXIS_*` pairs for x / y).
pub const STICKS: &[(&str, i32, i32)] = &[("LSTICK", 0, 1), ("RSTICK", 11, 14)];
const MAX_CONTROLS: usize = 24;
pub const PROFILE_VERSION: u32 = 1;
/// Id of Lunet's own 「菜单」 control, the same as the UI's `ScreenPadLayout.MENU_ID`.
pub const MENU_ID: &str = "lunet_menu";
/// Control diameter range, as a fraction of the view's short side (the UI's edit clamp is
/// `0.08..=0.45`; older profiles go down to 0.04).
pub const MIN_SIZE: f32 = 0.04;
pub const MAX_SIZE: f32 = 0.45;
/// `group` of the four D-pad direction buttons in [`InputProfile::resolved_controls`].
pub const DPAD_GROUP: &str = "dpad";

pub fn keycode(name: &str) -> Option<i32> {
    BUTTONS.iter().find(|(n, _)| *n == name).map(|(_, c)| *c)
}

fn stick(name: &str) -> Option<(i32, i32)> {
    STICKS.iter().find(|(n, _, _)| *n == name).map(|(_, x, y)| (*x, *y))
}

/// What an on-screen control is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ControlKind {
    Button,
    Stick,
    /// Lunet's 「菜单」 key: opens the session menu, sends nothing to the game.
    Menu,
}

/// One on-screen control. What an older profile leaves out is filled by
/// [`InputProfile::normalize`] (every load and save runs it).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct VirtualControl {
    /// Stable id (`[A-Za-z0-9_]`, at most 32 bytes): the UI keys layouts by it. Older profiles
    /// used the button / stick name, which stays the id. Empty when the JSON has none.
    #[serde(default)]
    pub id: String,
    /// What it sends: a button from [`BUTTONS`] or a stick from [`STICKS`]. Absent: the id
    /// (older profiles), or nothing for a `menu` control.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bind: Option<String>,
    /// Only `menu` is stored; buttons and sticks follow from what they send.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<ControlKind>,
    /// Centre, as a fraction of the view width / height (`0..=1`).
    #[serde(default = "unset")]
    pub x: f32,
    #[serde(default = "unset")]
    pub y: f32,
    /// Diameter as a fraction of the view's short side ([`MIN_SIZE`]..=[`MAX_SIZE`]).
    #[serde(default = "unset")]
    pub size: f32,
    /// Text drawn on the control (default: [`default_label`] of what it sends; for `menu` the
    /// UI's own 「菜单」).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
}

/// A coordinate the JSON left out; never valid, so it cannot survive [`InputProfile::validate`].
fn unset() -> f32 {
    f32::NAN
}

/// What a control does, from its kind and binding.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Target<'a> {
    Button(&'a str, i32),
    Stick(&'a str, i32, i32),
    Menu,
    Unknown,
}

impl VirtualControl {
    /// The button / stick name it sends (the id for older profiles); `None` for `menu`.
    pub fn binding(&self) -> Option<&str> {
        match self.kind {
            Some(ControlKind::Menu) => None,
            _ => Some(self.bind.as_deref().unwrap_or(&self.id)),
        }
    }

    fn target(&self) -> Target<'_> {
        if self.kind == Some(ControlKind::Menu) {
            return if self.bind.is_none() { Target::Menu } else { Target::Unknown };
        }
        let name = self.bind.as_deref().unwrap_or(&self.id);
        match (keycode(name), stick(name), self.kind) {
            (Some(code), _, None | Some(ControlKind::Button)) => Target::Button(name, code),
            (None, Some((x, y)), None | Some(ControlKind::Stick)) => Target::Stick(name, x, y),
            _ => Target::Unknown,
        }
    }
}

fn valid_id(id: &str) -> bool {
    (1..=32).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

/// `base`, else `base_2`, `base_3`, ...: the first not in `taken` (then taken).
fn unique_id(base: &str, taken: &mut BTreeSet<String>) -> String {
    let mut id = base.to_owned();
    let mut n = 2;
    while taken.contains(&id) {
        id = format!("{base}_{n}");
        n += 1;
    }
    taken.insert(id.clone());
    id
}

fn check_placement(id: &str, x: f32, y: f32, size: f32) -> Result<()> {
    let inside = |v: f32| (0.0..=1.0).contains(&v);
    if inside(x) && inside(y) && (MIN_SIZE..=MAX_SIZE).contains(&size) {
        Ok(())
    } else {
        Err(bad(format!("屏幕按键 {id} 的位置或大小超出范围")))
    }
}

/// One control's position and size from the UI's edit mode (units of [`VirtualControl`]).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Placement {
    pub x: f32,
    pub y: f32,
    pub size: f32,
}

/// A layout the UI writes back: placements by control id, and optionally the opacity.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Layout {
    #[serde(default)]
    pub placements: BTreeMap<String, Placement>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub opacity: Option<f32>,
}

/// Mapping plus layout of one game (or the default).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct InputProfile {
    #[serde(default = "profile_version")]
    pub version: u32,
    /// Physical button → button it acts as.
    #[serde(default)]
    pub remap: BTreeMap<String, String>,
    #[serde(default)]
    pub controls: Vec<VirtualControl>,
    /// Whether the on-screen controls are shown (they hide while a physical pad is used).
    #[serde(default = "yes")]
    pub show_controls: bool,
    /// Control opacity, `0.1..=1`.
    #[serde(default = "default_opacity")]
    pub opacity: f32,
}

fn yes() -> bool {
    true
}

fn profile_version() -> u32 {
    PROFILE_VERSION
}

fn default_opacity() -> f32 {
    0.5
}

fn bad(message: impl Into<String>) -> ComponentError {
    ComponentError::InvalidInput(message.into())
}

/// Text a control shows without its own label: arrows for the D-pad (the ids are too long to
/// fit a small round button), the id otherwise.
pub fn default_label(id: &str) -> &str {
    match id {
        "DPAD_UP" => "↑",
        "DPAD_DOWN" => "↓",
        "DPAD_LEFT" => "←",
        "DPAD_RIGHT" => "→",
        "SELECT" => "SEL",
        "THUMBL" => "L3",
        "THUMBR" => "R3",
        other => other,
    }
}

fn control(id: &str, x: f32, y: f32, size: f32) -> VirtualControl {
    VirtualControl { id: id.to_owned(), x, y, size, ..VirtualControl::default() }
}

/// The default 「菜单」 key: top centre below the guest's status bar, where the UI put its
/// placeholder (`ScreenPadLayout.DEFAULT_MENU`).
fn menu_control() -> VirtualControl {
    VirtualControl {
        id: MENU_ID.into(),
        kind: Some(ControlKind::Menu),
        x: 0.5,
        y: 0.22,
        size: 0.12,
        ..VirtualControl::default()
    }
}

impl Default for InputProfile {
    /// Landscape layout of a dual-stick pad: sticks and D-pad on the left, face buttons and the
    /// right stick on the right, shoulders on top, Select/Start in the middle, the 「菜单」 key at
    /// the top centre.
    fn default() -> Self {
        Self {
            version: PROFILE_VERSION,
            remap: BTreeMap::new(),
            controls: vec![
                control("LSTICK", 0.14, 0.62, 0.30),
                control("DPAD_UP", 0.30, 0.70, 0.10),
                control("DPAD_DOWN", 0.30, 0.90, 0.10),
                control("DPAD_LEFT", 0.25, 0.80, 0.10),
                control("DPAD_RIGHT", 0.35, 0.80, 0.10),
                control("A", 0.88, 0.78, 0.13),
                control("B", 0.95, 0.62, 0.13),
                control("X", 0.81, 0.62, 0.13),
                control("Y", 0.88, 0.46, 0.13),
                control("RSTICK", 0.70, 0.84, 0.22),
                control("L1", 0.08, 0.12, 0.12),
                control("L2", 0.20, 0.12, 0.12),
                control("R2", 0.80, 0.12, 0.12),
                control("R1", 0.92, 0.12, 0.12),
                control("SELECT", 0.44, 0.92, 0.09),
                control("START", 0.56, 0.92, 0.09),
                control("THUMBL", 0.105, 0.884, 0.105),
                control("THUMBR", 0.87, 0.938, 0.105),
                menu_control(),
            ],
            show_controls: true,
            opacity: default_opacity(),
        }
    }
}

impl InputProfile {
    /// Known names, unique controls, coordinates and sizes inside the view, bounded counts.
    pub fn validate(&self) -> Result<()> {
        if self.version != PROFILE_VERSION {
            return Err(bad(format!("不支持的按键配置版本 {}", self.version)));
        }
        if !(0.1..=1.0).contains(&self.opacity) {
            return Err(bad("按键不透明度须在 0.1 到 1 之间"));
        }
        for (from, to) in &self.remap {
            if keycode(from).is_none() || keycode(to).is_none() {
                return Err(bad(format!("未知按键映射 {from} → {to}")));
            }
        }
        if self.controls.len() > MAX_CONTROLS {
            return Err(bad(format!("屏幕按键最多 {MAX_CONTROLS} 个")));
        }
        let mut seen = BTreeSet::new();
        let mut menus = 0;
        for c in &self.controls {
            match c.target() {
                Target::Unknown => {
                    return Err(bad(format!("未知屏幕按键 {}", c.binding().unwrap_or(&c.id))));
                }
                Target::Menu => menus += 1,
                Target::Button(..) | Target::Stick(..) => {}
            }
            if !valid_id(&c.id) {
                return Err(bad(format!("屏幕按键 id 非法：{:?}", c.id)));
            }
            if !seen.insert(c.id.as_str()) {
                return Err(bad(format!("屏幕按键 {} 重复", c.id)));
            }
            check_placement(&c.id, c.x, c.y, c.size)?;
            if c.label.as_ref().is_some_and(|l| l.chars().count() > 8 || l.contains(['\n', '\0'])) {
                return Err(bad(format!("屏幕按键 {} 的标签过长", c.id)));
            }
        }
        if menus > 1 {
            return Err(bad("屏幕按键里最多一个「菜单」键"));
        }
        Ok(())
    }

    /// Fill what an older or hand-written profile leaves out, deterministically: a missing
    /// position / size comes from the built-in control with the same binding (else the view's
    /// centre), a missing id is generated ([`unique_id`] of the binding, [`MENU_ID`] for the menu
    /// key) after every given id is reserved, a `bind` equal to the id is dropped, a stored kind
    /// that follows from the binding is dropped, and a profile without a 「菜单」 key gets the
    /// default one. Invalid values stay for [`Self::validate`] to report. Running it twice
    /// changes nothing.
    pub fn normalize(&mut self) {
        let builtin = Self::default();
        let mut taken: BTreeSet<String> =
            self.controls.iter().filter(|c| !c.id.is_empty()).map(|c| c.id.clone()).collect();
        for c in &mut self.controls {
            let derived = matches!(
                (c.kind, c.target()),
                (Some(ControlKind::Button), Target::Button(..)) | (Some(ControlKind::Stick), Target::Stick(..))
            );
            if derived {
                c.kind = None;
            }
            let like = builtin.controls.iter().find(|d| d.binding() == c.binding());
            let (x, y, size) = like.map_or((0.5, 0.5, 0.12), |d| (d.x, d.y, d.size));
            for (value, fallback) in [(&mut c.x, x), (&mut c.y, y), (&mut c.size, size)] {
                if value.is_nan() {
                    *value = fallback;
                }
            }
            if c.id.is_empty() {
                let base = match c.target() {
                    Target::Menu => MENU_ID.to_owned(),
                    _ => c.bind.clone().filter(|b| valid_id(b)).unwrap_or_else(|| "control".into()),
                };
                c.id = unique_id(&base, &mut taken);
            }
            if c.kind != Some(ControlKind::Menu) && c.bind.as_deref() == Some(c.id.as_str()) {
                c.bind = None;
            }
        }
        let has_menu = self.controls.iter().any(|c| c.target() == Target::Menu);
        if !has_menu && self.controls.len() < MAX_CONTROLS {
            let mut menu = menu_control();
            menu.id = unique_id(MENU_ID, &mut taken);
            self.controls.push(menu);
        }

        // Upgrade only the old stock roster, including layouts moved in the editor.
        // An intentionally reduced or rebound custom roster must stay as authored.
        let stick_click = |c: &VirtualControl| matches!(c.id.as_str(), "THUMBL" | "THUMBR");
        if self.controls.iter().map(|c| (&c.id, &c.bind, c.kind))
            .eq(builtin.controls.iter().filter(|c| !stick_click(c)).map(|c| (&c.id, &c.bind, c.kind)))
        {
            let menu = self.controls.len() - 1;
            self.controls.splice(menu..menu, builtin.controls.into_iter().filter(stick_click));
        }
    }

    /// Move / resize controls by id and set the opacity. Every id must exist and every value be
    /// in range, else nothing changes.
    pub fn apply_layout(&mut self, layout: &Layout) -> Result<()> {
        let mut next = self.clone();
        for (id, p) in &layout.placements {
            let c = next
                .controls
                .iter_mut()
                .find(|c| c.id == *id)
                .ok_or_else(|| bad(format!("没有 id 为 {id} 的屏幕按键")))?;
            check_placement(id, p.x, p.y, p.size)?;
            (c.x, c.y, c.size) = (p.x, p.y, p.size);
        }
        if let Some(opacity) = layout.opacity {
            next.opacity = opacity;
        }
        next.validate()?;
        *self = next;
        Ok(())
    }

    /// Physical key code → key code it should send (only changed entries).
    pub fn remap_codes(&self) -> BTreeMap<i32, i32> {
        self.remap
            .iter()
            .filter_map(|(from, to)| Some((keycode(from)?, keycode(to)?)))
            .filter(|(from, to)| from != to)
            .collect()
    }

    /// Controls with what they send, for the UI: `id` (stable), `kind` (`button` / `stick` /
    /// `menu`), `x` / `y` / `size`, `label`, `bind` (button / stick name), `keyCode` for buttons
    /// (after the remap, so a remapped button's control sends the target too and both paths
    /// agree), `axisX` / `axisY` for sticks and `group: "dpad"` for the D-pad directions. A
    /// `menu` control has no `bind` and no `label` unless the profile sets one.
    pub fn resolved_controls(&self) -> Vec<serde_json::Value> {
        let remap = self.remap_codes();
        self.controls
            .iter()
            .map(|c| {
                let label = |name: &str| c.label.clone().unwrap_or_else(|| default_label(name).to_owned());
                let mut v = serde_json::json!({ "id": c.id, "x": c.x, "y": c.y, "size": c.size });
                match c.target() {
                    Target::Button(name, code) => {
                        v["kind"] = "button".into();
                        v["bind"] = name.into();
                        v["label"] = label(name).into();
                        v["keyCode"] = remap.get(&code).copied().unwrap_or(code).into();
                        if name.starts_with("DPAD_") {
                            v["group"] = DPAD_GROUP.into();
                        }
                    }
                    Target::Stick(name, ax, ay) => {
                        v["kind"] = "stick".into();
                        v["bind"] = name.into();
                        v["label"] = label(name).into();
                        v["axisX"] = ax.into();
                        v["axisY"] = ay.into();
                    }
                    Target::Menu => {
                        v["kind"] = "menu".into();
                        if let Some(own) = &c.label {
                            v["label"] = own.clone().into();
                        }
                    }
                    Target::Unknown => return serde_json::json!({ "id": c.id, "kind": "unknown" }),
                }
                v
            })
            .collect()
    }
}

fn profile_path(store_root: &Path, game: Option<&str>) -> Result<PathBuf> {
    let name = match game {
        Some(g) if safe_name(g, 64) && g != "default" => g,
        Some(g) => return Err(bad(format!("游戏 id 非法：{g:?}"))),
        None => "default",
    };
    Ok(store_root.join("input").join(format!("{name}.json")))
}

fn read_profile(path: &Path) -> Result<Option<InputProfile>> {
    match fs::read(path) {
        Ok(bytes) => {
            let mut profile: InputProfile =
                serde_json::from_slice(&bytes).map_err(|e| bad(format!("按键配置损坏：{e}")))?;
            profile.normalize();
            profile.validate()?;
            Ok(Some(profile))
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}

/// Where a loaded profile came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProfileSource {
    Game,
    Default,
    BuiltIn,
}

impl ProfileSource {
    pub fn name(self) -> &'static str {
        match self {
            Self::Game => "game",
            Self::Default => "default",
            Self::BuiltIn => "builtIn",
        }
    }
}

/// The game's profile, else the stored default, else the built-in layout.
pub fn load(store_root: &Path, game: Option<&str>) -> Result<(InputProfile, ProfileSource)> {
    if game.is_some()
        && let Some(p) = read_profile(&profile_path(store_root, game)?)?
    {
        return Ok((p, ProfileSource::Game));
    }
    if let Some(p) = read_profile(&profile_path(store_root, None)?)? {
        return Ok((p, ProfileSource::Default));
    }
    Ok((InputProfile::default(), ProfileSource::BuiltIn))
}

/// Normalize, validate and store atomically (per game, or the default with `None`).
pub fn save(store_root: &Path, game: Option<&str>, profile: &InputProfile) -> Result<()> {
    let mut profile = profile.clone();
    profile.normalize();
    profile.validate()?;
    let path = profile_path(store_root, game)?;
    fs::create_dir_all(path.parent().expect("profile has parent"))?;
    Ok(write_atomic(&path, &serde_json::to_vec_pretty(&profile)?)?)
}

/// Write a layout back: the profile `load` gives now for `game` (or the default with `None`),
/// with the placements applied, stored as that game's (or the default) profile. Nothing is
/// written when an id is unknown or a value out of range. Returns the stored profile.
pub fn save_layout(store_root: &Path, game: Option<&str>, layout: &Layout) -> Result<InputProfile> {
    let (mut profile, _) = load(store_root, game)?;
    profile.normalize();
    profile.apply_layout(layout)?;
    save(store_root, game, &profile)?;
    Ok(profile)
}

/// 「恢复默认」 of the layout: in the stored profile of `game` (or the default), every control the
/// fallback has by id (the stored default for a game, else the built-in layout) gets its position
/// and size back, and the opacity too; the remap and other controls stay. Without a stored
/// profile nothing is written. Returns the profile that applies afterwards.
pub fn reset_layout(store_root: &Path, game: Option<&str>) -> Result<InputProfile> {
    let Some(mut profile) = read_profile(&profile_path(store_root, game)?)? else {
        return Ok(load(store_root, game)?.0);
    };
    let fallback = match game {
        Some(_) => load(store_root, None)?.0,
        None => InputProfile::default(),
    };
    for c in &mut profile.controls {
        if let Some(d) = fallback.controls.iter().find(|d| d.id == c.id) {
            (c.x, c.y, c.size) = (d.x, d.y, d.size);
        }
    }
    profile.opacity = fallback.opacity;
    save(store_root, game, &profile)?;
    Ok(profile)
}

/// Drop a stored profile (the next fallback applies again).
pub fn remove(store_root: &Path, game: Option<&str>) -> Result<()> {
    Ok(remove_if_present(&profile_path(store_root, game)?)?)
}

#[cfg(test)]
#[path = "input_layout_tests.rs"]
mod input_layout_tests;
