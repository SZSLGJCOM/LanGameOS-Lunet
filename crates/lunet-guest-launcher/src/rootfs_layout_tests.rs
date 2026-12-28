use super::*;

const SHA: &str = "1f87cb43ee7789623d2c14ab8310618396d0b12eff6609bdf0e32508511f712c";

fn fex_desc() -> ComponentDescriptor {
    ComponentDescriptor::parse(&format!(
        "name=fex\nversion=2611\nsha256={SHA}\ndelivery=download\n"
    ))
    .unwrap()
}

#[test]
fn component_dir_is_name_version_sha_prefix() {
    let l = Layout::new("/data/data/app/files");
    assert_eq!(
        l.component_dir(&fex_desc()).unwrap(),
        PathBuf::from("/data/data/app/files/components/fex/2611-1f87cb43ee77")
    );
}

#[test]
fn descriptor_tells_apk_native_from_downloadable() {
    let d = ComponentDescriptor::parse(&format!(
        "# probe-driven\nname=fex-tramp\nversion=1\nsha256={SHA}\ndelivery=apk-native\nnative_file=libfexloader.so\n"
    ))
    .unwrap();
    assert_eq!(
        d.delivery,
        Delivery::ApkNative {
            files: vec!["libfexloader.so".into()]
        }
    );
    assert_eq!(Layout::new("/f").component_dir(&d), None);
    let head = format!("name=a\nversion=1\nsha256={SHA}\n");
    for (text, want) in [
        (head.clone(), LayoutError::BadDescriptor("delivery")),
        (
            head.replace(SHA, "xyz") + "delivery=download",
            LayoutError::BadDigest,
        ),
        (
            head.replace("name=a", "name=../a") + "delivery=download",
            LayoutError::BadName("../a".into()),
        ),
        (
            head.clone() + "delivery=apk-native\nnative_file=../x.so",
            LayoutError::BadDescriptor("native_file"),
        ),
        (
            head + "delivery=download\nnative_file=liba.so",
            LayoutError::BadDescriptor("native_file"),
        ),
    ] {
        assert_eq!(
            ComponentDescriptor::parse(&text).unwrap_err(),
            want,
            "{text}"
        );
    }
}

#[test]
fn names_markers_and_legacy_lookup() {
    assert!(PrefixId::new("steam-proton-1").is_ok());
    for bad in ["", ".wine", "a/b", "..", "A", &"x".repeat(65)] {
        assert!(PrefixId::new(bad).is_err(), "{bad}");
    }
}

#[test]
fn binds_keep_same_absolute_paths_and_no_home_remap() {
    let l = Layout::new("/data/data/app/files");
    let p = PrefixId::new("p1").unwrap();
    let binds = l.bind_plan(&[fex_desc()], Some(&p));
    let same = |h: &str| binds.iter().any(|b| b.host == h && b.guest == h);
    assert!(same("/data/data/app/files/userdata/wine/p1"));
    assert!(same("/data/data/app/files/userdata/fex"));
    assert!(same(
        "/data/data/app/files/components/fex/2611-1f87cb43ee77"
    ));
    assert!(
        binds
            .iter()
            .any(|b| b.guest == GUEST_STEAM_DIR && b.host.ends_with("userdata/steam"))
    );
    assert!(
        binds
            .iter()
            .any(|b| b.guest == GUEST_RUNTIME && b.host.ends_with("/runtime"))
    );
    assert!(!binds.iter().any(|b| b.guest.contains(".wine")));
    let env = l.env(Some(&p));
    let get = |k: &str| env.iter().find(|(n, _)| n == k).map(|(_, v)| v.as_str());
    assert_eq!(
        get("WINEPREFIX"),
        Some("/data/data/app/files/userdata/wine/p1")
    );
    assert!(l.env(None).iter().all(|(k, _)| k != "WINEPREFIX"));
    assert_eq!(
        resolve_tool("lunet-d3d11", |p| p.starts_with("/opt/p26")).as_deref(),
        Some("/opt/p26/bin/lunet-d3d11")
    );
    assert_eq!(
        resolve_tool("lunet-d3d11", |_| true).as_deref(),
        Some("/opt/lunet/bin/lunet-d3d11")
    );
    assert_eq!(resolve_tool("x", |_| false), None);
    assert_eq!(LayoutMode::from_marker(None), LayoutMode::SingleTree);
    assert_eq!(
        LayoutMode::from_marker(Some("three-layer-v2")),
        LayoutMode::SingleTree
    );
    assert_eq!(
        LayoutMode::from_marker(Some("three-layer-v1\n")),
        LayoutMode::ThreeLayer
    );
}

