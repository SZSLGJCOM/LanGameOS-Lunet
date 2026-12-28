use super::*;

use std::collections::HashSet;

struct FakeRootfs {
    locales: HashSet<&'static str>,
    zones: HashSet<&'static str>,
}

impl RootfsLocaleData for FakeRootfs {
    fn has_utf8_locale(&self, name: &str) -> bool {
        self.locales.contains(name)
    }
    fn has_zoneinfo(&self, id: &str) -> bool {
        self.zones.contains(id)
    }
}

fn rootfs(locales: &[&'static str], zones: &[&'static str]) -> FakeRootfs {
    FakeRootfs {
        locales: locales.iter().copied().collect(),
        zones: zones.iter().copied().collect(),
    }
}

fn device(tag: Option<&str>, tz: Option<&str>, offset: Option<i32>) -> DeviceLocale {
    DeviceLocale {
        language_tag: tag.map(str::to_string),
        time_zone: tz.map(str::to_string),
        utc_offset_secs: offset,
        posix_rule: None,
    }
}

fn get<'a>(env: &'a [(String, String)], key: &str) -> Option<&'a str> {
    env.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str())
}

#[test]
fn chinese_tags_map_by_script_then_region() {
    for (tag, want) in [
        ("zh-Hans-CN", "zh_CN"),
        ("zh-CN", "zh_CN"),
        ("zh", "zh_CN"),
        ("zh-Hans", "zh_CN"),
        ("zh-Hans-SG", "zh_SG"),
        ("zh-Hans-HK", "zh_CN"),
        ("zh-Hant", "zh_TW"),
        ("zh-Hant-TW", "zh_TW"),
        ("zh-Hant-HK", "zh_HK"),
        ("zh-Hant-MO", "zh_HK"),
        ("zh-TW", "zh_TW"),
        ("zh-HK", "zh_HK"),
        ("zh_CN", "zh_CN"),
        ("zh-Hans-CN-u-nu-hanidec", "zh_CN"),
    ] {
        assert_eq!(posix_locale_name(tag).as_deref(), Some(want), "{tag}");
    }
}

#[test]
fn other_languages_use_region_or_a_default() {
    assert_eq!(posix_locale_name("en-US").as_deref(), Some("en_US"));
    assert_eq!(posix_locale_name("en-GB").as_deref(), Some("en_GB"));
    assert_eq!(posix_locale_name("ja").as_deref(), Some("ja_JP"));
    assert_eq!(posix_locale_name("ko-KR").as_deref(), Some("ko_KR"));
    assert_eq!(posix_locale_name("es-419").as_deref(), Some("es_ES"));
    assert_eq!(posix_locale_name("sr-Latn-RS").as_deref(), Some("sr_RS"));
    assert_eq!(posix_locale_name("eo"), None);
    assert_eq!(posix_locale_name("und"), None);
    assert_eq!(posix_locale_name(""), None);
    assert_eq!(posix_locale_name("x1-CN"), None);
    assert_eq!(posix_locale_name("../etc"), None);
}

#[test]
fn lang_follows_the_device_only_when_the_rootfs_has_that_locale() {
    let zh = device(Some("zh-Hans-CN"), None, None);
    let with = guest_env(&zh, &rootfs(&["zh_CN"], &[]));
    assert_eq!(get(&with, "LANG"), Some("zh_CN.UTF-8"));
    // Uncompiled locale: glibc would drop to ASCII "C"; keep the UTF-8 fallback instead.
    let without = guest_env(&zh, &rootfs(&["en_US"], &[]));
    assert_eq!(get(&without, "LANG"), Some(FALLBACK_LANG));
    let unknown = guest_env(&DeviceLocale::default(), &rootfs(&["zh_CN"], &[]));
    assert_eq!(get(&unknown, "LANG"), Some(FALLBACK_LANG));
    assert_eq!(get(&unknown, "TZ"), None);
}

