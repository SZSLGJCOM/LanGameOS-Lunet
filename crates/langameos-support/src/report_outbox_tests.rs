use std::{fs, path::PathBuf, time::Duration};

use super::*;
use crate::{
    DiagnosticCategory, DiagnosticProduct, DiagnosticSeverity, ReportDeliveryState,
    ReportProcessingStatus, ReportReceipt,
};

struct Directory(PathBuf);
impl Directory {
    fn new() -> Self {
        Self(std::env::temp_dir().join(format!("diagnostic-outbox-{}", uuid::Uuid::new_v4())))
    }
    fn report_path(&self, id: &str) -> PathBuf {
        self.0.join("reports").join(format!("{id}.json"))
    }
    fn raw(&self, id: &str) -> serde_json::Value {
        serde_json::from_slice(&fs::read(self.report_path(id)).unwrap()).unwrap()
    }
    /// Lunet never submits; delivery states other than pending are simulated in the file.
    fn edit(&self, id: &str, change: impl FnOnce(&mut serde_json::Value)) {
        let mut stored = self.raw(id);
        change(&mut stored);
        fs::write(self.report_path(id), serde_json::to_vec(&stored).unwrap()).unwrap();
    }
}
impl Drop for Directory {
    fn drop(&mut self) {
        if self.0.exists() {
            fs::remove_dir_all(&self.0).unwrap();
        }
    }
}
fn outbox(root: &Directory) -> ReportOutbox {
    ReportOutbox::new(
        &root.0,
        ReportIdentity {
            product: DiagnosticProduct::Lunet,
            app_version: "1.0.0".into(),
            build_id: Some("build-1".into()),
        },
    )
    .unwrap()
}
fn draft() -> DiagnosticReportDraft {
    DiagnosticReportDraft {
        occurred_at_unix_ms: None,
        session_id: None,
        category: DiagnosticCategory::ApplicationError,
        severity: DiagnosticSeverity::Error,
        component: "lunet.webview".into(),
        message: "device failed at 0x123456789abc".into(),
        stack_trace: Some("render(frame=125)".into()),
        user_description: None,
        runtime: serde_json::json!({"driver":"example"}),
    }
}
fn receipt(id: &str, updated: u64) -> ReportReceipt {
    ReportReceipt {
        report_id: id.into(),
        received_at_unix_ms: 1,
        updated_at_unix_ms: updated,
        status: ReportProcessingStatus::Received,
        fixed_in_version: None,
        response: None,
    }
}
fn mark_submitting(stored: &mut serde_json::Value) {
    stored["delivery"]["state"] = serde_json::json!("submitting");
    stored["delivery"]["attemptCount"] = serde_json::json!(1);
    stored["delivery"]["attemptId"] = serde_json::json!(uuid::Uuid::new_v4().to_string());
    stored["delivery"]["startedAtUnixMs"] = serde_json::json!(now_unix_ms());
}
fn mark_submitted(stored: &mut serde_json::Value, id: &str) {
    stored["delivery"]["state"] = serde_json::json!("submitted");
    stored["delivery"]["attemptCount"] = serde_json::json!(1);
    stored["delivery"]["receipt"] = serde_json::to_value(receipt(id, 1)).unwrap();
}
async fn stored(outbox: &ReportOutbox, id: &str) -> ReportResult<StoredReport> {
    let id = id.to_owned();
    outbox.run(move |files| files.read(&id)).await
}
async fn count(outbox: &ReportOutbox) -> ReportResult<usize> {
    outbox.run(|files| Ok(files.read_all()?.len())).await
}
async fn delete(outbox: &ReportOutbox, id: &str) -> ReportResult<()> {
    let id = id.to_owned();
    outbox.run(move |files| files.delete(&id)).await
}

#[tokio::test]
async fn recovered_evidence_reuses_immutable_report_and_preserves_delivery() {
    let root = Directory::new();
    let outbox = outbox(&root);
    let first = outbox
        .create_recovered("native:example-run", draft())
        .await
        .unwrap();
    root.edit(&first.report_id, |stored| {
        mark_submitted(stored, &first.report_id)
    });
    let again = outbox
        .create_recovered("native:example-run", draft())
        .await
        .unwrap();
    assert_eq!(first.report_id, again.report_id);
    assert_eq!(again.delivery_state, ReportDeliveryState::Submitted);
    assert_eq!(count(&outbox).await.unwrap(), 1);
    let mut conflicting = draft();
    conflicting.category = DiagnosticCategory::NativeCrash;
    assert!(matches!(
        outbox
            .create_recovered("native:example-run", conflicting)
            .await,
        Err(ReportError::Conflict)
    ));
}