#[test]
fn fex_locations_are_absolute_directories_with_trailing_slash() {
    for files in ["/data/data/app/files", "/data/data/app/files/"] {
        let env = Layout::new(files).env(None);
        let get = |k: &str| env.iter().find(|(n, _)| n == k).unwrap().1.clone();
        assert_eq!(
            get("FEX_APP_CONFIG_LOCATION"),
            "/data/data/app/files/userdata/fex/"
        );
        assert_eq!(
            get("FEX_APP_DATA_LOCATION"),
            "/data/data/app/files/userdata/fex/"
        );
        assert_eq!(
            get("FEX_APP_CACHE_LOCATION"),
            "/data/data/app/files/userdata/fex/cache/"
        );
        for (k, v) in env.iter().filter(|(k, _)| k.starts_with("FEX_")) {
            assert!(
                v.starts_with('/') && v.ends_with('/') && !v.contains("//"),
                "{k}={v}"
            );
        }
    }
}

#[test]
fn driver_pairs_and_smoke_results_have_typed_paths() {
    let d = ComponentDescriptor::parse(&format!(
        "name=turnip\nversion=25\nsha256={SHA}\ndelivery=download\nkind=vulkan-driver\n"
    ))
    .unwrap();
    assert_eq!(d.kind, ComponentKind::VulkanDriver);
    assert_eq!(fex_desc().kind, ComponentKind::Generic);
    let l = Layout::new("/f");
    assert_eq!(
        l.component_dir(&d).unwrap(),
        PathBuf::from("/f/components/turnip/25-1f87cb43ee77")
    );
    assert_eq!(
        l.driver_smoke("turnip-25", "adreno-740").unwrap(),
        PathBuf::from("/f/userdata/drivers/smoke/turnip-25/adreno-740.json")
    );
    assert!(l.driver_smoke("../x", "g").is_err() && l.driver_smoke("p", "a/b").is_err());
    let bad = format!("name=a\nversion=1\nsha256={SHA}\ndelivery=download\nkind=gpu");
    assert_eq!(
        ComponentDescriptor::parse(&bad).unwrap_err(),
        LayoutError::BadDescriptor("kind")
    );
}

#[test]
fn vulkan_env_pins_the_product_icd_only() {
    let layout = Layout::new("/data/f");
    let icd = Path::new("/data/f/components/vk-panvk/1-abcdef012345/icd.json");
    let env = vulkan_env(&layout, icd).unwrap();
    assert_eq!(env.len(), 2);
    assert!(
        env.iter()
            .all(|(_, v)| v == "/data/f/components/vk-panvk/1-abcdef012345/icd.json")
    );
    assert_eq!(env[0].0, "VK_ICD_FILENAMES");
    for bad in [
        "/usr/share/vulkan/icd.d/panfrost_icd.json",
        "/data/f/components/../x.json",
        "/data/f/components/vk/icd.txt",
    ] {
        assert!(vulkan_env(&layout, Path::new(bad)).is_err(), "{bad}");
    }
    assert!(
        BASE_VULKAN_DIVERTS
            .iter()
            .any(|p| p.ends_with("panfrost_icd.json"))
    );
}
