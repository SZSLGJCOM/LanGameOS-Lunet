//! Splits encoder output into decoder configuration and picture data for MediaCodec.

use lunet_stream_protocol::SofaVideoCodec;

mod av1c;

const START_CODE: [u8; 4] = [0, 0, 0, 1];

#[derive(Debug, Default, PartialEq, Eq)]
pub struct AccessUnit {
    pub key_frame: bool,
    pub decoder_config: Vec<u8>,
    pub payload: Vec<u8>,
}

/// Splits one encoded access unit for `codec` into decoder configuration and picture payload.
pub fn split_access_unit(codec: SofaVideoCodec, stream: Vec<u8>) -> Option<AccessUnit> {
    match codec {
        SofaVideoCodec::H264 | SofaVideoCodec::H265 => split_annex_b(codec, stream),
        SofaVideoCodec::Av1 => split_av1_access_unit(&stream),
        SofaVideoCodec::Pyrowave => (!stream.is_empty()).then_some(AccessUnit {
            payload: stream,
            ..AccessUnit::default()
        }),
    }
}

/// Both Annex B prefixes end in 00 00 01. Ignore leading garbage and padding
/// between NALs, but keep the last NAL's trailing bytes exactly as encoded.
fn nal_units(codec: SofaVideoCodec, stream: &[u8]) -> impl Iterator<Item = (u8, &[u8])> {
    let mut start = None;
    stream
        .windows(3)
        .enumerate()
        .filter_map(|(i, bytes)| (bytes == [0, 0, 1]).then_some(i))
        .chain([stream.len()])
        .filter_map(move |end| {
            let begin = start.replace(end + 3)?;
            let mut nal = &stream[begin..end];
            if end != stream.len() {
                while let Some(trimmed) = nal.strip_suffix(&[0]) {
                    nal = trimmed;
                }
            }
            let header = *nal.first()?;
            let kind = match codec {
                SofaVideoCodec::H264 => header & 0x1f,
                SofaVideoCodec::H265 => (header >> 1) & 0x3f,
                _ => unreachable!("only AVC and HEVC use Annex B"),
            };
            Some((kind, nal))
        })
}

fn is_key_nal(codec: SofaVideoCodec, kind: u8) -> bool {
    // AVC IDR, HEVC IDR_W_RADL / IDR_N_LP / CRA_NUT.
    matches!(
        (codec, kind),
        (SofaVideoCodec::H264, 5) | (SofaVideoCodec::H265, 19..=21)
    )
}

/// True when `stream` carries the minimum sequence parameter set required to open a decoder.
pub fn has_parameter_sets(codec: SofaVideoCodec, stream: &[u8]) -> bool {
    match codec {
        SofaVideoCodec::H264 | SofaVideoCodec::H265 => {
            let mut has_sps = false;
            let mut has_pps = false;
            for (kind, _) in nal_units(codec, stream) {
                match (codec, kind) {
                    (SofaVideoCodec::H264, 7) | (SofaVideoCodec::H265, 33) => has_sps = true,
                    (SofaVideoCodec::H264, 8) | (SofaVideoCodec::H265, 34) => has_pps = true,
                    _ => {}
                }
                if has_sps && has_pps {
                    return true;
                }
            }
            false
        }
        SofaVideoCodec::Av1 => av1_obus(av1c::config_obus(stream)).any(|obu| obu.obu_type == 1),
        SofaVideoCodec::Pyrowave => !stream.is_empty(),
    }
}

/// MediaCodec accepts an AV1CodecConfigurationRecord as CSD, not a bare sequence
/// header OBU. Keep the latter in-band as well so a key frame stays self-contained.
pub fn decoder_configuration(codec: SofaVideoCodec, config: Vec<u8>) -> Result<Vec<u8>, String> {
    if codec != SofaVideoCodec::Av1 || config.is_empty() {
        return Ok(config);
    }
    if config.starts_with(&[0x81]) {
        return (config.len() >= 4)
            .then_some(config)
            .ok_or_else(|| "truncated av1C record".into());
    }
    let sequence = av1_obus(&config)
        .find(|obu| obu.obu_type == 1)
        .ok_or("missing AV1 sequence header")?;
    let header = av1c::record_header(sequence.payload)
        .map_err(|e| format!("invalid AV1 sequence header: {e}"))?;
    let mut record = Vec::with_capacity(4 + sequence.raw.len());
    record.extend_from_slice(&header);
    record.extend_from_slice(sequence.raw);
    Ok(record)
}

