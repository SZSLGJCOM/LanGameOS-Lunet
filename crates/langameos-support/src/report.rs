use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const MAX_REPORT_BYTES: usize = 384 * 1024;
pub const MAX_RUNTIME_BYTES: usize = 32 * 1024;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DiagnosticProduct {
    Lunet,
}

impl DiagnosticProduct {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Lunet => "lunet",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DiagnosticCategory {
    ApplicationError,
    RustPanic,
    WebviewFailure,
    NativeCrash,
    Hang,
    UserFeedback,
    /// System ApplicationExitInfo.REASON_LOW_MEMORY (API 30+). Not an lmkd or killinfo capture.
    LowMemory,
    /// User-requested snapshot of device, settings and recent logs; not a failure.
    DeviceReport,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DiagnosticSeverity {
    Warning,
    Error,
    Fatal,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DiagnosticLogExcerpt {
    pub category: String,
    pub lines: Vec<String>,
}

/// Immutable, sanitized wire body. Authentication and delivery bookkeeping are never included.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DiagnosticReport {
    pub schema_version: u8,
    pub report_id: String,
    pub created_at_unix_ms: u64,
    pub occurred_at_unix_ms: u64,
    pub product: DiagnosticProduct,
    pub app_version: String,
    pub build_id: Option<String>,
    pub operating_system: String,
    pub architecture: String,
    pub session_id: Option<String>,
    pub category: DiagnosticCategory,
    pub severity: DiagnosticSeverity,
    pub component: String,
    pub message: String,
    pub stack_trace: Option<String>,
    pub user_description: Option<String>,
    pub runtime: Value,
    pub logs: Vec<DiagnosticLogExcerpt>,
}

#[derive(Clone, Debug)]
pub struct ReportIdentity {
    pub product: DiagnosticProduct,
    pub app_version: String,
    pub build_id: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DiagnosticReportDraft {
    pub occurred_at_unix_ms: Option<u64>,
    pub session_id: Option<String>,
    pub category: DiagnosticCategory,
    pub severity: DiagnosticSeverity,
    pub component: String,
    pub message: String,
    pub stack_trace: Option<String>,
    pub user_description: Option<String>,
    pub runtime: Value,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReportProcessingStatus {
    Received,
    Investigating,
    Resolved,
    Closed,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReportReceipt {
    pub report_id: String,
    pub received_at_unix_ms: u64,
    pub updated_at_unix_ms: u64,
    pub status: ReportProcessingStatus,
    pub fixed_in_version: Option<String>,
    pub response: Option<String>,
}

#[derive(Debug, thiserror::Error)]
pub enum ReportError {
    #[error("diagnostic report is invalid: {0}")]
    Invalid(&'static str),
    #[error("diagnostic report operation is busy")]
    Busy,
    #[error("diagnostic report was not found")]
    NotFound,
    #[error("local diagnostic report storage is full")]
    Capacity,
    #[error("diagnostic report submission state changed")]
    Conflict,
    #[error("diagnostic report I/O failed: {0}")]
    Io(#[from] std::io::Error),
    #[error("diagnostic report serialization failed: {0}")]
    Serialize(#[from] serde_json::Error),
    #[error("diagnostic report worker failed: {0}")]
    Task(String),
}

pub type ReportResult<T> = Result<T, ReportError>;
