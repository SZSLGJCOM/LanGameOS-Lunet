use langameos_codec::{native, CodecError};

#[derive(
    Debug,
    PartialEq,
    langameos_codec::__wincode::SchemaWrite,
    langameos_codec::__wincode::SchemaRead,
)]
#[wincode(crate = "langameos_codec::__wincode")]
struct ConsumerMessage {
    id: u32,
    kind: ConsumerMessageKind,
}

#[derive(
    Debug,
    PartialEq,
    langameos_codec::__wincode::SchemaWrite,
    langameos_codec::__wincode::SchemaRead,
)]
#[wincode(crate = "langameos_codec::__wincode", tag_encoding = "u8")]
enum ConsumerMessageKind {
    #[wincode(tag = 0x21)]
    Request,
    #[wincode(tag = 0x42)]
    Response,
}

#[test]
fn external_consumer_derives_and_round_trips_without_direct_wincode_usage() {
    const FRAME_LIMIT_BYTES: usize = 2 * 1024;
    let message = ConsumerMessage {
        id: 7,
        kind: ConsumerMessageKind::Response,
    };

    let encoded = native::encode_bounded::<FRAME_LIMIT_BYTES, _>(&message, FRAME_LIMIT_BYTES)
        .expect("external consumer should encode");
    assert_eq!(encoded, [7, 0, 0, 0, 0x42]);

    let decoded = native::decode_exact_bounded::<FRAME_LIMIT_BYTES, ConsumerMessage>(
        &encoded,
        FRAME_LIMIT_BYTES,
    )
    .expect("external consumer should decode");
    assert_eq!(decoded, message);
}

#[test]
fn external_consumer_receives_typed_preallocation_errors() {
    assert!(matches!(
        native::encode_bounded::<0, _>(&ConsumerMessageKind::Request, 64),
        Err(CodecError::InvalidPreallocationLimit {
            requested: 0,
            max: 64
        })
    ));
}
