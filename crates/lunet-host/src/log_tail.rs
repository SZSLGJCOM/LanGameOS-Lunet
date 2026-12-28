//! A bounded, redacted tail of `host.log` for diagnostics: never reads more than the byte
//! limit from the end of the file, drops the partial first line (including a UTF-8 character
//! cut by the byte window) and a character still being written at the end, and hides
//! pairing confirmation codes and lines that look like credentials.

use std::{
    fs::File,
    io::{Read, Seek, SeekFrom},
    path::Path,
};

use serde::Serialize;

pub const DEFAULT_LINES: usize = 200;
pub const DEFAULT_BYTES: u64 = 64 * 1024;
pub const MAX_LINES: usize = 5_000;
pub const MAX_BYTES: u64 = 1024 * 1024;
const CODE_PLACEHOLDER: &str = "<已隐藏核验码>";
const SECRET_PLACEHOLDER: &str = "<已隐藏：该行可能含有凭据>";

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LogTail {
    pub lines: Vec<String>,
    /// Earlier content exists that is not included.
    pub truncated: bool,
    pub redacted_lines: usize,
    /// Size of the whole log file in bytes when it was read (0 when it does not exist). This
    /// was already the file size from `read`; only [`from_window`] alone reports its window.
    pub file_bytes: u64,
    /// Bytes actually read from the end of the file (≤ `--bytes`, ≤ [`MAX_BYTES`]), before
    /// partial lines are dropped. Added after `fileBytes`; `fileBytes` keeps its meaning.
    pub window_bytes: u64,
}

/// The last `max_lines` complete lines within the last `max_bytes` of `path`; limits are
/// clamped to [`MAX_LINES`]/[`MAX_BYTES`]. A missing file is an empty tail.
pub fn read(path: &Path, max_lines: usize, max_bytes: u64) -> Result<LogTail, String> {
    crate::state_store::reject_link(path)?;
    let max_lines = max_lines.min(MAX_LINES);
    let max_bytes = max_bytes.min(MAX_BYTES);
    let mut file = match File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(LogTail::default());
        }
        Err(error) => return Err(format!("{}: {error}", path.display())),
    };
    let length = file
        .metadata()
        .map_err(|error| format!("{}: {error}", path.display()))?
        .len();
    let start = length.saturating_sub(max_bytes);
    file.seek(SeekFrom::Start(start))
        .map_err(|error| format!("{}: {error}", path.display()))?;
    let mut window = Vec::with_capacity((length - start) as usize);
    file.take(max_bytes)
        .read_to_end(&mut window)
        .map_err(|error| format!("{}: {error}", path.display()))?;
    let mut tail = from_window(&window, start > 0, max_lines);
    tail.file_bytes = length.max(start + window.len() as u64);
    Ok(tail)
}

/// Decodes the byte window that ends at the end of the file.
pub fn from_window(window: &[u8], starts_mid_file: bool, max_lines: usize) -> LogTail {
    let mut bytes = window;
    if starts_mid_file {
        bytes = match bytes.iter().position(|&byte| byte == b'\n') {
            Some(newline) => &bytes[newline + 1..],
            // One long line: keep it, minus a character cut at the window start.
            None => {
                let cut = bytes
                    .iter()
                    .take(3)
                    .take_while(|&&byte| byte & 0xC0 == 0x80)
                    .count();
                &bytes[cut..]
            }
        };
    }
    // A writer may be in the middle of a multi-byte character at the end of the file.
    if let Err(error) = std::str::from_utf8(bytes)
        && error.error_len().is_none()
    {
        bytes = &bytes[..error.valid_up_to()];
    }
    let text = String::from_utf8_lossy(bytes);
    let mut newest = text.lines().rev();
    let mut redacted_lines = 0;
    let mut lines: Vec<_> = newest
        .by_ref()
        .take(max_lines)
        .map(|line| {
            let clean = redact(line);
            if clean != line {
                redacted_lines += 1;
            }
            clean
        })
        .collect();
    lines.reverse();
    LogTail {
        lines,
        truncated: starts_mid_file || newest.next().is_some(),
        redacted_lines,
        // Without the file, the window is all that is known; `read` sets the file size.
        file_bytes: window.len() as u64,
        window_bytes: window.len() as u64,
    }
}

/// Hides 32-hex-digit confirmation codes (also when grouped by spaces) and whole lines that
/// mention tokens, passwords, secrets or private keys. Public 64-hex fingerprints stay.
pub fn redact(line: &str) -> String {
    let lower = line.to_ascii_lowercase();
    if [
        "token",
        "password",
        "secret",
        "private key",
        "authorization",
    ]
    .iter()
    .any(|word| lower.contains(word))
    {
        return SECRET_PLACEHOLDER.to_owned();
    }
    // Codes are ASCII. Slice only at the start and end of a matched code so
    // surrounding UTF-8 text can be copied directly, including device names.
    let bytes = line.as_bytes();
    let mut output = String::with_capacity(line.len());
    let mut copied = 0;
    let mut index = 0;
    while index < bytes.len() {
        let boundary = index == 0 || !bytes[index - 1].is_ascii_alphanumeric();
        if boundary
            && bytes[index].is_ascii_hexdigit()
            && let Some(end) = confirmation_code_end(bytes, index)
        {
            output.push_str(&line[copied..index]);
            output.push_str(CODE_PLACEHOLDER);
            copied = end;
            index = end;
        } else {
            index += 1;
        }
    }
    output.push_str(&line[copied..]);
    output
}

