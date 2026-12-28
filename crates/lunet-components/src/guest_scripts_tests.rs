use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use super::WINE_SHIM;

fn executable(path: &Path, bytes: &[u8]) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, bytes).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

fn elf(machine: u8) -> Vec<u8> {
    let mut bytes = vec![0; 64];
    bytes[..4].copy_from_slice(b"\x7fELF");
    bytes[4] = if machine == 3 { 1 } else { 2 };
    bytes[5] = 1;
    bytes[18] = machine;
    bytes
}

#[test]
fn wine_shim_executes_only_the_selected_runtime_and_preserves_arguments() {
    let root = std::env::temp_dir().join(format!("lunet-wine-selected-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let wine = root.join("wine/bin/wine");
    let fex = root.join("fex/bin/FEXInterpreter");
    let box64 = root.join("rootfs/usr/bin/box64");
    let x64 = root.join("rootfs/usr/lib/x86_64-linux-gnu/libc.so.6");
    let x32 = root.join("rootfs/usr/lib/i386-linux-gnu/libc.so.6");
    let bash = root.join("rootfs/usr/lib/lunet-x86/bin/bash");
    let fex_root = root.join("fex-rootfs");
    fs::create_dir_all(&fex_root).unwrap();
    let report = b"#!/bin/sh\nprintf 'runner=%s\\n' \"$0\"\nprintf 'arg=%s\\n' \"$@\"\nprintf 'preload=%s fex=%s vk=%s wsi=%s\\n' \"${LD_PRELOAD-unset}\" \"${FEX_ROOTFS-unset}\" \"${LUNET_X86_VK-unset}\" \"${MESA_VK_WSI_DEBUG-unset}\"\n";
    executable(&wine, &elf(0x3e));
    executable(&fex, report);
    executable(&box64, report);
    executable(&bash, &elf(0x3e));
    executable(&x64, &elf(0x3e));
    let shim = root.join("lunet-wine");
    // Use the production constant. Substitute only absolute guest fixtures to avoid touching
    // the host's /usr; all selection, argument quoting and environment logic runs unchanged.
    let source = WINE_SHIM
        .replace("/usr/bin/box64", box64.to_str().unwrap())
        .replace("/usr/lib/x86_64-linux-gnu/libc.so.6", x64.to_str().unwrap())
        .replace("/usr/lib/i386-linux-gnu/libc.so.6", x32.to_str().unwrap())
        .replace("/usr/lib/lunet-x86/bin/bash", bash.to_str().unwrap());
    executable(&shim, source.as_bytes());
    let run = |choice: &str, rootfs: &Path| -> Output {
        Command::new("/bin/sh")
            .arg(&shim)
            .args(["Game with spaces.exe", "--quoted=value with spaces", "$(literal)"])
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("LUNET_WINE", &wine)
            .env("LUNET_WINE_DIR", root.join("wine"))
            .env("LUNET_X86_TRANSLATOR", choice)
            .env("LUNET_X86_EMULATOR", &fex)
            .env("FEX_ROOTFS", rootfs)
            .env("FEX_THUNKCONFIG", "/preset-thunks.json")
            .env("LUNET_X86_VK", "thunk")
            .env("DISPLAY", ":0")
            .env("LUNET_GAME_MESA_VK_WSI_DEBUG", "sw")
            .env("MESA_VK_WSI_DEBUG", "keep")
            .env("LD_PRELOAD", "")
            .output()
            .unwrap()
    };
    let assert_runner = |output: Output, runner: &Path| -> String {
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        let text = String::from_utf8(output.stdout).unwrap();
        assert!(text.starts_with(&format!("runner={}\narg={}\n", runner.display(), wine.display())), "{text}");
        assert!(text.contains("arg=Game with spaces.exe\narg=--quoted=value with spaces\narg=$(literal)\n"), "{text}");
        assert!(text.contains("preload=unset"), "{text}");
        text
    };
    let box_output = assert_runner(run("box64", &fex_root), &box64);
    assert!(box_output.contains("fex=unset vk=unset wsi=keep"), "{box_output}");
    let fex_output = assert_runner(run("fex", &fex_root), &fex);
    assert!(fex_output.contains(&format!("fex={} vk=thunk wsi=sw", fex_root.display())), "{fex_output}");

    let refuses = |output: Output, reason: &str| {
        assert_eq!(output.status.code(), Some(126));
        assert!(output.stdout.is_empty(), "no alternate runner may execute");
        assert!(String::from_utf8_lossy(&output.stderr).contains(reason));
    };
    refuses(run("fex", &PathBuf::from("/missing-lunet-rootfs")), "FEX RootFS");
    executable(&wine, &elf(3));
    refuses(run("box64", &fex_root), "libraries/bash");
    executable(&x32, &elf(3));
    assert_runner(run("box64", &fex_root), &box64);
    fs::remove_file(&box64).unwrap();
    refuses(run("box64", &fex_root), "Box64 runner");
    executable(&box64, report);
    fs::remove_file(&fex).unwrap();
    refuses(run("fex", &fex_root), "fex runner");

    // A non-x86 launcher executes directly despite unavailable selected x86 dependencies.
    executable(&wine, b"#!/bin/sh\nprintf 'native:%s\\n' \"$1\"\n");
    let native = run("fex", &PathBuf::from("/missing-lunet-rootfs"));
    assert!(native.status.success());
    assert_eq!(native.stdout, b"native:Game with spaces.exe\n");
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn media_bundle_search_path_excludes_public_wine_upgrades() {
    let root = std::env::temp_dir().join(format!("lunet-wine-media-search-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let media = root.join("media");
    fs::create_dir_all(media.join("gstreamer-1.0")).unwrap();
    let modules = media.join("aarch64-windows");
    fs::create_dir_all(&modules).unwrap();
    // Exercise the exact media-path selection of the production shell with a temporary guest tree.
    let selection = WINE_SHIM.split_once("        _wm_gst=\"\"").unwrap().1
        .split_once("        if [ -n \"$_wm_gst\" ]; then").unwrap().0;
    let selection = selection.replace("/opt/lunet/wine-media", media.to_str().unwrap());
    let script = format!("{selection}\nprintf '%s' \"$WINEDLLPATH\"");
    let run = || {
        let output = Command::new("/bin/sh").args(["-c", &script]).env_clear()
            .env("dir", root.join("wine")).env("WINEDLLPATH", "/user-modules").output().unwrap();
        assert!(output.status.success());
        String::from_utf8(output.stdout).unwrap()
    };
    assert_eq!(run(), format!("{}:/user-modules", media.display()));
    for name in ["mfreadwrite.dll", "msvproc.dll"] {
        fs::write(modules.join(name), b"present").unwrap();
        assert_eq!(run(), "/user-modules");
        fs::remove_file(modules.join(name)).unwrap();
    }
    fs::remove_dir_all(root).unwrap();
}
