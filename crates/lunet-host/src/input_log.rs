//! Per-event input injection log (`serve --input-log FILE`). JSON Lines, appended and flushed
//! per record so it can be followed while a session runs. A record holds only the event
//! category, timestamps, sequence numbers and the handling outcome; key codes, text, pointer
//! coordinates, button identities and rejection details are never written. Lunet-owned.

use std::{
    fs::{File, OpenOptions},
    io::{BufWriter, Write},
    path::Path,
    time::{Instant, SystemTime, UNIX_EPOCH},
};

use lunet_stream_transport::InputDeliveryMode;
use serde::Serialize;

use crate::input_map::{InputEventKind, InputRejection};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum InputLogDelivery {
    Reliable,
    Datagram,
}

impl From<InputDeliveryMode> for InputLogDelivery {
    fn from(mode: InputDeliveryMode) -> Self {
        match mode {
            InputDeliveryMode::ReliableOrderedStream => Self::Reliable,
            InputDeliveryMode::UnreliableSequencedDatagram => Self::Datagram,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum InputLogOutcome {
    /// Every mapped action reached SendInput (an event may map to zero actions).
    Injected,
    /// At least one mapped action was not fully accepted by SendInput.
    InjectFailed,
    Stale,
    NotForHost,
    NotPermitted,
    Unsupported,
    Malformed,
}

impl From<&InputRejection> for InputLogOutcome {
    fn from(rejection: &InputRejection) -> Self {
        match rejection {
            InputRejection::Stale => Self::Stale,
            InputRejection::NotForHost => Self::NotForHost,
            InputRejection::NotPermitted(_) => Self::NotPermitted,
            InputRejection::Unsupported(_) => Self::Unsupported,
            InputRejection::Malformed(_) => Self::Malformed,
        }
    }
}

/// One handled receiver input event.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InputLogEvent {
    pub wire_sequence: u64,
    pub generation: u64,
    pub kind: InputEventKind,
    pub delivery: InputLogDelivery,
    pub outcome: InputLogOutcome,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Record {
    /// Host-assigned, strictly increasing over the whole `serve` run.
    seq: u64,
    /// Receiver-assigned input sequence from the datagram / reliable message.
    wire_seq: u64,
    /// Input generation; one per session.
    generation: u64,
    /// Microseconds since the session started (host monotonic clock), taken after handling.
    session_us: u64,
    /// Wall clock in Unix microseconds, for correlating with other logs.
    unix_us: u64,
    kind: InputEventKind,
    delivery: InputLogDelivery,
    outcome: InputLogOutcome,
}

pub struct InputEventLog<W: Write> {
    out: Option<W>,
    next_seq: u64,
}

impl InputEventLog<BufWriter<File>> {
    pub fn open(path: &Path) -> Result<Self, String> {
        let file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .map_err(|error| format!("cannot open input log {}: {error}", path.display()))?;
        Ok(Self::new(BufWriter::new(file)))
    }
}

impl<W: Write> InputEventLog<W> {
    pub fn new(out: W) -> Self {
        Self {
            out: Some(out),
            next_seq: 1,
        }
    }

    pub fn disabled() -> Self {
        Self {
            out: None,
            next_seq: 1,
        }
    }

    /// Appends one record. A write failure disables the log and is returned once; input
    /// handling itself never depends on the log.
    pub fn record(&mut self, session_started: Instant, event: InputLogEvent) -> Result<(), String> {
        let Some(out) = self.out.as_mut() else {
            return Ok(());
        };
        let record = Record {
            seq: self.next_seq,
            wire_seq: event.wire_sequence,
            generation: event.generation,
            session_us: session_started.elapsed().as_micros() as u64,
            unix_us: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |since| since.as_micros() as u64),
            kind: event.kind,
            delivery: event.delivery,
            outcome: event.outcome,
        };
        self.next_seq += 1;
        let written = serde_json::to_writer(&mut *out, &record)
            .map_err(|error| error.to_string())
            .and_then(|()| out.write_all(b"\n").map_err(|error| error.to_string()))
            .and_then(|()| out.flush().map_err(|error| error.to_string()));
        if let Err(error) = written {
            self.out = None;
            return Err(format!("input log disabled: {error}"));
        }
        Ok(())
    }

    /// Records written so far.
    pub fn written(&self) -> u64 {
        if self.out.is_some() {
            self.next_seq - 1
        } else {
            0
        }
    }

    #[cfg(test)]
    fn into_inner(self) -> Option<W> {
        self.out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input_map::actions_for_payload;
    use lunet_stream_protocol::{
        AppliedGuestInputEvent, GuestInputEvent, GuestTextInputEvent, InputDestination, KeyCode,
        KeyModifiers, KeyboardPhysicalKey,
    };
    use lunet_stream_transport::SofaInputPermissionSnapshot;

    const GRANT: SofaInputPermissionSnapshot = SofaInputPermissionSnapshot {
        generation: 7,
        allow_gamepad: false,
        allow_keyboard_mouse: true,
        allow_keyboard: true,
        allow_mouse: true,
        allow_clipboard: false,
    };

    fn payload(event: GuestInputEvent) -> Vec<u8> {
        serde_json::to_vec(&AppliedGuestInputEvent {
            destination: InputDestination::Host,
            event,
        })
        .unwrap()
    }

    fn lines(bytes: &[u8]) -> Vec<serde_json::Value> {
        std::str::from_utf8(bytes)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }

    #[test]
    fn records_only_category_time_and_sequence() {
        let started = Instant::now();
        let mut log = InputEventLog::new(Vec::new());
        let events = [
            payload(GuestInputEvent::Text(GuestTextInputEvent {
                text: "hunter2-secret".into(),
            })),
            payload(GuestInputEvent::key_press(
                KeyCode::Character("q".into()),
                KeyboardPhysicalKey::new(0x99, true),
                KeyModifiers::default(),
            )),
            payload(GuestInputEvent::mouse_move(31337, -4242)),
            b"{\"secret\":\"not-json-input\"}".to_vec(),
        ];
        for (index, bytes) in events.iter().enumerate() {
            let (kind, decoded) = actions_for_payload(bytes, 7, GRANT);
            let outcome = match &decoded {
                Ok(_) => InputLogOutcome::Injected,
                Err(rejection) => rejection.into(),
            };
            log.record(
                started,
                InputLogEvent {
                    wire_sequence: 100 + index as u64,
                    generation: 7,
                    kind,
                    delivery: InputLogDelivery::Datagram,
                    outcome,
                },
            )
            .unwrap();
        }
        assert_eq!(log.written(), 4);
        let bytes = log.into_inner().unwrap();
        let records = lines(&bytes);
        // Numeric fields are checked exactly below; everything else must be free of content.
        let text: String = records
            .iter()
            .map(|record| {
                let mut record = record.clone();
                let object = record.as_object_mut().unwrap();
                for numeric in ["seq", "wireSeq", "generation", "sessionUs", "unixUs"] {
                    object.remove(numeric);
                }
                record.to_string()
            })
            .collect();
        for secret in ["hunter2", "99", "153", "31337", "4242", "secret", "\"q\""] {
            assert!(!text.contains(secret), "log leaked {secret}: {text}");
        }
        let expected = [
            ("text", "injected"),
            ("key", "unsupported"),
            ("mouseMove", "injected"),
            ("unparsed", "malformed"),
        ];
        for (index, (record, (kind, outcome))) in records.iter().zip(expected).enumerate() {
            let object = record.as_object().unwrap();
            let mut keys: Vec<_> = object.keys().map(String::as_str).collect();
            keys.sort_unstable();
            assert_eq!(
                keys,
                [
                    "delivery",
                    "generation",
                    "kind",
                    "outcome",
                    "seq",
                    "sessionUs",
                    "unixUs",
                    "wireSeq"
                ]
            );
            assert_eq!(object["seq"], index as u64 + 1);
            assert_eq!(object["wireSeq"], 100 + index as u64);
            assert_eq!(object["generation"], 7);
            assert_eq!(object["kind"], kind);
            assert_eq!(object["outcome"], outcome);
            assert_eq!(object["delivery"], "datagram");
            assert!(object["unixUs"].as_u64().unwrap() > 1_600_000_000_000_000);
        }
        let session_us: Vec<u64> = records
            .iter()
            .map(|record| record["sessionUs"].as_u64().unwrap())
            .collect();
        assert!(session_us.windows(2).all(|pair| pair[0] <= pair[1]));
    }

    struct FailingWriter;

    impl Write for FailingWriter {
        fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
            Err(std::io::Error::other("disk full"))
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn write_failure_disables_the_log_once() {
        let event = InputLogEvent {
            wire_sequence: 1,
            generation: 1,
            kind: InputEventKind::MouseMove,
            delivery: InputLogDelivery::Reliable,
            outcome: InputLogOutcome::Injected,
        };
        let mut log = InputEventLog::new(FailingWriter);
        assert!(log.record(Instant::now(), event).is_err());
        assert_eq!(log.written(), 0);
        assert!(log.record(Instant::now(), event).is_ok());
        let mut disabled = InputEventLog::<Vec<u8>>::disabled();
        assert!(disabled.record(Instant::now(), event).is_ok());
        assert_eq!(disabled.written(), 0);
    }

    #[test]
    fn open_appends_across_runs() {
        let dir = std::env::temp_dir().join(format!("lunet-input-log-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("input.jsonl");
        let event = InputLogEvent {
            wire_sequence: 9,
            generation: 2,
            kind: InputEventKind::Key,
            delivery: InputLogDelivery::Reliable,
            outcome: InputLogOutcome::Stale,
        };
        for _ in 0..2 {
            let mut log = InputEventLog::open(&path).unwrap();
            log.record(Instant::now(), event).unwrap();
        }
        let records = lines(&std::fs::read(&path).unwrap());
        assert_eq!(records.len(), 2);
        assert!(records.iter().all(|record| record["outcome"] == "stale"));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
