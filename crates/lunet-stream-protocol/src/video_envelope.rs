use crate::{SofaMediaProfile, SofaMediaProfileKind, SofaVideoCodec};

const MAGIC: &[u8; 8] = b"LGOSVID5";
const HEADER_BYTES: usize = 72;
const KEY_FRAME_FLAG: u8 = 0x01;
const CACHED_FRAME_FLAG: u8 = 0x02;
const SOURCE_DISCONTINUITY_FLAG: u8 = 0x04;
const SCREEN_REGIONS_FLAG: u8 = 0x08;
const MAX_DECODER_CONFIG_BYTES: usize = 1024 * 1024;
const MAX_VIDEO_PAYLOAD_BYTES: usize = 32 * 1024 * 1024;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SofaVideoFrameHeaderHint {
    pub configuration_generation: u64,
    pub target_fps: u16,
    pub key_frame: bool,
    pub configured_key_frame: bool,
    /// The source timeline crossed a known gap at this configured key frame.
    pub source_discontinuity: bool,
    /// Last receiver-confirmed reference retained by a non-IDR recovery frame.
    pub reference_frame_id: Option<u32>,
    pub timestamp_us: u64,
}

struct VideoEnvelope<'a> {
    frame: SofaVideoFrame<&'a [u8]>,
    reference_frame_id: Option<u32>,
    regions: Vec<SofaVideoScreenRegion>,
}

/// Independent screens in encoded-raster coordinates; never inferred from pixels.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SofaVideoScreenRegion {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

