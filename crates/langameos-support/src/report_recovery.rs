use crate::{
    DiagnosticCategory, DiagnosticReportDraft, DiagnosticSeverity, ReportIdentity, ReportResult,
    ReportSummary,
    exporter::collect_logs,
    redaction::Redactor,
    report_outbox::{assemble_report, now_unix_ms},
    report_storage::ReportFiles,
};

pub(crate) fn recover(
    files: &ReportFiles,
    identity: &ReportIdentity,
) -> ReportResult<Vec<ReportSummary>> {
    let redactor = Redactor::from_app_data_root(files.root());
    let mut cursor = files.panic_cursor()?;
    let mut recovered = Vec::new();
    let logs = collect_logs(files.root(), &redactor);
    let Some(crash) = logs.iter().find(|source| source.category == "crash") else {
        return Ok(recovered);
    };
    let events = crash
        .lines
        .iter()
        .rev()
        .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
        .filter(|event| event["data"]["event"] == "rust_panic")
        .take(8)
        .collect::<Vec<_>>();
    for event in events.into_iter().rev() {
        let (Some(session), Some(sequence), Some(timestamp)) = (
            event["sessionId"].as_str(),
            event["sequence"].as_u64(),
            event["timestampUnixMs"].as_u64(),
        ) else {
            continue;
        };
        if uuid::Uuid::parse_str(session).is_err() {
            continue;
        }
        let key = format!("{}:{session}:{sequence}", identity.product.as_str());
        let id = uuid::Uuid::new_v5(&uuid::Uuid::NAMESPACE_OID, key.as_bytes()).to_string();
        if cursor.contains(&id) {
            continue;
        }
        let stored = match files.read(&id) {
            Ok(stored) => stored,
            Err(crate::ReportError::NotFound) => {
                let draft = DiagnosticReportDraft {
                    occurred_at_unix_ms: Some(timestamp),
                    session_id: Some(session.into()),
                    category: DiagnosticCategory::RustPanic,
                    severity: DiagnosticSeverity::Fatal,
                    component: format!("{}.rust", identity.product.as_str()),
                    message: event["data"]["message"]
                        .as_str()
                        .unwrap_or("Rust panic")
                        .into(),
                    stack_trace: event["data"]["stackTrace"].as_str().map(str::to_owned),
                    user_description: None,
                    runtime: serde_json::json!({"sourceFile":event["data"]["sourceFile"],"sourceLine":event["data"]["sourceLine"]}),
                };
                let mut source_identity = ReportIdentity {
                    product: identity.product,
                    app_version: "unknown".into(),
                    build_id: None,
                };
                // A restart may follow an update. Never assign the current image to old evidence.
                if let Some(startup) = logs.iter().find(|source| source.category == "startup") {
                    for line in startup.lines.iter().rev() {
                        let Ok(start) = serde_json::from_str::<serde_json::Value>(line) else {
                            continue;
                        };
                        if start["sessionId"].as_str() != Some(session) {
                            continue;
                        }
                        let Some(version) = start["data"]["applicationVersion"]
                            .as_str()
                            .filter(|value| !value.is_empty() && value.len() <= 128)
                        else {
                            continue;
                        };
                        source_identity.app_version = version.into();
                        source_identity.build_id = start["data"]["buildId"]
                            .as_str()
                            .filter(|value| value.len() <= 128)
                            .map(str::to_owned);
                        break;
                    }
                }
                let stored = assemble_report(files, source_identity, draft, id.clone())?;
                files.admit_new(now_unix_ms())?;
                files.write(&stored, true)?;
                stored
            }
            Err(error) => return Err(error),
        };
        cursor.push(id);
        files.write_panic_cursor(&cursor)?;
        recovered.push(stored.summary()?);
    }
    Ok(recovered)
}
