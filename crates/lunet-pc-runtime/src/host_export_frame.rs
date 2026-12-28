//! Length-prefixed JSON frames for `lunet-hexp-swapchain-v1` (INTERFACE.md §12.2.5).
//!
//! SOCK_STREAM framing is `u32` little-endian length + UTF-8 JSON. The length
//! does not include the prefix and must be `<= MAX_FRAME_BYTES` (64 KiB).
//! A declared length of 0 is illegal (same recovery as overlong: `error` then
//! disconnect). Frames are never split by matching braces. SCM_RIGHTS fds
//! travel on the first `sendmsg` of a frame, which must include the length
//! prefix; `fd_count` must equal the number of received fds.

use crate::host_export_swapchain::Message;

pub const MAX_FRAME_BYTES: usize = 64 * 1024;
pub const LEN_PREFIX: usize = 4;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FrameError {
    Overlong { declared: u32 },
    ZeroLength,
    InvalidUtf8,
    FdCountMismatch { expected: usize, got: usize },
}

impl std::error::Error for FrameError {}

impl std::fmt::Display for FrameError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Overlong { declared } => {
                write!(f, "frame length {declared} exceeds 64 KiB")
            }
            Self::ZeroLength => write!(f, "zero-length frame"),
            Self::InvalidUtf8 => write!(f, "frame is not UTF-8"),
            Self::FdCountMismatch { expected, got } => {
                write!(f, "fd_count mismatch: json={expected} received={got}")
            }
        }
    }
}

/// Validate the UTF-8 byte length before sending the prefix and body together.
pub fn frame_prefix(json: &str) -> Result<[u8; LEN_PREFIX], FrameError> {
    if json.is_empty() {
        return Err(FrameError::ZeroLength);
    }
    if json.len() > MAX_FRAME_BYTES {
        return Err(FrameError::Overlong {
            declared: u32::try_from(json.len()).unwrap_or(u32::MAX),
        });
    }
    Ok((json.len() as u32).to_le_bytes())
}

/// Encode a contiguous frame for consumers that cannot write scatter/gather I/O.
pub fn encode_frame(json: &str) -> Result<Vec<u8>, FrameError> {
    let prefix = frame_prefix(json)?;
    let mut out = Vec::with_capacity(LEN_PREFIX + json.len());
    out.extend_from_slice(&prefix);
    out.extend_from_slice(json.as_bytes());
    Ok(out)
}

/// Stream decoder. Push arbitrary socket chunks; complete frames are yielded
/// only when the length prefix and the declared number of bytes have arrived.
#[derive(Debug, Default)]
pub struct FrameDecoder {
    buf: Vec<u8>,
    failed: Option<FrameError>,
}

impl FrameDecoder {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_empty(&self) -> bool {
        self.buf.is_empty()
    }

    pub fn failed(&self) -> bool {
        self.failed.is_some()
    }

    pub fn pending_bytes(&self) -> usize {
        self.buf.len()
    }

    fn fail(&mut self, err: FrameError) -> FrameError {
        self.failed = Some(err.clone());
        self.buf.clear();
        err
    }

    /// Append `data` and return every complete JSON frame. An over-length
    /// prefix fails immediately without waiting for the declared body.
    pub fn push(&mut self, data: &[u8]) -> Result<Vec<String>, FrameError> {
        if let Some(err) = self.failed.clone() {
            return Err(err);
        }
        // Decode directly from the socket read unless it continues a split frame.
        let buffered = !self.buf.is_empty();
        let bytes = if buffered {
            self.buf.extend_from_slice(data);
            self.buf.as_slice()
        } else {
            data
        };
        let mut out = Vec::new();
        let mut consumed = 0;
        while let Some((prefix, body)) = bytes[consumed..].split_first_chunk::<LEN_PREFIX>() {
            let declared = u32::from_le_bytes(*prefix);
            if declared == 0 {
                return Err(self.fail(FrameError::ZeroLength));
            }
            if declared as usize > MAX_FRAME_BYTES {
                return Err(self.fail(FrameError::Overlong { declared }));
            }
            let Some(payload) = body.get(..declared as usize) else {
                break;
            };
            let Ok(json) = std::str::from_utf8(payload) else {
                return Err(self.fail(FrameError::InvalidUtf8));
            };
            out.push(json.to_owned());
            consumed += LEN_PREFIX + payload.len();
        }
        // Only the unfinished tail survives this batch.
        if buffered {
            self.buf.drain(..consumed);
        } else {
            self.buf.extend_from_slice(&data[consumed..]);
        }
        Ok(out)
    }
}

