use super::{decode_xim_commit, encode_xim_commit};
use xim_parser::Request;

use crate::ximecho_feedback::UNICODE_FIXTURE as FIXTURE;

#[test]
fn commit_wire_roundtrip_is_xim_request_commit() {
    let record = encode_xim_commit(1, 2, FIXTURE);
    assert!(
        record.wire.len() >= FIXTURE.len(),
        "wire must carry the UTF-8 payload"
    );
    let decoded = xim_parser::read::<Request>(&record.wire).expect("XIM request");
    assert!(
        matches!(
            decoded,
            Request::Commit {
                input_method_id: 1,
                input_context_id: 2,
                ..
            }
        ),
        "decoded opcode must be XIM_COMMIT, got {decoded:?}"
    );
    let (im, ic, text) = decode_xim_commit(&record.wire).expect("chars commit");
    assert_eq!((im, ic, text.as_str()), (1, 2, FIXTURE));
}

#[test]
fn fixture_exceeds_sixteen_unique_han_and_keeps_repeats_and_emoji() {
    let unique_han = FIXTURE
        .chars()
        .filter(|ch| ('\u{4e00}'..='\u{9fff}').contains(ch))
        .collect::<std::collections::BTreeSet<_>>();
    assert!(
        unique_han.len() > 16,
        "fixture must exceed the 16-slot prototype, got {}",
        unique_han.len()
    );
    assert_eq!(FIXTURE.chars().filter(|ch| *ch == '\u{4e2d}').count(), 3);
    assert!(FIXTURE.contains('\u{1f600}'));
    let record = encode_xim_commit(3, 4, FIXTURE);
    let (_, _, text) = decode_xim_commit(&record.wire).expect("utf8");
    assert_eq!(text, FIXTURE);
    assert_eq!(record.scalars, FIXTURE.chars().count());
}

#[test]
fn keysym_only_commit_is_rejected_as_not_utf8_chars() {
    let request = xim_parser::Request::Commit {
        input_method_id: 1,
        input_context_id: 1,
        data: xim_parser::CommitData::Keysym {
            keysym: 0x20,
            syncronous: false,
        },
    };
    let wire = xim_parser::write_to_vec(&request);
    assert_eq!(
        decode_xim_commit(&wire),
        Err(super::DecodeError::NotUtf8Chars)
    );
}
