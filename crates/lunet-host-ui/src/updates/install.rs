//! Only three fixed leaf names cross the installation boundary. No files from the
//! Host's state directory are copied, replaced, migrated or removed by the updater.
use std::{
    fs::{self, File},
    io::{self, Read, Seek, SeekFrom},
    path::Path,
};

use super::{
    download,
    manifest::{MAX_ZIP, Package},
};
use crate::control;

pub const UI: &str = "lunet-host-ui.exe";
pub const FILES: [&str; 3] = ["lunet-host.exe", "lunet-hostw.exe", UI];

fn pe64(path: &Path) -> io::Result<()> {
    let mut file = File::open(path)?;
    let mut dos = [0; 64];
    file.read_exact(&mut dos)?;
    let offset = u32::from_le_bytes(dos[60..].try_into().unwrap());
    file.seek(SeekFrom::Start(u64::from(offset)))?;
    let mut pe = [0; 26];
    file.read_exact(&mut pe)?;
    if &dos[..2] != b"MZ"
        || offset < 64
        || &pe[..6] != b"PE\0\0\x64\x86"
        || &pe[24..] != b"\x0b\x02"
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "需要 Windows x64 程序",
        ));
    }
    Ok(())
}

pub fn unpack(mut file: File, package: &Package, target: &Path) -> Result<(), String> {
    if !download::verified(&mut file, package).map_err(|e| e.to_string())? {
        return Err("安装包长度或 SHA-256 不符".into());
    }
    file.rewind().map_err(|e| e.to_string())?;
    let mut archive = zip::ZipArchive::new(file).map_err(|_| "安装包不是有效 ZIP")?;
    if archive.len() != FILES.len() {
        return Err("安装包必须只包含三个主机程序".into());
    }
    fs::create_dir(target).map_err(|e| e.to_string())?;
    let mut total = 0u64;
    for name in FILES {
        let mut entry = archive
            .by_name(name)
            .map_err(|_| format!("安装包缺少 {name}"))?;
        let size = entry.size();
        if !entry.is_file()
            || entry.encrypted()
            || entry.name_raw() != name.as_bytes()
            || !matches!(
                entry.unix_mode().unwrap_or_default() & 0o170000,
                0 | 0o100000
            )
            || size == 0
            || size > MAX_ZIP
            || total + size > MAX_ZIP * 2
        {
            return Err(format!("安装包内的 {name} 无效"));
        }
        total += size;
        let path = target.join(name);
        let mut out = File::create_new(&path).map_err(|e| e.to_string())?;
        let count =
            io::copy(&mut entry.by_ref().take(size + 1), &mut out).map_err(|e| e.to_string())?;
        if count != size {
            return Err(format!("{name} 解压长度错误"));
        }
        out.sync_all().map_err(|e| e.to_string())?;
        drop(out);
        pe64(&path).map_err(|e| format!("{name} 格式错误（{e}）"))?;
    }
    Ok(())
}

/// Create and flush the complete recovery set before stopping an idle host.
pub fn backup(root: &Path, previous: &Path) -> Result<(), String> {
    fs::create_dir(previous).map_err(|e| e.to_string())?;
    for name in FILES {
        let path = root.join(name);
        control::reject_link(&path)?;
        let mut source = File::open(&path).map_err(|e| format!("无法备份 {name}（{e}）"))?;
        let mut copy = File::create_new(previous.join(name)).map_err(|e| e.to_string())?;
        io::copy(&mut source, &mut copy)
            .and_then(|_| copy.sync_all())
            .map_err(|e| e.to_string())?;
    }
    Ok(())
}

#[derive(Debug)]
pub struct Failure {
    pub restored: bool,
    pub message: String,
}

/// The old window can exit before a short-lived status command releases the EXE.
/// Windows also keeps an image mapped briefly during process teardown. Give those
/// handles up to three seconds to close, both on install and on rollback.
fn replace_executable(source: &Path, destination: &Path) -> io::Result<()> {
    #[cfg(windows)]
    for _ in 0..30 {
        match fs::rename(source, destination) {
            // ERROR_ACCESS_DENIED, ERROR_SHARING_VIOLATION, ERROR_LOCK_VIOLATION.
            Err(error) if matches!(error.raw_os_error(), Some(5 | 32 | 33)) => {
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
            result => return result,
        }
    }
    fs::rename(source, destination)
}

/// Replace each file without leaving its name missing. Replace the UI last, then
/// wait for its startup check. On failure restore only replacements we completed.
pub fn replace(
    root: &Path,
    transaction: &Path,
    validate: impl FnOnce() -> Result<(), String>,
) -> Result<(), Failure> {
    let mut changed = 0;
    let result = (|| {
        for name in FILES {
            control::reject_link(&root.join(name))?;
            replace_executable(&transaction.join("new").join(name), &root.join(name))
                .map_err(|e| format!("无法替换 {name}（{e}）"))?;
            changed += 1;
        }
        validate()
    })();
    if let Err(error) = result {
        let previous = transaction.join("previous");
        let mut failed = Vec::new();
        for name in FILES[..changed].iter().rev() {
            let restore = transaction.join(format!("{name}.restore"));
            if fs::copy(previous.join(name), &restore)
                .and_then(|_| replace_executable(&restore, &root.join(name)))
                .is_err()
            {
                failed.push(*name);
            }
        }
        if !failed.is_empty() {
            return Err(Failure {
                restored: false,
                message: format!(
                    "{error}。请退出主机和窗口后，从 {} 恢复三个程序",
                    previous.display()
                ),
            });
        }
        return Err(Failure {
            restored: true,
            message: format!("{error}。已保留原版本"),
        });
    }
    Ok(())
}
