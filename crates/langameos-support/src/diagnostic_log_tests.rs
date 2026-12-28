use std::{fs, path::PathBuf};

use super::*;
use crate::{exporter::collect_logs, redaction::Redactor};

struct TestDirectory(PathBuf);

impl TestDirectory {
    fn new() -> Self {
        Self(std::env::temp_dir().join(format!("langame-diagnostic-{}", Uuid::new_v4())))
    }

    fn records(&self, file: &str) -> Vec<Value> {
        fs::read_to_string(self.0.join("logs").join(file))
            .unwrap()
            .lines()
            .map(|line| {
                assert!(line.len() < MAX_RECORD_BYTES);
                serde_json::from_str(line).unwrap()
            })
            .collect()
    }
}

impl Drop for TestDirectory {
    fn drop(&mut self) {
        if self.0.exists() {
            fs::remove_dir_all(&self.0).unwrap();
        }
    }
}

#[tokio::test]
async fn shutdown_drains_in_order_and_report_log_collection_reads_every_category() {
    let root = TestDirectory::new();
    let (log, mut guard) = DiagnosticLog::open(&root.0).unwrap();
    let cloned = log.clone();
    for index in 0..24 {
        cloned
            .record(
                DiagnosticLogCategory::Startup,
                serde_json::json!({"event": "probe", "index": index}),
            )
            .unwrap();
    }
    log.record(
        DiagnosticLogCategory::Application,
        serde_json::json!({"event": "started"}),
    )
    .unwrap();
    log.record(
        DiagnosticLogCategory::Crash,
        serde_json::json!({"event": "webview_process_failed", "reason": "gpu_process_exited"}),
    )
    .unwrap();
    let status = guard.shutdown(Duration::from_secs(2)).unwrap();
    assert!(status.closed);
    assert_eq!(status.dropped_records, 0);
    assert_eq!(status.write_failures, 0);
    let records = root.records("startup.jsonl");
    assert_eq!(records.len(), 24);
    for (index, record) in records.iter().enumerate() {
        assert_eq!(record["sequence"], index + 1);
        assert_eq!(record["data"]["index"], index);
        assert!(record["timestampUnixMs"].as_u64().unwrap() > 0);
        assert_eq!(record["processId"], std::process::id());
        assert_eq!(record["sessionId"], records[0]["sessionId"]);
    }
    assert_eq!(root.records("application.log")[0]["sequence"], 25);
    assert_eq!(root.records("crash.jsonl")[0]["sequence"], 26);
    assert_eq!(
        cloned.record(DiagnosticLogCategory::Startup, Value::Null),
        Err(DiagnosticLogRecordError::Closed)
    );
    assert_eq!(log.status().dropped_records, 1);

    let canonical = root.0.canonicalize().unwrap();
    let bundle = serde_json::json!({
        "logs": collect_logs(&canonical, &Redactor::from_app_data_root(&canonical))
    });
    for (category, event) in [
        ("application", "started"),
        ("startup", "probe"),
        ("crash", "webview_process_failed"),
    ] {
        let source = bundle["logs"]
            .as_array()
            .unwrap()
            .iter()
            .find(|source| source["category"] == category)
            .unwrap();
        assert!(
            source["lines"]
                .as_array()
                .unwrap()
                .iter()
                .any(|line| line.as_str().unwrap().contains(event))
        );
    }
}

#[test]
fn credentials_paths_and_nested_values_are_redacted_without_corrupting_json() {
    let root = TestDirectory::new();
    let (log, mut guard) = DiagnosticLog::open(&root.0).unwrap();
    log.record(
        DiagnosticLogCategory::Crash,
        serde_json::json!({
            "event": "probe_failed",
            "error": r#"permission denied at C:\Users\private-name\Games\game.exe"#,
            "nested": [
                {"accessToken": "many words and punctuation, secret", "Cookie": ["session-secret"]},
                {"message": "Bearer do-not-leak", "path": "/home/private-name/game/file"},
            ],
            "api-key": {"nested": "api-secret"},
        }),
    )
    .unwrap();
    guard.shutdown(Duration::from_secs(2)).unwrap();
    let records = root.records("crash.jsonl");
    let text = records[0].to_string();
    for secret in [
        "private-name",
        "many words",
        "session-secret",
        "do-not-leak",
        "api-secret",
        "C:\\Users",
        "/home/",
    ] {
        assert!(!text.contains(secret), "diagnostic log leaked {secret}");
    }
    assert_eq!(records[0]["data"]["nested"][0]["accessToken"], "[REDACTED]");
    assert_eq!(records[0]["data"]["event"], "probe_failed");
}