/// Reports written before internalization carry `"ownerAccountId": null` (the field is part of
/// the stored format). They must still be readable and deduplicate recovered evidence.
#[tokio::test]
async fn legacy_report_with_null_owner_account_is_read_and_deduplicated() {
    let root = Directory::new();
    let key = "native:legacy-run";
    let id = uuid::Uuid::new_v5(
        &uuid::Uuid::NAMESPACE_OID,
        format!("langame-diagnostic-evidence:lunet:{key}").as_bytes(),
    )
    .to_string();
    let created = now_unix_ms() - 1000;
    let legacy = serde_json::json!({
        "report": {
            "schemaVersion": 1,
            "reportId": id,
            "createdAtUnixMs": created,
            "occurredAtUnixMs": created,
            "product": "lunet",
            "appVersion": "0.9.0",
            "buildId": null,
            "operatingSystem": "android",
            "architecture": "aarch64",
            "sessionId": null,
            "category": "application_error",
            "severity": "fatal",
            "component": "lunet.android",
            "message": "legacy failure",
            "stackTrace": null,
            "userDescription": null,
            "runtime": {},
            "logs": []
        },
        "delivery": {
            "state": "pending",
            "attemptCount": 0,
            "ownerAccountId": null,
            "attemptId": null,
            "startedAtUnixMs": null,
            "lastError": null,
            "receipt": null
        }
    });
    fs::create_dir_all(root.0.join("reports")).unwrap();
    fs::write(root.report_path(&id), serde_json::to_vec(&legacy).unwrap()).unwrap();
    let outbox = outbox(&root);
    let read = stored(&outbox, &id).await.unwrap();
    assert_eq!(read.report.message, "legacy failure");
    assert_eq!(read.delivery.state, ReportDeliveryState::Pending);
    assert!(read.delivery.owner_account_id.is_none());
    let mut recovered = draft();
    recovered.component = "lunet.android".into();
    recovered.severity = DiagnosticSeverity::Fatal;
    let summary = outbox.create_recovered(key, recovered).await.unwrap();
    assert_eq!(summary.report_id, id);
    assert_eq!(summary.message, "legacy failure");
    assert_eq!(summary.delivery_state, ReportDeliveryState::Pending);
    assert_eq!(count(&outbox).await.unwrap(), 1);
    assert_eq!(
        fs::read_dir(root.0.join("reports"))
            .unwrap()
            .filter(|entry| {
                entry
                    .as_ref()
                    .unwrap()
                    .file_name()
                    .to_string_lossy()
                    .ends_with(".json")
            })
            .count(),
        1
    );
    assert_eq!(root.raw(&id), legacy);
}

#[tokio::test]
async fn report_is_sanitized_and_new_reports_keep_the_null_owner_field() {
    let root = Directory::new();
    let outbox = outbox(&root);
    let mut input = draft();
    input.message = "password=private-value C:\\Users\\sensitive-user\\crash".into();
    input.user_description = Some("token=user-secret".into());
    input.runtime = serde_json::json!({"nested":{"apiKey":"private-key"}});
    let summary = outbox.create(input).await.unwrap();
    let raw = root.raw(&summary.report_id);
    assert!(raw["delivery"].get("ownerAccountId").unwrap().is_null());
    assert_eq!(raw["delivery"]["state"], "pending");
    let body =
        serde_json::to_string(&stored(&outbox, &summary.report_id).await.unwrap().report).unwrap();
    for secret in [
        "private-value",
        "sensitive-user",
        "user-secret",
        "private-key",
    ] {
        assert!(!body.contains(secret));
        assert!(!raw.to_string().contains(secret));
    }
}

#[tokio::test]
async fn restart_recovers_interrupted_submission_and_excludes_concurrent_directory_owners() {
    let root = Directory::new();
    let first = outbox(&root);
    let id = first.create(draft()).await.unwrap().report_id;
    root.edit(&id, mark_submitting);
    assert_eq!(
        stored(&first, &id).await.unwrap().delivery.state,
        ReportDeliveryState::Submitting
    );
    let second = outbox(&root);
    assert!(matches!(count(&second).await, Err(ReportError::Busy)));
    drop(first);
    let recovered = stored(&second, &id).await.unwrap();
    assert_eq!(recovered.delivery.state, ReportDeliveryState::Failed);
    assert_eq!(
        recovered.delivery.last_error.as_deref(),
        Some("submission_interrupted")
    );
    assert!(recovered.delivery.attempt_id.is_none());
}

