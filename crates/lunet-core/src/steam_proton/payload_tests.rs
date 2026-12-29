use super::*;
use std::path::PathBuf;

struct Temp(PathBuf);

impl Temp {
    fn new() -> Self {
        let dir = std::env::temp_dir().join(format!("lunet-proton-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&dir).unwrap();
        Self(dir)
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

fn write(path: &Path, bytes: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, bytes).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
    }
}

fn acf(steam: &Path, id: u32, folder: &str, flags: u32) {
    write(
        &steam.join(format!("steamapps/appmanifest_{id}.acf")),
        &format!(
            r#""AppState" {{ "appid" "{id}" "StateFlags" "{flags}" "installdir" "{folder}" }}"#
        ),
    );
}

#[test]
fn official_installation_requires_the_correct_manifest_and_the_actual_files() {
    let Temp(ref steam) = Temp::new();
    assert_eq!(dependencies(steam).unwrap(), [4628740, 4185400]);
    let valve = steam.join("steamapps/common/Proton 11.0 (ARM64)");
    for f in [
        "proton",
        "filelock.py",
        "files/lib/wine/aarch64-unix/lsteamclient.so",
        "files/share/default_pfx_arm64/drive_c/windows/system32/steam.exe",
    ] {
        write(&valve.join(f), "bin");
    }
    write(&valve.join("version"), "1795447101 proton-11.0-3-arm64\n");
    acf(steam, PROTON, VALVE, 1026);
    assert_eq!(dependencies(steam).unwrap(), [PROTON, RUNTIME]);
    acf(steam, PROTON, VALVE, 4);
    assert_eq!(dependencies(steam).unwrap(), [RUNTIME]);
    acf(steam, RUNTIME, SLR, 4);
    let rt = steam.join("steamapps/common/SteamLinuxRuntime_4-arm64");
    let files = rt.join("steamrt4_platform_4.0.1/files");
    write(&files.join("bin/python3.13"), "bin");
    assert_eq!(dependencies(steam).unwrap(), [RUNTIME]);
    for lib in MEDIA {
        write(&files.join(format!("lib/aarch64-linux-gnu/{lib}0")), "lib");
    }
    assert!(dependencies(steam).unwrap().is_empty());
    let second_library = files.join("lib/aarch64-linux-gnu/libvpx.so.9.1");
    write(&second_library, "updated");
    assert!(dependencies(steam).unwrap_err().contains("媒体库版本冲突"));
    fs::remove_file(second_library).unwrap();
    write(
        &rt.join("steamrt4_platform_4.0.2/files/bin/python3.13"),
        "bin",
    );
    assert!(dependencies(steam).unwrap_err().contains("多个"));
    write(&valve.join("version"), "other build");
    assert!(dependencies(steam).unwrap_err().contains("11.0-3"));
}

#[test]
fn mobile_checks_all_three_steam_bridges_and_the_installed_build() {
    let Temp(ref steam) = Temp::new();
    let valve = steam.join("steamapps/common").join(VALVE);
    write(&valve.join("version"), BUILD);
    for file in [
        "aarch64-unix/lsteamclient.so",
        "aarch64-windows/lsteamclient.dll",
        "i386-windows/lsteamclient.dll",
    ] {
        acf(steam, PROTON, VALVE, 4);
        let path = valve.join("files/lib/wine").join(file);
        write(&path, "");
        assert_eq!(mobile_dependencies(steam).unwrap(), [PROTON]);
        write(&path, "complete");
    }
    acf(steam, PROTON, VALVE, 1026);
    assert_eq!(mobile_dependencies(steam).unwrap(), [PROTON]);
    acf(steam, PROTON, VALVE, 4);
    assert!(mobile_dependencies(steam).unwrap().is_empty());
    let paths = mobile_bridge(steam).unwrap().unwrap();
    for (host, guest) in &paths {
        let relative = guest.strip_prefix("compatibilitytools.d/proton-lunet-mobile-arm64/").unwrap();
        assert_eq!(std::path::Path::new(host), valve.join(relative));
        assert_eq!(std::fs::read(host).unwrap(), b"complete");
        assert!(!steam.join(guest).exists());
    }
    assert!(paths.iter().any(|(_, guest)| guest.ends_with("/aarch64-unix/lsteamclient.so")));
    assert!(paths.iter().any(|(_, guest)| guest.ends_with("/aarch64-windows/lsteamclient.dll")));
    assert!(paths.iter().any(|(_, guest)| guest.ends_with("/i386-windows/lsteamclient.dll")));
    write(&valve.join("version"), "changed");
    assert!(mobile_dependencies(steam).unwrap_err().contains("11.0-3"));
}

// A tiny substitute for the pinned binary package; the bytes of both files are "abc".
const ABC: &str = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
const SAMPLE: &[Entry] = &[
    ("lunet-proton", 3, true, ABC),
    ("files/data", 3, false, ABC),
];

#[test]
fn publish_only_verified_files_and_preserve_existing_installations() {
    let Temp(ref root) = Temp::new();
    let steam = root.join("Steam");
    let source = root.join("component");
    let dest = steam.join(TOOLS).join(TOOL);
    fs::create_dir(&steam).unwrap();
    assert!(!tool_status(&steam).unwrap());
    write(&source.join("lunet-proton"), "abc");
    write(&source.join("files/data"), "xyz");
    write(&source.join("other"), "ignored");
    assert!(install_files(&steam, &source, SAMPLE).is_err());
    assert!(!dest.exists());
    assert_eq!(steam.read_dir().unwrap().count(), 1); // only compatibilitytools.d
    write(&source.join("files/data"), "abc");
    install_files(&steam, &source, SAMPLE).unwrap();
    assert!(!dest.join("other").exists());
    write(&dest.join("proton"), "user");
    install_files(&steam, &source, SAMPLE).unwrap();
    assert_eq!(fs::read(dest.join("proton")).unwrap(), b"user");
    assert!(tool_status(&steam).is_err()); // The sample is not a real build.
    write(&dest.join("lunet-proton"), "xyz");
    assert!(install_files(&steam, &source, SAMPLE).is_err());
    assert_eq!(fs::read(dest.join("lunet-proton")).unwrap(), b"xyz");
}

#[test]
fn refuse_existing_even_if_empty_or_incomplete() {
    let Temp(ref root) = Temp::new();
    let dest = root.join(TOOLS).join(TOOL);
    fs::create_dir_all(&dest).unwrap();
    assert!(tool_status(root).is_err());
    assert!(install(root, root).is_err());
    assert_eq!(dest.read_dir().unwrap().count(), 0);
    write(&dest.join("other"), "original");
    assert!(install(root, root).is_err());
    assert_eq!(fs::read(dest.join("other")).unwrap(), b"original");
}

#[cfg(unix)]
#[test]
fn reject_links_and_missing_execute_bit() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let Temp(ref root) = Temp::new();
    let steam = root.join("Steam");
    let source = root.join("component");
    fs::create_dir(&steam).unwrap();
    write(&source.join("lunet-proton"), "abc");
    write(&root.join("other/data"), "abc");
    symlink(root.join("other"), source.join("files")).unwrap();
    assert!(install_files(&steam, &source, SAMPLE).is_err());
    fs::remove_file(source.join("files")).unwrap();
    write(&source.join("files/data"), "abc");
    fs::set_permissions(
        source.join("lunet-proton"),
        fs::Permissions::from_mode(0o600),
    )
    .unwrap();
    assert!(install_files(&steam, &source, SAMPLE).is_err());
    write(&source.join("lunet-proton"), "abc");
    fs::remove_dir(steam.join(TOOLS)).unwrap();
    symlink(root.join("other"), steam.join(TOOLS)).unwrap();
    assert!(install_files(&steam, &source, SAMPLE).is_err());
    assert!(!root.join("other").join(TOOL).exists());
}
