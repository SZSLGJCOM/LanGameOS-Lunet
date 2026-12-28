#![forbid(unsafe_code)]

//! Bounded diagnostic logging, redaction and local report storage for Lunet.

mod diagnostic_hooks;
mod diagnostic_log;
mod diagnostic_storage;
mod exporter;
mod redaction;
mod report;
mod report_delivery;
mod report_outbox;
mod report_recovery;
mod report_storage;
mod report_validation;
mod storage;

pub use diagnostic_hooks::{DiagnosticHookError, DiagnosticPanicHookGuard};
pub use diagnostic_log::{
    DiagnosticLog, DiagnosticLogCategory, DiagnosticLogGuard, DiagnosticLogRecordError,
    DiagnosticLogStatus,
};
pub use report::*;
pub use report_delivery::{ReportDeliveryState, ReportSummary};
pub use report_outbox::ReportOutbox;
pub use report_storage::{LOCAL_REPORT_RETENTION_DAYS, MAX_LOCAL_REPORTS};
pub use report_validation::sanitize_diagnostic_text;
