use serde::{Deserialize, Serialize};

use crate::{
    DiagnosticCategory, DiagnosticProduct, DiagnosticReport, DiagnosticSeverity, ReportReceipt,
};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReportDeliveryState {
    #[default]
    Pending,
    Submitting,
    Submitted,
    Failed,
}

/// Persisted delivery bookkeeping. The field set is the stored-report format and must stay
/// readable: Lunet never submits reports, but every stored report carries these fields.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct ReportDelivery {
    pub state: ReportDeliveryState,
    pub attempt_count: u32,
    /// Compatibility field of the stored format. Lunet always writes `null` and only validates
    /// a value read from an existing report; no API binds or compares owners.
    pub owner_account_id: Option<String>,
    pub attempt_id: Option<String>,
    pub started_at_unix_ms: Option<u64>,
    pub last_error: Option<String>,
    pub receipt: Option<ReportReceipt>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReportSummary {
    pub report_id: String,
    pub created_at_unix_ms: u64,
    pub product: DiagnosticProduct,
    pub category: DiagnosticCategory,
    pub severity: DiagnosticSeverity,
    pub component: String,
    pub message: String,
    pub delivery_state: ReportDeliveryState,
    pub attempt_count: u32,
    pub last_error: Option<String>,
    pub receipt: Option<ReportReceipt>,
    pub size_bytes: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct StoredReport {
    pub report: DiagnosticReport,
    pub delivery: ReportDelivery,
}

impl StoredReport {
    pub fn summary(&self) -> crate::ReportResult<ReportSummary> {
        Ok(ReportSummary {
            report_id: self.report.report_id.clone(),
            created_at_unix_ms: self.report.created_at_unix_ms,
            product: self.report.product,
            category: self.report.category,
            severity: self.report.severity,
            component: self.report.component.clone(),
            message: self.report.message.clone(),
            delivery_state: self.delivery.state,
            attempt_count: self.delivery.attempt_count,
            last_error: self.delivery.last_error.clone(),
            receipt: self.delivery.receipt.clone(),
            size_bytes: serde_json::to_vec(&self.report)?.len() as u64,
        })
    }
}
