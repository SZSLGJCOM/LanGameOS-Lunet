use std::{
    fs::File,
    io::{Read, Seek, SeekFrom},
    path::Path,
};

use serde::Serialize;

use crate::redaction::Redactor;

const MAX_BYTES_PER_SOURCE: usize = 64 * 1024;
const MAX_LINES_PER_SOURCE: usize = 200;
const MAX_LINE_BYTES: usize = 4 * 1024;
const INCLUDED_GENERATIONS: usize = 2;
const LOG_SOURCES: [(&str, &str); 3] = [
    ("application", "application.log"),
    ("startup", "startup.jsonl"),
    ("crash", "crash.jsonl"),
];

/// Bounded, redacted log excerpt attached to a diagnostic report.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct LogExcerpt {
    pub category: &'static str,
    pub lines: Vec<String>,
}

pub(crate) fn collect_logs(root: &Path, redactor: &Redactor) -> Vec<LogExcerpt> {
    let logs_root = root.join("logs");
    LOG_SOURCES
        .into_iter()
        .filter_map(|(category, file_name)| {
            let mut lines = Vec::new();
            let mut remaining_bytes = MAX_BYTES_PER_SOURCE;
            let mut remaining_lines = MAX_LINES_PER_SOURCE;
            for generation in 0..=INCLUDED_GENERATIONS {
                if remaining_bytes == 0 || remaining_lines == 0 {
                    break;
                }
                let path = if generation == 0 {
                    logs_root.join(file_name)
                } else {
                    logs_root.join(format!("{file_name}.{generation}"))
                };
                let Ok(mut excerpt) =
                    read_recent_lines(root, &path, remaining_bytes, remaining_lines, redactor)
                else {
                    continue;
                };
                remaining_bytes = remaining_bytes
                    .saturating_sub(excerpt.iter().map(|line| line.len()).sum::<usize>());
                remaining_lines = remaining_lines.saturating_sub(excerpt.len());
                excerpt.append(&mut lines);
                lines = excerpt;
            }
            (!lines.is_empty()).then_some(LogExcerpt { category, lines })
        })
        .collect()
}

fn read_recent_lines(
    root: &Path,
    path: &Path,
    maximum_bytes: usize,
    maximum_lines: usize,
    redactor: &Redactor,
) -> std::io::Result<Vec<String>> {
    let metadata = std::fs::symlink_metadata(path)?;
    if !metadata.file_type().is_file() || metadata.file_type().is_symlink() {
        return Ok(Vec::new());
    }
    let canonical = path.canonicalize()?;
    if !canonical.starts_with(root) {
        return Ok(Vec::new());
    }
    let mut file = File::open(canonical)?;
    let length = file.metadata()?.len();
    let start = length.saturating_sub(maximum_bytes as u64);
    file.seek(SeekFrom::Start(start))?;
    let mut bytes = Vec::with_capacity((length - start) as usize);
    file.take(maximum_bytes as u64).read_to_end(&mut bytes)?;
    if start > 0 {
        if let Some(newline) = bytes.iter().position(|byte| *byte == b'\n') {
            bytes.drain(..=newline);
        } else {
            bytes.clear();
        }
    }
    let text = String::from_utf8_lossy(&bytes);
    let lines = text
        .lines()
        .rev()
        .take(maximum_lines)
        .map(|line| redactor.sanitize(line, MAX_LINE_BYTES))
        .collect::<Vec<_>>();
    Ok(lines.into_iter().rev().collect())
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::PathBuf;

    use super::*;

    fn temp_root() -> PathBuf {
        std::env::temp_dir().join(format!("lunet-support-logs-{}", uuid::Uuid::new_v4()))
    }

    #[test]
    fn collects_only_allowlisted_bounded_redacted_sources() {
        let root = temp_root();
        fs::create_dir_all(root.join("logs")).unwrap();
        let mut application_log = (0..250)
            .map(|index| format!("line-{index:03} {}", "x".repeat(500)))
            .collect::<Vec<_>>();
        application_log.push(format!(
            "token=do-not-leak C:\\Users\\private-user\\Games\\a.log {}",
            "y".repeat(MAX_LINE_BYTES * 2)
        ));
        fs::write(
            root.join("logs/application.log"),
            application_log.join("\n"),
        )
        .unwrap();
        fs::write(root.join("logs/config.env"), "SECRET=forbidden").unwrap();
        let canonical = root.canonicalize().unwrap();
        let logs = collect_logs(&canonical, &Redactor::from_app_data_root(&canonical));
        let output = serde_json::to_string(&logs).unwrap();
        assert!(!output.contains("do-not-leak"));
        assert!(!output.contains("private-user"));
        assert!(!output.contains("forbidden"));
        assert!(!output.contains("config.env"));
        assert!(output.contains("[REDACTED]") || output.contains("[PATH]"));
        assert_eq!(logs.len(), 1);
        assert_eq!(logs[0].category, "application");
        let lines = &logs[0].lines;
        assert!(lines.len() <= MAX_LINES_PER_SOURCE);
        assert!(lines.iter().all(|line| line.len() <= MAX_LINE_BYTES));
        assert!(lines.iter().map(String::len).sum::<usize>() <= MAX_BYTES_PER_SOURCE);
        fs::remove_dir_all(root).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn allowlisted_symlink_cannot_escape_app_data() {
        use std::os::unix::fs::symlink;

        let root = temp_root();
        fs::create_dir_all(root.join("logs")).unwrap();
        let outside = root.with_extension("secret");
        fs::write(&outside, "token=outside-secret").unwrap();
        symlink(&outside, root.join("logs/application.log")).unwrap();
        let canonical = root.canonicalize().unwrap();
        let logs = collect_logs(&canonical, &Redactor::from_app_data_root(&canonical));
        assert!(
            !serde_json::to_string(&logs)
                .unwrap()
                .contains("outside-secret")
        );
        fs::remove_dir_all(root).unwrap();
        fs::remove_file(outside).unwrap();
    }
}
