//! Real completed-frame captures shared by developer producers and GPU consumers.
//! Pixels are display RGB, with alpha explicitly made opaque without changing RGB.
//! A capture proves guest output, never native Present, scanout, or game playability.
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{fs, io::Read, path::Path};

pub const SCHEMA: &str = "langame.emulator.completed-frame-sequence.v1";
pub const MAX_FRAMES: usize = 16;
pub const MAX_FRAME_BYTES: usize = 64 * 1024 * 1024;
const MAX_MANIFEST_BYTES: u64 = 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CapturedSystem {
    Psp,
    Nds,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CaptureProducerIdentityKind {
    SourceSnapshot,
    CompiledSourceSet,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CaptureSource {
    pub media_sha256: String,
    pub producer_identity_kind: CaptureProducerIdentityKind,
    pub producer_source_identity_sha256: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CaptureCadence {
    pub numerator: u32,
    pub denominator: u32,
}

impl CaptureCadence {
    pub fn timestamp_us(self, guest_frame: u64) -> Option<u64> {
        if self.numerator == 0 || self.denominator == 0 {
            return None;
        }
        u64::try_from(
            u128::from(guest_frame) * u128::from(self.denominator) * 1_000_000
                / u128::from(self.numerator),
        )
        .ok()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CaptureScreen {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CompletedFrameRecord {
    pub guest_frame: u64,
    pub output_sequence: u64,
    pub timestamp_us: u64,
    pub path: String,
    pub sha256: String,
    /// Hash before the explicit display-alpha conversion; RGB is preserved.
    pub raw_rgba_sha256: String,
    pub alpha_bytes_changed: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CompletedFrameSequence {
    pub schema: String,
    pub system: CapturedSystem,
    pub source: CaptureSource,
    /// Increases on state restore. Every sequence stays inside one branch.
    pub generation: u64,
    pub width: u32,
    pub height: u32,
    pub pixel_format: String,
    pub color_space: String,
    pub alpha_policy: String,
    pub cadence: CaptureCadence,
    pub screens: Vec<CaptureScreen>,
    pub complete: bool,
    pub frames: Vec<CompletedFrameRecord>,
}

pub struct VerifiedFrameSequence {
    pub manifest: CompletedFrameSequence,
    pub rgba: Vec<Vec<u8>>,
}

pub fn sha256(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn digest_valid(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

impl CompletedFrameSequence {
    pub fn validate(&self) -> Result<usize, String> {
        let bytes = u64::from(self.width)
            .checked_mul(u64::from(self.height))
            .and_then(|n| n.checked_mul(4))
            .and_then(|n| usize::try_from(n).ok())
            .ok_or("frame extent overflow")?;
        if self.schema != SCHEMA
            || !self.complete
            || self.generation == 0
            || self.pixel_format != "rgba8"
            || self.color_space != "srgb"
            || self.alpha_policy != "opaque_preserve_rgb"
            || self.width == 0
            || self.height == 0
            || !(2..=MAX_FRAMES).contains(&self.frames.len())
            || bytes
                .checked_mul(self.frames.len())
                .is_none_or(|n| n > MAX_FRAME_BYTES)
            || !digest_valid(&self.source.media_sha256)
            || !digest_valid(&self.source.producer_source_identity_sha256)
            || self.screens.is_empty()
            || self.screens.len() > 8
        {
            return Err("invalid completed-frame capture contract or bounds".into());
        }
        for (index, screen) in self.screens.iter().enumerate() {
            if screen.width == 0
                || screen.height == 0
                || screen
                    .x
                    .checked_add(screen.width)
                    .is_none_or(|n| n > self.width)
                || screen
                    .y
                    .checked_add(screen.height)
                    .is_none_or(|n| n > self.height)
            {
                return Err("logical screen lies outside the captured raster".into());
            }
            if self.screens[..index].iter().any(|other| {
                screen.x < other.x + other.width
                    && other.x < screen.x + screen.width
                    && screen.y < other.y + other.height
                    && other.y < screen.y + screen.height
            }) {
                return Err("logical screens overlap in the captured raster".into());
            }
        }
        for (index, frame) in self.frames.iter().enumerate() {
            if frame.guest_frame == 0
                || frame.output_sequence == 0
                || !digest_valid(&frame.sha256)
                || !digest_valid(&frame.raw_rgba_sha256)
                || frame.alpha_bytes_changed > bytes / 4
                || frame.path.is_empty()
                || frame.path.len() > 128
                || !frame
                    .path
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"-_.".contains(&c))
                || frame.path == "."
                || frame.path == ".."
                || self.cadence.timestamp_us(frame.guest_frame) != Some(frame.timestamp_us)
            {
                return Err(format!("invalid frame record at index {index}"));
            }
            if index > 0 {
                let previous = &self.frames[index - 1];
                if previous.guest_frame.checked_add(1) != Some(frame.guest_frame)
                    || previous.output_sequence.checked_add(1) != Some(frame.output_sequence)
                    || previous.timestamp_us >= frame.timestamp_us
                    || self.frames[..index].iter().any(|r| r.path == frame.path)
                {
                    return Err(format!(
                        "capture identity or ordering discontinuity at index {index}"
                    ));
                }
            }
        }
        Ok(bytes)
    }

    pub fn load_verified(manifest_path: &Path) -> Result<VerifiedFrameSequence, String> {
        let parent = manifest_path
            .parent()
            .ok_or("manifest has no parent")?
            .canonicalize()
            .map_err(|e| format!("capture root: {e}"))?;
        let bytes = read_bounded_regular_file(manifest_path, MAX_MANIFEST_BYTES)?;
        let manifest: Self =
            serde_json::from_slice(&bytes).map_err(|e| format!("capture manifest: {e}"))?;
        let frame_bytes = manifest.validate()?;
        let mut rgba = Vec::with_capacity(manifest.frames.len());
        for frame in &manifest.frames {
            let path = parent.join(&frame.path);
            let resolved = path
                .canonicalize()
                .map_err(|e| format!("capture frame: {e}"))?;
            if resolved.parent() != Some(parent.as_path()) {
                return Err("frame resolves outside capture root".into());
            }
            let pixels = read_bounded_regular_file(&path, frame_bytes as u64)?;
            if pixels.len() != frame_bytes
                || sha256(&pixels) != frame.sha256
                || pixels.as_chunks::<4>().0.iter().any(|p| p[3] != 255)
            {
                return Err(format!(
                    "pixel length, hash or opacity mismatch: {}",
                    frame.path
                ));
            }
            rgba.push(pixels);
        }
        Ok(VerifiedFrameSequence { manifest, rgba })
    }
}

fn read_bounded_regular_file(path: &Path, maximum: u64) -> Result<Vec<u8>, String> {
    let metadata = fs::symlink_metadata(path).map_err(|e| format!("capture file: {e}"))?;
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if metadata.file_attributes() & 0x400 != 0 {
            return Err("capture reparse points are not supported".into());
        }
    }
    if !metadata.is_file() || metadata.len() > maximum {
        return Err("capture file is not a bounded regular file".into());
    }
    let mut bytes = Vec::new();
    fs::File::open(path)
        .map_err(|e| e.to_string())?
        .take(maximum + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() as u64 > maximum {
        return Err("capture file grew beyond its bound".into());
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sequence() -> CompletedFrameSequence {
        CompletedFrameSequence {
            schema: SCHEMA.into(),
            system: CapturedSystem::Nds,
            source: CaptureSource {
                media_sha256: "0".repeat(64),
                producer_identity_kind: CaptureProducerIdentityKind::SourceSnapshot,
                producer_source_identity_sha256: "1".repeat(64),
            },
            generation: 1,
            width: 2,
            height: 2,
            pixel_format: "rgba8".into(),
            color_space: "srgb".into(),
            alpha_policy: "opaque_preserve_rgb".into(),
            cadence: CaptureCadence {
                numerator: 60,
                denominator: 1,
            },
            screens: vec![CaptureScreen {
                x: 0,
                y: 0,
                width: 2,
                height: 2,
            }],
            complete: true,
            frames: (1..=2)
                .map(|n| CompletedFrameRecord {
                    guest_frame: n,
                    output_sequence: n,
                    timestamp_us: n * 1_000_000 / 60,
                    path: format!("frame-{n}.rgba"),
                    sha256: "2".repeat(64),
                    raw_rgba_sha256: "3".repeat(64),
                    alpha_bytes_changed: 0,
                })
                .collect(),
        }
    }

    #[test]
    fn rational_cadence_and_real_consecutive_identities_are_required() {
        let valid = sequence();
        assert_eq!(valid.validate(), Ok(16));
        for field in 0..4 {
            let mut broken = valid.clone();
            match field {
                0 => broken.frames[1].guest_frame += 1,
                1 => broken.frames[1].output_sequence += 1,
                2 => broken.frames[1].timestamp_us += 1,
                _ => broken.complete = false,
            }
            assert!(broken.validate().is_err());
        }
        assert_eq!(
            CaptureCadence {
                numerator: 60_000,
                denominator: 1001
            }
            .timestamp_us(60_000),
            Some(1_001_000_000)
        );
    }

    #[test]
    fn paths_dimensions_and_total_pixel_budget_are_bounded() {
        let mut value = sequence();
        value.frames[0].path = "../frame.rgba".into();
        assert!(value.validate().is_err());
        let mut value = sequence();
        value.width = 3840;
        value.height = 2160;
        value.frames = (0..16).map(|_| value.frames[0].clone()).collect();
        assert!(value.validate().is_err());
        let mut value = sequence();
        value.screens[0].x = 1;
        assert!(value.validate().is_err());
        let mut value = sequence();
        value.screens.push(value.screens[0]);
        assert!(value.validate().is_err());
        let mut value = sequence();
        value.width = u32::MAX;
        value.height = u32::MAX;
        assert!(value.validate().is_err());
    }

    #[test]
    fn reader_verifies_real_file_pixels_hash_opacity_and_manifest() {
        let temp = std::env::temp_dir().canonicalize().unwrap();
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = temp.join(format!(
            "langame-completed-sequence-{}-{stamp}",
            std::process::id()
        ));
        fs::create_dir(&root).unwrap();
        let pixels = [7, 19, 31, 255].repeat(4);
        let mut manifest = sequence();
        for frame in &mut manifest.frames {
            frame.sha256 = sha256(&pixels);
            frame.raw_rgba_sha256 = frame.sha256.clone();
            fs::write(root.join(&frame.path), &pixels).unwrap();
        }
        let path = root.join("manifest.json");
        fs::write(&path, serde_json::to_vec(&manifest).unwrap()).unwrap();
        let verified = CompletedFrameSequence::load_verified(&path).unwrap();
        assert_eq!(verified.rgba, vec![pixels.clone(), pixels.clone()]);
        let mut damaged = pixels;
        damaged[0] += 1;
        fs::write(root.join(&manifest.frames[0].path), damaged).unwrap();
        assert!(CompletedFrameSequence::load_verified(&path).is_err());
        let resolved = root.canonicalize().unwrap();
        assert_eq!(resolved.parent(), Some(temp.as_path()));
        assert!(
            resolved
                .file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("langame-completed-sequence-")
        );
        fs::remove_dir_all(resolved).unwrap();
    }
}
