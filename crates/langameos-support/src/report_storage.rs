use std::{
    fs::{self, File, OpenOptions},
    io::Read,
    path::{Path, PathBuf},
};

use crate::{
    DiagnosticCategory, ReportDeliveryState, ReportError, ReportResult,
    report_delivery::StoredReport, report_validation::validate_report, storage::atomic_write_new,
};

/// Newest reports kept on the device; admission evicts the oldest evictable report first.
pub const MAX_LOCAL_REPORTS: usize = 32;
/// Automatic reports older than this are removed when a new report is admitted.
pub const LOCAL_REPORT_RETENTION_DAYS: u64 = 30;
const MAX_REPORTS: usize = MAX_LOCAL_REPORTS;
const MAX_STORED_BYTES: u64 = 416 * 1024;
const RETENTION_MS: u64 = LOCAL_REPORT_RETENTION_DAYS * 24 * 60 * 60 * 1000;
const SUBMISSION_LEASE_MS: u64 = 5 * 60 * 1000;

pub(crate) struct ReportFiles {
    root: PathBuf,
    directory: PathBuf,
    _lease: File,
}

impl ReportFiles {
    pub fn open(root: &Path) -> ReportResult<Self> {
        fs::create_dir_all(root)?;
        let root = root.canonicalize()?;
        let directory = root.join("reports");
        fs::create_dir_all(&directory)?;
        check_path(&root, &directory, true)?;
        let lock_path = directory.join(".outbox.lock");
        check_optional_file(&directory, &lock_path)?;
        let lease = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&lock_path)?;
        lease.try_lock().map_err(|_| ReportError::Busy)?;
        let files = Self {
            root,
            directory,
            _lease: lease,
        };
        // Holding the process-lifetime lease proves no earlier sender is still using this outbox.
        for mut stored in files.read_all()? {
            if stored.delivery.state == ReportDeliveryState::Submitting {
                stored.delivery.state = ReportDeliveryState::Failed;
                stored.delivery.last_error = Some("submission_interrupted".into());
                stored.delivery.attempt_id = None;
                files.write(&stored, false)?;
            }
        }
        Ok(files)
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn panic_cursor(&self) -> ReportResult<Vec<String>> {
        let path = self.directory.join(".panic-cursor.json");
        check_optional_file(&self.directory, &path)?;
        let file = match File::open(&path) {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(error.into()),
        };
        let mut bytes = Vec::new();
        file.take(4097).read_to_end(&mut bytes)?;
        if bytes.len() > 4096 {
            return Err(ReportError::Invalid("panic cursor size"));
        }
        let cursor: Vec<String> = serde_json::from_slice(&bytes)?;
        if cursor.len() > 32 || cursor.iter().any(|id| uuid::Uuid::parse_str(id).is_err()) {
            return Err(ReportError::Invalid("panic cursor"));
        }
        Ok(cursor)
    }

    pub fn write_panic_cursor(&self, cursor: &[String]) -> ReportResult<()> {
        let path = self.directory.join(".panic-cursor.json");
        check_optional_file(&self.directory, &path)?;
        let tail = &cursor[cursor.len().saturating_sub(32)..];
        atomic_write_new(
            &self.directory,
            ".panic-cursor.json",
            &serde_json::to_vec(tail)?,
        )?;
        Ok(())
    }

    pub fn read(&self, id: &str) -> ReportResult<StoredReport> {
        let path = self.path(id)?;
        check_optional_file(&self.directory, &path)?;
        let file = File::open(path).map_err(|error| {
            if error.kind() == std::io::ErrorKind::NotFound {
                ReportError::NotFound
            } else {
                error.into()
            }
        })?;
        if file.metadata()?.len() > MAX_STORED_BYTES {
            return Err(ReportError::Invalid("stored report size"));
        }
        let mut bytes = Vec::new();
        file.take(MAX_STORED_BYTES + 1).read_to_end(&mut bytes)?;
        if bytes.len() as u64 > MAX_STORED_BYTES {
            return Err(ReportError::Invalid("stored report size"));
        }
        let mut stored: StoredReport = serde_json::from_slice(&bytes)?;
        validate_report(&stored.report)?;
        if stored.report.report_id != id {
            return Err(ReportError::Invalid("stored report identifier"));
        }
        let redactor = crate::redaction::Redactor::from_app_data_root(&self.root);
        stored.report =
            crate::report_validation::sanitize_with_redactor(&stored.report, &redactor)?;
        // Stored-format compatibility: an existing value must still be well formed.
        if stored
            .delivery
            .owner_account_id
            .as_ref()
            .is_some_and(|value| {
                value.trim().is_empty() || value.len() > 128 || value.chars().any(char::is_control)
            })
        {
            return Err(ReportError::Invalid("stored account binding"));
        }
        if let Some(value) = &mut stored.delivery.last_error {
            *value = redactor.sanitize(value, 1024);
        }
        if let Some(receipt) = &mut stored.delivery.receipt {
            crate::report_validation::validate_receipt(receipt, id)?;
            if let Some(value) = &mut receipt.response {
                *value = redactor.sanitize(value, 8192);
            }
            if let Some(value) = &mut receipt.fixed_in_version {
                *value = redactor.sanitize(value, 128);
            }
        }
        if stored.delivery.state == ReportDeliveryState::Submitting {
            let Some(started) = stored.delivery.started_at_unix_ms else {
                return Err(ReportError::Invalid("submission timestamp"));
            };
            if !stored
                .delivery
                .attempt_id
                .as_deref()
                .is_some_and(|id| uuid::Uuid::parse_str(id).is_ok())
            {
                return Err(ReportError::Invalid("submission attempt"));
            }
            // Product transports have bounded requests. A cancelled waiter cannot leave the
            // persisted attempt permanently uneditable while this process remains alive.
            if crate::report_outbox::now_unix_ms().saturating_sub(started) > SUBMISSION_LEASE_MS {
                stored.delivery.state = ReportDeliveryState::Failed;
                stored.delivery.last_error = Some("submission_interrupted".into());
                stored.delivery.attempt_id = None;
                self.write(&stored, false)?;
            }
        }
        Ok(stored)
    }

