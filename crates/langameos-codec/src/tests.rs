use crate::{native, serde_bridge, ArtifactFormat, CodecError};

#[derive(
    Debug, PartialEq, serde::Serialize, serde::Deserialize, crate::SchemaWrite, crate::SchemaRead,
)]
#[wincode(crate = "crate::__wincode")]
struct Fixture {
    id: u32,
    bytes: Vec<u8>,
}

const FORMAT: ArtifactFormat = ArtifactFormat::new(*b"LGCTEST1", 7, 64);
const TEST_PREALLOCATION_LIMIT_BYTES: usize = 64;

fn fixture() -> Fixture {
    Fixture {
        id: 7,
        bytes: vec![1, 2, 3],
    }
}

fn serde_payload_fixture() -> Vec<u8> {
    vec![7, 0, 0, 0, 3, 0, 0, 0, 0, 0, 0, 0, 1, 2, 3]
}

fn envelope_fixture() -> Vec<u8> {
    let mut bytes = vec![
        b'L', b'G', b'C', b'T', b'E', b'S', b'T', b'1', 1, 0, 1, 0, 7, 0, 0, 0, 15, 0, 0, 0, 0, 0,
        0, 0, 0xb2, 0x6a, 0xd8, 0x87, 0x48, 0x53, 0x72, 0x52, 0x5f, 0xcc, 0xde, 0x7b, 0x90, 0xb2,
        0x34, 0x30, 0x39, 0xfc, 0xa0, 0xaf, 0xcb, 0x84, 0xb6, 0x38, 0x06, 0xe6, 0x73, 0x75, 0x57,
        0x24, 0x1a, 0xab,
    ];
    bytes.extend_from_slice(&serde_payload_fixture());
    bytes
}

#[test]
fn serde_bridge_round_trip_is_deterministic() {
    let encoded =
        serde_bridge::encode_bounded::<TEST_PREALLOCATION_LIMIT_BYTES, _>(&fixture(), 64).unwrap();

    assert_eq!(encoded, serde_payload_fixture());
    assert_eq!(
        serde_bridge::encoded_size_bounded::<TEST_PREALLOCATION_LIMIT_BYTES, _>(&fixture(), 64)
            .unwrap(),
        15
    );
    assert_eq!(
        serde_bridge::decode_exact_bounded::<TEST_PREALLOCATION_LIMIT_BYTES, Fixture>(&encoded, 64)
            .unwrap(),
        fixture()
    );
}

#[test]
fn native_round_trip_is_deterministic() {
    let encoded =
        native::encode_bounded::<TEST_PREALLOCATION_LIMIT_BYTES, _>(&fixture(), 64).unwrap();

    assert_eq!(encoded, serde_payload_fixture());
    assert_eq!(
        native::encoded_size_bounded::<TEST_PREALLOCATION_LIMIT_BYTES, _>(&fixture(), 64).unwrap(),
        15
    );
    assert_eq!(
        native::decode_exact_bounded::<TEST_PREALLOCATION_LIMIT_BYTES, Fixture>(&encoded, 64)
            .unwrap(),
        fixture()
    );
}

#[test]
fn bounded_codecs_reject_empty_and_oversized_input() {
    assert!(matches!(
        serde_bridge::decode_exact_bounded::<TEST_PREALLOCATION_LIMIT_BYTES, Fixture>(&[], 64),
        Err(CodecError::EmptyInput)
    ));
    assert!(matches!(
        native::decode_exact_bounded::<TEST_PREALLOCATION_LIMIT_BYTES, Fixture>(&[], 64),
        Err(CodecError::EmptyInput)
    ));
    assert!(matches!(
        serde_bridge::decode_exact_bounded::<14, Fixture>(&serde_payload_fixture(), 14),
        Err(CodecError::InputLimitExceeded {
            actual: 15,
            max: 14
        })
    ));
    assert!(matches!(
        native::decode_exact_bounded::<14, Fixture>(&serde_payload_fixture(), 14),
        Err(CodecError::InputLimitExceeded {
            actual: 15,
            max: 14
        })
    ));
}

