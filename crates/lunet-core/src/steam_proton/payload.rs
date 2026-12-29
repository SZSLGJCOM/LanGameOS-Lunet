//! The guest tool is installed alongside Steam's own tools. Its first invocation adds
//! links to Valve's files, so only the files shipped by Lunet are copied and pinned.

use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::Path;

use lunet_components::library::parse_app_manifest;
use lunet_pc_runtime::manifest::Sha256Digest;
use sha2::{Digest, Sha256};

pub(super) const TOOL: &str = "proton-lunet-arm64";
const TOOLS: &str = "compatibilitytools.d";
const PROTON: u32 = 4628740;
pub(super) const RUNTIME: u32 = 4185400;
const VALVE: &str = "Proton 11.0 (ARM64)";
const SLR: &str = "SteamLinuxRuntime_4-arm64";
const BUILD: &str = "1795447101 proton-11.0-3-arm64";

// build.sh proton-arm64, paired with BUILD. Verify the individual files as well as
// the catalog archive: Steam can run this copy long after the cache is collected.
pub(super) type FileEntry<'a> = (&'a str, u64, bool, &'a str);
type Entry = FileEntry<'static>;
const WAYLAND: &str = "files/lib/wine/aarch64-unix/winewayland.so";
const DRIVER: Entry = (
    WAYLAND,
    172112,
    true,
    "11a3ec381081bc7fa5731339aa51b0e9764920b4af741bf73200eacbfd0e346c",
);
const PREVIOUS_DRIVER: Entry = (
    WAYLAND,
    172080,
    true,
    "3baa8eb59abe51969d0b395c1c88a306a3d59f962e825e5580fee1649a7b998e",
);
const LAUNCHER: Entry = (
    "lunet-proton", 6665, true,
    "f6b34a7aa214f1497730da2902bf86feb5c415b6ead6ddf0549412cd3356178d",
);
const LOCAL_LAUNCHER: Entry = (
    "lunet-proton", 6963, true,
    "5937f23d57aeb73dd8027fca5d294004621e28e54443f1ad27dcb249ff16d303",
);
const PREVIOUS_LAUNCHER: Entry = (
    "lunet-proton", 5863, true,
    "c527751a798ef253495959ca37b33cf98da2e8876a194d996049a95c85db4e97",
);

#[rustfmt::skip]
const fn files(driver: Entry, launcher: Entry) -> [Entry; 11] {
    [
        ("compatibilitytool.vdf", 215, false, "7775449f2fb2bc2c157a738382fb0a7301c55805e6e61987e2da8191e34dafd2"),
        ("files/bin-arm64/wine", 10744, true, "d5e9b9ced151e16caac650eb278a7047bcb3411354ff0828be18852d53618c1b"),
        ("files/bin-arm64/wineserver", 822616, true, "851aa0d529ad6a67508adf67b0524604b86fa71948757085c9b89a7d676dbc5c"),
        ("files/lib/wine/aarch64-unix/ntdll.so", 648288, true, "0ab6708c6c5abfa3a0e0f10e877c2277916f8f2a9646b7da05016367b690ad8a"),
        ("files/lib/wine/aarch64-unix/wine", 10000, true, "ddbfba713d8b270c7f3b24787165156d737314a53133dd80229950c3f7c70435"),
        ("files/lib/wine/aarch64-unix/winebus.so", 100240, true, "8b12dc392598f507f519d0d22feda102194299db80570f7ee1dece6b02ae3117"),
        driver,
        launcher,
        ("proton-prefix.py", 1381, false, "b9e20cfc83ec31f754957b5068a574396b62f90ffb9b263a12b7f91260e739b4"),
        ("toolmanifest.vdf", 108, false, "03e4600e79d6c015dca679be9cd784d4f79edd07df3c96b3668f428ac68c8d38"),
        ("wayland/aarch64-windows/winewayland.drv", 655360, true, "d0bbcaa8c1a061b0eab2d24023d303a0420e29a6f45aad52dbc767ede37ae00b"),
    ]
}

