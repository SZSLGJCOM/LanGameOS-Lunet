use super::*;
use crate::wine_dxvk_log::{KnownFailure, Verdict, parse_run_log};

const CUBE_LOG: &str = include_str!("fixtures/k50_pro_wine_dxvk_cube.txt");
const SMOKE_LOG: &str = include_str!("fixtures/k50_pro_wine_dxvk_smoke.txt");

fn fake_elf_with_feature(value: u32) -> Vec<u8> {
    let mut v = vec![0u8; 0x248];
    v.extend_from_slice(&AARCH64_FEATURE_1_AND_HEADER);
    v.extend_from_slice(&value.to_le_bytes());
    v.extend_from_slice(&[0u8; 64]);
    v
}

#[test]
fn deploy_table_digests_are_valid_and_paths_unique() {
    for (i, f) in DEPLOY_FILES.iter().enumerate() {
        assert!(
            Sha256Digest::from_hex(f.sha256_hex).is_ok(),
            "{}",
            f.rel_path
        );
        assert!(f.size > 0);
        assert!(
            DEPLOY_FILES[i + 1..]
                .iter()
                .all(|o| o.rel_path != f.rel_path)
        );
    }
    assert!(Sha256Digest::from_hex(NTDLL_UPSTREAM_SHA256).is_ok());
    assert!(Sha256Digest::from_hex(WIN32U_UPSTREAM_SHA256).is_ok());
}

#[test]
fn verify_deployed_checks_size_then_digest() {
    let f = deploy_file("icd.json").expect("pinned");
    let good = Sha256Digest::from_hex(f.sha256_hex).expect("hex");
    assert_eq!(verify_deployed("icd.json", 151, &good), Ok(()));
    assert!(matches!(
        verify_deployed("icd.json", 150, &good),
        Err(DeployError::SizeMismatch { .. })
    ));
    let bad = Sha256Digest([0; 32]);
    assert!(matches!(
        verify_deployed("icd.json", 151, &bad),
        Err(DeployError::DigestMismatch { .. })
    ));
    assert!(matches!(
        verify_deployed("nope", 1, &good),
        Err(DeployError::UnknownFile(_))
    ));
}

#[test]
fn strip_bti_flips_3_to_2_at_device_offset_and_is_idempotent() {
    let mut elf = fake_elf_with_feature(3);
    assert_eq!(requests_bti(&elf), Some(true));
    assert_eq!(
        strip_bti(&mut elf),
        Ok(PatchOutcome::Applied { offset: 0x250 })
    );
    assert_eq!(read_u32_le(&elf, 0x250), Some(2));
    assert_eq!(requests_bti(&elf), Some(false));
    assert_eq!(
        strip_bti(&mut elf),
        Ok(PatchOutcome::AlreadyApplied { offset: 0x250 })
    );
}

#[test]
fn strip_bti_rejects_missing_or_duplicate_property() {
    let mut none = vec![0u8; 128];
    assert_eq!(strip_bti(&mut none), Err(PatchError::PatternNotFound));
    let mut dup = fake_elf_with_feature(3);
    dup.extend_from_slice(&AARCH64_FEATURE_1_AND_HEADER);
    dup.extend_from_slice(&3u32.to_le_bytes());
    assert_eq!(strip_bti(&mut dup), Err(PatchError::Ambiguous(2)));
}

#[test]
fn headless_patch_keeps_length_and_is_idempotent() {
    let mut so = b"\x7fELF....VK_KHR_surface\0VK_WINE_nulldrv_surface\0tail".to_vec();
    let len = so.len();
    assert_eq!(
        patch_headless_surface(&mut so),
        Ok(PatchOutcome::Applied { offset: 23 })
    );
    assert_eq!(so.len(), len);
    assert!(find_all(&so, NULLDRV_SURFACE_EXT).is_empty());
    assert_eq!(
        patch_headless_surface(&mut so),
        Ok(PatchOutcome::AlreadyApplied { offset: 23 })
    );
    let mut other = b"nothing here".to_vec();
    assert_eq!(
        patch_headless_surface(&mut other),
        Err(PatchError::PatternNotFound)
    );
}

fn launch() -> WineLaunch {
    WineLaunch {
        root: "/data/data/com.langame.lunet.gfxprobe/files/g".to_owned(),
        work_dir: "test/cube".to_owned(),
        exe: "cube_offscreen.exe".to_owned(),
        args: vec![],
        extra_env: vec![("LUNET_FRAMES".to_owned(), "3000".to_owned())],
    }
}

#[test]
fn launch_spec_matches_validated_script() {
    let s = launch().spec().expect("valid");
    let g = "/data/data/com.langame.lunet.gfxprobe/files/g";
    assert_eq!(s.program, format!("{g}/wine/usr/lib/wine/wine64"));
    assert_eq!(s.argv[1], "cube_offscreen.exe");
    assert_eq!(s.cwd, format!("{g}/test/cube"));
    let get = |k: &str| {
        s.env
            .iter()
            .find(|(ek, _)| ek == k)
            .map(|(_, v)| v.as_str())
    };
    assert_eq!(
        get("WINEDLLOVERRIDES"),
        Some("d3d11,dxgi=n,b;mscoree,mshtml=")
    );
    assert_eq!(
        get("VK_ICD_FILENAMES"),
        Some(format!("{g}/icd.json").as_str())
    );
    assert_eq!(
        get("WINESERVER"),
        Some(format!("{g}/wine/usr/lib/wine/wineserver64").as_str())
    );
    assert_eq!(get("LUNET_FRAMES"), Some("3000"));
    assert_eq!(s.unset_env, &["DISPLAY", "WAYLAND_DISPLAY"]);
}

