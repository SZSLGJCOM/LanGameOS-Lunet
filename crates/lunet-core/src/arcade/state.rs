//! The board owns the state envelope, content binding and integrity checks.
//! Keep file replacement on its worker so a load never races a partial save.

use lgemu_arcade::ArcadeMachine;
use std::{
    fs::{self, File},
    io::{self, Read, Write},
    path::Path,
};

// Largest board envelope allows 128 MiB of payload, plus its versioned header.
const STATE_LIMIT: u64 = 129 * 1024 * 1024;

pub(super) fn save(machine: &ArcadeMachine, path: &Path) -> Result<(), String> {
    let bytes = machine.save_state()?;
    if bytes.len() as u64 > STATE_LIMIT {
        return Err("街机存档过大".into());
    }
    replace(path, &bytes).map_err(|err| format!("无法写入街机存档：{err}"))
}

fn replace(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let partial = path.with_added_extension(format!("{}.tmp", uuid::Uuid::new_v4()));
    let mut file = File::create_new(&partial)?;
    let result = (|| {
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&partial, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&partial);
    }
    result
}

pub(super) fn load(machine: &mut ArcadeMachine, path: &Path) -> Result<(), String> {
    let file = File::open(path).map_err(|err| format!("无法打开街机存档：{err}"))?;
    let len = file.metadata().map_err(|err| err.to_string())?.len();
    if len == 0 || len > STATE_LIMIT {
        return Err("街机存档大小异常".into());
    }
    let mut bytes = Vec::with_capacity(len as usize);
    file.take(len + 1)
        .read_to_end(&mut bytes)
        .map_err(|err| format!("无法读取街机存档：{err}"))?;
    if bytes.len() as u64 != len {
        return Err("读取期间街机存档已发生变化".into());
    }
    machine.load_state(&bytes)
}