/// NAL/OBU type tags in wire order for diagnostic reporting.
pub fn unit_types(codec: SofaVideoCodec, payload: &[u8]) -> Vec<u8> {
    match codec {
        SofaVideoCodec::H264 | SofaVideoCodec::H265 => {
            nal_units(codec, payload).map(|(kind, _)| kind).collect()
        }
        SofaVideoCodec::Av1 => av1_obus(payload).map(|obu| obu.obu_type).collect(),
        SofaVideoCodec::Pyrowave => Vec::new(),
    }
}

/// Checks whether an already-split picture payload contains a random-access key frame.
pub fn payload_has_key_frame(codec: SofaVideoCodec, payload: &[u8]) -> bool {
    match codec {
        SofaVideoCodec::H264 | SofaVideoCodec::H265 => {
            nal_units(codec, payload).any(|(kind, _)| is_key_nal(codec, kind))
        }
        SofaVideoCodec::Av1 => {
            av1_obus(payload).any(|obu| is_av1_key_obu(obu.obu_type, obu.payload))
        }
        SofaVideoCodec::Pyrowave => false,
    }
}

fn split_annex_b(codec: SofaVideoCodec, stream: Vec<u8>) -> Option<AccessUnit> {
    let mut unit = AccessUnit::default();
    let mut reuse_stream = false;
    for (kind, nal) in nal_units(codec, &stream) {
        let target = match (codec, kind) {
            (SofaVideoCodec::H264, 7 | 8) | (SofaVideoCodec::H265, 32..=34) => {
                &mut unit.decoder_config
            }
            (SofaVideoCodec::H264, 9) | (SofaVideoCodec::H265, 35) => continue,
            _ => {
                unit.key_frame |= is_key_nal(codec, kind);
                // A single picture NAL with a four-byte prefix is already ready to send.
                if nal.len() + START_CODE.len() == stream.len() && stream.starts_with(&START_CODE) {
                    reuse_stream = true;
                    break;
                }
                &mut unit.payload
            }
        };
        target.extend_from_slice(&START_CODE);
        target.extend_from_slice(nal);
    }
    if reuse_stream {
        unit.payload = stream;
    }
    (!unit.payload.is_empty()).then_some(unit)
}

#[derive(Debug, Clone, Copy)]
struct Av1Obu<'a> {
    obu_type: u8,
    raw: &'a [u8],
    payload: &'a [u8],
}

fn read_leb128(data: &[u8]) -> Option<(usize, usize)> {
    let mut value = 0usize;
    for (idx, &byte) in data.iter().take(8).enumerate() {
        value |= usize::from(byte & 0x7f) << (idx * 7);
        if (byte & 0x80) == 0 {
            return Some((value, idx + 1));
        }
    }
    None
}

fn av1_obus(mut stream: &[u8]) -> impl Iterator<Item = Av1Obu<'_>> {
    std::iter::from_fn(move || {
        let header = *stream.first()?;
        let obu_type = (header >> 3) & 0x0f;
        let has_extension = (header & 0x04) != 0;
        let has_size = (header & 0x02) != 0;
        let mut pos = 1 + usize::from(has_extension);
        let payload_len = if has_size {
            let (len, used) = read_leb128(stream.get(pos..)?)?;
            pos += used;
            len
        } else {
            stream.len().checked_sub(pos)?
        };
        let (raw, rest) = stream.split_at_checked(pos.checked_add(payload_len)?)?;
        stream = rest;
        Some(Av1Obu {
            obu_type,
            raw,
            payload: &raw[pos..],
        })
    })
}

fn is_av1_key_obu(obu_type: u8, payload: &[u8]) -> bool {
    // OBU_FRAME_HEADER (3) or OBU_FRAME (6):
    // When reduced_still_picture_header is false (normal streams), bit 7 is
    // `show_existing_frame` (0) and bits 6..5 are `frame_type` (0 = KEY_FRAME).
    if !matches!(obu_type, 3 | 6) {
        return false;
    }
    let Some(&first) = payload.first() else {
        return false;
    };
    let show_existing = (first >> 7) & 1;
    let frame_type = (first >> 5) & 0x03;
    show_existing == 0 && frame_type == 0
}

