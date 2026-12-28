use lunet_stream_protocol::SofaChannel;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaFrameLossReason {
    Superseded,
    Expired,
}

impl MediaFrameLossReason {
    pub fn label(self) -> &'static str {
        match self {
            Self::Superseded => "superseded",
            Self::Expired => "expired",
        }
    }
}

/// The local receiver boundary that retired a frame. This does not identify where a
/// datagram was lost on the network, and must not change reference recovery policy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaFrameLossOrigin {
    UnreadPacketQueue,
    ReassemblyFrontier,
    ReassemblyCapacity,
    FragmentDeadline,
}

impl MediaFrameLossOrigin {
    pub fn label(self) -> &'static str {
        match self {
            Self::UnreadPacketQueue => "unread_packet_queue",
            Self::ReassemblyFrontier => "reassembly_frontier",
            Self::ReassemblyCapacity => "reassembly_capacity",
            Self::FragmentDeadline => "fragment_deadline",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MediaFrameLoss {
    pub channel: SofaChannel,
    /// Carries the authenticated transport key-frame projection for video losses. Audio losses
    /// use `None`. Recovery feedback can therefore bypass the normal batching window when a
    /// reference frame is lost without guessing from sequence numbers or decoder state.
    pub key_frame: Option<bool>,
    pub session_id: u64,
    pub sequence: u64,
    pub frame_id: u32,
    pub fragment_count: usize,
    pub received_fragments: usize,
    pub fec_fragments: usize,
    pub recovered_fragments: usize,
    pub largest_missing_burst: usize,
    pub reason: MediaFrameLossReason,
    pub origin: MediaFrameLossOrigin,
}