pub(super) fn directory(path: &Path) -> io::Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(m) if m.is_dir() => Ok(true),
        Ok(_) => Err(io::ErrorKind::InvalidData.into()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e),
    }
}

fn executable(metadata: &fs::Metadata) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        metadata.permissions().mode() & 0o100 != 0
    }
    #[cfg(not(unix))]
    {
        let _ = metadata;
        true
    }
}

/// Check every directory on the path, including the source root. All names come
/// from the built-in table or a digest-pinned manifest checked by mobile.rs.
pub(super) fn verify(root: &Path, files: &[FileEntry<'_>], stage: Option<&Path>) -> io::Result<()> {
    if !root.is_absolute() || !directory(root)? {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut buffer = vec![0_u8; 128 * 1024];
    for &(name, size, exec, digest) in files {
        let mut path = root.to_owned();
        let mut parts = name.split('/').peekable();
        while let Some(part) = parts.next() {
            path.push(part);
            if parts.peek().is_some() && !directory(&path)? {
                return Err(io::ErrorKind::NotFound.into());
            }
        }
        let meta = fs::symlink_metadata(&path)?;
        if !meta.is_file() || meta.len() != size || (exec && !executable(&meta)) {
            return Err(io::ErrorKind::InvalidData.into());
        }
        // Copy only the bytes we actually hashed, not a second read of the path.
        let mut target = if let Some(stage) = stage {
            let dest = stage.join(name);
            fs::create_dir_all(dest.parent().expect("file under stage"))?;
            Some(File::create_new(dest)?)
        } else {
            None
        };
        let mut input = File::open(&path)?.take(size + 1);
        let mut hash = Sha256::new();
        loop {
            let n = input.read(&mut buffer)?;
            if n == 0 {
                break;
            }
            hash.update(&buffer[..n]);
            if let Some(file) = &mut target {
                file.write_all(&buffer[..n])?;
            }
        }
        if input.limit() != 1 || Sha256Digest(hash.finalize().into()).to_string() != digest {
            return Err(io::ErrorKind::InvalidData.into());
        }
        if let Some(file) = target {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                file.set_permissions(fs::Permissions::from_mode(if exec { 0o755 } else { 0o644 }))?;
            }
            file.sync_all()?;
        }
    }
    Ok(())
}

fn installed(steam: &Path, files: &[Entry]) -> io::Result<bool> {
    if !steam.is_absolute() || !directory(steam)? {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let tools = steam.join(TOOLS);
    let tool = tools.join(TOOL);
    if !directory(&tools)? || !directory(&tool)? {
        return Ok(false);
    }
    verify(&tool, files, None)?;
    Ok(true)
}

pub(super) fn tool_status(steam: &Path) -> Result<bool, String> {
    installed(steam, &files(DRIVER, LAUNCHER))
        .or_else(|_| installed(steam, &files(DRIVER, LOCAL_LAUNCHER)))
        .or_else(|_| installed(steam, &files(PREVIOUS_DRIVER, PREVIOUS_LAUNCHER)))
        .map_err(|_| "Steam 中的 Lunet Proton 工具目录冲突或校验失败，已保留原文件".into())
}

pub(super) fn previous_tool(steam: &Path) -> bool {
    matches!(installed(steam, &files(PREVIOUS_DRIVER, PREVIOUS_LAUNCHER)), Ok(true))
}

pub(super) fn tool_overlay(tree: &Path) -> Option<[(String, String); 2]> {
    verify(tree, &files(DRIVER, LOCAL_LAUNCHER), None).ok()?;
    let root = tree.to_str()?;
    Some([WAYLAND, "lunet-proton"].map(|name| {
        (format!("{root}/{name}"), format!("{TOOLS}/{TOOL}/{name}"))
    }))
}

#[cfg(all(feature = "android-jni", target_os = "android"))]
fn publish(steam: &Path, stage_name: &str, tool: &str) -> io::Result<()> {
    use rustix::fs::{Mode, OFlags, RenameFlags, open, openat, renameat_with};
    // Pin both parents across the final rename, rejecting a swapped tools link.
    let flags = OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::RDONLY;
    let root = open(steam, flags, Mode::empty())?;
    let tools = openat(&root, TOOLS, flags, Mode::empty())?;
    renameat_with(&root, stage_name, &tools, tool, RenameFlags::NOREPLACE)?;
    Ok(())
}

#[cfg(not(all(feature = "android-jni", target_os = "android")))]
fn publish(steam: &Path, stage_name: &str, tool: &str) -> io::Result<()> {
    // Host tests don't link the Android-only rustix dependency.
    let tools = steam.join(TOOLS);
    let dest = tools.join(tool);
    if !directory(&tools)? || directory(&dest)? {
        return Err(io::ErrorKind::AlreadyExists.into());
    }
    fs::rename(steam.join(stage_name), dest)
}

fn install_files(steam: &Path, source: &Path, files: &[Entry]) -> io::Result<()> {
    if installed(steam, files)? {
        return Ok(());
    }
    publish_verified(steam, TOOL, |stage| verify(source, files, Some(stage)))
}

pub(super) fn publish_verified(
    steam: &Path,
    tool: &'static str,
    prepare: impl FnOnce(&Path) -> io::Result<()>,
) -> io::Result<()> {
    if !steam.is_absolute() || !directory(steam)? {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let tools = steam.join(TOOLS);
    if !directory(&tools)? {
        fs::create_dir(&tools)?;
    }
    // Keep the unpacker's temporary files and incomplete manifests out of Steam's scan.
    let work = format!(".lunet-proton-{}", uuid::Uuid::new_v4());
    let stage_name = format!("{work}/tool");
    let stage = steam.join(&stage_name);
    fs::create_dir(steam.join(&work))?;
    let result = prepare(&stage).and_then(|()| publish(steam, &stage_name, tool));
    fs::remove_dir_all(steam.join(work))?;
    result
}

pub(super) fn install(steam: &Path, source: &Path) -> Result<(), String> {
    // The pinned local archive predates the launcher in the source recipe.
    let launcher = if source.file_name().is_some_and(|name| name == super::LOCAL_SHA) {
        LOCAL_LAUNCHER
    } else {
        LAUNCHER
    };
    install_files(steam, source, &files(DRIVER, launcher)).map_err(|e| match e.kind() {
        io::ErrorKind::InvalidData | io::ErrorKind::NotFound => {
            "Lunet Proton 文件缺失、校验失败或目录冲突，已保留现有工具".into()
        }
        io::ErrorKind::StorageFull => "存储空间不足，无法安装 Lunet Proton".into(),
        _ => "无法将 Lunet Proton 安装到当前 Steam 库，请检查目录和写入权限".into(),
    })
}

pub(super) fn read_text(path: &Path, limit: u64) -> Option<String> {
    let meta = fs::symlink_metadata(path).ok()?;
    if !meta.is_file() || meta.len() > limit {
        return None;
    }
    let mut text = String::new();
    File::open(path)
        .ok()?
        .take(limit + 1)
        .read_to_string(&mut text)
        .ok()?;
    (text.len() as u64 <= limit).then_some(text)
}

fn complete(apps: &Path, id: u32, expected: &str) -> bool {
    let manifest = apps.join(format!("appmanifest_{id}.acf"));
    read_text(&manifest, 1024 * 1024)
        .and_then(|text| parse_app_manifest(&text).ok())
        .is_some_and(|app| {
            app.app_id == u64::from(id) && app.fully_installed && app.install_dir == expected
        })
}

fn proton_ready(dir: &Path, required: &[&str]) -> Result<bool, String> {
    let Some(version) = read_text(&dir.join("version"), 256).filter(|v| !v.trim().is_empty())
    else {
        return Ok(false);
    };
    if version.trim() != BUILD {
        return Err("Steam 的 Proton 版本已变化，当前工具仅支持 Proton 11.0-3 ARM64。请更新 Lunet 及其兼容工具。".into());
    }
    Ok(required
        .iter()
        .all(|file| fs::metadata(dir.join(file)).is_ok_and(|m| m.is_file() && m.len() > 0)))
}

const MEDIA: &[&str] = &[
    "libvdpau.so.1.",
    "libva.so.2.",
    "libva-drm.so.2.",
    "libva-x11.so.2.",
    "libnettle.so.8.",
    "libtheoradec.so.1.",
    "libtheoraenc.so.1.",
    "libvpx.so.9.",
];

fn runtime_ready(dir: &Path) -> Result<bool, String> {
    let Ok(entries) = dir.read_dir() else {
        return Ok(false);
    };
    let mut platform = None;
    for item in entries {
        let item = item.map_err(|_| "无法读取 Steam Linux Runtime 目录")?;
        if !item
            .file_name()
            .to_string_lossy()
            .starts_with("steamrt4_platform_")
        {
            continue;
        }
        let files = item.path().join("files");
        if fs::metadata(files.join("bin/python3.13"))
            .is_ok_and(|m| m.is_file() && m.len() > 0 && executable(&m))
        {
            if platform.is_some() {
                return Err(
                    "检测到多个 Steam Linux Runtime 4.0，请等 Steam 完成更新后再试。".into(),
                );
            }
            platform = Some(files);
        }
    }
    let Some(files) = platform else {
        return Ok(false);
    };
    let Ok(libs) = files.join("lib/aarch64-linux-gnu").read_dir() else {
        return Ok(false);
    };
    let mut found = [false; MEDIA.len()];
    for item in libs {
        let item = item.map_err(|_| "无法读取 Steam Linux Runtime 媒体库")?;
        let name = item.file_name();
        let name = name.to_string_lossy();
        if let Some(i) = MEDIA.iter().position(|prefix| name.starts_with(*prefix))
            && fs::metadata(item.path()).is_ok_and(|m| m.is_file() && m.len() > 0)
        {
            // The guest launcher can link only one real file to each SONAME.
            if found[i] {
                return Err(
                    "Steam Linux Runtime 媒体库版本冲突，请等 Steam 完成更新后再试。".into(),
                );
            }
            found[i] = true;
        }
    }
    Ok(found.iter().all(|v| *v))
}

// Wine loads the Unix side during DLL initialization, before the game's prefix
// links alone are sufficient. Expose only Steam's matching pair of DLLs and
// their Unix library in Mobile's loader directories for this session.
pub(super) fn mobile_bridge(steam: &Path) -> Result<Option<[(String, String); 3]>, String> {
    let apps = steam.join("steamapps");
    let valve = apps.join("common").join(VALVE);
    let bridge = [
        "files/lib/wine/aarch64-unix/lsteamclient.so",
        "files/lib/wine/aarch64-windows/lsteamclient.dll",
        "files/lib/wine/i386-windows/lsteamclient.dll",
    ];
    if !complete(&apps, PROTON, VALVE) || !proton_ready(&valve, &bridge)? {
        return Ok(None);
    }
    Ok(Some(bridge.map(|relative| {
        let source = valve.join(relative);
        let target = format!("{TOOLS}/{}/{relative}", super::mobile::TOOL);
        (source.to_string_lossy().into_owned(), target)
    })))
}

pub(super) fn mobile_dependencies(steam: &Path) -> Result<Vec<u32>, String> {
    Ok(if mobile_bridge(steam)?.is_some() { Vec::new() } else { vec![PROTON] })
}

/// Only the main library is mounted at the paths used by lunet-proton. Never
/// treat a pending download or a copy in another library as an installed tool.
pub(super) fn dependencies(steam: &Path) -> Result<Vec<u32>, String> {
    let apps = steam.join("steamapps");
    let common = apps.join("common");
    let mut missing = Vec::new();
    let overlay = [
        "proton",
        "filelock.py",
        "files/lib/wine/aarch64-unix/lsteamclient.so",
        "files/share/default_pfx_arm64/drive_c/windows/system32/steam.exe",
    ];
    if !complete(&apps, PROTON, VALVE) || !proton_ready(&common.join(VALVE), &overlay)? {
        missing.push(PROTON);
    }
    if !complete(&apps, RUNTIME, SLR) || !runtime_ready(&common.join(SLR))? {
        missing.push(RUNTIME);
    }
    Ok(missing)
}

#[cfg(test)]
#[path = "payload_tests.rs"]
mod tests;
