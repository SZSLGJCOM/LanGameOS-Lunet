//! Stable control ids, the 「菜单」 control, the profile's D-pad, layout write-back and older
//! profiles without the new fields.

use std::fs;
use std::path::Path;

use super::{
    ControlKind, DPAD_GROUP, InputProfile, Layout, MENU_ID, Placement, ProfileSource, VirtualControl, default_label, load,
    reset_layout, save, save_layout,
};
use crate::tests::scratch;

const DEFAULT_IDS: [&str; 19] = [
    "LSTICK", "DPAD_UP", "DPAD_DOWN", "DPAD_LEFT", "DPAD_RIGHT", "A", "B", "X", "Y", "RSTICK", "L1", "L2", "R2",
    "R1", "SELECT", "START", "THUMBL", "THUMBR", MENU_ID,
];

fn write(root: &Path, game: &str, json: &str) {
    fs::create_dir_all(root.join("input")).unwrap();
    fs::write(root.join(format!("input/{game}.json")), json).unwrap();
}

fn ids(p: &InputProfile) -> Vec<&str> {
    p.controls.iter().map(|c| c.id.as_str()).collect()
}

fn find<'a>(p: &'a InputProfile, id: &str) -> &'a VirtualControl {
    p.controls.iter().find(|c| c.id == id).unwrap()
}

fn layout(entries: &[(&str, f32, f32, f32)], opacity: Option<f32>) -> Layout {
    Layout {
        placements: entries.iter().map(|&(id, x, y, size)| (id.to_owned(), Placement { x, y, size })).collect(),
        opacity,
    }
}

#[test]
fn default_ids_are_fixed_and_normalizing_the_default_changes_nothing() {
    let p = InputProfile::default();
    assert_eq!(ids(&p), DEFAULT_IDS);
    p.validate().unwrap();
    let mut again = p.clone();
    again.normalize();
    assert_eq!(again, p);
    // Older readers see the same control shape for buttons and sticks: no bind / kind stored.
    let json = serde_json::to_value(&p).unwrap();
    assert_eq!(json["controls"][5], serde_json::json!({"id": "A", "x": 0.88f32, "y": 0.78f32, "size": 0.13f32}));
    assert_eq!(json["controls"][18]["kind"], "menu");
}

#[test]
fn stick_click_upgrade_preserves_layout_and_leaves_custom_rosters_alone() {
    let mut old = InputProfile::default();
    old.controls.retain(|c| !c.id.starts_with("THUMB"));
    old.controls[5].x = 0.63;
    old.remap.insert("A".into(), "B".into());
    let mut custom = old.clone();
    custom.controls[5].bind = Some("START".into());
    custom.normalize();
    assert_eq!(custom.controls.len(), 17);
    old.normalize();
    old.normalize();
    assert_eq!(ids(&old), DEFAULT_IDS);
    assert_eq!(find(&old, "A").x, 0.63);
    assert_eq!(old.remap["A"], "B");
    assert_eq!(default_label("THUMBL"), "L3");
    assert_eq!(default_label("THUMBR"), "R3");
}

