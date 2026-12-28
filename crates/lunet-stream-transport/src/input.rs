//! Datagram types for input events and receiver telemetry.

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InputDatagram {
    pub session_id: u64,
    pub sequence: u64,
    pub payload: Vec<u8>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputDeliveryMode {
    ReliableOrderedStream,
    UnreliableSequencedDatagram,
}

impl InputDeliveryMode {
    pub const fn transport_protocol(self) -> &'static str {
        match self {
            Self::ReliableOrderedStream => "SofaLink QUIC Reliable Stream",
            Self::UnreliableSequencedDatagram => "SofaLink QUIC Sequenced Datagram",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TelemetryDatagram {
    pub session_id: u64,
    pub sequence: u64,
    pub payload: Vec<u8>,
}
