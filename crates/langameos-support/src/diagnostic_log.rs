use std::{
    io::{self, Write},
    path::Path,
    sync::{
        Arc, RwLock,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc::{self, Receiver, SyncSender, TrySendError},
    },
    thread::{self, JoinHandle},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use serde::Serialize;
use serde_json::Value;
use uuid::Uuid;

use crate::{diagnostic_storage::LogFiles, redaction::Redactor};

const QUEUE_CAPACITY: usize = 256;
const MAX_RECORD_BYTES: usize = 4096;
const MAX_PAYLOAD_BYTES: usize = 3072;
const OPEN_TIMEOUT: Duration = Duration::from_secs(2);

#[derive(Clone, Copy, Debug)]
pub enum DiagnosticLogCategory {
    Application,
    Startup,
    Crash,
}

impl DiagnosticLogCategory {
    pub(crate) fn index(self) -> usize {
        match self {
            Self::Application => 0,
            Self::Startup => 1,
            Self::Crash => 2,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum DiagnosticLogRecordError {
    #[error("diagnostic log queue is full")]
    Full,
    #[error("diagnostic log is closed")]
    Closed,
    #[error("diagnostic event exceeds its size or nesting limit")]
    TooLarge,
}

#[derive(Clone, Copy, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DiagnosticLogStatus {
    pub dropped_records: u64,
    pub write_failures: u64,
    pub closed: bool,
}

#[derive(Default)]
struct Counters {
    dropped: AtomicU64,
    failures: AtomicU64,
    closed: AtomicBool,
}

impl Counters {
    fn status(&self) -> DiagnosticLogStatus {
        DiagnosticLogStatus {
            dropped_records: self.dropped.load(Ordering::Relaxed),
            write_failures: self.failures.load(Ordering::Relaxed),
            closed: self.closed.load(Ordering::Acquire),
        }
    }
}

struct PendingRecord {
    category: DiagnosticLogCategory,
    timestamp: u64,
    payload: Vec<u8>,
    persisted: Option<SyncSender<io::Result<()>>>,
}

struct Shared {
    // Producers share access; only shutdown needs exclusive access to disconnect the queue.
    sender: RwLock<Option<SyncSender<PendingRecord>>>,
    counters: Arc<Counters>,
    session_id: String,
}

/// A bounded, nonblocking event producer. Only its owned worker accesses log files.
#[derive(Clone)]
pub struct DiagnosticLog {
    shared: Arc<Shared>,
}

/// Retain until the application event loop ends, then call `shutdown` explicitly.
pub struct DiagnosticLogGuard {
    shared: Arc<Shared>,
    completion: Receiver<io::Result<()>>,
    worker: Option<JoinHandle<()>>,
}

impl DiagnosticLog {
    /// Initialize the worker before starting the application event loop. This waits at most
    /// two seconds for initialization; filesystem operations run on the worker thread.
    pub fn open(root: &Path) -> io::Result<(Self, DiagnosticLogGuard)> {
        if !root.is_absolute() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "absolute app-data root required",
            ));
        }
        let (sender, receiver) = mpsc::sync_channel(QUEUE_CAPACITY);
        let (ready_tx, ready_rx) = mpsc::sync_channel(1);
        let (done_tx, done_rx) = mpsc::sync_channel(1);
        let counters = Arc::new(Counters::default());
        let shared = Arc::new(Shared {
            sender: RwLock::new(Some(sender)),
            counters: Arc::clone(&counters),
            session_id: Uuid::new_v4().to_string(),
        });
        let session_id = shared.session_id.clone();
        let root = root.to_path_buf();
        let worker = thread::Builder::new()
            .name("diagnostic-log".into())
            .spawn(move || {
                let redactor = Redactor::from_app_data_root(&root);
                let result = match LogFiles::open(&root) {
                    Ok(mut files) => {
                        let _ = ready_tx.send(Ok(()));
                        write_records(&mut files, receiver, &redactor, &counters, &session_id)
                    }
                    Err(error) => {
                        counters.failures.fetch_add(1, Ordering::Relaxed);
                        let error = sanitized_error(error, &redactor);
                        let _ = ready_tx.send(Err(io::Error::new(error.kind(), error.to_string())));
                        Err(error)
                    }
                };
                counters.closed.store(true, Ordering::Release);
                let _ = done_tx.send(result);
            })?;
        let mut guard = DiagnosticLogGuard {
            shared: Arc::clone(&shared),
            completion: done_rx,
            worker: Some(worker),
        };
        let initialized = ready_rx
            .recv_timeout(OPEN_TIMEOUT)
            .map_err(|error| match error {
                mpsc::RecvTimeoutError::Timeout => io::Error::new(
                    io::ErrorKind::TimedOut,
                    "diagnostic log initialization timed out",
                ),
                mpsc::RecvTimeoutError::Disconnected => {
                    io::Error::other("diagnostic log worker stopped during initialization")
                }
            })
            .and_then(|result| result);
        if let Err(error) = initialized {
            let _ = guard.shutdown(Duration::ZERO);
            return Err(error);
        }
        Ok((Self { shared }, guard))
    }

    /// Success means queued, not persisted. The worker preserves queue order and flushes
    /// every complete JSON line, including operation-begin events, without blocking callers.
    pub fn record(
        &self,
        category: DiagnosticLogCategory,
        payload: Value,
    ) -> Result<(), DiagnosticLogRecordError> {
        self.enqueue(category, payload, None)
    }

    pub fn session_id(&self) -> &str {
        &self.shared.session_id
    }

    /// For panic evidence or blocking shutdown only. Normal callbacks must use `record`.
    /// A successful return confirms the worker synchronized the containing log file.
    pub fn record_persistent(
        &self,
        category: DiagnosticLogCategory,
        payload: Value,
        timeout: Duration,
    ) -> io::Result<()> {
        let (sender, receiver) = mpsc::sync_channel(1);
        self.enqueue(category, payload, Some(sender))
            .map_err(io::Error::other)?;
        receiver.recv_timeout(timeout).map_err(|error| {
            io::Error::new(
                if error == mpsc::RecvTimeoutError::Timeout {
                    io::ErrorKind::TimedOut
                } else {
                    io::ErrorKind::BrokenPipe
                },
                "diagnostic persistence acknowledgement unavailable",
            )
        })?
    }

    fn enqueue(
        &self,
        category: DiagnosticLogCategory,
        payload: Value,
        persisted: Option<SyncSender<io::Result<()>>>,
    ) -> Result<(), DiagnosticLogRecordError> {
        let result = (|| {
            if self.shared.counters.closed.load(Ordering::Acquire) {
                return Err(DiagnosticLogRecordError::Closed);
            }
            let mut remaining_nodes = 256;
            if !bounded_value(&payload, 0, &mut remaining_nodes) {
                return Err(DiagnosticLogRecordError::TooLarge);
            }
            let payload = encode_bounded(&payload, MAX_PAYLOAD_BYTES)
                .map_err(|_| DiagnosticLogRecordError::TooLarge)?;
            // Only shutdown takes the write lock, after marking the log closed. A writer
            // holding or poisoning this lock therefore means closed, never queue saturation.
            let sender = self
                .shared
                .sender
                .try_read()
                .map_err(|_| DiagnosticLogRecordError::Closed)?;
            sender
                .as_ref()
                .ok_or(DiagnosticLogRecordError::Closed)?
                .try_send(PendingRecord {
                    category,
                    timestamp: now_unix_ms(),
                    payload,
                    persisted,
                })
                .map_err(|error| match error {
                    TrySendError::Full(_) => DiagnosticLogRecordError::Full,
                    TrySendError::Disconnected(_) => DiagnosticLogRecordError::Closed,
                })
        })();
        if result.is_err() {
            self.shared.counters.dropped.fetch_add(1, Ordering::Relaxed);
        }
        result
    }

    pub fn status(&self) -> DiagnosticLogStatus {
        self.shared.counters.status()
    }
}

