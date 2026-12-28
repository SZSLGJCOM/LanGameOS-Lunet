use std::{
    fmt::{self, Write as _},
    path::Path,
    sync::{
        Arc, Mutex, Once, Weak,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

use serde_json::{Map, Value, json};
use tracing::{
    Event, Metadata, Subscriber,
    field::{Field, Visit},
    span::{Attributes, Id, Record},
};

use crate::{DiagnosticLog, DiagnosticLogCategory};

#[derive(Debug, thiserror::Error)]
pub enum DiagnosticHookError {
    #[error("a diagnostic panic owner is already installed")]
    PanicOwnerExists,
    #[error("diagnostic panic hook owner lock is unavailable")]
    PanicOwnerUnavailable,
    #[error("a global tracing subscriber is already installed")]
    TracingAlreadyInstalled,
}

static PANIC_TARGET: Mutex<Weak<PanicTarget>> = Mutex::new(Weak::new());
static PANIC_HOOK: Once = Once::new();
struct PanicTarget {
    log: DiagnosticLog,
}

/// Owns only this reporter's hook target; dropping it leaves other chained hooks intact.
pub struct DiagnosticPanicHookGuard {
    _target: Arc<PanicTarget>,
}

impl DiagnosticLog {
    /// Installs an event-only subscriber. It intentionally does not export distributed spans.
    pub fn install_tracing(&self) -> Result<(), DiagnosticHookError> {
        tracing::subscriber::set_global_default(DiagnosticSubscriber {
            log: self.clone(),
            next_span: AtomicU64::new(1),
        })
        .map_err(|_| DiagnosticHookError::TracingAlreadyInstalled)
    }

    pub fn install_panic_hook(&self) -> Result<DiagnosticPanicHookGuard, DiagnosticHookError> {
        let mut target = PANIC_TARGET
            .lock()
            .map_err(|_| DiagnosticHookError::PanicOwnerUnavailable)?;
        if target.upgrade().is_some() {
            return Err(DiagnosticHookError::PanicOwnerExists);
        }
        PANIC_HOOK.call_once(|| {
            let previous = std::panic::take_hook();
            std::panic::set_hook(Box::new(move |info| {
                let target = PANIC_TARGET.try_lock().ok().and_then(|target| target.upgrade());
                if let Some(target) = target {
                    let message = info.payload().downcast_ref::<&str>().copied()
                        .or_else(|| info.payload().downcast_ref::<String>().map(String::as_str))
                        .unwrap_or("non-string Rust panic");
                    let message = bounded_format(format_args!("{message}"), 512);
                    let stack = bounded_format(format_args!("{}", std::backtrace::Backtrace::force_capture()), 768);
                    let location = info.location();
                    let source_file = location.and_then(|location| Path::new(location.file()).file_name())
                        .and_then(|name| name.to_str()).map(|name| bounded_format(format_args!("{name}"), 128));
                    let evidence = json!({
                        "event": "rust_panic", "message": message, "stackTrace": stack,
                        "sourceFile": source_file, "sourceLine": location.map(|location| location.line()),
                    });
                    if let Err(error) = target.log.record_persistent(DiagnosticLogCategory::Crash, evidence, Duration::from_millis(250)) {
                        eprintln!("diagnostic panic evidence could not be persisted: {error}");
                    }
                }
                previous(info);
            }));
        });
        let owner = Arc::new(PanicTarget { log: self.clone() });
        *target = Arc::downgrade(&owner);
        Ok(DiagnosticPanicHookGuard { _target: owner })
    }
}

struct DiagnosticSubscriber {
    log: DiagnosticLog,
    next_span: AtomicU64,
}

impl Subscriber for DiagnosticSubscriber {
    fn enabled(&self, metadata: &Metadata<'_>) -> bool {
        *metadata.level() <= tracing::Level::INFO
    }
    fn max_level_hint(&self) -> Option<tracing::metadata::LevelFilter> {
        Some(tracing::metadata::LevelFilter::INFO)
    }
    fn new_span(&self, _: &Attributes<'_>) -> Id {
        Id::from_u64(self.next_span.fetch_add(1, Ordering::Relaxed).max(1))
    }
    fn record(&self, _: &Id, _: &Record<'_>) {}
    fn record_follows_from(&self, _: &Id, _: &Id) {}
    fn enter(&self, _: &Id) {}
    fn exit(&self, _: &Id) {}
    fn event(&self, event: &Event<'_>) {
        let mut visitor = EventFields {
            values: Map::new(),
            remaining: 1536,
        };
        event.record(&mut visitor);
        let _=self.log.record(DiagnosticLogCategory::Application,json!({"event":"rust_event","level":event.metadata().level().as_str(),"target":bounded_format(format_args!("{}",event.metadata().target()),128),"fields":visitor.values}));
    }
}

struct EventFields {
    values: Map<String, Value>,
    remaining: usize,
}
impl Visit for EventFields {
    fn record_debug(&mut self, field: &Field, value: &dyn fmt::Debug) {
        if self.values.len() >= 16 || self.remaining == 0 {
            return;
        }
        let value = bounded_format(format_args!("{value:?}"), self.remaining.min(512));
        self.remaining = self.remaining.saturating_sub(value.len());
        self.values
            .insert(field.name().to_owned(), Value::String(value));
    }
    fn record_str(&mut self, field: &Field, value: &str) {
        if self.values.len() >= 16 || self.remaining == 0 {
            return;
        }
        let value = bounded_format(format_args!("{value}"), self.remaining.min(1024));
        self.remaining = self.remaining.saturating_sub(value.len());
        self.values
            .insert(field.name().to_owned(), Value::String(value));
    }
}

fn bounded_format(arguments: fmt::Arguments<'_>, limit: usize) -> String {
    struct Buffer {
        value: String,
        limit: usize,
    }
    impl fmt::Write for Buffer {
        fn write_str(&mut self, value: &str) -> fmt::Result {
            let available = self.limit.saturating_sub(self.value.len());
            let mut boundary = available.min(value.len());
            while !value.is_char_boundary(boundary) {
                boundary -= 1;
            }
            self.value
                .extend(value[..boundary].chars().map(|character| {
                    if character.is_control() {
                        ' '
                    } else {
                        character
                    }
                }));
            if boundary < value.len() {
                Err(fmt::Error)
            } else {
                Ok(())
            }
        }
    }
    let mut buffer = Buffer {
        value: String::new(),
        limit,
    };
    let _ = buffer.write_fmt(arguments);
    buffer.value
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tracing_events_and_panic_evidence_reach_redacted_log_files() {
        let root = std::env::temp_dir().join(format!("diagnostic-hooks-{}", uuid::Uuid::new_v4()));
        let (log, mut guard) = DiagnosticLog::open(&root).unwrap();
        let subscriber = DiagnosticSubscriber {
            log: log.clone(),
            next_span: AtomicU64::new(1),
        };
        tracing::subscriber::with_default(subscriber, || {
            tracing::error!(
                password = "private-value",
                error = "Bearer hidden-token",
                "a test failure"
            )
        });
        let panic_guard = log.install_panic_hook().unwrap();
        assert!(std::panic::catch_unwind(|| panic!("password=panic-secret")).is_err());
        // The panic hook waits for sync_data acknowledgement before unwinding resumes.
        let crash = std::fs::read_to_string(root.join("logs/crash.jsonl")).unwrap();
        assert!(crash.contains("rust_panic"));
        assert!(!crash.contains("panic-secret"));
        drop(panic_guard);
        guard.shutdown(Duration::from_secs(2)).unwrap();
        let application = std::fs::read_to_string(root.join("logs/application.log")).unwrap();
        assert!(!application.contains("private-value"));
        assert!(!application.contains("hidden-token"));
        std::fs::remove_dir_all(root).unwrap();
    }
}