    pub fn read_all(&self) -> ReportResult<Vec<StoredReport>> {
        let mut reports = Vec::new();
        for (index, entry) in fs::read_dir(&self.directory)?.enumerate() {
            if index >= 128 {
                return Err(ReportError::Capacity);
            }
            let entry = entry?;
            let name = entry.file_name();
            let Some(name) = name.to_str() else {
                continue;
            };
            let Some(id) = name.strip_suffix(".json") else {
                continue;
            };
            if uuid::Uuid::parse_str(id).is_err() {
                continue;
            }
            reports.push(self.read(id)?);
        }
        reports.sort_by_key(|stored| std::cmp::Reverse(stored.report.created_at_unix_ms));
        Ok(reports)
    }

    pub fn write(&self, stored: &StoredReport, new: bool) -> ReportResult<()> {
        let path = self.path(&stored.report.report_id)?;
        check_optional_file(&self.directory, &path)?;
        if new && path.exists() {
            return Err(ReportError::Conflict);
        }
        let bytes = serde_json::to_vec(stored)?;
        if bytes.len() as u64 > MAX_STORED_BYTES {
            return Err(ReportError::Invalid("stored report size"));
        }
        atomic_write_new(
            &self.directory,
            &format!("{}.json", stored.report.report_id),
            &bytes,
        )?;
        Ok(())
    }

    pub fn admit_new(&self, now: u64) -> ReportResult<()> {
        let reports = self.read_all()?;
        let mut retained = reports.len();
        let mut evictable = Vec::new();
        // read_all is newest first. Cleanup and capacity eviction both prefer old evidence.
        for stored in reports.into_iter().rev() {
            let manual = stored.report.category == DiagnosticCategory::UserFeedback
                || stored
                    .report
                    .user_description
                    .as_ref()
                    .is_some_and(|text| !text.trim().is_empty());
            let eligible = stored.delivery.state != ReportDeliveryState::Submitting
                && (!manual || stored.delivery.state == ReportDeliveryState::Submitted);
            if eligible && now.saturating_sub(stored.report.created_at_unix_ms) > RETENTION_MS {
                self.delete(&stored.report.report_id)?;
                retained -= 1;
            } else if eligible {
                evictable.push(stored.report.report_id);
            }
        }
        for id in evictable {
            if retained < MAX_REPORTS {
                break;
            }
            self.delete(&id)?;
            retained -= 1;
        }
        if retained >= MAX_REPORTS {
            Err(ReportError::Capacity)
        } else {
            Ok(())
        }
    }

    /// Remove every local report except one in an active submission. Unreadable report files are
    /// removed too, so a damaged file cannot keep the outbox permanently full.
    pub fn clear(&self) -> ReportResult<usize> {
        let mut removed = 0;
        for entry in fs::read_dir(&self.directory)?.take(128) {
            let entry = entry?;
            let name = entry.file_name();
            let Some(id) = name.to_str().and_then(|name| name.strip_suffix(".json")) else {
                continue;
            };
            if self.path(id).is_err() {
                continue;
            }
            if self
                .read(id)
                .is_ok_and(|stored| stored.delivery.state == ReportDeliveryState::Submitting)
            {
                continue;
            }
            self.delete(id)?;
            removed += 1;
        }
        Ok(removed)
    }

    pub fn delete(&self, id: &str) -> ReportResult<()> {
        let path = self.path(id)?;
        check_path(&self.directory, &path, false)?;
        fs::remove_file(path)?;
        Ok(())
    }

    fn path(&self, id: &str) -> ReportResult<PathBuf> {
        let parsed =
            uuid::Uuid::parse_str(id).map_err(|_| ReportError::Invalid("report identifier"))?;
        if parsed.to_string() != id {
            return Err(ReportError::Invalid("canonical report identifier"));
        }
        Ok(self.directory.join(format!("{id}.json")))
    }
}

fn check_optional_file(root: &Path, path: &Path) -> ReportResult<()> {
    match fs::symlink_metadata(path) {
        Ok(_) => check_path(root, path, false),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.into()),
    }
}

fn check_path(root: &Path, path: &Path, directory: bool) -> ReportResult<()> {
    let metadata = fs::symlink_metadata(path)?;
    #[cfg(windows)]
    let linked = {
        use std::os::windows::fs::MetadataExt;
        metadata.file_attributes() & 0x400 != 0
    };
    #[cfg(not(windows))]
    let linked = metadata.file_type().is_symlink();
    if linked
        || (directory && !metadata.is_dir())
        || (!directory && !metadata.is_file())
        || !path.canonicalize()?.starts_with(root)
    {
        return Err(ReportError::Invalid(
            "report storage must remain within app-data",
        ));
    }
    Ok(())
}
