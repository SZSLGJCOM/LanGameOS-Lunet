use crate::{TelemetryDatagram, TransportError};
use serde::{Deserialize, Serialize};

/// An input session generation belongs to the authenticated host connection, independently
/// of the continuing video/audio sessions. Queued input from older grants cannot be replayed.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SofaInputPermissionSnapshot {
    pub generation: u64,
    pub allow_gamepad: bool,
    /// Aggregate used to enable the capture surface; each event uses its own grant.
    pub allow_keyboard_mouse: bool,
    pub allow_keyboard: bool,
    pub allow_mouse: bool,
    pub allow_clipboard: bool,
}

impl SofaInputPermissionSnapshot {
    pub const PENDING: Self = Self {
        generation: 0,
        allow_gamepad: false,
        allow_keyboard_mouse: false,
        allow_keyboard: false,
        allow_mouse: false,
        allow_clipboard: false,
    };

    pub fn validate(self) -> Result<Self, TransportError> {
        if self.generation == 0
            || self.allow_keyboard_mouse != (self.allow_keyboard || self.allow_mouse)
        {
            return Err(TransportError::Protocol);
        }
        Ok(self)
    }
}

pub fn encode_input_permissions(
    snapshot: SofaInputPermissionSnapshot,
) -> Result<TelemetryDatagram, TransportError> {
    snapshot.validate()?;
    let mut payload = vec![0; 16];
    payload[..4].copy_from_slice(b"SLIP");
    payload[4] = 2;
    payload[5] = u8::from(snapshot.allow_gamepad)
        | (u8::from(snapshot.allow_mouse) << 1)
        | (u8::from(snapshot.allow_keyboard) << 2)
        | (u8::from(snapshot.allow_clipboard) << 3);
    payload[8..].copy_from_slice(&snapshot.generation.to_le_bytes());
    Ok(TelemetryDatagram {
        session_id: 1,
        sequence: snapshot.generation,
        payload,
    })
}

pub fn decode_input_permissions(
    datagram: &TelemetryDatagram,
) -> Result<Option<SofaInputPermissionSnapshot>, TransportError> {
    let bytes = &datagram.payload;
    if bytes.get(..4) != Some(b"SLIP".as_slice()) {
        return Ok(None);
    }
    if bytes.len() != 16
        || bytes[4] != 2
        || bytes[5] & !15 != 0
        || bytes[6..8] != [0, 0]
        || datagram.session_id != 1
    {
        return Err(TransportError::Protocol);
    }
    let generation = u64::from_le_bytes(
        bytes[8..16]
            .try_into()
            .map_err(|_| TransportError::Protocol)?,
    );
    if datagram.sequence != generation {
        return Err(TransportError::Protocol);
    }
    Ok(Some(
        SofaInputPermissionSnapshot {
            generation,
            allow_gamepad: bytes[5] & 1 != 0,
            allow_keyboard_mouse: bytes[5] & 6 != 0,
            allow_keyboard: bytes[5] & 4 != 0,
            allow_mouse: bytes[5] & 2 != 0,
            allow_clipboard: bytes[5] & 8 != 0,
        }
        .validate()?,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn permission_wire_roundtrip_and_generation_binding() {
        let snapshot = SofaInputPermissionSnapshot {
            generation: 9,
            allow_gamepad: true,
            allow_keyboard_mouse: false,
            allow_keyboard: false,
            allow_mouse: false,
            allow_clipboard: false,
        };
        let mut wire = encode_input_permissions(snapshot).unwrap();
        assert_eq!(decode_input_permissions(&wire).unwrap(), Some(snapshot));
        wire.sequence = 8;
        assert!(decode_input_permissions(&wire).is_err());
        assert!(encode_input_permissions(SofaInputPermissionSnapshot::PENDING).is_err());
    }
}
