//! Version 1 wire bytes frozen from the pre-negotiation encoder (captured by running the
//! unchanged `direct_wire` of the working tree before capability negotiation was added).
//! A version 1 peer must keep seeing exactly these bytes, and the version 1 decoder must keep
//! rejecting every kind it did not know, which is what an old host or receiver does.
use lunet_stream_protocol::{SofaChannel, SofaVideoCodec};
use lunet_stream_transport::{
    InputDatagram, MediaKeyFrameRequest, SofaInputPermissionSnapshot, SofaLinkMediaRouteClass,
    SofaLinkMediaSubscription, SofaLinkVideoDecodeFormatCapability, TransportError,
    direct_wire::{
        self, ControlMessage, DIRECT_PROTOCOL_V2, DirectCapabilities, DirectHello, FecReceiveReport,
    },
};

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn unhex(text: &str) -> Vec<u8> {
    (0..text.len())
        .step_by(2)
        .map(|index| u8::from_str_radix(&text[index..index + 2], 16).unwrap())
        .collect()
}

fn v1_messages() -> Vec<(ControlMessage, &'static str)> {
    let subscription = SofaLinkMediaSubscription::with_route_class(
        [SofaVideoCodec::H265, SofaVideoCodec::H264],
        SofaLinkMediaRouteClass::LocalLan,
    )
    .with_subscriber_id("activity-1")
    .unwrap()
    .with_decode_formats(SofaLinkVideoDecodeFormatCapability::from_label("tenBit").unwrap())
    .with_download_limit_bps(Some(20_000_000));
    vec![
        (
            ControlMessage::Subscribe(subscription),
            "d2000000017b22766964656f436f64656373223a5b2268323635222c2268323634225d2c22726f757465436c617373223a226c6f63616c4c616e222c22737562736372696265724964223a2261637469766974792d31222c22617574686f72697a6174696f6e546f6b656e223a6e756c6c2c226465636f6465466f726d617473223a2274656e426974222c22646f776e6c6f61644c696d6974427073223a32303030303030302c22766964656f4361706162696c6974696573223a6e756c6c2c227072656665725175616c697479223a66616c73657d",
        ),
        (ControlMessage::SubscribeResult(Ok(())), "020000000200"),
        (
            ControlMessage::SubscribeResult(Err("denied".to_owned())),
            "08000000020164656e696564",
        ),
        (
            ControlMessage::InputPermissions(SofaInputPermissionSnapshot {
                generation: 3,
                allow_gamepad: true,
                allow_keyboard_mouse: true,
                allow_keyboard: true,
                allow_mouse: false,
                allow_clipboard: true,
            }),
            "1100000003534c4950020d00000300000000000000",
        ),
        (
            ControlMessage::ReliableInput(InputDatagram {
                session_id: 7,
                sequence: 9,
                payload: b"key".to_vec(),
            }),
            "1400000004070000000000000009000000000000006b6579",
        ),
        (
            ControlMessage::KeyFrameRequest(MediaKeyFrameRequest {
                video_session_id: 5,
                reference_frame_id: Some(4),
            }),
            "2500000005736f66616c696e6b2e6d656469612e6b65796672616d6502050000000000000004000000",
        ),
    ]
}

#[test]
fn v1_control_bytes_are_unchanged_and_decode_with_both_decoders() {
    for (message, expected) in v1_messages() {
        let encoded = direct_wire::encode_control(&message).unwrap();
        assert_eq!(hex(&encoded), expected, "{message:?}");
        let bytes = unhex(expected);
        assert_eq!(
            direct_wire::decode_control(bytes[4], &bytes[5..]).unwrap(),
            message
        );
        assert_eq!(
            direct_wire::decode_control_v2(bytes[4], &bytes[5..]).unwrap(),
            message,
            "version 2 keeps every version 1 kind"
        );
    }
}

#[test]
fn v1_media_and_input_datagram_bytes_are_unchanged() {
    let header =
        direct_wire::encode_media_header_fields(SofaChannel::Video, Some(true), 2, 3, 4, 10)
            .unwrap();
    assert_eq!(
        hex(&header),
        "4c4e4d3101020200000000000000030000000000000004000000"
    );
    let input = direct_wire::encode_input_datagram(&InputDatagram {
        session_id: 1,
        sequence: 2,
        payload: vec![0xaa],
    });
    assert_eq!(hex(&input), "4901000000000000000200000000000000aa");
}

/// The old decoder answered `Err(Protocol)` for kinds 0, 6, 7, 8, 99 and 255, so an old
/// peer closes the connection on `Capabilities` or `FecReceiveReport`. That is why both are
/// only sent on `lunet-direct/2` sessions, and reports only with the agreed bit.
#[test]
fn v1_decoder_still_rejects_the_version_2_kinds() {
    for kind in [0u8, 6, 7, 8, 9, 10, 99, 255] {
        assert_eq!(
            direct_wire::decode_control(kind, &[]),
            Err(TransportError::Protocol),
            "kind {kind}"
        );
    }
    for message in [
        ControlMessage::Capabilities(DirectHello {
            protocol_version: DIRECT_PROTOCOL_V2,
            capabilities: DirectCapabilities::SUPPORTED,
        }),
        ControlMessage::FecReceiveReport(FecReceiveReport::default()),
    ] {
        let encoded = direct_wire::encode_control(&message).unwrap();
        assert_eq!(
            direct_wire::decode_control(encoded[4], &encoded[5..]),
            Err(TransportError::Protocol)
        );
    }
}