fn split_av1_access_unit(stream: &[u8]) -> Option<AccessUnit> {
    let mut unit = AccessUnit::default();
    let mut has_picture = false;
    for obu in av1_obus(stream) {
        match obu.obu_type {
            // OBU_SEQUENCE_HEADER (1)
            1 => {
                unit.decoder_config.extend_from_slice(obu.raw);
                // Keep Sequence Header ahead of key-frame payload as well for MediaCodec resilience.
                unit.payload.extend_from_slice(obu.raw);
            }
            // OBU_TEMPORAL_DELIMITER (2)
            2 => continue,
            _ => {
                has_picture = true;
                if is_av1_key_obu(obu.obu_type, obu.payload) {
                    unit.key_frame = true;
                }
                unit.payload.extend_from_slice(obu.raw);
            }
        }
    }
    has_picture.then_some(unit)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_avc_parameter_sets_from_picture_and_drops_delimiters() {
        let codec = SofaVideoCodec::H264;
        let stream = [
            &[0, 0, 0, 1, 0x09, 0xf0][..],
            &[0, 0, 0, 1, 0x67, 1, 2],
            &[0, 0, 1, 0x68, 3],
            &[0, 0, 0, 1, 0x65, 4, 0, 0, 5],
        ]
        .concat();
        let unit = split_access_unit(codec, stream).unwrap();
        assert!(unit.key_frame);
        assert_eq!(
            unit.decoder_config,
            [0, 0, 0, 1, 0x67, 1, 2, 0, 0, 0, 1, 0x68, 3]
        );
        assert_eq!(unit.payload, [0, 0, 0, 1, 0x65, 4, 0, 0, 5]);
        assert!(has_parameter_sets(codec, &unit.decoder_config));
        assert!(payload_has_key_frame(codec, &unit.payload));
        assert_eq!(split_access_unit(codec, vec![0, 0, 0, 1, 0x09, 0xf0]), None);
        assert_eq!(split_access_unit(codec, b"no start code".to_vec()), None);
    }

    #[test]
    fn preserves_single_picture_storage_and_normalizes_mixed_prefixes() {
        for (codec, tag) in [(SofaVideoCodec::H264, 0x41), (SofaVideoCodec::H265, 1 << 1)] {
            let stream = vec![0, 0, 0, 1, tag, 9, 0];
            let ptr = stream.as_ptr();
            let unit = split_access_unit(codec, stream).unwrap();
            assert!(!unit.key_frame && unit.decoder_config.is_empty());
            assert_eq!(unit.payload.as_ptr(), ptr);
            assert_eq!(unit.payload, [0, 0, 0, 1, tag, 9, 0]);

            let mixed = vec![9, 0, 0, 1, 0, 0, 1, tag, 4, 0, 0, 0, 0, 1, tag, 5, 0];
            let unit = split_access_unit(codec, mixed).unwrap();
            assert_eq!(unit.payload, [0, 0, 0, 1, tag, 4, 0, 0, 0, 1, tag, 5, 0]);
            assert_eq!(unit_types(codec, &unit.payload), [1, 1]);
        }
    }

    #[test]
    fn splits_hevc_vps_sps_pps_and_idr() {
        // NAL headers (2 bytes): (type << 1)
        let stream = [
            &[0, 0, 0, 1, 35 << 1, 1, 0x50][..], // AUD (35)
            &[0, 0, 0, 1, 32 << 1, 1, 0xaa][..], // VPS (32)
            &[0, 0, 0, 1, 33 << 1, 1, 0xbb][..], // SPS (33)
            &[0, 0, 0, 1, 34 << 1, 1, 0xcc][..], // PPS (34)
            &[0, 0, 0, 1, 19 << 1, 1, 0xdd][..], // IDR_W_RADL (19)
        ]
        .concat();
        let unit = split_access_unit(SofaVideoCodec::H265, stream).unwrap();
        assert!(unit.key_frame);
        assert!(has_parameter_sets(
            SofaVideoCodec::H265,
            &unit.decoder_config
        ));
        assert_eq!(
            unit_types(SofaVideoCodec::H265, &unit.decoder_config),
            vec![32, 33, 34]
        );
        assert_eq!(unit_types(SofaVideoCodec::H265, &unit.payload), vec![19]);
        assert!(payload_has_key_frame(SofaVideoCodec::H265, &unit.payload));

        let delta =
            split_access_unit(SofaVideoCodec::H265, vec![0, 0, 0, 1, 1 << 1, 1, 0xee]).unwrap();
        assert!(!delta.key_frame);
        assert!(!payload_has_key_frame(SofaVideoCodec::H265, &delta.payload));
        assert_eq!(
            split_access_unit(SofaVideoCodec::H265, vec![0, 0, 0, 1, 35 << 1, 1]),
            None
        );
    }

    #[test]
    fn av1_decoder_config_matches_the_stream_and_preserves_the_picture() {
        // NVIDIA AV1 MFT, 1080p60 NV12. Main profile, level 4.1 high tier, 8-bit 4:2:0.
        let sequence = [
            0x0a, 0x0f, 0, 0, 0, 0x4e, 0xab, 0xbf, 0xc3, 0x7e, 0, 0x10, 0xcc, 0x80, 0x80, 0x80,
            0x82,
        ];
        let stream = [&sequence[..], &[0x32, 0x02, 0x10, 0x99]].concat();
        let unit = split_access_unit(SofaVideoCodec::Av1, stream.clone()).unwrap();
        let record = decoder_configuration(SofaVideoCodec::Av1, unit.decoder_config).unwrap();
        assert_eq!(record, [&[0x81, 9, 0x8c, 0][..], &sequence].concat());
        assert_eq!(unit.payload, stream);
        assert!(has_parameter_sets(SofaVideoCodec::Av1, &record));
        assert_eq!(
            decoder_configuration(SofaVideoCodec::Av1, record.clone()).unwrap(),
            record
        );
        // Same syntax with main tier, high_bitdepth and colocated chroma.
        let mut ten_bit = sequence;
        ten_bit[5] &= !0x04;
        ten_bit[12] |= 0x02;
        ten_bit[16] |= 0x20;
        let record = decoder_configuration(SofaVideoCodec::Av1, ten_bit.to_vec()).unwrap();
        assert_eq!(&record[..4], &[0x81, 9, 0x4e, 0]);
    }

    #[test]
    fn rejects_truncated_av1_config_and_preserves_annex_b() {
        assert!(decoder_configuration(SofaVideoCodec::Av1, vec![0x0a, 1, 0]).is_err());
        assert!(decoder_configuration(SofaVideoCodec::Av1, vec![0x81, 0]).is_err());
        for codec in [SofaVideoCodec::H264, SofaVideoCodec::H265] {
            let bytes = vec![0, 0, 0, 1, 0x67, 0x01];
            assert_eq!(decoder_configuration(codec, bytes.clone()).unwrap(), bytes);
        }
    }

    #[test]
    fn splits_av1_sequence_header_and_key_frame_obu() {
        // OBU_TEMPORAL_DELIMITER (type=2, has_size=1, size=0): [0x12, 0x00]
        // OBU_SEQUENCE_HEADER (type=1, has_size=1, size=2): [0x0a, 0x02, 0x11, 0x22]
        // OBU_FRAME (type=6, has_size=1, size=2, first=0x10 => show_existing=0, frame_type=0): [0x32, 0x02, 0x10, 0x99]
        let key_stream = [0x12, 0x00, 0x0a, 0x02, 0x11, 0x22, 0x32, 0x02, 0x10, 0x99];
        let unit = split_access_unit(SofaVideoCodec::Av1, key_stream.to_vec()).unwrap();
        assert!(unit.key_frame);
        assert!(has_parameter_sets(
            SofaVideoCodec::Av1,
            &unit.decoder_config
        ));
        assert_eq!(unit.decoder_config, vec![0x0a, 0x02, 0x11, 0x22]);
        assert!(payload_has_key_frame(SofaVideoCodec::Av1, &unit.payload));

        // Inter frame: first=0x20 => show_existing=0, frame_type=1 (INTER)
        let inter_stream = [0x12, 0x00, 0x32, 0x02, 0x20, 0x88];
        let inter = split_access_unit(SofaVideoCodec::Av1, inter_stream.to_vec()).unwrap();
        assert!(!inter.key_frame);
        assert!(inter.decoder_config.is_empty());
        assert!(!payload_has_key_frame(SofaVideoCodec::Av1, &inter.payload));

        // Only TD + SequenceHeader with no picture is ignored.
        assert_eq!(
            split_access_unit(
                SofaVideoCodec::Av1,
                vec![0x12, 0x00, 0x0a, 0x02, 0x11, 0x22]
            ),
            None
        );
    }
}