#[test]
fn older_profiles_without_the_new_fields_load_with_defaults() {
    let root = scratch();
    // Version 1 as written before: ids are button names, no menu, no opacity / showControls.
    write(&root, "570", r#"{"version":1,"controls":[{"id":"A","x":0.9,"y":0.8,"size":0.13},{"id":"DPAD_UP","x":0.3,"y":0.7,"size":0.1}]}"#);
    let (p, source) = load(&root, Some("570")).unwrap();
    assert_eq!(source, ProfileSource::Game);
    assert_eq!(ids(&p), ["A", "DPAD_UP", MENU_ID]);
    assert_eq!((p.opacity, p.show_controls), (0.5, true));
    assert_eq!(find(&p, MENU_ID).kind, Some(ControlKind::Menu));
    // No version, a control with only its binding: id from the binding, place from the built-in.
    write(&root, "571", r#"{"controls":[{"bind":"B"},{"bind":"LSTICK","x":0.2}]}"#);
    let (p, _) = load(&root, Some("571")).unwrap();
    assert_eq!(p.version, 1);
    let b = find(&p, "B");
    assert_eq!((b.x, b.y, b.size, b.bind.as_deref()), (0.95, 0.62, 0.13, None));
    let stick = find(&p, "LSTICK");
    assert_eq!((stick.x, stick.y, stick.size), (0.2, 0.62, 0.30));
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn generated_ids_are_deterministic_and_stay_after_a_write_back() {
    let root = scratch();
    let json = r#"{"controls":[{"id":"A_2","bind":"B","x":0.5,"y":0.5,"size":0.1},
        {"bind":"A","x":0.6,"y":0.5,"size":0.1},{"bind":"A","x":0.7,"y":0.5,"size":0.1},
        {"kind":"menu","x":0.5,"y":0.1,"size":0.1}]}"#;
    let parsed = |s: &str| {
        let mut p: InputProfile = serde_json::from_str(s).unwrap();
        p.normalize();
        p
    };
    let first = parsed(json);
    assert_eq!(ids(&first), ["A_2", "A", "A_3", MENU_ID]);
    assert_eq!(parsed(json), first, "same input, same ids");
    assert_eq!(find(&first, "A_3").binding(), Some("A"));
    assert_eq!(find(&first, "A").bind, None, "a bind equal to the id is not stored");
    save(&root, Some("570"), &first).unwrap();
    let stored: InputProfile = serde_json::from_slice(&fs::read(root.join("input/570.json")).unwrap()).unwrap();
    assert_eq!(ids(&stored), ["A_2", "A", "A_3", MENU_ID], "ids are written");
    let (loaded, _) = load(&root, Some("570")).unwrap();
    assert_eq!(loaded, first);
    // Moving a control keeps every id.
    let moved = save_layout(&root, Some("570"), &layout(&[("A_3", 0.2, 0.3, 0.2)], None)).unwrap();
    assert_eq!(ids(&moved), ids(&first));
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn layout_written_back_reads_back_the_same_and_resets() {
    let root = scratch();
    let wanted = layout(&[("A", 0.7, 0.6, 0.2), (MENU_ID, 0.5, 0.1, 0.1), ("DPAD_LEFT", 0.1, 0.5, 0.08)], Some(0.8));
    let stored = save_layout(&root, Some("570"), &wanted).unwrap();
    let (p, source) = load(&root, Some("570")).unwrap();
    assert_eq!((&p, source), (&stored, ProfileSource::Game));
    for (id, place) in &wanted.placements {
        let c = find(&p, id);
        assert_eq!(Placement { x: c.x, y: c.y, size: c.size }, *place, "{id}");
    }
    assert_eq!(p.opacity, 0.8);
    let resolved = p.resolved_controls();
    let a = resolved.iter().find(|c| c["id"] == "A").unwrap();
    assert_eq!((a["x"].as_f64().unwrap() as f32, a["size"].as_f64().unwrap() as f32), (0.7, 0.2));
    // Untouched controls keep the built-in place; the default profile is not written.
    assert_eq!(find(&p, "B").x, 0.95);
    assert!(!root.join("input/default.json").exists());

    let reset = reset_layout(&root, Some("570")).unwrap();
    assert_eq!(reset, InputProfile::default());
    assert_eq!(load(&root, Some("570")).unwrap().0, InputProfile::default());
    // The default profile itself takes a layout too.
    save_layout(&root, None, &layout(&[("B", 0.9, 0.5, 0.15)], None)).unwrap();
    assert_eq!(find(&load(&root, None).unwrap().0, "B").x, 0.9);
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn menu_control_sends_nothing_and_is_unique() {
    let p = InputProfile::default();
    let menus: Vec<_> = p.resolved_controls().into_iter().filter(|c| c["kind"] == "menu").collect();
    assert_eq!(menus.len(), 1);
    let menu = &menus[0];
    assert_eq!(menu["id"], MENU_ID);
    for absent in ["bind", "label", "keyCode", "axisX"] {
        assert!(menu.get(absent).is_none(), "{absent} in {menu}");
    }
    // Its own label is passed on, and a profile with a menu key gets no second one.
    let mut own: InputProfile =
        serde_json::from_str(r#"{"controls":[{"id":"m","kind":"menu","label":"MENU","x":0.5,"y":0.1,"size":0.1}]}"#)
            .unwrap();
    own.normalize();
    assert_eq!(ids(&own), ["m"]);
    assert_eq!(own.resolved_controls()[0]["label"], "MENU");
    let mut two = InputProfile::default();
    two.controls.push(VirtualControl { id: "menu2".into(), kind: Some(ControlKind::Menu), x: 0.5, y: 0.5, size: 0.1, ..VirtualControl::default() });
    assert!(two.validate().is_err());
    let mut bound = InputProfile::default();
    bound.controls.last_mut().unwrap().bind = Some("A".into());
    assert!(bound.validate().is_err(), "a menu key sends nothing");
}

#[test]
fn dpad_comes_from_the_profile_as_a_cross_that_can_be_moved() {
    let root = scratch();
    let p = InputProfile::default();
    let resolved = p.resolved_controls();
    let dpad: Vec<_> = resolved.iter().filter(|c| c["group"] == DPAD_GROUP).collect();
    let code = |id: &str| dpad.iter().find(|c| c["id"] == id).map(|c| c["keyCode"].as_i64().unwrap());
    assert_eq!(dpad.len(), 4);
    assert_eq!((code("DPAD_UP"), code("DPAD_DOWN"), code("DPAD_LEFT"), code("DPAD_RIGHT")), (Some(19), Some(20), Some(21), Some(22)));
    let (up, down, left, right) = (find(&p, "DPAD_UP"), find(&p, "DPAD_DOWN"), find(&p, "DPAD_LEFT"), find(&p, "DPAD_RIGHT"));
    assert!(left.x < up.x && up.x == down.x && up.x < right.x);
    assert!(up.y < left.y && left.y == right.y && left.y < down.y);
    // Positioned by the profile: moving the cross writes four placements.
    let moved: Vec<(&str, f32, f32, f32)> = [up, down, left, right].iter().map(|c| (c.id.as_str(), c.x + 0.1, c.y - 0.1, c.size)).collect();
    let stored = save_layout(&root, Some("570"), &layout(&moved, None)).unwrap();
    for (id, x, y, _) in moved {
        assert_eq!((find(&stored, id).x, find(&stored, id).y), (x, y));
    }
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn bad_layouts_and_profiles_are_refused_without_writing() {
    let root = scratch();
    for bad in [
        layout(&[("A", 1.2, 0.5, 0.1)], None),
        layout(&[("A", 0.5, -0.1, 0.1)], None),
        layout(&[("A", 0.5, 0.5, -0.1)], None),
        layout(&[("A", 0.5, 0.5, 0.5)], None),
        layout(&[("A", 0.5, 0.5, 0.0)], None),
        layout(&[("TURBO", 0.5, 0.5, 0.1)], None),
        layout(&[("B", 0.5, 0.5, 0.1), ("nope", 0.5, 0.5, 0.1)], None),
        layout(&[], Some(1.5)),
    ] {
        assert!(save_layout(&root, Some("570"), &bad).is_err(), "{bad:?}");
    }
    assert!(!root.join("input").exists(), "nothing written");
    assert!(save_layout(&root, Some("../x"), &layout(&[], None)).is_err());
    assert!(serde_json::from_str::<Layout>(r#"{"placements":{"A":{"x":0.5,"y":0.5}}}"#).is_err(), "size required");
    assert!(serde_json::from_str::<Layout>(r#"{"placements":{},"extra":1}"#).is_err());

    // Profiles: bad id text, a stick bound as a button, an unknown binding, an unknown kind.
    for json in [
        r#"{"controls":[{"id":"a:b","bind":"A","x":0.5,"y":0.5,"size":0.1}]}"#,
        r#"{"controls":[{"id":"s","bind":"LSTICK","kind":"button","x":0.5,"y":0.5,"size":0.1}]}"#,
        r#"{"controls":[{"bind":"TURBO"}]}"#,
        r#"{"controls":[{"id":"A","x":0.5,"y":0.5,"size":0.42,"label":"0123456789"}]}"#,
    ] {
        let p: InputProfile = serde_json::from_str(json).unwrap();
        assert!(save(&root, Some("570"), &p).is_err(), "{json}");
    }
    assert!(serde_json::from_str::<InputProfile>(r#"{"controls":[{"id":"x","kind":"turbo"}]}"#).is_err());
    // A stored profile that is broken is reported, not replaced.
    write(&root, "570", r#"{"controls":[{"id":"A","x":3,"y":0.5,"size":0.1}]}"#);
    assert!(load(&root, Some("570")).is_err());
    assert!(save_layout(&root, Some("570"), &layout(&[("A", 0.5, 0.5, 0.1)], None)).is_err());
    let _ = fs::remove_dir_all(&root);
}