impl DiagnosticLogGuard {
    /// Close all producer handles, drain accepted records, flush and join the worker.
    /// A timeout retains the owned thread so a later call can finish its cleanup. A blocked
    /// filesystem cannot be forcibly cancelled safely; dropping after timeout detaches it.
    pub fn shutdown(&mut self, timeout: Duration) -> io::Result<DiagnosticLogStatus> {
        self.shared.counters.closed.store(true, Ordering::Release);
        self.shared
            .sender
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take();
        if self.worker.is_none() {
            return Ok(self.shared.counters.status());
        }
        let result = match self.completion.recv_timeout(timeout) {
            Ok(result) => result,
            Err(mpsc::RecvTimeoutError::Timeout) => {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "diagnostic log shutdown timed out",
                ));
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => Err(io::Error::other(
                "diagnostic log worker stopped unexpectedly",
            )),
        };
        if let Some(worker) = self.worker.take() {
            worker
                .join()
                .map_err(|_| io::Error::other("diagnostic log worker panicked"))?;
        }
        result?;
        Ok(self.shared.counters.status())
    }
}

impl Drop for DiagnosticLogGuard {
    fn drop(&mut self) {
        if self.worker.is_some()
            && let Err(error) = self.shutdown(Duration::from_millis(250))
        {
            eprintln!("diagnostic log cleanup failed: {error}");
        }
    }
}