#[test]
fn bounded_codecs_reject_oversized_output() {
    assert!(matches!(
        serde_bridge::encode_bounded::<14, _>(&fixture(), 14),
        Err(CodecError::OutputLimitExceeded {
            actual: 15,
            max: 14
        })
    ));
    assert!(matches!(
        native::encoded_size_bounded::<14, _>(&fixture(), 14),
        Err(CodecError::OutputLimitExceeded {
            actual: 15,
            max: 14
        })
    ));
    assert!(matches!(
        native::encode_bounded::<14, _>(&fixture(), 14),
        Err(CodecError::OutputLimitExceeded {
            actual: 15,
            max: 14
        })
    ));
}

#[test]
fn bounded_codecs_reject_truncated_and_trailing_input() {
    let mut truncated = serde_payload_fixture();
    truncated.pop();
    assert!(matches!(
        serde_bridge::decode_exact_bounded::<TEST_PREALLOCATION_LIMIT_BYTES, Fixture>(
            &truncated, 64
        ),
        Err(CodecError::Decode(_))
    ));
    assert!(matches!(
        native::decode_exact_bounded::<TEST_PREALLOCATION_LIMIT_BYTES, Fixture>(&truncated, 64),
        Err(CodecError::Decode(_))
    ));

    let mut trailing = serde_payload_fixture();
    trailing.push(0);
    assert!(matches!(
        serde_bridge::decode_exact_bounded::<TEST_PREALLOCATION_LIMIT_BYTES, Fixture>(
            &trailing, 64
        ),
        Err(CodecError::TrailingBytes { remaining: 1 })
    ));
    assert!(matches!(
        native::decode_exact_bounded::<TEST_PREALLOCATION_LIMIT_BYTES, Fixture>(&trailing, 64),
        Err(CodecError::TrailingBytes { remaining: 1 })
    ));
}

#[test]
fn bounded_codecs_reject_zero_byte_output() {
    assert!(matches!(
        serde_bridge::encoded_size_bounded::<TEST_PREALLOCATION_LIMIT_BYTES, _>(&(), 64),
        Err(CodecError::EmptyOutput)
    ));
    assert!(matches!(
        serde_bridge::encode_bounded::<TEST_PREALLOCATION_LIMIT_BYTES, _>(&(), 64),
        Err(CodecError::EmptyOutput)
    ));
    assert!(matches!(
        native::encoded_size_bounded::<TEST_PREALLOCATION_LIMIT_BYTES, _>(&(), 64),
        Err(CodecError::EmptyOutput)
    ));
    assert!(matches!(
        native::encode_bounded::<TEST_PREALLOCATION_LIMIT_BYTES, _>(&(), 64),
        Err(CodecError::EmptyOutput)
    ));
    assert!(matches!(
        FORMAT.encode_serde::<TEST_PREALLOCATION_LIMIT_BYTES, _>(&()),
        Err(CodecError::EmptyOutput)
    ));
    assert!(matches!(
        FORMAT.encode_native::<TEST_PREALLOCATION_LIMIT_BYTES, _>(&()),
        Err(CodecError::EmptyOutput)
    ));
}

