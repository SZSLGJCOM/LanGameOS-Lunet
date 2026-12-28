//! Encode and decode public XIM `Request::Commit` UTF-8 bytes.

use xim_parser::{CommitData, Request};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommitRecord {
    pub input_method_id: u16,
    pub input_context_id: u16,
    pub text: String,
    pub utf8_len: usize,
    pub scalars: usize,
    pub wire: Vec<u8>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DecodeError {
    Unreadable,
    NotCommit,
    NotUtf8Chars,
}

pub fn encode_xim_commit(input_method_id: u16, input_context_id: u16, text: &str) -> CommitRecord {
    let request = Request::Commit {
        input_method_id,
        input_context_id,
        data: CommitData::Chars {
            commited: text.as_bytes().to_vec(),
            syncronous: false,
        },
    };
    let wire = xim_parser::write_to_vec(&request);
    CommitRecord {
        input_method_id,
        input_context_id,
        text: text.to_string(),
        utf8_len: text.len(),
        scalars: text.chars().count(),
        wire,
    }
}

pub fn decode_xim_commit(wire: &[u8]) -> Result<(u16, u16, String), DecodeError> {
    let request: Request = xim_parser::read(wire).map_err(|_| DecodeError::Unreadable)?;
    match request {
        Request::Commit {
            input_method_id,
            input_context_id,
            data: CommitData::Chars { commited, .. },
        } => {
            let text = String::from_utf8(commited).map_err(|_| DecodeError::NotUtf8Chars)?;
            Ok((input_method_id, input_context_id, text))
        }
        Request::Commit { .. } => Err(DecodeError::NotUtf8Chars),
        _ => Err(DecodeError::NotCommit),
    }
}

#[cfg(test)]
#[path = "commit_tests.rs"]
mod tests;
