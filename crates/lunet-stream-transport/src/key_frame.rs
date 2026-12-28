//! Wire format for decoder requests to start a new key frame.

use crate::TransportError;

const MEDIA_KEY_FRAME_REQUEST_NAMESPACE: &[u8] = b"sofalink.media.keyframe";
const MEDIA_KEY_FRAME_REQUEST_VERSION: u8 = 2;

/// A coalesced decoder-reference refresh signal, not an encoder-reset command.
///
/// The receiver can name a retained decoded reference for bounded H.264/H.265 repair.
/// Without that proof the current encoder generation must produce a key frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MediaKeyFrameRequest {
    pub video_session_id: u64,
    /// Present only when the receiver retains this decoded reference. None requires IDR.
    pub reference_frame_id: Option<u32>,
}

pub fn encode_media_key_frame_request(
    request: MediaKeyFrameRequest,
) -> Result<Vec<u8>, TransportError> {
    if request.video_session_id == 0 || request.reference_frame_id == Some(0) {
        return Err(TransportError::Protocol);
    }
    let mut payload = Vec::with_capacity(MEDIA_KEY_FRAME_REQUEST_NAMESPACE.len() + 1 + 8 + 4);
    payload.extend_from_slice(MEDIA_KEY_FRAME_REQUEST_NAMESPACE);
    payload.push(MEDIA_KEY_FRAME_REQUEST_VERSION);
    payload.extend_from_slice(&request.video_session_id.to_le_bytes());
    payload.extend_from_slice(&request.reference_frame_id.unwrap_or(0).to_le_bytes());
    Ok(payload)
}

pub fn decode_media_key_frame_request(
    payload: &[u8],
) -> Result<Option<MediaKeyFrameRequest>, TransportError> {
    if !payload.starts_with(MEDIA_KEY_FRAME_REQUEST_NAMESPACE) {
        return Ok(None);
    }
    let expected_len = MEDIA_KEY_FRAME_REQUEST_NAMESPACE.len() + 1 + 8 + 4;
    if payload.len() != expected_len
        || payload[MEDIA_KEY_FRAME_REQUEST_NAMESPACE.len()] != MEDIA_KEY_FRAME_REQUEST_VERSION
    {
        return Err(TransportError::Protocol);
    }
    let video_session_id = u64::from_le_bytes(
        payload[MEDIA_KEY_FRAME_REQUEST_NAMESPACE.len() + 1
            ..MEDIA_KEY_FRAME_REQUEST_NAMESPACE.len() + 9]
            .try_into()
            .map_err(|_| TransportError::Protocol)?,
    );
    if video_session_id == 0 {
        return Err(TransportError::Protocol);
    }
    let reference = u32::from_le_bytes(
        payload[expected_len - 4..]
            .try_into()
            .map_err(|_| TransportError::Protocol)?,
    );
    Ok(Some(MediaKeyFrameRequest {
        video_session_id,
        reference_frame_id: std::num::NonZeroU32::new(reference).map(std::num::NonZeroU32::get),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_frame_request_wire_is_versioned_exact_and_nonzero() {
        let expected = MediaKeyFrameRequest {
            video_session_id: 42,
            reference_frame_id: None,
        };
        let encoded = encode_media_key_frame_request(expected).unwrap();
        assert_eq!(
            decode_media_key_frame_request(&encoded).unwrap(),
            Some(expected)
        );
        assert_eq!(decode_media_key_frame_request(b"unrelated").unwrap(), None);

        let mut wrong_version = encoded.clone();
        wrong_version[MEDIA_KEY_FRAME_REQUEST_NAMESPACE.len()] = 1;
        assert_eq!(
            decode_media_key_frame_request(&wrong_version).unwrap_err(),
            TransportError::Protocol
        );
        assert_eq!(
            encode_media_key_frame_request(MediaKeyFrameRequest {
                video_session_id: 0,
                reference_frame_id: None,
            })
            .unwrap_err(),
            TransportError::Protocol
        );
    }
}