#[test]
fn another_producer_can_enqueue_while_sender_access_is_held() {
    let (sender, receiver) = mpsc::sync_channel(2);
    let log = DiagnosticLog {
        shared: Arc::new(Shared {
            sender: RwLock::new(Some(sender)),
            counters: Arc::new(Counters::default()),
            session_id: "concurrent-session".into(),
        }),
    };
    // Pause one producer in its sender critical section. Queue capacity remains available.
    let sender_access = log.shared.sender.read().unwrap();
    let producer = log.clone();
    let (result_tx, result_rx) = mpsc::sync_channel(1);
    let worker = thread::spawn(move || {
        result_tx
            .send(producer.record(DiagnosticLogCategory::Startup, Value::Null))
            .unwrap();
    });
    let result = result_rx.recv_timeout(Duration::from_secs(2));
    drop(sender_access);
    worker.join().unwrap();
    assert_eq!(result.unwrap(), Ok(()));
    assert_eq!(log.status().dropped_records, 0);
    assert!(receiver.try_recv().is_ok());
}

#[test]
fn queue_saturation_and_oversized_events_report_drops_without_waiting_for_a_worker() {
    let (sender, receiver) = mpsc::sync_channel(1);
    let log = DiagnosticLog {
        shared: Arc::new(Shared {
            sender: RwLock::new(Some(sender)),
            counters: Arc::new(Counters::default()),
            session_id: "test-session".into(),
        }),
    };
    log.record(DiagnosticLogCategory::Startup, Value::Null)
        .unwrap();
    assert_eq!(
        log.record(DiagnosticLogCategory::Startup, Value::Null),
        Err(DiagnosticLogRecordError::Full)
    );
    assert_eq!(
        log.record(
            DiagnosticLogCategory::Startup,
            Value::String("x".repeat(MAX_PAYLOAD_BYTES + 1))
        ),
        Err(DiagnosticLogRecordError::TooLarge)
    );
    let nested = (0..18).fold(Value::Null, |value, _| serde_json::json!([value]));
    assert_eq!(
        log.record(DiagnosticLogCategory::Startup, nested),
        Err(DiagnosticLogRecordError::TooLarge)
    );
    assert_eq!(log.status().dropped_records, 3);
    assert!(receiver.try_recv().is_ok());
    log.record(DiagnosticLogCategory::Startup, Value::Null)
        .unwrap();
}

#[test]
fn rotation_keeps_two_bounded_generations_of_complete_json_records() {
    let root = TestDirectory::new();
    let mut files = LogFiles::open(&root.0).unwrap();
    let redactor = Redactor::from_app_data_root(&root.0);
    for sequence in 1..=1800 {
        let payload =
            serde_json::to_vec(&serde_json::json!({"event": "sample", "detail": "x".repeat(2400)}))
                .unwrap();
        let bytes =
            encode_record(payload, sequence, sequence, "rotation-session", &redactor).unwrap();
        files
            .append(DiagnosticLogCategory::Startup, &bytes)
            .unwrap();
    }
    drop(files);
    let mut all = Vec::new();
    for name in ["startup.jsonl.2", "startup.jsonl.1", "startup.jsonl"] {
        assert!(fs::metadata(root.0.join("logs").join(name)).unwrap().len() <= 1024 * 1024);
        all.extend(root.records(name));
    }
    assert!(all.first().unwrap()["sequence"].as_u64().unwrap() > 1);
    assert_eq!(all.last().unwrap()["sequence"], 1800);
    assert!(
        all.windows(2)
            .all(|pair| pair[0]["sequence"].as_u64().unwrap() + 1
                == pair[1]["sequence"].as_u64().unwrap())
    );
    assert!(!root.0.join("logs/startup.jsonl.3").exists());
}

