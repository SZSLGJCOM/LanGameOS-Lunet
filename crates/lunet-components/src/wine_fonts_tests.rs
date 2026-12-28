//! CJK font-name replacements in the prefix's `user.reg`.

use std::fs;
use std::path::Path;

use super::{
    ANDROID_NOTO_CJK_FILE, FontSync, KEY, RECORD, REPLACEMENTS, Replacement, TARGET_FAMILIES,
    TargetFonts, USER_REG, VERSION, WQY, WQY_FILE, escape, merge, sync_replacements_at, unescape,
    value_line,
};
use crate::tests::scratch;

const NOW: u64 = 1_763_000_000;
const KNOWN: TargetFonts = TargetFonts::Present {
    wqy: true,
    android_noto: false,
};

/// Values of `KEY` in a Wine registry text, decoded the way wineserver reads them.
fn values(text: &str) -> Vec<(String, Vec<String>)> {
    let mut out = Vec::new();
    let mut inside = false;
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix('[') {
            let (key, _) = unescape(rest, ']').unwrap();
            inside = key.eq_ignore_ascii_case(KEY);
            continue;
        }
        let Some(rest) = line.strip_prefix('"').filter(|_| inside) else {
            continue;
        };
        let (name, used) = unescape(rest, '"').unwrap();
        let data = &rest[used..];
        let quoted = data
            .strip_prefix("=str(7):\"")
            .or_else(|| data.strip_prefix("=\""))
            .unwrap();
        let (data, _) = unescape(quoted, '"').unwrap();
        let targets = data
            .split('\0')
            .filter(|t| !t.is_empty())
            .map(str::to_owned)
            .collect();
        out.push((name, targets));
    }
    out
}

fn read(path: &Path) -> String {
    String::from_utf8(fs::read(path).unwrap()).unwrap()
}

#[test]
fn mapping_covers_the_cjk_families_wine_and_games_ask_for() {
    // Wine's own CJK `MS Shell Dlg` / `Tms Rmn` substitutes (win32u nls_update_font_list) and the
    // usual game requests, English and localized.
    for name in [
        "SimSun",
        "NSimSun",
        "SimHei",
        "Microsoft YaHei",
        "宋体",
        "黑体",
        "微软雅黑",
        "PMingLiU",
        "MingLiU",
        "新細明體",
        "MS Gothic",
        "MS PGothic",
        "MS UI Gothic",
        "MS Mincho",
        "ＭＳ ゴシック",
        "Gulim",
        "Dotum",
        "Batang",
        "Malgun Gothic",
        "굴림",
    ] {
        assert!(REPLACEMENTS.iter().any(|r| r.name == name), "{name}");
    }
    for r in REPLACEMENTS {
        assert!(!r.targets.is_empty(), "{}", r.name);
        assert!(
            r.targets.contains(&WQY) || r.targets.contains(&super::WQY_MONO),
            "{}: no rootfs font",
            r.name
        );
        // win32u enumerates names into a LF_FACESIZE (32 WCHAR) buffer.
        assert!(r.name.encode_utf16().count() < 32, "{}", r.name);
        let data: usize = r
            .targets
            .iter()
            .map(|t| t.encode_utf16().count() + 1)
            .sum::<usize>()
            + 1;
        assert!(data * 2 < 1024, "{}", r.name);
    }
    // One value per name (registry names are case-insensitive).
    for (i, a) in REPLACEMENTS.iter().enumerate() {
        for b in &REPLACEMENTS[i + 1..] {
            assert!(a.name.to_lowercase() != b.name.to_lowercase(), "{}", a.name);
        }
    }
    // MS Shell Dlg is Wine's own substitute; aliasing it would put CJK on every Latin dialog.
    assert!(
        REPLACEMENTS
            .iter()
            .all(|r| !r.name.starts_with("MS Shell Dlg"))
    );
}

#[test]
fn targets_are_redistributable_families_never_font_files() {
    for r in REPLACEMENTS {
        for t in r.targets {
            assert!(
                TARGET_FAMILIES.contains(t),
                "{}: {t} is not an allowed family",
                r.name
            );
            assert!(
                !REPLACEMENTS.iter().any(|x| x.name.eq_ignore_ascii_case(t)),
                "{t} is itself replaced"
            );
        }
    }
    for t in TARGET_FAMILIES {
        let lower = t.to_ascii_lowercase();
        for bad in [
            ".ttf", ".ttc", ".otf", ".fon", "simsun", "yahei", "gothic", "mingliu", "gulim",
            "batang", "dotum",
        ] {
            assert!(!lower.contains(bad), "{t}");
        }
    }
    // The module never names a commercial font file.
    let source = include_str!("wine_fonts.rs").to_ascii_lowercase();
    for file in [
        "simsun.ttc",
        "msyh.ttc",
        "msgothic.ttc",
        "mingliu.ttc",
        "gulim.ttc",
        "batang.ttc",
        "malgun.ttf",
        "simhei.ttf",
    ] {
        assert!(!source.contains(file), "{file}");
    }
}