#[test]
fn tz_uses_the_zone_id_when_zoneinfo_exists_else_the_fixed_offset() {
    let d = device(None, Some("Asia/Shanghai"), Some(8 * 3600));
    let with = guest_env(&d, &rootfs(&[], &["Asia/Shanghai"]));
    assert_eq!(get(&with, "TZ"), Some("Asia/Shanghai"));
    let without = guest_env(&d, &rootfs(&[], &[]));
    assert_eq!(get(&without, "TZ"), Some("<+08>-8"));
    let no_offset = guest_env(
        &device(None, Some("Asia/Shanghai"), None),
        &rootfs(&[], &[]),
    );
    assert_eq!(get(&no_offset, "TZ"), None);
    // An id that could escape zoneinfo is never used, even if a probe would say yes.
    let evil = guest_env(
        &device(None, Some("../../etc/passwd"), Some(0)),
        &rootfs(&[], &["../../etc/passwd"]),
    );
    assert_eq!(get(&evil, "TZ"), Some("<+00>0"));
}

#[test]
fn zone_ids_are_validated() {
    for ok in [
        "Asia/Shanghai",
        "America/Argentina/Buenos_Aires",
        "Etc/GMT+8",
        "UTC",
    ] {
        assert!(valid_zone_id(ok), "{ok}");
    }
    for bad in [
        "",
        "/etc/localtime",
        "Asia//Shanghai",
        "../x",
        "Asia/./x",
        "Asia/Sh anghai",
        "Asia/Shanghai\n",
    ] {
        assert!(!valid_zone_id(bad), "{bad:?}");
    }
}

#[test]
fn placeholder_zone_ids_are_not_used_even_when_zoneinfo_has_them() {
    assert!(valid_zone_id("Etc/Unknown"));
    assert!(valid_zone_id("Factory"));
    assert!(!usable_iana_zone_id("Etc/Unknown"));
    assert!(!usable_iana_zone_id("etc/unknown"));
    assert!(!usable_iana_zone_id("Factory"));
    assert!(usable_iana_zone_id("UTC"));
    assert!(usable_iana_zone_id("Etc/GMT-8"));
    // A rootfs that actually ships Etc/Unknown must still not set TZ to that name.
    let env = guest_env(
        &device(None, Some("Etc/Unknown"), Some(8 * 3600)),
        &rootfs(&[], &["Etc/Unknown", "Etc/GMT-8", "UTC"]),
    );
    assert_ne!(get(&env, "TZ"), Some("Etc/Unknown"));
    assert_eq!(get(&env, "TZ"), Some("<+08>-8"));
    let utc = guest_env(
        &device(None, Some("Factory"), Some(0)),
        &rootfs(&[], &["Factory", "UTC"]),
    );
    assert_ne!(get(&utc, "TZ"), Some("Factory"));
    assert_eq!(get(&utc, "TZ"), Some("<+00>0"));
}

#[test]
fn fixed_offsets_use_posix_sign_and_named_offsets() {
    assert_eq!(posix_fixed_offset(8 * 3600).as_deref(), Some("<+08>-8"));
    assert_eq!(posix_fixed_offset(0).as_deref(), Some("<+00>0"));
    assert_eq!(posix_fixed_offset(-5 * 3600).as_deref(), Some("<-05>5"));
    assert_eq!(
        posix_fixed_offset(5 * 3600 + 1800).as_deref(),
        Some("<+0530>-5:30")
    );
    assert_eq!(
        posix_fixed_offset(-(9 * 3600 + 1800)).as_deref(),
        Some("<-0930>9:30")
    );
    assert_eq!(
        posix_fixed_offset(5 * 3600 + 45 * 60 + 30).as_deref(),
        Some("<+0545>-5:45")
    );
    assert_eq!(posix_fixed_offset(19 * 3600), None);
}

#[test]
fn font_binds_cover_existing_android_font_dirs_under_usr_share_fonts() {
    let binds = android_font_binds(|p| p == "/system/fonts" || p == "/product/fonts");
    assert_eq!(
        binds,
        vec![
            Bind {
                host: "/system/fonts".into(),
                guest: "/usr/share/fonts/lunet-android/system".into(),
            },
            Bind {
                host: "/product/fonts".into(),
                guest: "/usr/share/fonts/lunet-android/product".into(),
            },
        ]
    );
    assert!(android_font_binds(|_| false).is_empty());
    for (_, guest) in ANDROID_FONT_DIRS {
        assert!(guest.starts_with("/usr/share/fonts/"), "{guest}");
    }
}

