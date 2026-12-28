use super::*;

const RUN: &str = "/data/user/0/com.langame.lunet/files/guest/run";
const HOST: &str = "/data/user/0/com.langame.lunet/files/library/local/0123456789abcdef";

fn app(exe: &str, arch: Option<LocalArch>) -> LocalApp {
    LocalApp {
        game_id: "0123456789abcdef".into(),
        host_dir: HOST.into(),
        exe: exe.into(),
        args: vec![],
        arch,
        root: LocalRoot::Imported,
    }
}

#[test]
fn only_the_app_private_copy_is_accepted() {
    assert_eq!(app("Game.exe", None).validate(RUN), Ok(()));
    for host in [
        "/storage/emulated/0/Games/0123456789abcdef",
        "/data/user/0/com.langame.lunet/files/library/local/0123456789abcdee",
        "/data/user/0/com.langame.lunet/files/library/local",
        "/data/user/0/com.langame.lunet/files/library/local/0123456789abcdef/..",
        "/data/user/0/com.langame.lunet/files/userdata",
    ] {
        let mut a = app("Game.exe", None);
        a.host_dir = host.into();
        assert!(a.validate(RUN).is_err(), "{host}");
    }
    assert!(app("Game.exe", None).validate("/tmp/run").is_err());
}

#[test]
fn bad_ids_exe_paths_and_args_are_refused() {
    for id in ["", "0123456789ABCDEF", "0123456789abcde", "../../../../etc/x"] {
        let mut a = app("Game.exe", None);
        a.game_id = id.into();
        assert!(a.validate(RUN).is_err(), "{id}");
    }
    for exe in ["", "/Game.exe", "../Game.exe", "bin/../../x", "a//b", "a\\b.exe", "./a"] {
        assert!(app(exe, None).validate(RUN).is_err(), "{exe}");
    }
    let mut a = app("Game.exe", None);
    a.args = vec!["x".into(); MAX_ARGS + 1];
    assert!(a.validate(RUN).is_err());
}

#[test]
fn bind_is_the_single_whitelisted_directory() {
    assert_eq!(
        app("Bin/Game.exe", None).bind(),
        (HOST.to_owned(), "/mnt/lunet/local/0123456789abcdef".to_owned())
    );
}

#[test]
fn wine_program_starts_in_the_exe_directory() {
    let mut a = app("Proj/Binaries/Win64/Proj-Win64-Shipping.exe", None);
    a.args = vec!["-dx11".into()];
    assert_eq!(
        a.wine_program("/opt/lunet/bin/lunet-wine"),
        vec![
            "/bin/sh",
            "-c",
            "cd \"$1\" && shift && exec \"$@\"",
            "lunet-local",
            "/mnt/lunet/local/0123456789abcdef/Proj/Binaries/Win64",
            "/opt/lunet/bin/lunet-wine",
            "/mnt/lunet/local/0123456789abcdef/Proj/Binaries/Win64/Proj-Win64-Shipping.exe",
            "-dx11",
        ]
    );
}

#[test]
fn linux_program_wraps_only_x86_with_the_selected_runtime() {
    let fex = X86Translator::Fex { interpreter: "/fex/FEXInterpreter".into() };
    let arm = app("game.arm64", Some(LocalArch::Arm64))
        .linux_program(&fex)
        .unwrap();
    assert_eq!(arm[4], "/mnt/lunet/local/0123456789abcdef");
    assert_eq!(arm[5], "/mnt/lunet/local/0123456789abcdef/game.arm64");
    for arch in [LocalArch::X86_64, LocalArch::I386] {
        for runtime in [&fex, &X86Translator::Box64] {
            let x86 = app("bin/game.x86_64", Some(arch)).linux_program(runtime).unwrap();
            assert_eq!(&x86[5..8], ["/usr/bin/env", "-u", "LD_PRELOAD"]);
            assert_eq!(x86[8], runtime.interpreter());
            assert_eq!(x86[9], "/mnt/lunet/local/0123456789abcdef/bin/game.x86_64");
        }
        assert!(app("g", Some(arch)).linux_program(&X86Translator::Fex { interpreter: String::new() }).is_err());
    }
    assert!(app("g", Some(LocalArch::Unknown)).linux_program(&fex).is_err());
    assert!(app("g", None).linux_program(&fex).is_err());
}