fn write_records(
    files: &mut LogFiles,
    receiver: Receiver<PendingRecord>,
    redactor: &Redactor,
    counters: &Counters,
    session_id: &str,
) -> io::Result<()> {
    let mut sequence = 0;
    while let Ok(pending) = receiver.recv() {
        sequence += 1;
        let result = encode_record(
            pending.payload,
            pending.timestamp,
            sequence,
            session_id,
            redactor,
        )
        .and_then(|bytes| files.append(pending.category, &bytes))
        .and_then(|()| {
            if pending.persisted.is_some() {
                files.sync(pending.category)
            } else {
                Ok(())
            }
        });
        if let Some(sender) = pending.persisted {
            let acknowledgement = result.as_ref().map(|_| ()).map_err(|error| {
                sanitized_error(io::Error::new(error.kind(), error.to_string()), redactor)
            });
            let _ = sender.send(acknowledgement);
        }
        if let Err(error) = result {
            counters.failures.fetch_add(1, Ordering::Relaxed);
            counters.closed.store(true, Ordering::Release);
            counters
                .dropped
                .fetch_add(1 + receiver.try_iter().count() as u64, Ordering::Relaxed);
            let error = sanitized_error(error, redactor);
            eprintln!("diagnostic log write failed: {error}");
            return Err(error);
        }
    }
    Ok(())
}

fn encode_record(
    payload: Vec<u8>,
    timestamp: u64,
    sequence: u64,
    session_id: &str,
    redactor: &Redactor,
) -> io::Result<Vec<u8>> {
    let mut data: Value = serde_json::from_slice(&payload)?;
    redactor.sanitize_value(&mut data, MAX_PAYLOAD_BYTES);
    let mut envelope = serde_json::json!({
        "timestampUnixMs": timestamp,
        "sessionId": session_id,
        "processId": std::process::id(),
        "sequence": sequence,
        "data": data,
    });
    let bytes = encode_bounded(&envelope, MAX_RECORD_BYTES - 1);
    let mut bytes = match bytes {
        Ok(bytes) => bytes,
        Err(_) => {
            let event = envelope["data"]["event"]
                .as_str()
                .map(|event| redactor.sanitize(event, 128));
            envelope["data"] = serde_json::json!({"event": event, "detailsTruncated": true});
            encode_bounded(&envelope, MAX_RECORD_BYTES - 1)?
        }
    };
    bytes.push(b'\n');
    Ok(bytes)
}

fn bounded_value(value: &Value, depth: usize, remaining_nodes: &mut usize) -> bool {
    if depth > 16 || *remaining_nodes == 0 {
        return false;
    }
    *remaining_nodes -= 1;
    match value {
        Value::String(text) => text.len() <= MAX_PAYLOAD_BYTES,
        Value::Array(values) => values
            .iter()
            .all(|value| bounded_value(value, depth + 1, remaining_nodes)),
        Value::Object(values) => values.iter().all(|(key, value)| {
            key.len() <= MAX_PAYLOAD_BYTES && bounded_value(value, depth + 1, remaining_nodes)
        }),
        _ => true,
    }
}

fn encode_bounded(value: &Value, limit: usize) -> io::Result<Vec<u8>> {
    struct Buffer {
        bytes: Vec<u8>,
        limit: usize,
    }
    impl Write for Buffer {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            if bytes.len() > self.limit.saturating_sub(self.bytes.len()) {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "diagnostic event size limit exceeded",
                ));
            }
            self.bytes.extend_from_slice(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let mut buffer = Buffer {
        bytes: Vec::with_capacity(limit),
        limit,
    };
    serde_json::to_writer(&mut buffer, value)?;
    Ok(buffer.bytes)
}

fn sanitized_error(error: io::Error, redactor: &Redactor) -> io::Error {
    io::Error::new(error.kind(), redactor.sanitize(&error.to_string(), 512))
}

fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
        .min(u128::from(u64::MAX)) as u64
}

#[cfg(test)]
#[path = "diagnostic_log_tests.rs"]
mod tests;