fn temp_root(tag: &str) -> PathBuf {
    let root =
        std::env::temp_dir().join(format!("lunet-guest-locale-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("root");
    root
}

/// A minimal glibc locale-archive: header, name hash table, string table.
fn write_archive(path: &Path, names: &[(&str, bool)]) {
    let header_len = 56u32;
    let namehash_offset = header_len;
    let namehash_size = names.len() as u32 + 1;
    let string_offset = namehash_offset + namehash_size * 12;
    let mut strings = Vec::new();
    let mut entries = Vec::new();
    for (name, live) in names {
        let offset = string_offset + strings.len() as u32;
        strings.extend_from_slice(name.as_bytes());
        strings.push(0);
        entries.push((offset, if *live { 4096u32 } else { 0 }));
    }
    let mut out = Vec::new();
    for word in [
        AR_MAGIC,
        0,
        namehash_offset,
        names.len() as u32,
        namehash_size,
        string_offset,
        strings.len() as u32,
        strings.len() as u32,
        0,
        0,
        0,
        0,
        0,
        0,
    ] {
        out.extend_from_slice(&word.to_le_bytes());
    }
    for (offset, locrec) in &entries {
        out.extend_from_slice(&7u32.to_le_bytes());
        out.extend_from_slice(&offset.to_le_bytes());
        out.extend_from_slice(&locrec.to_le_bytes());
    }
    out.extend_from_slice(&[0u8; 12]); // one empty slot
    out.extend_from_slice(&strings);
    std::fs::create_dir_all(path.parent().expect("parent")).expect("dir");
    std::fs::write(path, out).expect("archive");
}

#[test]
fn host_rootfs_reads_locale_archive_dirs_and_zoneinfo() {
    let root = temp_root("host");
    let fs = HostRootfs::new(&root);
    assert!(!fs.has_utf8_locale("zh_CN"));
    assert!(!fs.has_zoneinfo("Asia/Shanghai"));

    write_archive(
        &root.join(LOCALE_ARCHIVE),
        &[
            ("C.utf8", true),
            ("zh_CN.utf8", true),
            ("ja_JP.utf8", false),
        ],
    );
    assert_eq!(
        archive_locale_names(&root.join(LOCALE_ARCHIVE)).expect("names"),
        vec!["C.utf8".to_string(), "zh_CN.utf8".to_string()]
    );
    assert!(fs.has_utf8_locale("zh_CN"));
    assert!(!fs.has_utf8_locale("ja_JP"), "deleted entries do not count");

    let ko = root.join(LOCALE_DIR).join("ko_KR.utf8");
    std::fs::create_dir_all(&ko).expect("ko");
    std::fs::write(ko.join("LC_CTYPE"), b"x").expect("ctype");
    assert!(fs.has_utf8_locale("ko_KR"));

    let zone = root.join(ZONEINFO_DIR).join("Asia");
    std::fs::create_dir_all(&zone).expect("zone");
    std::fs::write(zone.join("Shanghai"), b"TZif").expect("tzif");
    assert!(fs.has_zoneinfo("Asia/Shanghai"));

    let env = guest_env(
        &device(Some("zh-Hans-CN"), Some("Asia/Shanghai"), Some(28800)),
        &fs,
    );
    assert_eq!(get(&env, "LANG"), Some("zh_CN.UTF-8"));
    assert_eq!(get(&env, "TZ"), Some("Asia/Shanghai"));
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn malformed_archives_are_rejected_not_trusted() {
    let root = temp_root("bad");
    let path = root.join(LOCALE_ARCHIVE);
    std::fs::create_dir_all(path.parent().expect("parent")).expect("dir");
    std::fs::write(&path, [0u8; 64]).expect("zero");
    assert!(archive_locale_names(&path).is_err());
    let mut huge = Vec::new();
    for word in [AR_MAGIC, 0, 56, 1, u32::MAX, 56, 1, 1] {
        huge.extend_from_slice(&word.to_le_bytes());
    }
    std::fs::write(&path, huge).expect("huge");
    assert!(archive_locale_names(&path).is_err());
    assert!(!HostRootfs::new(&root).has_utf8_locale("zh_CN"));
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn tz_prefers_zoneinfo_then_the_device_rule_then_the_fixed_offset() {
    let berlin = "<+01>-1<+02>-2,M3.5.0/2,M10.5.0/3";
    let d = DeviceLocale {
        posix_rule: Some(berlin.to_string()),
        ..device(None, Some("Europe/Berlin"), Some(3600))
    };
    let with_zone = guest_env(&d, &rootfs(&[], &["Europe/Berlin"]));
    assert_eq!(get(&with_zone, "TZ"), Some("Europe/Berlin"));
    // Without tzdata the rule keeps summer time switching inside a long session.
    let rule_only = guest_env(&d, &rootfs(&[], &[]));
    assert_eq!(get(&rule_only, "TZ"), Some(berlin));
    // A value glibc could read as a file (or garbage) falls back to the fixed offset.
    for bad in [":/etc/passwd", "/etc/localtime", "<+01>-1<+02>,M3.5.0/2", "x"] {
        let d = DeviceLocale {
            posix_rule: Some(bad.to_string()),
            ..device(None, None, Some(3600))
        };
        assert_eq!(get(&guest_env(&d, &rootfs(&[], &[])), "TZ"), Some("<+01>-1"), "{bad}");
    }
}

#[test]
fn posix_rules_are_validated() {
    for ok in [
        "<+08>-8",
        "<+01>-1<+02>,M3.5.0/2,M10.5.0/3",
        "<+01>-1<+02>-2,M3.5.0/2,M10.5.0/3",
        "<-05>5<-04>4,M3.2.0/2,M11.1.0/2",
        "<+10>-10<+11>-11,M10.1.0/2,M4.1.0/3",
        "<-0330>3:30<-0230>2:30,M3.2.0/2,M11.1.0/2",
        "<+00>0<+01>-1,M3.5.0/1,M10.5.0/2",
        "<+1030>-10:30<+11>-11,M10.1.0/2,M4.1.0/2",
        "<-03>3<-02>,M3.5.0/-2,M10.5.0/-1",
        "<+02>-2<+03>,M3.5.4/24,M10.5.5/1",
        "EST5EDT,M3.2.0,M11.1.0",
        "<+00>0<+01>,J60/2,J300/2",
    ] {
        assert!(valid_posix_rule(ok), "{ok}");
    }
    for bad in [
        "",
        ":Europe/Berlin",
        "Europe/Berlin",
        "<+08>",
        "<>0",
        "AB0",
        "<+08>-25",
        "<+01>-1<+02>,M13.5.0,M10.5.0",
        "<+01>-1<+02>,M3.6.0,M10.5.0",
        "<+01>-1<+02>,M3.5.7,M10.5.0",
        "<+01>-1<+02>,M3.5.0/168,M10.5.0",
        "<+01>-1<+02>,M3.5.0",
        "<+01>-1<+02>,M3.5.0,M10.5.0,",
        "<+01>-1<+02>,J0,J300",
        "<+01>-1 <+02>",
        &"A".repeat(80),
    ] {
        assert!(!valid_posix_rule(bad), "{bad}");
    }
}

#[test]
fn app_language_options_map_to_the_generated_rootfs_locales() {
    // GuestLanguage.OPTIONS in the app against the six locale.gen lines of the SteamOS rootfs recipe.
    for (tag, want) in [
        ("zh-Hans-CN", "zh_CN"),
        ("zh-Hant-TW", "zh_TW"),
        ("zh-Hant-HK", "zh_HK"),
        ("ja-JP", "ja_JP"),
        ("ko-KR", "ko_KR"),
        ("en-US", "en_US"),
    ] {
        assert_eq!(posix_locale_name(tag).as_deref(), Some(want), "{tag}");
    }
}

#[test]
fn result_record_says_what_the_guest_got() {
    let dir = temp_root("result");
    std::fs::create_dir_all(&dir).expect("dir");
    record_result(&dir, Some("zh-Hans-CN"), "zh_CN.UTF-8").expect("write");
    let text = std::fs::read_to_string(dir.join(RESULT_FILE)).expect("read");
    assert_eq!(text, "requested=zh-Hans-CN\nlang=zh_CN.UTF-8\nfallback=0\n");
    record_result(&dir, None, FALLBACK_LANG).expect("rewrite");
    let text = std::fs::read_to_string(dir.join(RESULT_FILE)).expect("read");
    assert_eq!(text, "requested=\nlang=C.UTF-8\nfallback=1\n");
    record_result(&dir, Some("zh\nlang=evil/../x"), "C.UTF-8").expect("odd tag");
    let text = std::fs::read_to_string(dir.join(RESULT_FILE)).expect("read");
    assert_eq!(text.lines().count(), 3, "{text}");
    assert!(text.starts_with("requested=zhlangevil..x\n"), "{text}");
    assert!(!dir.join(".guest_locale.tmp").exists());
    // A leftover at the temp name (the dir is visible to the guest) is replaced, never written through.
    std::fs::write(dir.join(".guest_locale.tmp"), "stale").expect("stale tmp");
    record_result(&dir, Some("ja-JP"), "ja_JP.UTF-8").expect("over stale tmp");
    let text = std::fs::read_to_string(dir.join(RESULT_FILE)).expect("read");
    assert_eq!(text, "requested=ja-JP\nlang=ja_JP.UTF-8\nfallback=0\n");
    assert!(!dir.join(".guest_locale.tmp").exists());
    #[cfg(unix)]
    {
        let outside = dir.join("outside");
        std::fs::write(&outside, "keep").expect("outside");
        std::os::unix::fs::symlink(&outside, dir.join(".guest_locale.tmp")).expect("symlink");
        record_result(&dir, None, FALLBACK_LANG).expect("over symlink");
        assert_eq!(std::fs::read_to_string(&outside).expect("outside"), "keep");
        assert!(
            std::fs::symlink_metadata(dir.join(RESULT_FILE))
                .expect("meta")
                .is_file()
        );
    }
    let missing = dir.join("missing");
    assert!(record_result(&missing, None, FALLBACK_LANG).is_err());
    assert!(!missing.exists());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn synthetic_tzif2_encodes_rfc8536_footer_and_writes_under_runtime_zoneinfo() {
    let bytes = encode_synthetic_tzif2("<+08>-8").expect("tzif2");
    // TZif v2 magic + version byte '2' at offset 0 and second header at offset 51 (44 header + 6 ttinfo + 1 char).
    assert_eq!(&bytes[0..5], b"TZif2");
    assert_eq!(&bytes[51..56], b"TZif2");
    assert!(bytes.ends_with(b"\n<+08>-8\n"), "missing POSIX TZ footer");
    assert!(encode_synthetic_tzif2(":/etc/passwd").is_none());

    let dir = temp_root("synth-tzif");
    let written = write_synthetic_tzif2(&dir, "Asia/Shanghai", "<+08>-8").expect("write");
    assert_eq!(written, dir.join(RUNTIME_ZONEINFO_DIR).join("Asia/Shanghai"));
    assert_eq!(std::fs::read(&written).expect("read"), bytes);

    // Invalid/traversal zone IDs or bad POSIX rules are rejected without writing anything.
    assert!(write_synthetic_tzif2(&dir, "../etc/passwd", "<+08>-8").is_err());
    assert!(write_synthetic_tzif2(&dir, "Etc/Unknown", "<+08>-8").is_err());
    assert!(write_synthetic_tzif2(&dir, "Asia/Shanghai", ":/etc/passwd").is_err());

    // Device fallback rule prefers valid posix_rule, else fixed UTC offset.
    let d_rule = DeviceLocale {
        posix_rule: Some("<+01>-1<+02>-2,M3.5.0/2,M10.5.0/3".into()),
        ..device(None, Some("Europe/Berlin"), Some(3600))
    };
    assert_eq!(
        fallback_posix_rule(&d_rule).as_deref(),
        Some("<+01>-1<+02>-2,M3.5.0/2,M10.5.0/3")
    );
    let d_off = device(None, Some("Asia/Shanghai"), Some(8 * 3600));
    assert_eq!(fallback_posix_rule(&d_off).as_deref(), Some("<+08>-8"));
    let _ = std::fs::remove_dir_all(&dir);
}