#[test]
fn redaction_expansion_still_produces_a_bounded_valid_record() {
    let redactor = Redactor::from_app_data_root(Path::new("/home/private/app"));
    let data = serde_json::json!({"event": "large_error", "messages": ["token=x ".repeat(170), "token=x ".repeat(170)]});
    let payload = serde_json::to_vec(&data).unwrap();
    assert!(payload.len() <= MAX_PAYLOAD_BYTES);
    let bytes = encode_record(payload, 1, 1, "test-session", &redactor).unwrap();
    assert!(bytes.len() <= MAX_RECORD_BYTES);
    let record: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(record["data"]["event"], "large_error");
    assert_eq!(record["data"]["detailsTruncated"], true);
}

#[test]
fn rejects_a_nonregular_log_destination_without_replacing_it() {
    let root = TestDirectory::new();
    fs::create_dir_all(root.0.join("logs/application.log")).unwrap();
    assert!(DiagnosticLog::open(&root.0).is_err());
    assert!(root.0.join("logs/application.log").is_dir());
}

#[test]
fn write_failure_closes_the_worker_and_reports_unwritten_records() {
    let root = TestDirectory::new();
    fs::create_dir_all(root.0.join("logs")).unwrap();
    fs::write(root.0.join("logs/startup.jsonl"), vec![b'x'; 1024 * 1024]).unwrap();
    let mut files = LogFiles::open(&root.0).unwrap();
    // A destination changed after startup must not be replaced during rotation.
    fs::create_dir(root.0.join("logs/startup.jsonl.2")).unwrap();
    let (sender, receiver) = mpsc::sync_channel(2);
    for _ in 0..2 {
        sender
            .send(PendingRecord {
                category: DiagnosticLogCategory::Startup,
                timestamp: 1,
                payload: b"null".to_vec(),
                persisted: None,
            })
            .unwrap();
    }
    let counters = Counters::default();
    let result = write_records(
        &mut files,
        receiver,
        &Redactor::from_app_data_root(&root.0),
        &counters,
        "test-session",
    );
    assert!(result.is_err());
    assert!(counters.status().closed);
    assert_eq!(counters.status().write_failures, 1);
    assert_eq!(counters.status().dropped_records, 2);
    assert!(root.0.join("logs/startup.jsonl.2").is_dir());
}

#[test]
fn shutdown_timeout_retains_the_worker_until_a_later_join() {
    let (sender, receiver) = mpsc::sync_channel(1);
    let shared = Arc::new(Shared {
        sender: RwLock::new(Some(sender)),
        counters: Arc::new(Counters::default()),
        session_id: "test-session".into(),
    });
    let (release_tx, release_rx) = mpsc::sync_channel(1);
    let (done_tx, done_rx) = mpsc::sync_channel(1);
    let worker = thread::spawn(move || {
        for _ in receiver {}
        release_rx.recv().unwrap();
        done_tx.send(Ok(())).unwrap();
    });
    let mut guard = DiagnosticLogGuard {
        shared,
        completion: done_rx,
        worker: Some(worker),
    };
    assert_eq!(
        guard.shutdown(Duration::ZERO).unwrap_err().kind(),
        io::ErrorKind::TimedOut
    );
    assert!(guard.worker.is_some());
    release_tx.send(()).unwrap();
    assert!(guard.shutdown(Duration::from_secs(2)).unwrap().closed);
    assert!(guard.worker.is_none());
}

#[cfg(unix)]
#[test]
fn rejects_a_linked_log_before_writing_outside_app_data() {
    use std::os::unix::fs::symlink;
    let root = TestDirectory::new();
    fs::create_dir_all(root.0.join("logs")).unwrap();
    let outside = root.0.join("external.log");
    fs::write(&outside, "preserve").unwrap();
    symlink(&outside, root.0.join("logs/application.log")).unwrap();
    assert!(DiagnosticLog::open(&root.0).is_err());
    assert_eq!(fs::read_to_string(outside).unwrap(), "preserve");
}