#[test]
fn spec_json_round_trip() {
    let a: LocalApp = serde_json::from_str(&format!(
        r#"{{"gameId":"0123456789abcdef","hostDir":"{HOST}","exe":"g","arch":"x86_64"}}"#
    ))
    .unwrap();
    assert_eq!(a.arch, Some(LocalArch::X86_64));
    assert!(a.args.is_empty());
    assert!(serde_json::from_str::<LocalApp>(r#"{"gameId":"x","hostDir":"/","exe":"g","bind":"/storage"}"#).is_err());
}

#[test]
fn host_dir_must_be_a_real_directory() {
    let root = std::env::temp_dir().join(format!("lunet-local-app-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("game")).unwrap();
    std::fs::write(root.join("file"), b"x").unwrap();
    assert!(check_host_dir(&root.join("game")).is_ok());
    assert!(check_host_dir(&root.join("file")).is_err());
    assert!(check_host_dir(&root.join("missing")).is_err());
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink("/storage", root.join("link")).unwrap();
        assert!(check_host_dir(&root.join("link")).is_err());
    }
    std::fs::remove_dir_all(root).unwrap();
}

const STEAM_GAME: &str = "/storage/emulated/0/Android/data/com.langame.lunet/files/steam/steamapps/common/Portal 2";

fn steam_app(host: &str, id: &str, exe: &str) -> LocalApp {
    LocalApp {
        game_id: id.into(),
        host_dir: host.into(),
        exe: exe.into(),
        args: vec![],
        arch: None,
        root: LocalRoot::SteamLibrary,
    }
}

#[test]
fn steam_library_root_accepts_only_a_common_install_dir() {
    assert_eq!(steam_app(STEAM_GAME, "620", "portal2.exe").validate(RUN), Ok(()));
    for host in [
        "/storage/emulated/0/Android/data/com.langame.lunet/files/steam/steamapps/common",
        "/storage/emulated/0/Android/data/com.langame.lunet/files/steam/steamapps/common/../x",
        "/storage/emulated/0/Android/data/com.langame.lunet/files/steam/steamapps/workshop/x",
        "/x/steamapps/common/a\\b",
        "relative/steamapps/common/Game",
        "/steamapps/common//",
    ] {
        assert!(steam_app(host, "620", "g.exe").validate(RUN).is_err(), "{host}");
    }
    for id in ["", "0620", "62a", "123456789012345678901"] {
        assert!(steam_app(STEAM_GAME, id, "g.exe").validate(RUN).is_err(), "{id}");
    }
    assert!(steam_app(STEAM_GAME, "620", "../g.exe").validate(RUN).is_err());
}

#[test]
fn steam_library_binds_its_install_dir_under_steam_direct() {
    let a = steam_app(STEAM_GAME, "620", "bin/win64/portal2.exe");
    assert_eq!(a.bind(), (STEAM_GAME.to_owned(), "/mnt/lunet/steam-direct/620".to_owned()));
    let argv = a.wine_program("/opt/lunet/bin/lunet-wine");
    assert_eq!(argv[4], "/mnt/lunet/steam-direct/620/bin/win64");
    assert_eq!(argv[6], "/mnt/lunet/steam-direct/620/bin/win64/portal2.exe");
}

#[test]
fn steam_direct_spec_json_names_the_root() {
    let a: LocalApp = serde_json::from_str(&format!(
        r#"{{"gameId":"620","hostDir":"{STEAM_GAME}","exe":"portal2.exe","root":"steamLibrary"}}"#
    ))
    .unwrap();
    assert_eq!(a.root, LocalRoot::SteamLibrary);
    assert!(serde_json::from_str::<LocalApp>(r#"{"gameId":"1","hostDir":"/","exe":"g","root":"storage"}"#).is_err());
}

#[test]
fn local_and_epic_titles_bind_only_their_install_dir_and_are_not_spec_roots() {
    use lunet_components::direct_launch::DirectTarget;
    use lunet_components::title_library::{TitleLaunch, TitleSource};
    let launch = |source, id: &str, dir: &str| TitleLaunch {
        source,
        id: id.into(),
        title: id.into(),
        install_dir: dir.into(),
        target: DirectTarget { exe: "Bin/g.exe".into(), machine: PeMachine::X86_64, steam_api: false, anti_cheat: None },
    };
    let local = LocalApp::from_title(&launch(TitleSource::Local, "Hollow Knight", "/ext/games/Hollow Knight"));
    assert_eq!(local.bind(), ("/ext/games/Hollow Knight".to_owned(), "/mnt/lunet/games/Hollow Knight".to_owned()));
    assert_eq!(local.wine_program("/opt/lunet/bin/lunet-wine")[6], "/mnt/lunet/games/Hollow Knight/Bin/g.exe");
    let colon = LocalApp::from_title(&launch(TitleSource::Local, "Game: Edition", "/ext/games/Game: Edition"));
    assert_eq!(
        colon.bind(),
        (
            "/ext/games/Game: Edition".to_owned(),
            "/mnt/lunet/games/.id.Game%3A Edition".to_owned()
        )
    );
    assert!(!colon.bind().1.contains(':'));
    let epic = LocalApp::from_title(&launch(TitleSource::Epic, "Turaco", "/ext/epic/NuclearThrone"));
    assert_eq!(epic.bind().1, "/mnt/lunet/epic/Turaco");
    assert!(local.validate(RUN).is_err() && epic.validate(RUN).is_err(), "only reachable via the resolvers");
    for root in ["localLibrary", "epicLibrary", "LocalLibrary"] {
        let json = format!(r#"{{"gameId":"0123456789abcdef","hostDir":"{HOST}","exe":"g.exe","root":"{root}"}}"#);
        assert!(serde_json::from_str::<LocalApp>(&json).is_err(), "{root}");
    }
}

fn pe(machine: u16) -> Vec<u8> {
    let mut image = vec![0u8; 0x80];
    image[..2].copy_from_slice(b"MZ");
    image[0x3c..0x40].copy_from_slice(&0x40u32.to_le_bytes());
    image[0x40..0x44].copy_from_slice(b"PE\0\0");
    image[0x44..0x46].copy_from_slice(&machine.to_le_bytes());
    image
}

#[test]
fn wine_pe_check_refuses_32_bit_games_on_a_win64_only_wine() {
    let root = std::env::temp_dir().join(format!("lunet-local-pe-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let game = root.join("steamapps/common/G");
    let wine64 = root.join("wine64");
    let wow = root.join("wow");
    std::fs::create_dir_all(&game).unwrap();
    std::fs::create_dir_all(wine64.join("lib/wine/x86_64-windows")).unwrap();
    std::fs::create_dir_all(wow.join("lib/wine/x86_64-windows")).unwrap();
    std::fs::create_dir_all(wow.join("lib/wine/i386-windows")).unwrap();
    std::fs::write(game.join("g64.exe"), pe(0x8664)).unwrap();
    std::fs::write(game.join("g32.exe"), pe(0x014c)).unwrap();
    std::fs::write(game.join("text.exe"), b"hello").unwrap();
    let host = game.to_string_lossy().replace('\\', "/");
    let at = |exe: &str| steam_app(&host, "1", exe);
    assert_eq!(at("g64.exe").check_wine_pe(Some(&wine64)), Ok(PeMachine::X86_64));
    let err = at("g32.exe").check_wine_pe(Some(&wine64)).unwrap_err();
    assert_eq!(err.error, LaunchError::WineArchMissing);
    assert!(err.detail.contains("32 位"), "{}", err.detail);
    assert_eq!(at("g32.exe").check_wine_pe(Some(&wow)), Ok(PeMachine::I386));
    let code = |exe: &str, wine: Option<&std::path::Path>| at(exe).check_wine_pe(wine).unwrap_err().error;
    assert_eq!(code("text.exe", Some(&wow)), LaunchError::ExeNotWindows);
    assert_eq!(code("missing.exe", Some(&wow)), LaunchError::ExeNotFound);
    assert_eq!(code("g64.exe", None), LaunchError::WineMissing);

    // ARM64EC Wine (`lib/wine/aarch64-windows`) and Proton (`files/lib/wine/...`) host x86_64 PEs.
    let wine_arm64ec = root.join("wine-arm64ec");
    std::fs::create_dir_all(wine_arm64ec.join("lib/wine/aarch64-windows")).unwrap();
    assert_eq!(at("g64.exe").check_wine_pe(Some(&wine_arm64ec)), Ok(PeMachine::X86_64));
    assert_eq!(at("g32.exe").check_wine_pe(Some(&wine_arm64ec)).unwrap_err().error, LaunchError::WineArchMissing);
    let proton_arm64ec = root.join("proton-arm64ec");
    std::fs::create_dir_all(proton_arm64ec.join("files/lib/wine/aarch64-windows")).unwrap();
    std::fs::create_dir_all(proton_arm64ec.join("files/lib/wine/i386-windows")).unwrap();
    assert_eq!(at("g64.exe").check_wine_pe(Some(&proton_arm64ec)), Ok(PeMachine::X86_64));
    assert_eq!(at("g32.exe").check_wine_pe(Some(&proton_arm64ec)), Ok(PeMachine::I386));

    std::fs::remove_dir_all(root).unwrap();
}
fn env(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
    pairs.iter().map(|(k, v)| ((*k).to_owned(), (*v).to_owned())).collect()
}

fn elf(machine: u16) -> Vec<u8> {
    let mut header = vec![0u8; 64];
    header[..4].copy_from_slice(b"\x7fELF");
    header[4] = if machine == 3 { 1 } else { 2 };
    header[5] = 1;
    header[18..20].copy_from_slice(&machine.to_le_bytes());
    header
}

#[test]
fn wine_runtime_needs_dxvk_and_an_emulator_for_x86_wine() {
    let root = std::env::temp_dir().join(format!("lunet-local-wine-rt-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("x86/bin")).unwrap();
    std::fs::create_dir_all(root.join("arm/bin")).unwrap();
    std::fs::write(root.join("x86/bin/wine"), elf(0x3e)).unwrap();
    std::fs::write(root.join("arm/bin/wine"), elf(0xb7)).unwrap();
    let host_of = |tree: &'static str| {
        let root = root.clone();
        move |guest: &str| guest.strip_prefix("/opt/lunet/wine").map(|rest| root.join(format!("{tree}{rest}")))
    };
    let wine = ("LUNET_WINE", "/opt/lunet/wine/bin/wine");
    let dxvk = ("LUNET_DXVK_DIR", "/opt/lunet/dxvk");
    let fex = ("LUNET_X86_EMULATOR", "/opt/lunet/fex/FEXInterpreter");
    let code = |e: Vec<(String, String)>, dxvk_wanted: bool, tree: &'static str| {
        let mut e = e;
        e.push(("FEX_ROOTFS".into(), "/opt/lunet/fex-rootfs".into()));
        check_wine_runtime(&e, dxvk_wanted, host_of(tree)).map_err(|f| (f.error, f.detail))
    };
    // No Wine: left to check_wine_pe (wine_missing).
    assert_eq!(code(env(&[]), true, "x86"), Ok(()));
    let err = code(env(&[wine, fex]), true, "x86").unwrap_err();
    assert_eq!(err.0, LaunchError::ComponentsInvalid);
    assert!(err.1.contains("DXVK"), "{}", err.1);
    // A game whose configuration turned DXVK off runs without it.
    assert_eq!(code(env(&[wine, fex]), false, "x86"), Ok(()));
    let err = code(env(&[wine, dxvk]), true, "x86").unwrap_err();
    assert_eq!(err.0, LaunchError::ComponentsInvalid);
    assert!(err.1.contains("Box64"), "{}", err.1);
    assert_eq!(code(env(&[wine, dxvk, fex]), true, "x86"), Ok(()));
    // An arm64 Wine, or a launcher that cannot be mapped/read, needs no emulator here.
    assert_eq!(code(env(&[wine, dxvk]), true, "arm"), Ok(()));
    assert_eq!(code(env(&[("LUNET_WINE", "/elsewhere/wine"), dxvk]), true, "x86"), Ok(()));
    // The last injected value wins, and an empty one counts as unset.
    assert!(code(env(&[wine, dxvk, ("LUNET_DXVK_DIR", "")]), true, "arm").is_err());
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn wine_inspection_uses_elf_class_and_machine() {
    let root = std::env::temp_dir().join(format!("lunet-wine-arch-{}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    let launcher = root.join("wine");
    for (header, expected) in [
        (elf(0x3e), WineImage::X86(ElfMachine::X86_64)),
        (elf(0x03), WineImage::X86(ElfMachine::I386)),
        (elf(0xb7), WineImage::Other),
        (b"\x7fELF".to_vec(), WineImage::Undetermined),
        (b"not-elf-and-long-enough!!".to_vec(), WineImage::Undetermined),
    ] {
        std::fs::write(&launcher, header).unwrap();
        assert_eq!(inspect_wine_launcher(&launcher), expected);
    }
    let mut wrong_class = elf(0x3e);
    wrong_class[4] = 1;
    std::fs::write(&launcher, wrong_class).unwrap();
    assert_eq!(inspect_wine_launcher(&launcher), WineImage::Other);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn host_path_of_uses_the_longest_prefix_on_a_slash_boundary() {
    let binds = [
        ("/host/opt", "/opt"),
        ("/host/wine", "/opt/lunet/wine"),
    ];
    // Longest prefix wins; exact bind target maps to the host dir itself.
    assert_eq!(
        host_path_of("/opt/lunet/wine/bin/wine", binds).as_deref(),
        Some(std::path::Path::new("/host/wine/bin/wine"))
    );
    assert_eq!(
        host_path_of("/opt/lunet/wine", binds).as_deref(),
        Some(std::path::Path::new("/host/wine"))
    );
    assert_eq!(
        host_path_of("/opt/other", binds).as_deref(),
        Some(std::path::Path::new("/host/opt/other"))
    );
    // Prefix boundary: /opt/lunet is not a prefix of /opt/lunet2.
    assert_eq!(
        host_path_of("/opt/lunet2/wine", [("/host/lunet", "/opt/lunet")]).as_deref(),
        None
    );
    // Nested bind still loses to a longer, more specific one.
    assert_eq!(
        host_path_of("/opt/lunet/wine/lib", binds).as_deref(),
        Some(std::path::Path::new("/host/wine/lib"))
    );
}

#[test]
fn wine_runtime_respects_selected_backend_and_payload_architecture() {
    let root = std::env::temp_dir().join(format!("lunet-selected-runtime-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let host = |guest: &str| root.join(guest.trim_start_matches('/'));
    let write = |guest: &str, data: &[u8]| {
        let path = host(guest);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, data).unwrap();
    };
    let wine = "/opt/lunet/wine/bin/wine";
    let fex = "/opt/lunet/x86/bin/FEXInterpreter";
    let fex_root = "/opt/lunet/fex-rootfs";
    write(wine, &elf(0x3e));
    write(fex, &elf(0xb7));
    std::fs::create_dir_all(host(fex_root)).unwrap();
    let run = |translator: &str, with_rootfs: bool| {
        let mut values = env(&[
            ("LUNET_WINE", wine),
            ("LUNET_X86_EMULATOR", fex),
            ("LUNET_X86_TRANSLATOR", translator),
        ]);
        if with_rootfs {
            values.push(("FEX_ROOTFS".into(), fex_root.into()));
        }
        check_wine_runtime(&values, false, |p| Some(host(p)))
    };
    // FEX being installed must not replace an explicit Box64 choice.
    let missing = run("box64", true).unwrap_err();
    assert!(missing.detail.contains("Box64"), "{}", missing.detail);
    assert_eq!(run("fex", true), Ok(()));
    assert!(run("fex", false).unwrap_err().detail.contains("RootFS"));

    write(lunet_x86_runtime::BOX64_PATH, &elf(0xb7));
    write(lunet_x86_runtime::X86_BASH, &elf(0x3e));
    let x64_lib = format!("{}/libc.so.6", lunet_x86_runtime::X86_64_LIB_DIR);
    let x32_lib = format!("{}/libc.so.6", lunet_x86_runtime::I386_LIB_DIR);
    assert!(run("box64", true).unwrap_err().detail.contains("64 位"));
    write(&x64_lib, &elf(0x3e));
    assert_eq!(run("box64", false), Ok(()), "x64 needs no FEX or i386 libraries");
    write(wine, &elf(0x03));
    assert!(run("box64", true).unwrap_err().detail.contains("32 位"));
    write(&x32_lib, &elf(0x03));
    assert_eq!(run("box64", false), Ok(()));
    write(lunet_x86_runtime::BOX64_PATH, &elf(0x3e));
    assert!(run("box64", true).unwrap_err().detail.contains("Box64"));
    write(lunet_x86_runtime::BOX64_PATH, &elf(0xb7));

    // The converse holds too: usable Box64 cannot conceal a missing selected FEX.
    std::fs::remove_file(host(fex)).unwrap();
    assert!(run("fex", true).unwrap_err().detail.contains("FEX"));
    assert_eq!(run("box64", false), Ok(()));
    write(fex, &elf(0xb7));
    std::fs::remove_dir(host(fex_root)).unwrap();
    assert!(run("fex", true).unwrap_err().detail.contains("RootFS"));
    std::fs::remove_file(host(lunet_x86_runtime::X86_BASH)).unwrap();
    assert!(run("box64", false).unwrap_err().detail.contains("bash"));

    // Native ARM64 Wine does not acquire a dependency on either selected x86 runtime.
    write(wine, &elf(0xb7));
    assert_eq!(run("fex", false), Ok(()));
    assert_eq!(run("box64", false), Ok(()));
    assert_eq!(check_x86_runtime(
        &X86Translator::Fex { interpreter: String::new() },
        ElfMachine::Aarch64, &[], |_| None,
    ), Ok(()));
    assert!(check_x86_runtime(
        &X86Translator::Fex { interpreter: String::new() },
        ElfMachine::X86_64, &[], |_| None,
    ).unwrap_err().detail.contains("安装"));
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn wine_runtime_covers_short_files_empty_emulator_symlinks_and_mapped_components() {
    let root = std::env::temp_dir().join(format!("lunet-local-wine-rt2-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("x86/bin")).unwrap();
    std::fs::create_dir_all(root.join("i386/bin")).unwrap();
    std::fs::create_dir_all(root.join("dxvk")).unwrap();
    std::fs::create_dir_all(root.join("fex")).unwrap();
    std::fs::write(root.join("x86/bin/wine"), elf(0x3e)).unwrap();
    std::fs::write(root.join("i386/bin/wine"), elf(0x03)).unwrap();
    std::fs::write(root.join("x86/bin/short"), b"\x7fEL").unwrap();
    std::fs::write(root.join("x86/bin/script"), b"#!/bin/sh\nexec wine64 \"$@\"\n").unwrap();
    std::fs::write(root.join("fex/FEXInterpreter"), b"fex").unwrap();
    std::fs::create_dir_all(root.join("x86/bin/dirwine")).unwrap();
    let slash = |p: std::path::PathBuf| p.to_string_lossy().replace('\\', "/");
    let binds_x86 = vec![
        (slash(root.join("x86")), "/opt/lunet/wine"),
        (slash(root.join("dxvk")), "/opt/lunet/dxvk"),
        (slash(root.join("fex")), "/opt/lunet/fex"),
    ];
    let binds_i386 = vec![
        (slash(root.join("i386")), "/opt/lunet/wine"),
        (slash(root.join("dxvk")), "/opt/lunet/dxvk"),
        (slash(root.join("fex")), "/opt/lunet/fex"),
    ];
    let mapper = |rows: Vec<(String, &'static str)>| {
        move |guest: &str| {
            let pairs: Vec<(&str, &str)> = rows.iter().map(|(h, g)| (h.as_str(), *g)).collect();
            host_path_of(guest, pairs)
        }
    };
    let wine = ("LUNET_WINE", "/opt/lunet/wine/bin/wine");
    let dxvk = ("LUNET_DXVK_DIR", "/opt/lunet/dxvk");
    let fex = ("LUNET_X86_EMULATOR", "/opt/lunet/fex/FEXInterpreter");
    let run = |e: Vec<(String, String)>, wanted: bool, rows: Vec<(String, &'static str)>| {
        let mut e = e;
        e.push(("FEX_ROOTFS".into(), "/opt/lunet/fex-rootfs".into()));
        check_wine_runtime(&e, wanted, mapper(rows)).map_err(|f| f.error)
    };
    // i386 Wine (e_machine 0x03) also needs FEX.
    assert_eq!(
        run(env(&[wine, dxvk]), true, binds_i386.clone()),
        Err(LaunchError::ComponentsInvalid)
    );
    assert_eq!(run(env(&[wine, dxvk, fex]), true, binds_i386.clone()), Ok(()));
    // Empty LUNET_X86_EMULATOR counts as unset.
    assert_eq!(
        run(env(&[wine, dxvk, ("LUNET_X86_EMULATOR", "")]), true, binds_x86.clone()),
        Err(LaunchError::ComponentsInvalid)
    );
    // Short or non-ELF launchers cannot be classified: fail-open.
    assert_eq!(
        run(env(&[("LUNET_WINE", "/opt/lunet/wine/bin/short"), dxvk]), true, binds_x86.clone()),
        Ok(())
    );
    assert_eq!(
        run(env(&[("LUNET_WINE", "/opt/lunet/wine/bin/script"), dxvk]), true, binds_x86.clone()),
        Ok(())
    );
    // A directory at the launcher path is not opened (FIFO/device analogue).
    assert_eq!(
        run(env(&[("LUNET_WINE", "/opt/lunet/wine/bin/dirwine"), dxvk]), true, binds_x86.clone()),
        Ok(())
    );
    // Mapped DXVK / FEX must actually exist.
    let _ = std::fs::remove_dir(root.join("dxvk"));
    assert_eq!(
        run(env(&[wine, dxvk, fex]), true, binds_x86.clone()),
        Err(LaunchError::ComponentsInvalid)
    );
    std::fs::create_dir_all(root.join("dxvk")).unwrap();
    let _ = std::fs::remove_file(root.join("fex/FEXInterpreter"));
    assert_eq!(
        run(env(&[wine, dxvk, fex]), true, binds_x86.clone()),
        Err(LaunchError::ComponentsInvalid)
    );
    // Symlink: do not follow; cannot classify, fail-open.
    std::fs::write(root.join("fex/FEXInterpreter"), b"fex").unwrap();
    let link = root.join("x86/bin/wine-link");
    let target = root.join("x86/bin/wine");
    let made = {
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&target, &link).is_ok()
        }
        #[cfg(windows)]
        {
            std::os::windows::fs::symlink_file(&target, &link).is_ok()
        }
    };
    if made {
        assert_eq!(inspect_wine_launcher(&link), WineImage::Undetermined);
        assert_eq!(
            run(
                env(&[("LUNET_WINE", "/opt/lunet/wine/bin/wine-link"), dxvk]),
                true,
                binds_x86.clone()
            ),
            Ok(())
        );
    }
    std::fs::remove_dir_all(root).unwrap();
}
