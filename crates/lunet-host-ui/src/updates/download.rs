use std::{
    fs::{self, File},
    io::{self, Read, Seek, Write},
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
};

use sha2::{Digest, Sha256};

use super::manifest::Package;
use crate::update_config::MAX_DOCUMENT;

pub struct Response {
    pub status: u16,
    pub length: Option<u64>,
    pub range: Option<String>,
    pub body: Box<dyn Read>,
}

impl Response {
    pub fn document(self) -> Result<Vec<u8>, String> {
        if self.status != 200 || self.length.is_some_and(|n| n > MAX_DOCUMENT) {
            return Err(format!("更新清单请求失败（HTTP {}）", self.status));
        }
        let mut data = Vec::new();
        self.body
            .take(MAX_DOCUMENT + 1)
            .read_to_end(&mut data)
            .map_err(|e| e.to_string())?;
        if data.len() as u64 > MAX_DOCUMENT || self.length.is_some_and(|n| n != data.len() as u64) {
            return Err("更新清单长度无效".into());
        }
        Ok(data)
    }

    fn start(&self, offset: u64, size: u64) -> Result<u64, String> {
        let start = match self.status {
            200 if self.range.is_none() => 0,
            206 if self.range.as_deref()
                == Some(&format!("bytes {offset}-{}/{size}", size - 1)) =>
            {
                offset
            }
            status => return Err(format!("下载响应或续传范围无效（HTTP {status}）")),
        };
        if self.length.is_some_and(|n| n != size - start) {
            return Err("下载长度与签名清单不符".into());
        }
        Ok(start)
    }
}

pub fn verified(file: &mut File, package: &Package) -> io::Result<bool> {
    if file.metadata()?.len() != package.size {
        return Ok(false);
    }
    file.rewind()?;
    let mut hash = Sha256::new();
    let mut buffer = [0u8; 64 * 1024];
    let mut reader = file.take(package.size + 1);
    loop {
        let count = reader.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        hash.update(&buffer[..count]);
    }
    Ok(hex::encode(hash.finalize()) == package.sha256)
}

fn append(
    file: &mut File,
    response: Response,
    offset: u64,
    size: u64,
    cancelled: &AtomicBool,
    progress: &mut impl FnMut(u64),
) -> Result<(), String> {
    let mut written = response.start(offset, size)?;
    file.set_len(written).map_err(|e| e.to_string())?;
    file.seek(io::SeekFrom::End(0)).map_err(|e| e.to_string())?;
    progress(written);
    let mut reader = response.body;
    let mut buffer = [0; 64 * 1024];
    loop {
        if cancelled.load(Ordering::Acquire) {
            return Err("已取消下载，下次可续传".into());
        }
        let count = reader.read(&mut buffer).map_err(|e| e.to_string())?;
        if count == 0 {
            break;
        }
        written += count as u64;
        if written > size {
            return Err("下载内容超过签名清单大小".into());
        }
        file.write_all(&buffer[..count])
            .map_err(|e| e.to_string())?;
        progress(written);
    }
    if written < size {
        return Err("下载中断，重试可继续".into());
    }
    file.sync_all().map_err(|e| e.to_string())
}

/// The cache is keyed by the signed digest, never by the URL. Across mirrors a 206 must
/// cover the exact remainder. A 200 restarts from zero. Corrupted prefixes are discarded.
pub fn download(
    path: &Path,
    package: &Package,
    urls: &[String],
    cancelled: &AtomicBool,
    mut fetch: impl FnMut(&str, u64) -> Result<Response, String>,
    mut progress: impl FnMut(u64),
) -> Result<File, String> {
    crate::control::reject_link(path)?;
    let mut file = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)
        .map_err(|e| e.to_string())?;
    let mut last = "没有可用的下载源".to_owned();
    let mut length = file.metadata().map_err(|e| e.to_string())?.len();
    if length >= package.size {
        if verified(&mut file, package).map_err(|e| e.to_string())? {
            progress(package.size);
            return Ok(file);
        }
        file.set_len(0).map_err(|e| e.to_string())?;
    }
    for url in urls {
        loop {
            if cancelled.load(Ordering::Acquire) {
                return Err("已取消下载，下次可续传".into());
            }
            length = file.metadata().map_err(|e| e.to_string())?.len();
            if length >= package.size {
                file.set_len(0).map_err(|e| e.to_string())?;
                length = 0;
            }
            match fetch(url, length).and_then(|reply| {
                append(
                    &mut file,
                    reply,
                    length,
                    package.size,
                    cancelled,
                    &mut progress,
                )
            }) {
                Err(error) => {
                    last = error;
                    break;
                }
                Ok(()) if verified(&mut file, package).map_err(|e| e.to_string())? => {
                    file.rewind().map_err(|e| e.to_string())?;
                    return Ok(file);
                }
                Ok(()) => {
                    last = "安装包 SHA-256 不符".into();
                    file.set_len(0).map_err(|e| e.to_string())?;
                    // Retry once from zero only if the local prefix may be the bad part.
                    if length == 0 {
                        break;
                    }
                }
            }
        }
    }
    Err(format!("下载失败，{last}"))
}
