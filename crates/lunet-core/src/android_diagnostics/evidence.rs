//! Bounded Android recovery cursor and durable JVM evidence; called only on blocking workers.
use super::display;
use serde_json::Value;
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Seek, SeekFrom, Write},
    path::Path,
};

fn ordinary_file(path: &Path) -> Result<bool, String> {
    let parent = path.parent().ok_or("诊断路径无效")?;
    let canonical = parent.canonicalize().map_err(display)?;
    if canonical != parent
        || fs::symlink_metadata(parent)
            .map_err(display)?
            .file_type()
            .is_symlink()
    {
        return Err("诊断目录不能是链接".into());
    }
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_file() && !metadata.file_type().is_symlink() => {
            if path.canonicalize().map_err(display)? != path {
                return Err("诊断文件不能是链接".into());
            }
            Ok(true)
        }
        Ok(_) => Err("诊断文件不是普通文件".into()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(display(error)),
    }
}

pub(super) fn read_cursor(path: &Path) -> Result<Vec<String>, String> {
    if !ordinary_file(path)? {
        return Ok(Vec::new());
    }
    let mut bytes = Vec::new();
    File::open(path)
        .map_err(display)?
        .take(8193)
        .read_to_end(&mut bytes)
        .map_err(display)?;
    if bytes.len() > 8192 {
        return Err("诊断恢复索引过大".into());
    }
    let values: Vec<String> = serde_json::from_slice(&bytes).map_err(display)?;
    if values.len() > 48 || values.iter().any(|value| value.len() > 128) {
        return Err("诊断恢复索引无效".into());
    }
    Ok(values)
}
pub(super) fn write_cursor(path: &Path, values: &[String]) -> Result<(), String> {
    ordinary_file(path)?;
    let temporary = path.with_extension(format!("{}.tmp", uuid::Uuid::new_v4()));
    let result = (|| -> std::io::Result<()> {
        let mut file = OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&temporary)?;
        file.write_all(&serde_json::to_vec(
            &values[values.len().saturating_sub(48)..],
        )?)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&temporary, path)
    })()
    .map_err(display);
    if result.is_err() {
        let _ = fs::remove_file(temporary);
    }
    result
}
pub(super) fn read_fatal_events(root: &Path) -> Result<Vec<Value>, String> {
    let mut events = Vec::new();
    for suffix in [".2", ".1", ""] {
        let path = root.join("logs").join(format!("crash.jsonl{suffix}"));
        if !ordinary_file(&path)? {
            continue;
        }
        let mut file = File::open(path).map_err(display)?;
        let start = file
            .metadata()
            .map_err(display)?
            .len()
            .saturating_sub(64 * 1024);
        file.seek(SeekFrom::Start(start)).map_err(display)?;
        let mut bytes = Vec::new();
        file.take(64 * 1024)
            .read_to_end(&mut bytes)
            .map_err(display)?;
        let text = String::from_utf8_lossy(&bytes);
        events.extend(
            text.lines()
                .skip(usize::from(start > 0))
                .filter(|line| line.len() <= 4096)
                .filter_map(|line| serde_json::from_str::<Value>(line).ok())
                .filter(|event| event["data"]["event"] == "android_uncaught"),
        );
    }
    Ok(events.into_iter().rev().take(8).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cursor_is_bounded_and_crash_reader_ignores_other_events() {
        let root = std::env::temp_dir().join(format!("lunet-diagnostics-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(root.join("logs")).unwrap();
        let root = root.canonicalize().unwrap();
        let cursor = root.join("android-evidence.json");
        let values = (0..60)
            .map(|index| format!("exit:{index}"))
            .collect::<Vec<_>>();
        write_cursor(&cursor, &values).unwrap();
        assert_eq!(read_cursor(&cursor).unwrap(), values[12..]);
        fs::write(
            root.join("logs/crash.jsonl"),
            concat!(
                "{\"data\":{\"event\":\"rust_panic\"}}\n",
                "{\"sequence\":2,\"data\":{\"event\":\"android_uncaught\"}}\n"
            ),
        )
        .unwrap();
        assert_eq!(read_fatal_events(&root).unwrap().len(), 1);
        fs::remove_dir_all(root).unwrap();
    }
}
