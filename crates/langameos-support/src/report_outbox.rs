use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
    time::{SystemTime, UNIX_EPOCH},
};

use crate::{
    DiagnosticLogExcerpt, DiagnosticReport, DiagnosticReportDraft, ReportError, ReportIdentity,
    ReportResult, ReportSummary,
    exporter::collect_logs,
    redaction::Redactor,
    report_delivery::{ReportDelivery, StoredReport},
    report_storage::ReportFiles,
    report_validation::sanitize_with_redactor,
};

/// One process owns an outbox directory for this handle's lifetime. Clones share admission and
/// its filesystem lease. This component never performs network requests or schedules uploads.
#[derive(Clone)]
pub struct ReportOutbox {
    root: PathBuf,
    identity: ReportIdentity,
    files: Arc<Mutex<Option<ReportFiles>>>,
    admission: Arc<tokio::sync::Semaphore>,
}

impl ReportOutbox {
    /// Recovery may describe a previous executable. Preserve the same storage owner and limits.
    pub fn with_recovered_identity(
        &self,
        app_version: String,
        build_id: Option<String>,
    ) -> ReportResult<Self> {
        if app_version.trim().is_empty()
            || app_version.len() > 128
            || build_id.as_ref().is_some_and(|value| value.len() > 128)
        {
            return Err(ReportError::Invalid("recovered report identity"));
        }
        let mut recovered = self.clone();
        recovered.identity.app_version = app_version;
        recovered.identity.build_id = build_id;
        Ok(recovered)
    }

    pub fn new(root: impl Into<PathBuf>, identity: ReportIdentity) -> ReportResult<Self> {
        let root = root.into();
        if !root.is_absolute()
            || identity.app_version.trim().is_empty()
            || identity.app_version.len() > 128
            || identity
                .build_id
                .as_ref()
                .is_some_and(|value| value.len() > 128)
        {
            return Err(ReportError::Invalid("report identity/root"));
        }
        Ok(Self {
            root,
            identity,
            files: Arc::new(Mutex::new(None)),
            admission: Arc::new(tokio::sync::Semaphore::new(1)),
        })
    }

    pub async fn create(&self, draft: DiagnosticReportDraft) -> ReportResult<ReportSummary> {
        let identity = self.identity.clone();
        self.run(move |files| {
            let stored = assemble_report(files, identity, draft, uuid::Uuid::new_v4().to_string())?;
            files.admit_new(now_unix_ms())?;
            files.write(&stored, true)?;
            stored.summary()
        })
        .await
    }

    /// Stable evidence identity survives a crash between report creation and source acknowledgement.
    /// Callers acknowledge source evidence only after this operation succeeds.
    pub async fn create_recovered(
        &self,
        evidence_key: &str,
        draft: DiagnosticReportDraft,
    ) -> ReportResult<ReportSummary> {
        if evidence_key.is_empty()
            || evidence_key.len() > 128
            || evidence_key.chars().any(char::is_control)
            || draft.category == crate::DiagnosticCategory::UserFeedback
            || draft.user_description.is_some()
        {
            return Err(ReportError::Invalid("recovered evidence identity"));
        }
        let id = uuid::Uuid::new_v5(
            &uuid::Uuid::NAMESPACE_OID,
            format!(
                "langame-diagnostic-evidence:{}:{evidence_key}",
                self.identity.product.as_str()
            )
            .as_bytes(),
        )
        .to_string();
        let identity = self.identity.clone();
        self.run(move |files| {
            match files.read(&id) {
                Ok(existing) => {
                    if existing.report.product != identity.product
                        || existing.report.category != draft.category
                        || existing.report.component != draft.component
                    {
                        return Err(ReportError::Conflict);
                    }
                    return existing.summary();
                }
                Err(ReportError::NotFound) => {}
                Err(error) => return Err(error),
            }
            let stored = assemble_report(files, identity, draft, id)?;
            files.admit_new(now_unix_ms())?;
            files.write(&stored, true)?;
            stored.summary()
        })
        .await
    }