#[test]
fn escaping_is_ascii_and_round_trips_through_the_wineserver_parser() {
    for r in REPLACEMENTS {
        let line = value_line(r);
        assert!(line.is_ascii(), "{line}");
        let parsed = values(&format!("[{}] 0\n{line}", escape(KEY)));
        assert_eq!(parsed.len(), 1, "{line}");
        assert_eq!(parsed[0].0, r.name);
        assert_eq!(parsed[0].1, r.targets.to_vec());
    }
    // Four hex digits always: a hex-looking character after a CJK one is not swallowed.
    assert_eq!(escape("宋A"), "\\x5b8bA");
    assert_eq!(unescape("\\x5b8bA\"", '"').unwrap().0, "宋A");
    assert_eq!(escape(r#"a"b\c"#), r#"a\"b\\c"#);
    assert_eq!(
        escape("ＭＳ ゴシック"),
        "\\xff2d\\xff33 \\x30b4\\x30b7\\x30c3\\x30af"
    );
    assert_eq!(
        value_line(&Replacement {
            name: "SimSun",
            targets: &[WQY, "Noto Sans CJK SC"]
        }),
        "\"SimSun\"=str(7):\"WenQuanYi Micro Hei\\0Noto Sans CJK SC\\0\"\n"
    );
    // wineserver also reads raw UTF-8 and octal escapes.
    assert_eq!(
        unescape("宋体\\101\"rest", '"').unwrap(),
        ("宋体A".to_owned(), "宋体\\101\"".len())
    );
}

#[test]
fn fresh_prefix_gets_a_wine_registry_file_with_only_the_key() {
    let prefix = scratch();
    assert_eq!(
        sync_replacements_at(&prefix, KNOWN, NOW).unwrap(),
        FontSync::Updated {
            added: REPLACEMENTS.len()
        }
    );
    let text = read(&prefix.join(USER_REG));
    assert!(text.starts_with("WINE REGISTRY Version 2\n"));
    assert!(text.is_ascii());
    assert!(
        !text.contains("#arch="),
        "the prefix arch is left to wineboot"
    );
    assert!(text.contains(&format!(
        "[Software\\\\Wine\\\\Fonts\\\\Replacements] {NOW}\n"
    )));
    let got = values(&text);
    assert_eq!(got.len(), REPLACEMENTS.len());
    for (r, (name, targets)) in REPLACEMENTS.iter().zip(&got) {
        assert_eq!(name, r.name);
        assert_eq!(*targets, r.targets.to_vec());
    }
    let record: serde_json::Value =
        serde_json::from_slice(&fs::read(prefix.join(RECORD)).unwrap()).unwrap();
    assert_eq!(record["version"], VERSION);
    assert_eq!(
        record["written"].as_array().unwrap().len(),
        REPLACEMENTS.len()
    );
}

#[test]
fn second_run_does_not_read_or_touch_user_reg() {
    let prefix = scratch();
    sync_replacements_at(&prefix, KNOWN, NOW).unwrap();
    // Even an unreadable user.reg is not looked at once the version is recorded.
    fs::write(prefix.join(USER_REG), b"\xff\xfe not wine").unwrap();
    assert_eq!(
        sync_replacements_at(&prefix, KNOWN, NOW + 5).unwrap(),
        FontSync::Unchanged
    );
    assert_eq!(
        fs::read(prefix.join(USER_REG)).unwrap(),
        b"\xff\xfe not wine"
    );
}

#[test]
fn existing_values_are_kept_and_only_missing_names_are_added() {
    let prefix = scratch();
    let original = "WINE REGISTRY Version 2\n;; All keys relative to \\\\User\\\\S-1-5-21-0-0-0-1000\n\n#arch=win64\n\n\
[Software\\\\Wine] 1700000000\n#time=1da0000000000000\n\"Version\"=\"win10\"\n\n\
[Software\\\\wine\\\\fonts\\\\replacements] 1700000001\n#time=1da0000000000001\n\"simsun\"=\"My Own Font\"\n\"\\x5b8b\\x4f53\"=\"Other\"\n\n\
[Software\\\\Wine\\\\X11 Driver] 1700000002\n\"Decorated\"=\"N\"\n";
    fs::write(prefix.join(USER_REG), original).unwrap();
    let added = REPLACEMENTS.len() - 2;
    assert_eq!(
        sync_replacements_at(&prefix, KNOWN, NOW).unwrap(),
        FontSync::Updated { added }
    );
    let text = read(&prefix.join(USER_REG));
    // Everything that was there is still there, in order; new lines sit inside the section.
    let mut rest = text.as_str();
    for line in original.lines() {
        let at = rest.find(line).unwrap_or_else(|| panic!("lost {line:?}"));
        rest = &rest[at + line.len()..];
    }
    let got = values(&text);
    assert_eq!(got.len(), REPLACEMENTS.len());
    assert_eq!(
        got[0],
        ("simsun".to_owned(), vec!["My Own Font".to_owned()])
    );
    assert_eq!(got[1], ("宋体".to_owned(), vec!["Other".to_owned()]));
    let x11 = text.find("[Software\\\\Wine\\\\X11 Driver]").unwrap();
    assert!(
        text.rfind("\"MS Gothic\"").unwrap() < x11,
        "added inside the Replacements section"
    );
    let record: serde_json::Value =
        serde_json::from_slice(&fs::read(prefix.join(RECORD)).unwrap()).unwrap();
    let written: Vec<&str> = record["written"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    assert!(
        !written.contains(&"SimSun") && !written.contains(&"宋体"),
        "user values are not claimed"
    );
    assert_eq!(written.len(), added);
}

#[test]
fn a_new_section_is_appended_to_a_booted_prefix() {
    let prefix = scratch();
    let original = "WINE REGISTRY Version 2\n\n#arch=win64\n\n[Control Panel\\\\Desktop] 1700000000\n\"FontSmoothing\"=\"2\"";
    fs::write(prefix.join(USER_REG), original).unwrap();
    sync_replacements_at(&prefix, KNOWN, NOW).unwrap();
    let text = read(&prefix.join(USER_REG));
    assert!(text.starts_with(original));
    assert!(text.contains(&format!(
        "\n\n[Software\\\\Wine\\\\Fonts\\\\Replacements] {NOW}\n\"SimSun\"="
    )));
    assert_eq!(values(&text).len(), REPLACEMENTS.len());
}

#[test]
fn names_the_user_deleted_are_not_written_again_on_a_version_bump() {
    let prefix = scratch();
    sync_replacements_at(&prefix, KNOWN, NOW).unwrap();
    // User removed SimSun's value; an older mapping version is recorded.
    let text = read(&prefix.join(USER_REG));
    let without: String = text
        .split_inclusive('\n')
        .filter(|l| !l.starts_with("\"SimSun\"="))
        .collect();
    fs::write(prefix.join(USER_REG), &without).unwrap();
    let record = fs::read_to_string(prefix.join(RECORD))
        .unwrap()
        .replace(&format!("\"version\": {VERSION}"), "\"version\": 0");
    fs::write(prefix.join(RECORD), record).unwrap();
    assert_eq!(
        sync_replacements_at(&prefix, KNOWN, NOW).unwrap(),
        FontSync::Updated { added: 0 }
    );
    assert_eq!(read(&prefix.join(USER_REG)), without);
}

#[test]
fn foreign_user_reg_is_left_alone_and_retried() {
    let prefix = scratch();
    for bytes in [
        &b"REGEDIT4\n[HKEY_CURRENT_USER\\x]\n"[..],
        &b"\xff\xfeW\0"[..],
    ] {
        fs::write(prefix.join(USER_REG), bytes).unwrap();
        assert_eq!(
            sync_replacements_at(&prefix, KNOWN, NOW).unwrap(),
            FontSync::ForeignUserReg
        );
        assert_eq!(fs::read(prefix.join(USER_REG)).unwrap(), bytes);
        assert!(!prefix.join(RECORD).exists());
    }
}

#[test]
fn target_font_presence_decides_whether_to_write() {
    let root = scratch();
    let rootfs = root.join("rootfs");
    let android = root.join("system-fonts");
    fs::create_dir_all(&android).unwrap();
    assert_eq!(
        TargetFonts::probe(&rootfs, &[android.as_path()]),
        TargetFonts::Unknown,
        "not imported yet"
    );
    fs::create_dir_all(rootfs.join("usr/share/fonts")).unwrap();
    let none = TargetFonts::probe(&rootfs, &[android.as_path()]);
    assert_eq!(
        none,
        TargetFonts::Present {
            wqy: false,
            android_noto: false
        }
    );
    let prefix = root.join("prefix");
    assert_eq!(
        sync_replacements_at(&prefix, none, NOW).unwrap(),
        FontSync::NoTargetFont
    );
    assert!(!prefix.join(USER_REG).exists() && !prefix.join(RECORD).exists());
    fs::write(android.join(ANDROID_NOTO_CJK_FILE), b"x").unwrap();
    assert_eq!(
        TargetFonts::probe(&rootfs, &[android.as_path()]),
        TargetFonts::Present {
            wqy: false,
            android_noto: true
        }
    );
    let wqy = rootfs.join(WQY_FILE);
    fs::create_dir_all(wqy.parent().unwrap()).unwrap();
    fs::write(&wqy, b"x").unwrap();
    let both = TargetFonts::probe(&rootfs, &[android.as_path()]);
    assert_eq!(
        both,
        TargetFonts::Present {
            wqy: true,
            android_noto: true
        }
    );
    assert!(both.any() && TargetFonts::Unknown.any());
    assert!(matches!(
        sync_replacements_at(&prefix, TargetFonts::Unknown, NOW).unwrap(),
        FontSync::Updated { .. }
    ));
}

#[test]
fn merge_without_wanted_names_changes_nothing() {
    assert_eq!(merge(None, &[], NOW), Some((String::new(), vec![])));
    let text = "WINE REGISTRY Version 2\n";
    assert_eq!(merge(Some(text), &[], NOW), Some((text.to_owned(), vec![])));
    assert_eq!(merge(Some("garbage"), &REPLACEMENTS[..1], NOW), None);
}