#[tokio::test]
async fn full_outbox_preserves_unsubmitted_handwritten_feedback() {
    let root = Directory::new();
    let outbox = outbox(&root);
    for _ in 0..32 {
        let mut input = draft();
        input.category = DiagnosticCategory::UserFeedback;
        input.user_description = Some("Please preserve my report".into());
        outbox.create(input).await.unwrap();
    }
    assert!(matches!(
        outbox.create(draft()).await,
        Err(ReportError::Capacity)
    ));
    assert_eq!(count(&outbox).await.unwrap(), 32);
    let entries = fs::read_dir(root.0.join("reports"))
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect::<Vec<_>>();
    assert!(!entries.iter().any(|name| name.ends_with(".tmp")));
}

#[tokio::test]
async fn full_mixed_outbox_evicts_expired_then_oldest_eligible_without_losing_manual_or_inflight() {
    let root = Directory::new();
    let outbox = outbox(&root);
    let mut ids = Vec::new();
    for index in 0..32 {
        let mut input = draft();
        if index == 0 || index == 2 {
            input.category = DiagnosticCategory::UserFeedback;
            input.user_description = Some("User's saved explanation".into());
        }
        ids.push(outbox.create(input).await.unwrap().report_id);
    }
    let now = now_unix_ms();
    for (index, id) in ids.iter().enumerate() {
        root.edit(id, |stored| {
            if index == 1 {
                mark_submitting(stored);
            } else if index == 2 {
                mark_submitted(stored, id);
            }
            stored["report"]["createdAtUnixMs"] = serde_json::json!(if index == 4 {
                now - 31 * 24 * 60 * 60 * 1000
            } else {
                now - 1000 + index as u64
            });
        });
    }
    let mut manual = draft();
    manual.category = DiagnosticCategory::UserFeedback;
    manual.user_description =
        Some("A new report must still be savable after an error burst".into());
    outbox.create(manual.clone()).await.unwrap();
    assert!(matches!(
        stored(&outbox, &ids[4]).await,
        Err(ReportError::NotFound)
    ));
    assert!(stored(&outbox, &ids[2]).await.is_ok());
    outbox.create(manual.clone()).await.unwrap();
    assert!(matches!(
        stored(&outbox, &ids[2]).await,
        Err(ReportError::NotFound)
    ));
    outbox.create(manual).await.unwrap();
    assert!(matches!(
        stored(&outbox, &ids[3]).await,
        Err(ReportError::NotFound)
    ));
    assert_eq!(
        stored(&outbox, &ids[0]).await.unwrap().delivery.state,
        ReportDeliveryState::Pending
    );
    assert_eq!(
        stored(&outbox, &ids[1]).await.unwrap().delivery.state,
        ReportDeliveryState::Submitting
    );
    assert_eq!(count(&outbox).await.unwrap(), 32);
}

#[tokio::test]
async fn durable_panic_import_is_deduplicated_even_after_the_report_is_deleted() {
    let root = Directory::new();
    let outbox = outbox(&root);
    let (log, mut guard) = crate::DiagnosticLog::open(&root.0).unwrap();
    log.record(crate::DiagnosticLogCategory::Startup,
        serde_json::json!({"phase":"initialize","applicationVersion":"0.9.0","buildId":"previous-image"})).unwrap();
    log.record_persistent(
        crate::DiagnosticLogCategory::Crash,
        serde_json::json!({"event":"rust_panic","message":"test crash","stackTrace":"frame 1"}),
        Duration::from_secs(2),
    )
    .unwrap();
    guard.shutdown(Duration::from_secs(2)).unwrap();
    let recovered = outbox.recover_panic_reports().await.unwrap();
    assert_eq!(recovered.len(), 1);
    assert_eq!(recovered[0].category, DiagnosticCategory::RustPanic);
    let report = stored(&outbox, &recovered[0].report_id)
        .await
        .unwrap()
        .report;
    assert_eq!(report.app_version, "0.9.0");
    assert_eq!(report.build_id.as_deref(), Some("previous-image"));
    assert!(outbox.recover_panic_reports().await.unwrap().is_empty());
    delete(&outbox, &recovered[0].report_id).await.unwrap();
    assert!(outbox.recover_panic_reports().await.unwrap().is_empty());
}

