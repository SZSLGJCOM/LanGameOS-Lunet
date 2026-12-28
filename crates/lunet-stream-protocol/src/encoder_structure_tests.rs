use super::*;

fn request(period: Option<u16>, slices: u8) -> SofaEncoderStructureRequest {
    SofaEncoderStructureRequest {
        version: SOFA_ENCODER_STRUCTURE_VERSION,
        intra_refresh_period_frames: period,
        slices_per_frame: slices,
    }
}

#[test]
fn default_request_matches_todays_preset() {
    let default = SofaEncoderStructureRequest::default();
    assert_eq!(default, request(None, 1));
    assert_eq!(default.validate(), Ok(default));
}

#[test]
fn wire_form_is_camel_case_and_rejects_unknown_fields() {
    let json = serde_json::to_string(&request(Some(60), 2)).unwrap();
    assert_eq!(
        json,
        r#"{"version":1,"intraRefreshPeriodFrames":60,"slicesPerFrame":2}"#
    );
    let unknown = r#"{"version":1,"intraRefreshPeriodFrames":null,"slicesPerFrame":1,"x":0}"#;
    assert!(serde_json::from_str::<SofaEncoderStructureRequest>(unknown).is_err());
}

#[test]
fn foreign_versions_and_out_of_range_values_are_rejected() {
    let mut future = request(None, 1);
    future.version = SOFA_ENCODER_STRUCTURE_VERSION + 1;
    assert!(future.validate().is_err());
    for slices in [0, MAX_SOFA_SLICES_PER_FRAME + 1] {
        assert!(request(None, slices).validate().is_err());
    }
    for period in [0, 14, 601] {
        assert!(request(Some(period), 1).validate().is_err());
    }
    assert!(request(Some(15), MAX_SOFA_SLICES_PER_FRAME).validate().is_ok());
    assert!(request(Some(600), 1).validate().is_ok());
}

#[test]
fn shared_encoder_enables_intra_refresh_only_when_every_receiver_asks() {
    let merged = merge_encoder_structure_requests(&[request(Some(120), 1), request(Some(60), 3)]);
    assert_eq!(merged, Ok(request(Some(60), 3)));
    let mixed = merge_encoder_structure_requests(&[request(Some(60), 1), request(None, 2)]);
    assert_eq!(mixed, Ok(request(None, 2)));
}

#[test]
fn empty_or_invalid_receiver_sets_fall_back_or_fail_explicitly() {
    assert_eq!(
        merge_encoder_structure_requests(&[]),
        Ok(SofaEncoderStructureRequest::default())
    );
    assert!(merge_encoder_structure_requests(&[request(None, 1), request(None, 0)]).is_err());
}