    /// Import only the latest eight durable panic events, with stable IDs and an atomic cursor.
    pub async fn recover_panic_reports(&self) -> ReportResult<Vec<ReportSummary>> {
        let identity = self.identity.clone();
        self.run(move |files| crate::report_recovery::recover(files, &identity))
            .await
    }

    /// Local reports, newest first. Reads never touch the network.
    pub async fn list(&self) -> ReportResult<Vec<ReportSummary>> {
        self.run(|files| {
            files
                .read_all()?
                .iter()
                .map(StoredReport::summary)
                .collect()
        })
        .await
    }

    /// The redacted report body exactly as a user-initiated share or export would contain it.
    /// Storage re-applies redaction on every read, so older files follow current rules.
    pub async fn read(&self, report_id: &str) -> ReportResult<DiagnosticReport> {
        let id = report_id.to_owned();
        self.run(move |files| Ok(files.read(&id)?.report)).await
    }

    /// Delete one local copy. A report in an active submission cannot be removed.
    pub async fn delete(&self, report_id: &str) -> ReportResult<()> {
        let id = report_id.to_owned();
        self.run(move |files| {
            if files.read(&id)?.delivery.state == crate::ReportDeliveryState::Submitting {
                return Err(ReportError::Conflict);
            }
            files.delete(&id)
        })
        .await
    }

    /// Delete all local reports that are not in an active submission; returns how many.
    pub async fn clear(&self) -> ReportResult<usize> {
        self.run(|files| files.clear()).await
    }

    async fn run<T: Send + 'static>(
        &self,
        operation: impl FnOnce(&ReportFiles) -> ReportResult<T> + Send + 'static,
    ) -> ReportResult<T> {
        let permit = Arc::clone(&self.admission)
            .try_acquire_owned()
            .map_err(|_| ReportError::Busy)?;
        let files = Arc::clone(&self.files);
        let root = self.root.clone();
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            let mut slot = files
                .lock()
                .map_err(|_| ReportError::Task("outbox lock poisoned".into()))?;
            if slot.is_none() {
                *slot = Some(ReportFiles::open(&root)?);
            }
            let files = slot
                .as_ref()
                .ok_or(ReportError::Invalid("outbox unavailable"))?;
            operation(files)
        })
        .await
        .map_err(|error| ReportError::Task(error.to_string()))?
    }
}

pub(crate) fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
        .min(u128::from(u64::MAX)) as u64
}

pub(crate) fn assemble_report(
    files: &ReportFiles,
    identity: ReportIdentity,
    draft: DiagnosticReportDraft,
    report_id: String,
) -> ReportResult<StoredReport> {
    let now = now_unix_ms();
    let redactor = Redactor::from_app_data_root(files.root());
    let report = DiagnosticReport {
        schema_version: 1,
        report_id,
        created_at_unix_ms: now,
        occurred_at_unix_ms: draft.occurred_at_unix_ms.unwrap_or(now),
        product: identity.product,
        app_version: identity.app_version,
        build_id: identity.build_id,
        operating_system: std::env::consts::OS.into(),
        architecture: std::env::consts::ARCH.into(),
        session_id: draft.session_id,
        category: draft.category,
        severity: draft.severity,
        component: draft.component,
        message: draft.message,
        stack_trace: draft.stack_trace,
        user_description: draft.user_description,
        runtime: draft.runtime,
        logs: collect_logs(files.root(), &redactor)
            .into_iter()
            .map(|source| DiagnosticLogExcerpt {
                category: source.category.into(),
                lines: source.lines,
            })
            .collect(),
    };
    Ok(StoredReport {
        report: sanitize_with_redactor(&report, &redactor)?,
        delivery: ReportDelivery::default(),
    })
}

#[cfg(test)]
#[path = "report_outbox_tests.rs"]
mod tests;
