use lunet_stream_protocol::{SofaChannel, SofaDatagramHeader, SofaProtocolError};

#[test]
fn encodes_and_decodes_fixed_sofalink_datagram_header() {
    let header = SofaDatagramHeader {
        version: 1,
        channel: SofaChannel::Video,
        flags: 0b1010,
        session_id: 42,
        sequence: 99,
        send_time_us: 1_700_000,
        frame_id: 7,
        fragment_index: 2,
        fragment_count: 4,
    };

    let encoded = header.encode();
    let decoded = SofaDatagramHeader::decode(&encoded).expect("header should decode");

    assert_eq!(encoded.len(), SofaDatagramHeader::ENCODED_LEN);
    assert_eq!(decoded, header);
}

#[test]
fn rejects_malformed_datagram_headers() {
    let short = vec![0; SofaDatagramHeader::ENCODED_LEN - 1];
    assert_eq!(
        SofaDatagramHeader::decode(&short),
        Err(SofaProtocolError::HeaderTooShort {
            expected: SofaDatagramHeader::ENCODED_LEN,
            actual: short.len()
        })
    );

    let mut unknown_channel = vec![0; SofaDatagramHeader::ENCODED_LEN];
    unknown_channel[0] = 1;
    unknown_channel[1] = 99;

    assert_eq!(
        SofaDatagramHeader::decode(&unknown_channel),
        Err(SofaProtocolError::UnknownChannel(99))
    );
}