#[test]
fn bounded_codecs_reject_invalid_preallocation_limits_before_codec_work() {
    assert!(matches!(
        serde_bridge::encoded_size_bounded::<0, _>(&fixture(), 64),
        Err(CodecError::InvalidPreallocationLimit {
            requested: 0,
            max: 64
        })
    ));
    assert!(matches!(
        serde_bridge::encode_bounded::<0, _>(&(), 64),
        Err(CodecError::InvalidPreallocationLimit {
            requested: 0,
            max: 64
        })
    ));
    assert!(matches!(
        native::encoded_size_bounded::<0, _>(&fixture(), 64),
        Err(CodecError::InvalidPreallocationLimit {
            requested: 0,
            max: 64
        })
    ));
    assert!(matches!(
        serde_bridge::decode_exact_bounded::<65, Fixture>(&[0xff], 64),
        Err(CodecError::InvalidPreallocationLimit {
            requested: 65,
            max: 64
        })
    ));
    assert!(matches!(
        native::encode_bounded::<0, _>(&(), 64),
        Err(CodecError::InvalidPreallocationLimit {
            requested: 0,
            max: 64
        })
    ));
    assert!(matches!(
        native::decode_exact_bounded::<65, Fixture>(&[0xff], 64),
        Err(CodecError::InvalidPreallocationLimit {
            requested: 65,
            max: 64
        })
    ));
    assert!(matches!(
        FORMAT.encode_native::<65, _>(&fixture()),
        Err(CodecError::InvalidPreallocationLimit {
            requested: 65,
            max: 64
        })
    ));
    assert!(matches!(
        FORMAT.decode_native::<65, Fixture>(&envelope_fixture()),
        Err(CodecError::InvalidPreallocationLimit {
            requested: 65,
            max: 64
        })
    ));
    assert!(matches!(
        FORMAT.encode_serde::<65, _>(&fixture()),
        Err(CodecError::InvalidPreallocationLimit {
            requested: 65,
            max: 64
        })
    ));
    assert!(matches!(
        FORMAT.decode_serde::<65, Fixture>(&envelope_fixture()),
        Err(CodecError::InvalidPreallocationLimit {
            requested: 65,
            max: 64
        })
    ));
}

#[test]
fn native_two_kibibyte_preallocation_cap_round_trips() {
    const FRAME_LIMIT_BYTES: usize = 2 * 1024;

    let encoded =
        native::encode_bounded::<FRAME_LIMIT_BYTES, _>(&fixture(), FRAME_LIMIT_BYTES).unwrap();
    let decoded =
        native::decode_exact_bounded::<FRAME_LIMIT_BYTES, Fixture>(&encoded, FRAME_LIMIT_BYTES)
            .unwrap();

    assert_eq!(decoded, fixture());
}

#[test]
fn envelope_encoding_matches_the_fixed_width_fixture() {
    let encoded = FORMAT
        .encode_serde::<TEST_PREALLOCATION_LIMIT_BYTES, _>(&fixture())
        .unwrap();

    assert_eq!(encoded, envelope_fixture());
    assert_eq!(
        FORMAT
            .decode_serde::<TEST_PREALLOCATION_LIMIT_BYTES, Fixture>(&encoded)
            .unwrap(),
        fixture()
    );
}

#[test]
fn native_envelope_round_trip_is_deterministic() {
    let first = FORMAT
        .encode_native::<TEST_PREALLOCATION_LIMIT_BYTES, _>(&fixture())
        .unwrap();
    let second = FORMAT
        .encode_native::<TEST_PREALLOCATION_LIMIT_BYTES, _>(&fixture())
        .unwrap();

    assert_eq!(first, second);
    assert_eq!(
        FORMAT
            .decode_native::<TEST_PREALLOCATION_LIMIT_BYTES, Fixture>(&first)
            .unwrap(),
        fixture()
    );
}

#[test]
fn envelope_rejects_empty_and_truncated_header() {
    assert!(matches!(
        FORMAT.decode_serde::<TEST_PREALLOCATION_LIMIT_BYTES, Fixture>(&[]),
        Err(CodecError::EmptyInput)
    ));
    assert!(matches!(
        FORMAT.decode_serde::<TEST_PREALLOCATION_LIMIT_BYTES, Fixture>(&[0; 55]),
        Err(CodecError::TruncatedHeader {
            actual: 55,
            expected: 56
        })
    ));
}

