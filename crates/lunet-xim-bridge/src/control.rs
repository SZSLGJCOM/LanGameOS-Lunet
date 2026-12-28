//! Session-owner control frames exchanged over an app-private mailbox file.
//!
//! Not a network service. The payload length is bounded and must be valid UTF-8.
//! `Debug` for requests never prints the text body.

use std::fs;
use std::io;
use std::path::Path;
use std::thread;
use std::time::{Duration, Instant};

pub const MAGIC: &[u8; 4] = b"LXIM";
pub const VERSION: u8 = 1;
pub const MAX_TEXT_BYTES: u32 = 4096;
pub const INBOX_NAME: &str = "xim-inbox";
pub const OUTBOX_NAME: &str = "xim-outbox";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ControlOp {
    Commit,
    Shutdown,
    Query,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ControlStatus {
    Ok,
    NoFocusedIc,
    SessionMismatch,
    GenerationMismatch,
    SessionClosed,
    Unsupported,
    BadMagic,
    BadUtf8,
    TooLong,
    Timeout,
    Io,
}

#[derive(Clone, PartialEq, Eq)]
pub struct ControlRequest {
    pub op: ControlOp,
    pub session: u64,
    pub generation: u64,
    pub text: String,
}

impl std::fmt::Debug for ControlRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ControlRequest")
            .field("op", &self.op)
            .field("session", &self.session)
            .field("generation", &self.generation)
            .field("utf8_len", &self.text.len())
            .field("scalars", &self.text.chars().count())
            .finish()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ControlReply {
    pub status: ControlStatus,
    pub im: u16,
    pub ic: u16,
    pub utf8_len: u32,
    pub scalars: u32,
}

impl ControlReply {
    pub fn ok(im: u16, ic: u16, utf8_len: u32, scalars: u32) -> Self {
        Self {
            status: ControlStatus::Ok,
            im,
            ic,
            utf8_len,
            scalars,
        }
    }

    pub fn reject(status: ControlStatus) -> Self {
        Self {
            status,
            im: 0,
            ic: 0,
            utf8_len: 0,
            scalars: 0,
        }
    }

    pub fn is_ok(&self) -> bool {
        self.status == ControlStatus::Ok
    }

    pub fn reason_label(&self) -> &'static str {
        match self.status {
            ControlStatus::Ok => "ok",
            ControlStatus::NoFocusedIc => "no-focused-ic",
            ControlStatus::SessionMismatch => "session-mismatch",
            ControlStatus::GenerationMismatch => "generation-mismatch",
            ControlStatus::SessionClosed => "session-closed",
            ControlStatus::Unsupported => "unsupported",
            ControlStatus::BadMagic => "bad-magic",
            ControlStatus::BadUtf8 => "bad-utf8",
            ControlStatus::TooLong => "too-long",
            ControlStatus::Timeout => "timeout",
            ControlStatus::Io => "io",
        }
    }
}

impl ControlOp {
    fn code(self) -> u8 {
        match self {
            Self::Commit => 1,
            Self::Shutdown => 2,
            Self::Query => 3,
        }
    }

    fn from_code(code: u8) -> Option<Self> {
        match code {
            1 => Some(Self::Commit),
            2 => Some(Self::Shutdown),
            3 => Some(Self::Query),
            _ => None,
        }
    }
}

impl ControlStatus {
    fn code(self) -> u8 {
        match self {
            Self::Ok => 0,
            Self::NoFocusedIc => 1,
            Self::SessionMismatch => 2,
            Self::GenerationMismatch => 3,
            Self::SessionClosed => 4,
            Self::Unsupported => 5,
            Self::BadMagic => 6,
            Self::BadUtf8 => 7,
            Self::TooLong => 8,
            Self::Timeout => 9,
            Self::Io => 10,
        }
    }

