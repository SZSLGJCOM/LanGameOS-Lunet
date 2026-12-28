//! Single-stream Opus encoder and decoder for host audio and receiver playback.

use std::{ffi::CStr, fmt, ptr::NonNull};

use opus_head_sys as sys;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NativeOpusError {
    operation: &'static str,
    code: i32,
}

impl NativeOpusError {
    fn check(operation: &'static str, code: i32) -> Result<i32, Self> {
        if code < 0 {
            Err(Self { operation, code })
        } else {
            Ok(code)
        }
    }
}

impl fmt::Display for NativeOpusError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let description = unsafe {
            let pointer = sys::opus_strerror(self.code);
            if pointer.is_null() {
                "unknown Opus error"
            } else {
                CStr::from_ptr(pointer)
                    .to_str()
                    .unwrap_or("unknown Opus error")
            }
        };
        write!(formatter, "{}: {description}", self.operation)
    }
}

impl std::error::Error for NativeOpusError {}

#[derive(Debug)]
pub struct NativeOpusEncoder {
    inner: NonNull<sys::OpusEncoder>,
}

unsafe impl Send for NativeOpusEncoder {}

impl NativeOpusEncoder {
    /// 48 kHz, restricted low delay, CBR, music signal, no DTX or in-band FEC.
    pub fn new(channels: u8, bitrate_bps: u32, complexity: u8) -> Result<Self, NativeOpusError> {
        let mut error = 0;
        let inner = unsafe {
            sys::opus_encoder_create(
                48_000,
                i32::from(channels),
                sys::OPUS_APPLICATION_RESTRICTED_LOWDELAY as i32,
                &mut error,
            )
        };
        NativeOpusError::check("opus_encoder_create", error)?;
        let inner = NonNull::new(inner).ok_or(NativeOpusError {
            operation: "opus_encoder_create",
            code: sys::OPUS_ALLOC_FAIL,
        })?;
        let mut encoder = Self { inner };
        encoder.set_control(
            sys::OPUS_SET_BITRATE_REQUEST,
            bitrate_bps as i32,
            "opus_encoder_ctl(OPUS_SET_BITRATE)",
        )?;
        encoder.set_control(
            sys::OPUS_SET_COMPLEXITY_REQUEST,
            i32::from(complexity),
            "opus_encoder_ctl(OPUS_SET_COMPLEXITY)",
        )?;
        encoder.set_control(
            sys::OPUS_SET_VBR_REQUEST,
            0,
            "opus_encoder_ctl(OPUS_SET_VBR)",
        )?;
        encoder.set_control(
            sys::OPUS_SET_SIGNAL_REQUEST,
            sys::OPUS_SIGNAL_MUSIC as i32,
            "opus_encoder_ctl(OPUS_SET_SIGNAL)",
        )?;
        encoder.set_control(
            sys::OPUS_SET_DTX_REQUEST,
            0,
            "opus_encoder_ctl(OPUS_SET_DTX)",
        )?;
        Ok(encoder)
    }

    pub fn encode_float(
        &mut self,
        samples: &[f32],
        frame_samples: u16,
        output: &mut [u8],
    ) -> Result<usize, NativeOpusError> {
        let code = unsafe {
            sys::opus_encode_float(
                self.inner.as_ptr(),
                samples.as_ptr(),
                i32::from(frame_samples),
                output.as_mut_ptr(),
                output.len().min(i32::MAX as usize) as i32,
            )
        };
        Ok(NativeOpusError::check("opus_encode_float", code)? as usize)
    }

    fn set_control(
        &mut self,
        request: u32,
        value: i32,
        operation: &'static str,
    ) -> Result<(), NativeOpusError> {
        let code = unsafe { sys::opus_encoder_ctl(self.inner.as_ptr(), request as i32, value) };
        NativeOpusError::check(operation, code)?;
        Ok(())
    }
}

impl Drop for NativeOpusEncoder {
    fn drop(&mut self) {
        unsafe {
            sys::opus_encoder_destroy(self.inner.as_ptr());
        }
    }
}

#[derive(Debug)]
pub struct NativeOpusDecoder {
    inner: NonNull<sys::OpusDecoder>,
    channels: u8,
}

unsafe impl Send for NativeOpusDecoder {}

impl NativeOpusDecoder {
    pub fn new(channels: u8) -> Result<Self, NativeOpusError> {
        let mut error = 0;
        let inner = unsafe { sys::opus_decoder_create(48_000, i32::from(channels), &mut error) };
        NativeOpusError::check("opus_decoder_create", error)?;
        let inner = NonNull::new(inner).ok_or(NativeOpusError {
            operation: "opus_decoder_create",
            code: sys::OPUS_ALLOC_FAIL,
        })?;
        Ok(Self { inner, channels })
    }

    /// Returns decoded samples per channel.
    pub fn decode_float(
        &mut self,
        packet: &[u8],
        output: &mut Vec<f32>,
    ) -> Result<usize, NativeOpusError> {
        const MAX_FRAME_SAMPLES: usize = 5_760;
        output.resize(MAX_FRAME_SAMPLES * usize::from(self.channels), 0.0);
        let code = unsafe {
            sys::opus_decode_float(
                self.inner.as_ptr(),
                packet.as_ptr(),
                packet.len().min(i32::MAX as usize) as i32,
                output.as_mut_ptr(),
                MAX_FRAME_SAMPLES as i32,
                0,
            )
        };
        let frames = NativeOpusError::check("opus_decode_float", code)? as usize;
        output.truncate(frames * usize::from(self.channels));
        Ok(frames)
    }
}

impl Drop for NativeOpusDecoder {
    fn drop(&mut self) {
        unsafe {
            sys::opus_decoder_destroy(self.inner.as_ptr());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opus_roundtrip_of_a_20ms_stereo_tone() {
        let mut encoder = NativeOpusEncoder::new(2, 128_000, 5).unwrap();
        let mut decoder = NativeOpusDecoder::new(2).unwrap();
        let mut packet = [0u8; 4000];
        let mut decoded = Vec::new();
        let mut energy = 0.0f32;
        for frame in 0..10 {
            let samples: Vec<f32> = (0..960 * 2)
                .map(|index| {
                    let t = (frame * 960 + index / 2) as f32 / 48_000.0;
                    (t * 440.0 * std::f32::consts::TAU).sin() * 0.5
                })
                .collect();
            let length = encoder.encode_float(&samples, 960, &mut packet).unwrap();
            assert!(length > 0 && length <= 4000);
            assert_eq!(
                decoder
                    .decode_float(&packet[..length], &mut decoded)
                    .unwrap(),
                960
            );
            energy = decoded.iter().map(|sample| sample * sample).sum();
        }
        assert!(energy > 1.0, "decoded tone has energy {energy}");
    }
}