/// Compare received SCM_RIGHTS fds with the count declared in `msg`.
pub fn check_fd_count(msg: &Message, got: usize) -> Result<(), FrameError> {
    let expected = msg.fd_count();
    if expected == got {
        Ok(())
    } else {
        Err(FrameError::FdCountMismatch { expected, got })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host_export_swapchain::{Acquire, Hello, Message, Present, SurfaceKind};

    fn hello_json() -> String {
        Message::Hello(Hello {
            client: "panvk-wsi".into(),
            surface_kind: SurfaceKind::Wayland,
            wanted_caps: vec!["header_align_explicit".into()],
        })
        .encode_json()
    }

    #[test]
    fn half_packets_do_not_yield_until_complete() {
        let json = hello_json();
        let frame = encode_frame(&json).unwrap();
        assert_eq!(&frame[..4], &(json.len() as u32).to_le_bytes());
        let mut d = FrameDecoder::new();
        assert!(d.push(&frame[..1]).unwrap().is_empty());
        assert!(d.push(&frame[1..3]).unwrap().is_empty());
        assert!(d.push(&frame[3..4]).unwrap().is_empty());
        assert_eq!(d.pending_bytes(), 4);
        // Prefix known, body still short.
        assert!(d.push(&frame[4..4 + json.len() / 2]).unwrap().is_empty());
        let got = d.push(&frame[4 + json.len() / 2..]).unwrap();
        assert_eq!(got, vec![json.clone()]);
        assert!(d.is_empty());

        // Two frames, split across the boundary of the second prefix.
        let mut d = FrameDecoder::new();
        let a = encode_frame(&json).unwrap();
        let b = encode_frame(&json).unwrap();
        let mut both = a.clone();
        both.extend_from_slice(&b);
        let mid = a.len() + 2;
        assert_eq!(d.push(&both[..mid]).unwrap(), vec![json.clone()]);
        assert!(!d.is_empty());
        assert_eq!(d.push(&both[mid..]).unwrap(), vec![json]);
        assert!(d.is_empty());
    }

    #[test]
    fn batch_between_split_frames_preserves_order_and_partial_utf8() {
        let mut bytes = encode_frame("first").unwrap();
        bytes.extend(encode_frame("second").unwrap());
        let last = encode_frame("就绪").unwrap();
        bytes.extend_from_slice(&last[..last.len() - 1]);
        let mut d = FrameDecoder::new();
        assert!(d.push(&bytes[..2]).unwrap().is_empty());
        assert_eq!(d.push(&bytes[2..]).unwrap(), ["first", "second"]);
        assert_eq!(d.pending_bytes(), last.len() - 1);
        assert_eq!(d.push(&last[last.len() - 1..]).unwrap(), ["就绪"]);
        assert!(d.is_empty());
    }

    #[test]
    fn invalid_utf8_rejects_the_whole_batch_and_stops_decoding() {
        let mut bytes = encode_frame("first").unwrap();
        bytes.extend([1, 0, 0, 0, 0xff]);
        let mut d = FrameDecoder::new();
        assert_eq!(d.push(&bytes), Err(FrameError::InvalidUtf8));
        assert!(d.is_empty());
        assert_eq!(d.push(&encode_frame("next").unwrap()), Err(FrameError::InvalidUtf8));
    }

    #[test]
    fn zero_length_frame_is_illegal_like_overlong() {
        let mut d = FrameDecoder::new();
        // Prefix only; there is no body to wait for.
        assert_eq!(d.push(&0u32.to_le_bytes()), Err(FrameError::ZeroLength));
        assert!(d.failed());
        // Trailing bytes after a zero prefix are not parsed as the next frame.
        let mut d = FrameDecoder::new();
        let mut buf = 0u32.to_le_bytes().to_vec();
        buf.extend_from_slice(&encode_frame(&hello_json()).unwrap());
        assert_eq!(d.push(&buf), Err(FrameError::ZeroLength));
        assert!(d.failed());
        assert!(d.push(&[1, 0, 0, 0, b'x']).is_err());
        assert_eq!(encode_frame(""), Err(FrameError::ZeroLength));
    }

    #[test]
    fn overlong_prefix_errors_without_waiting_for_the_body() {
        let mut d = FrameDecoder::new();
        let declared = (MAX_FRAME_BYTES as u32) + 1;
        let mut buf = declared.to_le_bytes().to_vec();
        buf.extend_from_slice(&[b'{'; 8]); // not a full body; framing must not wait
        assert_eq!(
            d.push(&buf),
            Err(FrameError::Overlong { declared })
        );
        assert!(d.failed());
        // Subsequent data is rejected; decoder does not try to resync.
        assert!(d.push(&[0, 0, 0, 1, b'x']).is_err());
        assert!(encode_frame(&"x".repeat(MAX_FRAME_BYTES + 1)).is_err());
        // Exactly 64 KiB is accepted.
        let max = "y".repeat(MAX_FRAME_BYTES);
        let frame = encode_frame(&max).unwrap();
        let mut d = FrameDecoder::new();
        assert_eq!(d.push(&frame).unwrap(), vec![max]);
    }

    #[test]
    fn framing_does_not_use_brace_matching() {
        // Declared length ends in the middle of the object; we must yield
        // the truncated bytes instead of waiting for a closing brace.
        let full = hello_json();
        let cut = full.len() / 2;
        assert!(full[cut..].contains('}'), "sanity: remainder still has a brace");
        let truncated = full[..cut].to_string();
        assert!(!truncated.ends_with('}'));
        let mut frame = (truncated.len() as u32).to_le_bytes().to_vec();
        frame.extend_from_slice(truncated.as_bytes());
        // Trailing bytes after the declared length belong to the next frame,
        // even if they would have completed the braces.
        let mut extra = encode_frame(&full).unwrap();
        frame.append(&mut extra);
        let mut d = FrameDecoder::new();
        let got = d.push(&frame).unwrap();
        assert_eq!(got, vec![truncated, full]);
        assert!(Message::decode_json(&got[0]).is_err());
    }

    #[test]
    fn fd_count_mismatch_closes_the_contract() {
        let present = Message::Present(Present {
            pool_generation: 1,
            buffer_id: 1,
            has_release: true,
            producer_copy: crate::host_export_swapchain::FrameCopy::Direct,
            damage: None,
        });
        assert_eq!(present.fd_count(), 1);
        assert_eq!(
            check_fd_count(&present, 0),
            Err(FrameError::FdCountMismatch {
                expected: 1,
                got: 0
            })
        );
        assert_eq!(
            check_fd_count(&present, 2),
            Err(FrameError::FdCountMismatch {
                expected: 1,
                got: 2
            })
        );
        assert!(check_fd_count(&present, 1).is_ok());

        let first_round = Message::Acquire(Acquire {
            pool_generation: 1,
            buffer_id: 2,
            has_acquire: false,
        });
        assert_eq!(first_round.fd_count(), 0);
        assert!(check_fd_count(&first_round, 0).is_ok());
        assert!(check_fd_count(&first_round, 1).is_err());

        let with_fence = Message::Acquire(Acquire {
            pool_generation: 1,
            buffer_id: 2,
            has_acquire: true,
        });
        assert_eq!(with_fence.fd_count(), 1);
        assert!(check_fd_count(&with_fence, 1).is_ok());

        let offer = Message::decode_json(
            r#"{"protocol":"lunet-hexp-swapchain-v1","proto_version":1,"type":"pool_offered","pool_generation":1,"fd_count":3,"buffers":[]}"#,
        );
        // fd_count=3 disagrees with empty buffers.
        assert!(offer.is_err());
    }

    #[test]
    fn hello_carries_no_fds() {
        let msg = Message::Hello(Hello {
            client: "x".into(),
            surface_kind: SurfaceKind::X11,
            wanted_caps: vec![],
        });
        assert_eq!(msg.fd_count(), 0);
        assert!(check_fd_count(&msg, 0).is_ok());
        assert!(check_fd_count(&msg, 1).is_err());
    }
}