    fn from_code(code: u8) -> Option<Self> {
        match code {
            0 => Some(Self::Ok),
            1 => Some(Self::NoFocusedIc),
            2 => Some(Self::SessionMismatch),
            3 => Some(Self::GenerationMismatch),
            4 => Some(Self::SessionClosed),
            5 => Some(Self::Unsupported),
            6 => Some(Self::BadMagic),
            7 => Some(Self::BadUtf8),
            8 => Some(Self::TooLong),
            9 => Some(Self::Timeout),
            10 => Some(Self::Io),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ControlError {
    BadMagic,
    BadUtf8,
    TooLong,
    Truncated,
    UnknownOp,
    UnknownStatus,
    Timeout,
    Io(String),
}

pub fn encode_request(request: &ControlRequest) -> Result<Vec<u8>, ControlError> {
    let text = request.text.as_bytes();
    let text_len = u32::try_from(text.len()).map_err(|_| ControlError::TooLong)?;
    if text_len > MAX_TEXT_BYTES {
        return Err(ControlError::TooLong);
    }
    if request.op != ControlOp::Commit && text_len != 0 {
        return Err(ControlError::TooLong);
    }
    let mut out = Vec::with_capacity(4 + 1 + 1 + 8 + 8 + 4 + text.len());
    out.extend_from_slice(MAGIC);
    out.push(VERSION);
    out.push(request.op.code());
    out.extend_from_slice(&request.session.to_le_bytes());
    out.extend_from_slice(&request.generation.to_le_bytes());
    out.extend_from_slice(&text_len.to_le_bytes());
    out.extend_from_slice(text);
    Ok(out)
}

pub fn decode_request(bytes: &[u8]) -> Result<ControlRequest, ControlError> {
    if bytes.len() < 26 {
        return Err(ControlError::Truncated);
    }
    if bytes[0..4] != MAGIC[..] || bytes[4] != VERSION {
        return Err(ControlError::BadMagic);
    }
    let op = ControlOp::from_code(bytes[5]).ok_or(ControlError::UnknownOp)?;
    let session = u64::from_le_bytes(bytes[6..14].try_into().unwrap());
    let generation = u64::from_le_bytes(bytes[14..22].try_into().unwrap());
    let text_len = u32::from_le_bytes(bytes[22..26].try_into().unwrap());
    if text_len > MAX_TEXT_BYTES {
        return Err(ControlError::TooLong);
    }
    let expected = 26 + text_len as usize;
    if bytes.len() != expected {
        return Err(ControlError::Truncated);
    }
    let text = std::str::from_utf8(&bytes[26..]).map_err(|_| ControlError::BadUtf8)?;
    if op != ControlOp::Commit && !text.is_empty() {
        return Err(ControlError::TooLong);
    }
    Ok(ControlRequest {
        op,
        session,
        generation,
        text: text.to_string(),
    })
}

pub fn encode_reply(reply: &ControlReply) -> Vec<u8> {
    let mut out = Vec::with_capacity(4 + 1 + 1 + 2 + 2 + 4 + 4);
    out.extend_from_slice(MAGIC);
    out.push(VERSION);
    out.push(reply.status.code());
    out.extend_from_slice(&reply.im.to_le_bytes());
    out.extend_from_slice(&reply.ic.to_le_bytes());
    out.extend_from_slice(&reply.utf8_len.to_le_bytes());
    out.extend_from_slice(&reply.scalars.to_le_bytes());
    out
}

pub fn decode_reply(bytes: &[u8]) -> Result<ControlReply, ControlError> {
    if bytes.len() != 18 {
        return Err(ControlError::Truncated);
    }
    if bytes[0..4] != MAGIC[..] || bytes[4] != VERSION {
        return Err(ControlError::BadMagic);
    }
    let status = ControlStatus::from_code(bytes[5]).ok_or(ControlError::UnknownStatus)?;
    Ok(ControlReply {
        status,
        im: u16::from_le_bytes(bytes[6..8].try_into().unwrap()),
        ic: u16::from_le_bytes(bytes[8..10].try_into().unwrap()),
        utf8_len: u32::from_le_bytes(bytes[10..14].try_into().unwrap()),
        scalars: u32::from_le_bytes(bytes[14..18].try_into().unwrap()),
    })
}

pub fn write_reply_file(runtime: &Path, reply: &ControlReply) -> Result<(), ControlError> {
    atomic_write(runtime.join(OUTBOX_NAME), &encode_reply(reply))
}

pub fn take_request_file(runtime: &Path) -> Result<Option<ControlRequest>, ControlError> {
    let inbox = runtime.join(INBOX_NAME);
    match fs::read(&inbox) {
        Ok(bytes) => {
            let _ = fs::remove_file(&inbox);
            decode_request(&bytes).map(Some)
        }
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(ControlError::Io(err.to_string())),
    }
}

pub fn exchange(
    runtime: &Path,
    request: &ControlRequest,
    timeout: Duration,
) -> Result<ControlReply, ControlError> {
    let outbox = runtime.join(OUTBOX_NAME);
    let _ = fs::remove_file(&outbox);
    let encoded = encode_request(request)?;
    atomic_write(runtime.join(INBOX_NAME), &encoded)?;
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        match fs::read(&outbox) {
            Ok(bytes) => {
                let _ = fs::remove_file(&outbox);
                return decode_reply(&bytes);
            }
            Err(err) if err.kind() == io::ErrorKind::NotFound => {
                thread::sleep(Duration::from_millis(10));
            }
            Err(err) => return Err(ControlError::Io(err.to_string())),
        }
    }
    Err(ControlError::Timeout)
}

pub fn write_command_file(path: &Path, body: &str) -> Result<(), ControlError> {
    if body.is_empty() {
        return Err(ControlError::Truncated);
    }
    atomic_write(path.to_path_buf(), body.as_bytes())
}

fn is_unimplemented(err: &io::Error) -> bool {
    err.kind() == io::ErrorKind::Unsupported || err.raw_os_error() == Some(38)
}

fn decode_command_bytes(bytes: Vec<u8>) -> Result<Option<String>, ControlError> {
    if bytes.is_empty() {
        return Ok(None);
    }
    let body = std::str::from_utf8(&bytes).map_err(|_| ControlError::BadUtf8)?;
    let body = body.trim();
    if body.is_empty() {
        return Ok(None);
    }
    Ok(Some(body.to_string()))
}

/// Mailbox consume path: read then unlink. Safe when the writer used
/// `atomic_write` (tmp + rename) on a rename-capable side of the bind.
pub fn take_command_file_read_unlink(path: &Path) -> Result<Option<String>, ControlError> {
    match fs::read(path) {
        Ok(bytes) => {
            let _ = fs::remove_file(path);
            decode_command_bytes(bytes)
        }
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(ControlError::Io(err.to_string())),
    }
}

/// Take a command by renaming it aside first so a truncate-then-write race
/// cannot deliver an empty body as a real command.
///
/// Guest PRoot may return ENOSYS (38) for rename(2). Do not fall back to a
/// truncate writer; consume with the mailbox read+unlink path instead.
pub fn take_command_file(path: &Path) -> Result<Option<String>, ControlError> {
    let name = path
        .file_name()
        .and_then(|value| value.to_str())
        .ok_or_else(|| ControlError::Io("command path".into()))?;
    let taking = path.with_file_name(format!("{name}.taking"));
    match fs::rename(path, &taking) {
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(err) if is_unimplemented(&err) => {
            take_command_file_read_unlink(path)
        }
        Err(err) => Err(ControlError::Io(format!("syscall=rename {err}"))),
        Ok(()) => {
            let bytes = fs::read(&taking).map_err(|err| ControlError::Io(err.to_string()));
            let _ = fs::remove_file(&taking);
            decode_command_bytes(bytes?)
        }
    }
}

pub(crate) fn atomic_write(path: std::path::PathBuf, bytes: &[u8]) -> Result<(), ControlError> {
    let name = path
        .file_name()
        .and_then(|value| value.to_str())
        .unwrap_or("tmp");
    let tmp = path.with_file_name(format!("{name}.tmp"));
    fs::write(&tmp, bytes).map_err(|err| ControlError::Io(err.to_string()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600));
    }
    fs::rename(&tmp, &path).map_err(|err| ControlError::Io(err.to_string()))
}


pub fn identity_line_matches(contents: &str, session: u64, generation: u64) -> bool {
    let expected = format!("session={session} generation={generation}");
    contents.lines().any(|line| line.trim() == expected)
}

pub fn format_closed(writer: &str, session: u64, generation: u64) -> String {
    format!("writer={writer}\nsession={session} generation={generation}\nstate=closed\n")
}

pub fn closed_matches_session(contents: &str, session: u64, generation: u64) -> bool {
    contents.lines().any(|line| line.trim() == "state=closed")
        && identity_line_matches(contents, session, generation)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FocusHostEvent {
    pub session: u64,
    pub generation: u64,
    pub seq: u64,
    pub event: String,
    pub im: u16,
    pub ic: u16,
}

pub fn format_focus_json(event: &FocusHostEvent) -> String {
    format!(
        r#"{{"event":"{}","im":{},"ic":{},"session":{},"generation":{},"seq":{}}}"#,
        event.event, event.im, event.ic, event.session, event.generation, event.seq
    )
}

pub fn format_focus_line(event: &FocusHostEvent) -> String {
    format!(
        "session={} generation={} seq={} event={} im={} ic={}",
        event.session, event.generation, event.seq, event.event, event.im, event.ic
    )
}

fn json_u64(line: &str, key: &str) -> Option<u64> {
    let pat = format!("\"{key}\":");
    let rest = line.split(&pat).nth(1)?.trim_start();
    let digits: String = rest.chars().take_while(|ch| ch.is_ascii_digit()).collect();
    digits.parse().ok()
}

fn json_str(line: &str, key: &str) -> Option<String> {
    let pat = format!("\"{key}\":\"");
    let rest = line.split(&pat).nth(1)?;
    Some(rest.split('"').next()?.to_string())
}

pub fn parse_focus_json(line: &str) -> Option<FocusHostEvent> {
    Some(FocusHostEvent {
        session: json_u64(line, "session")?,
        generation: json_u64(line, "generation")?,
        seq: json_u64(line, "seq")?,
        event: json_str(line, "event")?,
        im: u16::try_from(json_u64(line, "im")?).ok()?,
        ic: u16::try_from(json_u64(line, "ic")?).ok()?,
    })
}

#[cfg(test)]
#[path = "control_tests.rs"]
mod tests;
