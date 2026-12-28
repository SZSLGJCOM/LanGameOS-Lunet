const PAIRING_MAGIC: [u8; 4] = *b"SPP1";
const PAIRING_HEADER_BYTES: usize = 10;

pub const PAIRING_MAX_PAYLOAD_BYTES: usize = 64 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum PairingOperation {
    ActiveSession = 1,
    Exchange = 2,
    Confirm = 3,
    /// Read the current encoder mode after paired-identity authorization.
    /// This does not negotiate a mode or grant media access.
    CurrentVideoMode = 4,
}

impl TryFrom<u8> for PairingOperation {
    type Error = PairingFrameError;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        match value {
            1 => Ok(Self::ActiveSession),
            2 => Ok(Self::Exchange),
            3 => Ok(Self::Confirm),
            4 => Ok(Self::CurrentVideoMode),
            _ => Err(PairingFrameError::UnknownOperation),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum PairingResponseStatus {
    Ok = 0,
    Rejected = 1,
    Busy = 2,
}

impl TryFrom<u8> for PairingResponseStatus {
    type Error = PairingFrameError;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        match value {
            0 => Ok(Self::Ok),
            1 => Ok(Self::Rejected),
            2 => Ok(Self::Busy),
            _ => Err(PairingFrameError::UnknownStatus),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PairingFrame {
    pub operation: PairingOperation,
    pub status: PairingResponseStatus,
    pub payload: Vec<u8>,
}

impl PairingFrame {
    pub fn request(
        operation: PairingOperation,
        payload: Vec<u8>,
    ) -> Result<Self, PairingFrameError> {
        Self::new(operation, PairingResponseStatus::Ok, payload)
    }

    pub fn response(
        operation: PairingOperation,
        status: PairingResponseStatus,
        payload: Vec<u8>,
    ) -> Result<Self, PairingFrameError> {
        Self::new(operation, status, payload)
    }

    fn new(
        operation: PairingOperation,
        status: PairingResponseStatus,
        payload: Vec<u8>,
    ) -> Result<Self, PairingFrameError> {
        if payload.len() > PAIRING_MAX_PAYLOAD_BYTES {
            return Err(PairingFrameError::PayloadTooLarge);
        }
        Ok(Self {
            operation,
            status,
            payload,
        })
    }

    pub fn encode(&self) -> Result<Vec<u8>, PairingFrameError> {
        if self.payload.len() > PAIRING_MAX_PAYLOAD_BYTES {
            return Err(PairingFrameError::PayloadTooLarge);
        }
        let payload_len =
            u32::try_from(self.payload.len()).map_err(|_| PairingFrameError::PayloadTooLarge)?;
        let mut bytes = Vec::with_capacity(PAIRING_HEADER_BYTES + self.payload.len());
        bytes.extend_from_slice(&PAIRING_MAGIC);
        bytes.push(self.operation as u8);
        bytes.push(self.status as u8);
        bytes.extend_from_slice(&payload_len.to_be_bytes());
        bytes.extend_from_slice(&self.payload);
        Ok(bytes)
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, PairingFrameError> {
        if bytes.len() < PAIRING_HEADER_BYTES {
            return Err(PairingFrameError::Truncated);
        }
        if bytes[..4] != PAIRING_MAGIC {
            return Err(PairingFrameError::InvalidMagic);
        }
        let operation = PairingOperation::try_from(bytes[4])?;
        let status = PairingResponseStatus::try_from(bytes[5])?;
        let payload_len = u32::from_be_bytes(
            bytes[6..10]
                .try_into()
                .map_err(|_| PairingFrameError::Truncated)?,
        ) as usize;
        if payload_len > PAIRING_MAX_PAYLOAD_BYTES {
            return Err(PairingFrameError::PayloadTooLarge);
        }
        if bytes.len() != PAIRING_HEADER_BYTES + payload_len {
            return Err(PairingFrameError::InvalidLength);
        }
        Ok(Self {
            operation,
            status,
            payload: bytes[PAIRING_HEADER_BYTES..].to_vec(),
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PairingFrameError {
    Truncated,
    InvalidMagic,
    InvalidLength,
    PayloadTooLarge,
    UnknownOperation,
    UnknownStatus,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pairing_frame_round_trips() {
        let frame = PairingFrame::request(PairingOperation::Exchange, vec![1, 2, 3])
            .expect("request frame");
        assert_eq!(
            PairingFrame::decode(&frame.encode().expect("encode")),
            Ok(frame)
        );
    }

    #[test]
    fn current_video_mode_has_a_distinct_bounded_wire_operation() {
        let frame = PairingFrame::request(PairingOperation::CurrentVideoMode, Vec::new()).unwrap();
        let encoded = frame.encode().unwrap();
        assert_eq!(encoded.len(), PAIRING_HEADER_BYTES);
        assert_eq!(encoded[4], 4);
        assert_eq!(PairingFrame::decode(&encoded), Ok(frame));
        let mut unknown = encoded;
        unknown[4] = 5;
        assert_eq!(
            PairingFrame::decode(&unknown),
            Err(PairingFrameError::UnknownOperation)
        );
        assert_eq!(
            PairingFrame::request(
                PairingOperation::CurrentVideoMode,
                vec![0; PAIRING_MAX_PAYLOAD_BYTES + 1]
            ),
            Err(PairingFrameError::PayloadTooLarge)
        );
    }

    #[test]
    fn pairing_frame_rejects_oversized_and_trailing_payloads() {
        assert_eq!(
            PairingFrame::request(
                PairingOperation::Confirm,
                vec![0; PAIRING_MAX_PAYLOAD_BYTES + 1]
            ),
            Err(PairingFrameError::PayloadTooLarge)
        );
        let mut encoded = PairingFrame::request(PairingOperation::ActiveSession, Vec::new())
            .expect("request")
            .encode()
            .expect("encode");
        encoded.push(0);
        assert_eq!(
            PairingFrame::decode(&encoded),
            Err(PairingFrameError::InvalidLength)
        );
    }
}
