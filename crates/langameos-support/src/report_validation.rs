use std::path::Path;

use serde_json::Value;
use uuid::Uuid;

use crate::{
    DiagnosticReport, MAX_REPORT_BYTES, MAX_RUNTIME_BYTES, ReportError, ReportReceipt,
    ReportResult, redaction::Redactor,
};

pub(crate) fn validate_report(report: &DiagnosticReport) -> ReportResult<()> {
    if report.schema_version != 1
        || !Uuid::parse_str(&report.report_id)
            .is_ok_and(|id| !id.is_nil() && id.to_string() == report.report_id)
    {
        return Err(ReportError::Invalid("schemaVersion/reportId"));
    }
    if report.created_at_unix_ms == 0 || report.occurred_at_unix_ms == 0 {
        return Err(ReportError::Invalid("timestamps"));
    }
    required(&report.app_version, 128)?;
    required(&report.operating_system, 64)?;
    required(&report.architecture, 64)?;
    optional(&report.build_id, 128)?;
    optional(&report.session_id, 128)?;
    required(&report.component, 128)?;
    if !report
        .component
        .bytes()
        .all(|byte| byte.is_ascii_alphanumeric() || b"_.:-".contains(&byte))
    {
        return Err(ReportError::Invalid(
            "component must be a stable identifier",
        ));
    }
    required(&report.message, 4096)?;
    optional(&report.stack_trace, 16 * 1024)?;
    optional(&report.user_description, 8 * 1024)?;
    let mut nodes = 4096;
    if !bounded_value(&report.runtime, 0, &mut nodes)
        || serde_json::to_vec(&report.runtime)?.len() > MAX_RUNTIME_BYTES
    {
        return Err(ReportError::Invalid("runtime limits"));
    }
    if report.logs.len() > 3 {
        return Err(ReportError::Invalid("log source count"));
    }
    let mut categories = std::collections::HashSet::new();
    for source in &report.logs {
        if !matches!(
            source.category.as_str(),
            "application" | "startup" | "crash"
        ) || !categories.insert(&source.category)
            || source.lines.len() > 200
            || source.lines.iter().any(|line| line.len() > 4096)
            || source.lines.iter().map(String::len).sum::<usize>() > 64 * 1024
        {
            return Err(ReportError::Invalid("log source limits"));
        }
    }
    if serde_json::to_vec(report)?.len() > MAX_REPORT_BYTES {
        return Err(ReportError::Invalid("report size limit"));
    }
    Ok(())
}

pub fn sanitize_diagnostic_text(text: &str, maximum_bytes: usize) -> String {
    Redactor::from_app_data_root(Path::new("/")).sanitize(text, maximum_bytes.min(16 * 1024))
}

pub(crate) fn sanitize_with_redactor(
    report: &DiagnosticReport,
    redactor: &Redactor,
) -> ReportResult<DiagnosticReport> {
    validate_report(report)?;
    let mut report = report.clone();
    for text in [
        &mut report.app_version,
        &mut report.operating_system,
        &mut report.architecture,
    ] {
        *text = redactor.sanitize(text, 128);
    }
    for text in [&mut report.build_id, &mut report.session_id]
        .into_iter()
        .flatten()
    {
        *text = redactor.sanitize(text, 128);
    }
    report.message = redactor.sanitize(&report.message, 4096);
    if let Some(stack) = &mut report.stack_trace {
        *stack = redactor.sanitize(stack, 16 * 1024);
    }
    if let Some(description) = &mut report.user_description {
        *description = redactor.sanitize(description, 8 * 1024);
    }
    redactor.sanitize_value(&mut report.runtime, MAX_RUNTIME_BYTES);
    // Redaction may grow short secrets. Bound the already-sanitized result a second time.
    if serde_json::to_vec(&report.runtime)?.len() > MAX_RUNTIME_BYTES {
        report.runtime = serde_json::json!({"detailsTruncated": true});
    }
    for source in &mut report.logs {
        let mut remaining = 64 * 1024;
        for line in source.lines.iter_mut().rev() {
            *line = redactor.sanitize(line, 4096.min(remaining));
            remaining = remaining.saturating_sub(line.len());
        }
        source.lines.retain(|line| !line.is_empty());
    }
    validate_report(&report)?;
    Ok(report)
}

pub(crate) fn validate_receipt(receipt: &ReportReceipt, report_id: &str) -> ReportResult<()> {
    if receipt.report_id != report_id
        || receipt.received_at_unix_ms == 0
        || receipt.updated_at_unix_ms < receipt.received_at_unix_ms
    {
        return Err(ReportError::Invalid("report receipt"));
    }
    optional(&receipt.fixed_in_version, 128)?;
    optional(&receipt.response, 8192)
}

fn required(value: &str, maximum: usize) -> ReportResult<()> {
    if value.trim().is_empty() || value.len() > maximum {
        Err(ReportError::Invalid("text field size"))
    } else {
        Ok(())
    }
}

fn optional(value: &Option<String>, maximum: usize) -> ReportResult<()> {
    if value.as_ref().is_some_and(|value| value.len() > maximum) {
        Err(ReportError::Invalid("optional field size"))
    } else {
        Ok(())
    }
}

fn bounded_value(value: &Value, depth: usize, nodes: &mut usize) -> bool {
    if depth > 16 || *nodes == 0 {
        return false;
    }
    *nodes -= 1;
    match value {
        Value::String(value) => value.len() <= MAX_RUNTIME_BYTES,
        Value::Array(values) => values
            .iter()
            .all(|value| bounded_value(value, depth + 1, nodes)),
        Value::Object(values) => values
            .iter()
            .all(|(key, value)| key.len() <= 128 && bounded_value(value, depth + 1, nodes)),
        _ => true,
    }
}