#[test]
fn envelope_rejects_unknown_magic_version_codec_and_schema() {
    let mut wrong_magic = envelope_fixture();
    wrong_magic[0] ^= 1;
    assert!(matches!(
        FORMAT.decode_serde::<TEST_PREALLOCATION_LIMIT_BYTES, Fixture>(&wrong_magic),
        Err(CodecError::MagicMismatch { .. })
    ));

    let mut wrong_version = envelope_fixture();
    wrong_version[8..10].copy_from_slice(&2u16.to_le_bytes());
    assert!(matches!(
        FORMAT.decode_serde::<TEST_PREALLOCATION_LIMIT_BYTES, Fixture>(&wrong_version),
        Err(CodecError::UnsupportedEnvelopeVersion { actual: 2 })
    ));

    let mut wrong_codec = envelope_fixture();
    wrong_codec[10..12].copy_from_slice(&2u16.to_le_bytes());
    assert!(matches!(
        FORMAT.decode_serde::<TEST_PREALLOCATION_LIMIT_BYTES, Fixture>(&wrong_codec),
        Err(CodecError::UnsupportedCodec { actual: 2 })
    ));

    let mut wrong_schema = envelope_fixture();
    wrong_schema[12..16].copy_from_slice(&8u32.to_le_bytes());
    assert!(matches!(
        FORMAT.decode_serde::<TEST_PREALLOCATION_LIMIT_BYTES, Fixture>(&wrong_schema),
        Err(CodecError::SchemaVersionMismatch {
            expected: 7,
            actual: 8
        })
    ));
}

#[test]
fn envelope_rejects_forged_overflowing_and_oversized_lengths() {
    let mut forged = envelope_fixture();
    forged[16..24].copy_from_slice(&14u64.to_le_bytes());
    assert!(matches!(
        FORMAT.decode_serde::<TEST_PREALLOCATION_LIMIT_BYTES, Fixture>(&forged),
        Err(CodecError::PayloadLengthMismatch {
            declared: 14,
            actual: 15
        })
    ));

    let mut overflowing = envelope_fixture();
    overflowing[16..24].copy_from_slice(&u64::MAX.to_le_bytes());
    assert!(matches!(
        FORMAT.decode_serde::<TEST_PREALLOCATION_LIMIT_BYTES, Fixture>(&overflowing),
        Err(CodecError::LengthOverflow { declared: u64::MAX })
    ));

    let mut over_limit = envelope_fixture();
    over_limit[16..24].copy_from_slice(&65u64.to_le_bytes());
    assert!(matches!(
        FORMAT.decode_serde::<TEST_PREALLOCATION_LIMIT_BYTES, Fixture>(&over_limit),
        Err(CodecError::InputLimitExceeded {
            actual: 65,
            max: 64
        })
    ));

    let oversized = Fixture {
        id: 7,
        bytes: vec![0; 53],
    };
    assert!(matches!(
        FORMAT.encode_serde::<TEST_PREALLOCATION_LIMIT_BYTES, _>(&oversized),
        Err(CodecError::OutputLimitExceeded { .. })
    ));
}

#[test]
fn envelope_rejects_truncated_and_trailing_payload() {
    let mut truncated = envelope_fixture();
    truncated.pop();
    assert!(matches!(
        FORMAT.decode_serde::<TEST_PREALLOCATION_LIMIT_BYTES, Fixture>(&truncated),
        Err(CodecError::PayloadLengthMismatch {
            declared: 15,
            actual: 14
        })
    ));

    let mut trailing = envelope_fixture();
    trailing.push(0);
    assert!(matches!(
        FORMAT.decode_serde::<TEST_PREALLOCATION_LIMIT_BYTES, Fixture>(&trailing),
        Err(CodecError::PayloadLengthMismatch {
            declared: 15,
            actual: 16
        })
    ));
}

#[test]
fn envelope_rejects_payload_integrity_failure() {
    let mut corrupted = envelope_fixture();
    corrupted[56] ^= 1;

    assert!(matches!(
        FORMAT.decode_serde::<TEST_PREALLOCATION_LIMIT_BYTES, Fixture>(&corrupted),
        Err(CodecError::IntegrityMismatch)
    ));
}