#[tokio::test]
async fn path_traversal_and_link_like_storage_are_rejected() {
    let root = Directory::new();
    let writer = outbox(&root);
    assert!(matches!(
        stored(&writer, "../../secrets").await,
        Err(ReportError::Invalid(_))
    ));
    drop(writer);
    let report_root = root.0.join("reports");
    let id = uuid::Uuid::new_v4().to_string();
    fs::create_dir(report_root.join(format!("{id}.json"))).unwrap();
    assert!(count(&outbox(&root)).await.is_err());
}

#[tokio::test]
async fn local_reports_are_listed_newest_first_and_read_back_redacted() {
    let root = Directory::new();
    fs::create_dir_all(root.0.join("logs")).unwrap();
    fs::write(
        root.0.join("logs/application.log"),
        "{\"sessionId\":\"s\",\"data\":{\"message\":\"token=log-secret\"}}\n",
    )
    .unwrap();
    let outbox = outbox(&root);
    let first = outbox.create(draft()).await.unwrap();
    root.edit(&first.report_id, |stored| {
        stored["report"]["createdAtUnixMs"] = serde_json::json!(now_unix_ms() - 5000);
    });
    let mut snapshot = draft();
    snapshot.category = DiagnosticCategory::DeviceReport;
    snapshot.severity = DiagnosticSeverity::Warning;
    snapshot.component = "lunet.device_report".into();
    snapshot.message = "password=typed-secret".into();
    let second = outbox.create(snapshot).await.unwrap();

    let listed = outbox.list().await.unwrap();
    let ids: Vec<_> = listed
        .iter()
        .map(|summary| summary.report_id.as_str())
        .collect();
    assert_eq!(ids, [second.report_id.as_str(), first.report_id.as_str()]);
    assert_eq!(listed[0].category, DiagnosticCategory::DeviceReport);

    let body = serde_json::to_string(&outbox.read(&second.report_id).await.unwrap()).unwrap();
    assert!(!body.contains("typed-secret"));
    assert!(!body.contains("log-secret"));
    assert!(body.contains("[REDACTED]"));
    assert!(matches!(
        outbox.read("../escape").await,
        Err(ReportError::Invalid(_))
    ));
}

#[tokio::test]
async fn delete_and_clear_remove_local_copies_but_keep_inflight_reports() {
    let root = Directory::new();
    let outbox = outbox(&root);
    let removed = outbox.create(draft()).await.unwrap();
    let inflight = outbox.create(draft()).await.unwrap();
    let ordinary = outbox.create(draft()).await.unwrap();
    outbox.delete(&removed.report_id).await.unwrap();
    assert!(matches!(
        outbox.delete(&removed.report_id).await,
        Err(ReportError::NotFound)
    ));
    root.edit(&inflight.report_id, mark_submitting);
    assert!(matches!(
        outbox.delete(&inflight.report_id).await,
        Err(ReportError::Conflict)
    ));
    // A damaged file blocks listing; clearing must still recover the outbox.
    let damaged = uuid::Uuid::new_v4().to_string();
    fs::write(root.report_path(&damaged), b"{not json").unwrap();
    assert!(outbox.list().await.is_err());
    assert_eq!(outbox.clear().await.unwrap(), 2);
    assert!(!root.report_path(&ordinary.report_id).exists());
    assert!(!root.report_path(&damaged).exists());
    let remaining = outbox.list().await.unwrap();
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining[0].report_id, inflight.report_id);
}

#[tokio::test]
async fn device_reports_are_evicted_like_automatic_reports() {
    let root = Directory::new();
    let outbox = outbox(&root);
    let mut snapshot = draft();
    snapshot.category = DiagnosticCategory::DeviceReport;
    let oldest = outbox.create(snapshot.clone()).await.unwrap();
    root.edit(&oldest.report_id, |stored| {
        stored["report"]["createdAtUnixMs"] = serde_json::json!(now_unix_ms() - 60_000);
    });
    for _ in 1..crate::MAX_LOCAL_REPORTS {
        outbox.create(snapshot.clone()).await.unwrap();
    }
    outbox.create(snapshot).await.unwrap();
    assert_eq!(count(&outbox).await.unwrap(), crate::MAX_LOCAL_REPORTS);
    assert!(matches!(
        stored(&outbox, &oldest.report_id).await,
        Err(ReportError::NotFound)
    ));
}