pub fn validate_video_screen_regions(
    regions: &[SofaVideoScreenRegion],
    width: u32,
    height: u32,
) -> Result<(), String> {
    if regions.len() > 8 {
        return Err("Video permits at most eight independent screens".into());
    }
    for (index, region) in regions.iter().enumerate() {
        let right = region
            .x
            .checked_add(region.width)
            .ok_or("Screen extent overflow")?;
        let bottom = region
            .y
            .checked_add(region.height)
            .ok_or("Screen extent overflow")?;
        if region.width == 0 || region.height == 0 || right > width || bottom > height {
            return Err("Screen lies outside the encoded raster".into());
        }
        if regions[..index].iter().any(|other| {
            region.x < other.x + other.width
                && other.x < right
                && region.y < other.y + other.height
                && other.y < bottom
        }) {
            return Err("Logical screens overlap".into());
        }
    }
    Ok(())
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SofaVideoFrame<B = Vec<u8>> {
    /// Monotonic within the video session; configuration changes begin with an IDR.
    pub configuration_generation: u64,
    pub codec: SofaVideoCodec,
    pub media_profile: SofaMediaProfile,
    pub hdr_static_metadata: Option<SofaHdrStaticMetadata>,
    pub width: u32,
    pub height: u32,
    pub timestamp_us: u64,
    pub duration_us: u64,
    pub key_frame: bool,
    /// A known gap in the source timeline, carried on a configured key frame.
    /// This is source evidence, not a command to flush a decoder. The codec boundary
    /// must independently verify that the access unit is a random-access frame.
    pub source_discontinuity: bool,
    /// Reused source pixels, not permission to skip a newly encoded access unit.
    pub cached_frame: bool,
    pub host_frame_path: SofaHostFramePath,
    pub decoder_config: B,
    pub payload: B,
}

impl<B> SofaVideoFrame<B> {
    /// Change ownership of the two buffers while preserving the validated frame metadata.
    pub fn map_buffers<T>(self, mut map: impl FnMut(B) -> T) -> SofaVideoFrame<T> {
        SofaVideoFrame {
            configuration_generation: self.configuration_generation,
            codec: self.codec,
            media_profile: self.media_profile,
            hdr_static_metadata: self.hdr_static_metadata,
            width: self.width,
            height: self.height,
            timestamp_us: self.timestamp_us,
            duration_us: self.duration_us,
            key_frame: self.key_frame,
            source_discontinuity: self.source_discontinuity,
            cached_frame: self.cached_frame,
            host_frame_path: self.host_frame_path,
            decoder_config: map(self.decoder_config),
            payload: map(self.payload),
        }
    }
}

/// Validated, borrowed codec input without copying its configuration or payload.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SofaVideoAccessUnitRef<'a> {
    pub codec: SofaVideoCodec,
    pub key_frame: bool,
    pub source_discontinuity: bool,
    pub decoder_config: &'a [u8],
    pub payload: &'a [u8],
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SofaHostFramePath {
    DirectCaptureZeroCopy,
    EmbeddedEmulatorGpuDerivedSurface,
    GpuResidentCacheCopy,
    GpuNativeScaling,
    GpuNativeScalingWithCache,
    GpuColorConversion,
    GpuColorConversionWithCache,
    /// Capture is GPU resident; the codec imports a copied GPU working surface.
    GpuCodecConversion,
    /// Capture was read back to system memory and colour-converted on the CPU
    /// (Lunet `lunet-host` system-memory encode path).
    SystemMemoryConversion,
}

impl SofaHostFramePath {
    pub const fn strict_zero_copy(self) -> bool {
        matches!(self, Self::DirectCaptureZeroCopy)
    }

    const fn supports_cached_frame(self) -> bool {
        matches!(
            self,
            Self::EmbeddedEmulatorGpuDerivedSurface
                | Self::GpuResidentCacheCopy
                | Self::GpuNativeScalingWithCache
                | Self::GpuColorConversionWithCache
                | Self::GpuCodecConversion
        )
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SofaHdrStaticMetadata {
    pub max_content_light_level: u16,
    pub max_frame_average_light_level: u16,
    pub max_display_mastering_luminance: u32,
    pub min_display_mastering_luminance: u32,
}

impl SofaHdrStaticMetadata {
    fn validate(self) -> Result<Self, String> {
        if self.max_content_light_level == 0
            || self.max_frame_average_light_level == 0
            || self.max_display_mastering_luminance == 0
            || self.min_display_mastering_luminance == 0
        {
            return Err("HDR10 static metadata must be non-zero".to_owned());
        }
        Ok(self)
    }
}

pub fn encode_video_frame(frame: &SofaVideoFrame) -> Result<Vec<u8>, String> {
    encode_video_frame_with_reference(frame, None)
}

pub fn encode_video_frame_with_reference(
    frame: &SofaVideoFrame,
    reference_frame_id: Option<u32>,
) -> Result<Vec<u8>, String> {
    encode_video_frame_with_layout(frame, reference_frame_id, &[])
}

/// Layout is bounded transport metadata; codec configuration remains untouched.
/// Frames without a layout retain their exact existing envelope bytes.
pub fn encode_video_frame_with_layout(
    frame: &SofaVideoFrame,
    reference_frame_id: Option<u32>,
    regions: &[SofaVideoScreenRegion],
) -> Result<Vec<u8>, String> {
    validate_video_screen_regions(regions, frame.width, frame.height)?;
    validate_reference_recovery(frame.codec, frame.key_frame, reference_frame_id)?;
    validate_source_discontinuity(
        frame.source_discontinuity,
        frame.key_frame,
        frame.decoder_config.len(),
        reference_frame_id,
    )?;
    if frame.configuration_generation == 0 {
        return Err("Video configuration generation must be nonzero".to_owned());
    }
    frame.media_profile.validate_for_codec(frame.codec)?;
    validate_profile_metadata(frame.media_profile, frame.hdr_static_metadata)?;
    if frame.width == 0 || frame.height == 0 || frame.duration_us == 0 {
        return Err("Video frame dimensions and duration must be non-zero".to_owned());
    }
    if frame.cached_frame && !frame.host_frame_path.supports_cached_frame() {
        return Err("Cached video frame requires a GPU-resident cache path".to_owned());
    }
    if frame.decoder_config.len() > MAX_DECODER_CONFIG_BYTES
        || frame.payload.is_empty()
        || frame.payload.len() > MAX_VIDEO_PAYLOAD_BYTES
    {
        return Err("Video frame payload is invalid".to_owned());
    }
    let decoder_config_len = u32::try_from(frame.decoder_config.len())
        .map_err(|_| "Video decoder config is too large".to_owned())?;
    let payload_len = u32::try_from(frame.payload.len())
        .map_err(|_| "Video payload is too large".to_owned())?;
    let mut encoded = Vec::with_capacity(
        HEADER_BYTES
            .saturating_add(frame.decoder_config.len())
            .saturating_add(frame.payload.len()),
    );
    encoded.extend_from_slice(MAGIC);
    encoded.push(codec_id(frame.codec));
    encoded.push(
        (if frame.key_frame { KEY_FRAME_FLAG } else { 0 })
            | (if frame.cached_frame {
                CACHED_FRAME_FLAG
            } else {
                0
            })
            | (if frame.source_discontinuity {
                SOURCE_DISCONTINUITY_FLAG
            } else {
                0
            })
            | if regions.is_empty() {
                0
            } else {
                SCREEN_REGIONS_FLAG
            },
    );
    encoded.extend_from_slice(&frame.media_profile.version.to_be_bytes());
    encoded.push(profile_kind_id(frame.media_profile.kind));
    encoded.push(host_frame_path_id(frame.host_frame_path));
    encoded.extend_from_slice(&[regions.len() as u8, 0]);
    encoded.extend_from_slice(&frame.width.to_be_bytes());
    encoded.extend_from_slice(&frame.height.to_be_bytes());
    encoded.extend_from_slice(&frame.timestamp_us.to_be_bytes());
    encoded.extend_from_slice(&frame.duration_us.to_be_bytes());
    encoded.extend_from_slice(&decoder_config_len.to_be_bytes());
    encoded.extend_from_slice(&payload_len.to_be_bytes());
    if let Some(metadata) = frame.hdr_static_metadata {
        encoded.extend_from_slice(&metadata.max_content_light_level.to_be_bytes());
        encoded.extend_from_slice(&metadata.max_frame_average_light_level.to_be_bytes());
        encoded.extend_from_slice(&metadata.max_display_mastering_luminance.to_be_bytes());
        encoded.extend_from_slice(&metadata.min_display_mastering_luminance.to_be_bytes());
    } else {
        encoded.extend_from_slice(&[0; 12]);
    }
    encoded.extend_from_slice(&reference_frame_id.unwrap_or(0).to_be_bytes());
    encoded.extend_from_slice(&frame.configuration_generation.to_be_bytes());
    for region in regions {
        for value in [region.x, region.y, region.width, region.height] {
            encoded.extend_from_slice(&value.to_be_bytes());
        }
    }
    encoded.extend_from_slice(&frame.decoder_config);
    encoded.extend_from_slice(&frame.payload);
    Ok(encoded)
}

/// Reads the fully validated envelope header needed by ingress queue policy without copying the
/// decoder configuration or encoded payload.
pub fn video_frame_header_hint(encoded: &[u8]) -> Option<SofaVideoFrameHeaderHint> {
    let envelope = parse_video_envelope(encoded).ok()?;
    let frame = envelope.frame;
    Some(SofaVideoFrameHeaderHint {
        configuration_generation: frame.configuration_generation,
        target_fps: target_fps_from_frame_duration_us(frame.duration_us),
        key_frame: frame.key_frame,
        configured_key_frame: frame.key_frame && !frame.decoder_config.is_empty(),
        source_discontinuity: frame.source_discontinuity,
        reference_frame_id: envelope.reference_frame_id,
        timestamp_us: frame.timestamp_us,
    })
}

/// Projects the envelope's integer-microsecond duration onto the integer-FPS policy.
///
/// Exact rational cadence is intentionally not inferred from one sample: adjacent durations can
/// differ by one microsecond. Nearest-integer rounding keeps 60/1, 90/1, and 60000/1001 stable
/// instead of oscillating below their nominal policy tier until a versioned cadence field exists.
pub fn target_fps_from_frame_duration_us(duration_us: u64) -> u16 {
    let duration_us = duration_us.max(1);
    let rounded = 1_000_000u64.saturating_add(duration_us / 2) / duration_us;
    rounded.clamp(1, 360) as u16
}

pub fn decode_video_frame(encoded: &[u8]) -> Result<SofaVideoFrame, String> {
    Ok(borrow_video_frame(encoded)?.map_buffers(<[u8]>::to_vec))
}

/// Validate the entire envelope and borrow its codec buffers from the input.
pub fn borrow_video_frame(encoded: &[u8]) -> Result<SofaVideoFrame<&[u8]>, String> {
    Ok(parse_video_envelope(encoded)?.frame)
}

/// Borrows codec input through the same full envelope validation used by owned decoding
/// and ingress hints. Codec-specific random-access validation remains with the codec owner.
pub fn borrow_video_frame_access_unit(
    encoded: &[u8],
) -> Result<SofaVideoAccessUnitRef<'_>, String> {
    let frame = borrow_video_frame(encoded)?;
    Ok(SofaVideoAccessUnitRef {
        codec: frame.codec,
        key_frame: frame.key_frame,
        source_discontinuity: frame.source_discontinuity,
        decoder_config: frame.decoder_config,
        payload: frame.payload,
    })
}

fn parse_video_envelope(encoded: &[u8]) -> Result<VideoEnvelope<'_>, String> {
    if encoded.len() < HEADER_BYTES || &encoded[..MAGIC.len()] != MAGIC {
        return Err("Video frame envelope is invalid".to_owned());
    }
    if encoded[9]
        & !(KEY_FRAME_FLAG | CACHED_FRAME_FLAG | SOURCE_DISCONTINUITY_FLAG | SCREEN_REGIONS_FLAG)
        != 0
        || encoded[15] != 0
        || encoded[14] > 8
        || (encoded[9] & SCREEN_REGIONS_FLAG != 0) != (encoded[14] != 0)
    {
        return Err("Video frame flags are invalid".to_owned());
    }
    let codec = codec_from_id(encoded[8])?;
    let configuration_generation = read_u64(encoded, 64);
    if configuration_generation == 0 {
        return Err("Video configuration generation must be nonzero".to_owned());
    }
    let reference_frame_id = std::num::NonZeroU32::new(read_u32(encoded, 60)).map(|id| id.get());
    validate_reference_recovery(codec, encoded[9] & KEY_FRAME_FLAG != 0, reference_frame_id)?;
    let media_profile = SofaMediaProfile {
        version: read_u16(encoded, 10),
        kind: profile_kind_from_id(encoded[12])?,
    }
    .validate_for_codec(codec)?;
    let host_frame_path = host_frame_path_from_id(encoded[13])?;
    let cached_frame = encoded[9] & CACHED_FRAME_FLAG != 0;
    if cached_frame && !host_frame_path.supports_cached_frame() {
        return Err("Cached video frame path is invalid".to_owned());
    }
    let width = read_u32(encoded, 16);
    let height = read_u32(encoded, 20);
    let timestamp_us = read_u64(encoded, 24);
    let duration_us = read_u64(encoded, 32);
    let decoder_config_len = read_u32(encoded, 40) as usize;
    let payload_len = read_u32(encoded, 44) as usize;
    let source_discontinuity = encoded[9] & SOURCE_DISCONTINUITY_FLAG != 0;
    validate_source_discontinuity(
        source_discontinuity,
        encoded[9] & KEY_FRAME_FLAG != 0,
        decoder_config_len,
        reference_frame_id,
    )?;
    let metadata = SofaHdrStaticMetadata {
        max_content_light_level: read_u16(encoded, 48),
        max_frame_average_light_level: read_u16(encoded, 50),
        max_display_mastering_luminance: read_u32(encoded, 52),
        min_display_mastering_luminance: read_u32(encoded, 56),
    };
    let hdr_static_metadata = (metadata
        != (SofaHdrStaticMetadata {
            max_content_light_level: 0,
            max_frame_average_light_level: 0,
            max_display_mastering_luminance: 0,
            min_display_mastering_luminance: 0,
        }))
    .then_some(metadata);
    validate_profile_metadata(media_profile, hdr_static_metadata)?;
    if width == 0
        || height == 0
        || duration_us == 0
        || decoder_config_len > MAX_DECODER_CONFIG_BYTES
        || payload_len == 0
        || payload_len > MAX_VIDEO_PAYLOAD_BYTES
    {
        return Err("Video frame envelope is invalid".to_owned());
    }
    let decoder_start = HEADER_BYTES + usize::from(encoded[14]) * 16;
    if encoded.len() < decoder_start {
        return Err("Truncated Sofa screen layout".into());
    }
    let regions = read_screen_regions(encoded);
    validate_video_screen_regions(&regions, width, height)?;
    let decoder_end = decoder_start
        .checked_add(decoder_config_len)
        .ok_or_else(|| "Video frame envelope is invalid".to_owned())?;
    let payload_end = decoder_end
        .checked_add(payload_len)
        .ok_or_else(|| "Video frame envelope is invalid".to_owned())?;
    if payload_end != encoded.len() {
        return Err("Video frame envelope is invalid".to_owned());
    }
    Ok(VideoEnvelope {
        frame: SofaVideoFrame {
            configuration_generation,
            codec,
            media_profile,
            hdr_static_metadata,
            width,
            height,
            timestamp_us,
            duration_us,
            key_frame: encoded[9] & KEY_FRAME_FLAG != 0,
            cached_frame,
            source_discontinuity,
            host_frame_path,
            decoder_config: &encoded[decoder_start..decoder_end],
            payload: &encoded[decoder_end..],
        },
        reference_frame_id,
        regions,
    })
}

fn read_screen_regions(encoded: &[u8]) -> Vec<SofaVideoScreenRegion> {
    (0..usize::from(encoded[14]))
        .map(|index| {
            let offset = HEADER_BYTES + index * 16;
            SofaVideoScreenRegion {
                x: read_u32(encoded, offset),
                y: read_u32(encoded, offset + 4),
                width: read_u32(encoded, offset + 8),
                height: read_u32(encoded, offset + 12),
            }
        })
        .collect()
}

/// Uses the same complete validation as codec ingress, including payload size.
pub fn video_frame_screen_regions(encoded: &[u8]) -> Result<Vec<SofaVideoScreenRegion>, String> {
    Ok(parse_video_envelope(encoded)?.regions)
}

fn read_u16(encoded: &[u8], offset: usize) -> u16 {
    u16::from_be_bytes([encoded[offset], encoded[offset + 1]])
}

fn read_u32(encoded: &[u8], offset: usize) -> u32 {
    u32::from_be_bytes([
        encoded[offset],
        encoded[offset + 1],
        encoded[offset + 2],
        encoded[offset + 3],
    ])
}

fn read_u64(encoded: &[u8], offset: usize) -> u64 {
    u64::from_be_bytes([
        encoded[offset],
        encoded[offset + 1],
        encoded[offset + 2],
        encoded[offset + 3],
        encoded[offset + 4],
        encoded[offset + 5],
        encoded[offset + 6],
        encoded[offset + 7],
    ])
}

const fn host_frame_path_id(path: SofaHostFramePath) -> u8 {
    match path {
        SofaHostFramePath::DirectCaptureZeroCopy => 1,
        SofaHostFramePath::GpuResidentCacheCopy => 2,
        SofaHostFramePath::GpuNativeScaling => 3,
        SofaHostFramePath::GpuNativeScalingWithCache => 4,
        SofaHostFramePath::EmbeddedEmulatorGpuDerivedSurface => 5,
        SofaHostFramePath::GpuColorConversion => 6,
        SofaHostFramePath::GpuColorConversionWithCache => 7,
        SofaHostFramePath::GpuCodecConversion => 8,
        SofaHostFramePath::SystemMemoryConversion => 9,
    }
}

fn host_frame_path_from_id(value: u8) -> Result<SofaHostFramePath, String> {
    match value {
        1 => Ok(SofaHostFramePath::DirectCaptureZeroCopy),
        2 => Ok(SofaHostFramePath::GpuResidentCacheCopy),
        3 => Ok(SofaHostFramePath::GpuNativeScaling),
        4 => Ok(SofaHostFramePath::GpuNativeScalingWithCache),
        5 => Ok(SofaHostFramePath::EmbeddedEmulatorGpuDerivedSurface),
        6 => Ok(SofaHostFramePath::GpuColorConversion),
        7 => Ok(SofaHostFramePath::GpuColorConversionWithCache),
        8 => Ok(SofaHostFramePath::GpuCodecConversion),
        9 => Ok(SofaHostFramePath::SystemMemoryConversion),
        _ => Err("Video frame host path is invalid".to_owned()),
    }
}

fn validate_profile_metadata(
    profile: SofaMediaProfile,
    metadata: Option<SofaHdrStaticMetadata>,
) -> Result<(), String> {
    match (profile.is_hdr(), metadata) {
        (false, None) => Ok(()),
        (false, Some(_)) => Err("SDR video cannot carry HDR10 metadata".to_owned()),
        (true, Some(metadata)) => metadata.validate().map(|_| ()),
        (true, None) => Err("HDR10 video requires static metadata".to_owned()),
    }
}

const fn codec_id(codec: SofaVideoCodec) -> u8 {
    match codec {
        SofaVideoCodec::H264 => 1,
        SofaVideoCodec::H265 => 2,
        SofaVideoCodec::Av1 => 3,
        SofaVideoCodec::Pyrowave => 4,
    }
}

fn codec_from_id(value: u8) -> Result<SofaVideoCodec, String> {
    match value {
        1 => Ok(SofaVideoCodec::H264),
        2 => Ok(SofaVideoCodec::H265),
        3 => Ok(SofaVideoCodec::Av1),
        4 => Ok(SofaVideoCodec::Pyrowave),
        _ => Err("Video frame codec is invalid".to_owned()),
    }
}

const fn profile_kind_id(kind: SofaMediaProfileKind) -> u8 {
    match kind {
        SofaMediaProfileKind::Sdr8Bt709Limited420 => 1,
        SofaMediaProfileKind::Hdr10Main10Bt2020PqFull420 => 2,
        SofaMediaProfileKind::Sdr8Bt709Limited444 => 3,
        SofaMediaProfileKind::Hdr10Main44410Bt2020PqFull444 => 4,
        SofaMediaProfileKind::Sdr8Bt709Full420 => 5,
        SofaMediaProfileKind::Sdr8Bt709Full444 => 6,
    }
}

fn profile_kind_from_id(value: u8) -> Result<SofaMediaProfileKind, String> {
    match value {
        1 => Ok(SofaMediaProfileKind::Sdr8Bt709Limited420),
        2 => Ok(SofaMediaProfileKind::Hdr10Main10Bt2020PqFull420),
        3 => Ok(SofaMediaProfileKind::Sdr8Bt709Limited444),
        4 => Ok(SofaMediaProfileKind::Hdr10Main44410Bt2020PqFull444),
        5 => Ok(SofaMediaProfileKind::Sdr8Bt709Full420),
        6 => Ok(SofaMediaProfileKind::Sdr8Bt709Full444),
        _ => Err("Video frame media profile is invalid".to_owned()),
    }
}

#[cfg(test)]
mod tests;

fn validate_reference_recovery(
    codec: SofaVideoCodec,
    key_frame: bool,
    reference: Option<u32>,
) -> Result<(), String> {
    if reference.is_some_and(|id| id == 0)
        || reference.is_some()
            && (key_frame || !matches!(codec, SofaVideoCodec::H264 | SofaVideoCodec::H265))
    {
        return Err(
            "Reference recovery requires a non-IDR H.264/H.265 frame and a nonzero reference"
                .to_owned(),
        );
    }
    Ok(())
}

fn validate_source_discontinuity(
    source_discontinuity: bool,
    key_frame: bool,
    decoder_config_len: usize,
    reference_frame_id: Option<u32>,
) -> Result<(), String> {
    if source_discontinuity
        && (!key_frame || decoder_config_len == 0 || reference_frame_id.is_some())
    {
        return Err(
            "Source discontinuity requires a configured key frame without reference recovery"
                .to_owned(),
        );
    }
    Ok(())
}