/// End of a 32-hex-digit code starting at `start`, written as one word or as groups separated
/// by single spaces, that is not part of a longer hex word.
fn confirmation_code_end(bytes: &[u8], start: usize) -> Option<usize> {
    let mut digits = 0;
    let mut index = start;
    while index < bytes.len() && digits < 32 {
        if bytes[index].is_ascii_hexdigit() {
            digits += 1;
            index += 1;
        } else if bytes[index] == b' '
            && digits > 0
            && bytes.get(index + 1).is_some_and(u8::is_ascii_hexdigit)
        {
            index += 1;
        } else {
            break;
        }
    }
    let ends_word = bytes
        .get(index)
        .is_none_or(|character| !character.is_ascii_alphanumeric());
    (digits == 32 && ends_word).then_some(index)
}

#[cfg(test)]
mod tests {
    use super::*;

    const CODE: &str = "0123456789abcdef0123456789abcdef";

    #[test]
    fn redacts_codes_and_credentials_but_keeps_fingerprints() {
        let fingerprint = format!("sha256:{}", "a".repeat(64));
        let line = format!(
            "pairing request from \"Phone\" ({fingerprint}); confirmation code {CODE} - compare"
        );
        assert_eq!(
            redact(&line),
            format!(
                "pairing request from \"Phone\" ({fingerprint}); confirmation code <已隐藏核验码> - compare"
            )
        );
        assert_eq!(
            redact("control \"approve 0123 4567 89ab cdef 0123 4567 89ab cdef\""),
            "control \"approve <已隐藏核验码>\""
        );
        assert_eq!(
            redact(&format!("x{CODE}")),
            format!("x{CODE}"),
            "inside a word"
        );
        assert_eq!(
            redact(&format!("{CODE}0")),
            format!("{CODE}0"),
            "longer hex"
        );
        assert_eq!(redact("authorization_token=abc"), SECRET_PLACEHOLDER);
        assert_eq!(
            redact(&format!("设备甲{CODE}，设备乙{CODE}。")),
            format!("设备甲{CODE_PLACEHOLDER}，设备乙{CODE_PLACEHOLDER}。")
        );
        assert_eq!(
            redact("session ended: host stopped"),
            "session ended: host stopped"
        );
    }

    #[test]
    fn window_drops_partial_lines_and_cut_characters() {
        // "…中文\n" cut inside the first character, then a complete line and a half-written one.
        let mut window = "中文\n第二行\n第三".as_bytes().to_vec();
        window.extend_from_slice(&"行".as_bytes()[..2]);
        let tail = from_window(&window[1..], true, 10);
        assert_eq!(tail.lines, ["第二行", "第三"]);
        assert!(tail.truncated);

        let long = "日志".repeat(10);
        let tail = from_window(&long.as_bytes()[2..], true, 10);
        assert_eq!(tail.lines, [format!("志{}", "日志".repeat(9))]);

        let tail = from_window(b"a\r\nb\nc\n", false, 2);
        assert_eq!(tail.lines, ["b", "c"]);
        assert!(tail.truncated, "line limit");
    }

    #[test]
    fn read_is_bounded_and_tolerates_a_missing_file() {
        let directory =
            std::env::temp_dir().join(format!("lunet-log-tail-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&directory).unwrap();
        let path = directory.join("host.log");
        assert_eq!(read(&path, 10, 1024).unwrap(), LogTail::default());
        let mut text = String::new();
        for line in 0..1000 {
            text.push_str(&format!("第 {line} 行 confirmation code {CODE}\n"));
        }
        std::fs::write(&path, &text).unwrap();
        let tail = read(&path, 3, 4096).unwrap();
        assert_eq!(tail.file_bytes, text.len() as u64, "whole file");
        assert_eq!(tail.window_bytes, 4096, "bytes read");
        let json = serde_json::to_value(&tail).unwrap();
        assert_eq!(json["fileBytes"], text.len() as u64);
        assert_eq!(json["windowBytes"], 4096);
        let whole = read(&path, usize::MAX, MAX_BYTES).unwrap();
        assert_eq!(
            whole.window_bytes,
            text.len() as u64,
            "small file read whole"
        );
        assert!(!whole.truncated);
        assert!(tail.truncated);
        assert_eq!(
            tail.lines,
            [997, 998, 999].map(|line| format!("第 {line} 行 confirmation code <已隐藏核验码>"))
        );
        assert_eq!(tail.redacted_lines, 3);
        let bounded = read(&path, usize::MAX, 100).unwrap();
        assert!(bounded.lines.len() <= 2);
        assert!(
            bounded
                .lines
                .iter()
                .all(|line| line.ends_with("<已隐藏核验码>"))
        );
        std::fs::remove_dir_all(directory).unwrap();
    }
}