#[test]
fn launch_spec_rejects_bad_input() {
    let mut l = launch();
    l.root = "relative".to_owned();
    assert_eq!(l.spec(), Err(LaunchError::RootNotAbsolute));
    let mut l = launch();
    l.exe = "../x.exe".to_owned();
    assert!(matches!(l.spec(), Err(LaunchError::BadExe(_))));
    let mut l = launch();
    l.work_dir = "test/../..".to_owned();
    assert!(matches!(l.spec(), Err(LaunchError::BadPath(_))));
    let mut l = launch();
    l.extra_env
        .push(("WINEPREFIX".to_owned(), "/tmp".to_owned()));
    assert!(matches!(l.spec(), Err(LaunchError::ReservedEnv(_))));
    let mut l = launch();
    l.extra_env.push(("DISPLAY".to_owned(), ":0".to_owned()));
    assert!(matches!(l.spec(), Err(LaunchError::ReservedEnv(_))));
}

#[test]
fn parses_real_cube_run() {
    let r = parse_run_log(CUBE_LOG);
    assert_eq!(
        r.dxvk_device.as_deref(),
        Some("Mali-G710 MC10 (panvk 26.2.99)")
    );
    assert_eq!(r.dxvk_driver.as_deref(), Some("panvk 26.2.99"));
    let a = r.adapter.as_ref().expect("adapter");
    assert_eq!(
        (a.name.as_str(), a.vendor_id, a.device_id),
        ("Mali-G710 MC10", 0x13b5, 0xa862_0004)
    );
    let f = r.frames.expect("frames");
    assert_eq!(f.frames, 40_000);
    assert!((f.avg_fps - 741.1).abs() < 1e-9);
    assert!(r.fps_samples.len() >= 50);
    assert_eq!(r.center_pixel, Some([45, 67, 108, 255]));
    assert_eq!(r.exit_code, Some(0));
    assert_eq!(r.verdict(), Verdict::Pass);
}

#[test]
fn parses_real_smoke_run() {
    let r = parse_run_log(SMOKE_LOG);
    assert!(r.readback_pass);
    assert_eq!(r.adapter.as_ref().and_then(|a| a.vram_mib), Some(8583));
    assert_eq!(r.center_pixel, Some([64, 128, 191, 255]));
    assert_eq!(r.verdict(), Verdict::Pass);
}

#[test]
fn recognises_failure_signatures() {
    let log = "0024:err:virtual:map_image_into_view failed to set 60000020 protection on L\"x\" section .text, noexec filesystem?\n\
               0024:err:virtual:map_image_into_view failed to set 60000020 protection on L\"y\" section .text\n\
               0024:err:vulkan:wine_vkCreateInstance Failed to create instance, res=-7\n\
               D3D11_CLEAR_READBACK FAIL\nrc=1\n";
    let r = parse_run_log(log);
    assert_eq!(
        r.failures,
        vec![
            KnownFailure::MapImageProtection,
            KnownFailure::VkCreateInstance(-7),
            KnownFailure::ReadbackFail
        ]
    );
    assert_eq!(r.exit_code, Some(1));
    assert_eq!(r.verdict(), Verdict::Fail);
    assert_eq!(
        parse_run_log("garbage\nadapter \"broken\nFRAMES x seconds y\n").verdict(),
        Verdict::Fail
    );
}

#[test]
fn launch_spec_rejects_windows_path_executables() {
    for exe in [
        r"..\outside.exe",
        r"dir\other.exe",
        r"C:\other.exe",
        "C:other.exe",
        r"\\server\share\other.exe",
    ] {
        let mut request = launch();
        request.exe = exe.to_owned();
        assert_eq!(
            request.spec(),
            Err(LaunchError::BadExe(exe.to_owned())),
            "Wine executable must be a filename, not a Windows path: {exe}"
        );
    }
}

#[test]
fn launch_spec_preserves_filename_and_argument_boundaries() {
    let mut request = launch();
    request.exe = "My Game.EXE".to_owned();
    request.args = vec![
        "--level".to_owned(),
        "level one".to_owned(),
        r"C:\Game Data".to_owned(),
    ];
    let spec = request.spec().expect("filename with spaces is valid");
    assert_eq!(spec.argv[0], spec.program);
    assert_eq!(spec.argv[1], request.exe);
    assert_eq!(&spec.argv[2..], request.args.as_slice());
    assert_eq!(spec.cwd, format!("{}/{}", request.root, request.work_dir));
}
#[test]
fn android_icd_pin_matches_verified_triad() {
    use crate::driver_plan::{VERIFIED_MALI_ANDROID_ICD_SHA256, VERIFIED_MALI_ANDROID_ICD_SIZE};
    assert_eq!(ANDROID_ICD_FILE.size, VERIFIED_MALI_ANDROID_ICD_SIZE);
    assert_eq!(ANDROID_ICD_FILE.sha256_hex, VERIFIED_MALI_ANDROID_ICD_SHA256);
    let good = Sha256Digest::from_hex(ANDROID_ICD_FILE.sha256_hex).unwrap();
    assert_eq!(verify_android_icd(ANDROID_ICD_FILE.size, &good), Ok(()));
    assert!(matches!(
        verify_android_icd(ANDROID_ICD_FILE.size - 1, &good),
        Err(DeployError::SizeMismatch { .. })
    ));
}
