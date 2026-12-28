//! The CPS-1 OKI MSM6295: four ADPCM voices decoded in chip time. Like MAME's
//! `okim6295_device`, the chip produces one stream sample per decoder tick,
//! the sum of its voices at 1.0 per full-scale voice (ADPCM signal / 2048
//! times the start command's attenuation), with no clamp; MAME's default
//! stream resampler ([`resample`]) brings that stream to the output rate.

use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::sync::Arc;

use adpcm::{OKI_MAX_STEP_INDEX, OKI_SIGNAL_MAX, OKI_SIGNAL_MIN, OKI_VOLUME_TABLE, Voice};
use resample::{HISTORY_LEN, MAX_GAIN, interpolate};

mod adpcm;
mod resample;

const OKI_VOICE_COUNT: usize = 4;
const OKI_ADDRESS_MASK: usize = 0x3_FFFF;
pub(crate) const MSM6295_CLOCK_HZ: u64 = 1_000_000;
const OKI_PIN7_HIGH_DIVISOR: u64 = 132;
const OKI_PIN7_LOW_DIVISOR: u64 = 165;
const MAX_QUEUED_AUDIO_SECONDS: usize = 2;
/// Largest stream sample: every voice at full scale and 0 dB.
const OKI_STREAM_PEAK: f32 = OKI_VOICE_COUNT as f32;

#[derive(Debug, Clone)]
pub struct Msm6295 {
    rom: Arc<[u8]>,
    rom_start: usize,
    sample_rate: u32,
    timebase_hz: u32,
    pin7_high: bool,
    pending_sample: Option<u8>,
    voices: [Voice; OKI_VOICE_COUNT],
    decoder_clock_accumulator: u64,
    output_cycle_remainder: u64,
    /// The newest stream samples, oldest first.
    history: [f32; HISTORY_LEN],
    queued_samples: VecDeque<f32>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(super) struct Msm6295State {
    pin7_high: bool,
    pending_sample: Option<u8>,
    voices: [Voice; OKI_VOICE_COUNT],
    decoder_clock_accumulator: u64,
    pub(super) output_cycle_remainder: u64,
    history: [f32; HISTORY_LEN],
    queued_samples: Vec<f32>,
}

impl Msm6295 {
    #[cfg(test)]
    pub fn new(rom: Vec<u8>, sample_rate: u32) -> Self {
        Self::from_shared_rom(Arc::from(rom), 0, sample_rate, 3_579_545)
    }

    pub(super) fn from_shared_rom(
        rom: Arc<[u8]>,
        rom_start: usize,
        sample_rate: u32,
        timebase_hz: u32,
    ) -> Self {
        let queue_capacity = usize::try_from(sample_rate / 30)
            .unwrap_or_default()
            .saturating_add(32);
        Self {
            rom_start: rom_start.min(rom.len()),
            rom,
            sample_rate,
            timebase_hz,
            pin7_high: true,
            pending_sample: None,
            voices: [Voice::default(); OKI_VOICE_COUNT],
            decoder_clock_accumulator: 0,
            output_cycle_remainder: 0,
            history: [0.0; HISTORY_LEN],
            queued_samples: VecDeque::with_capacity(queue_capacity),
        }
    }

    pub(super) fn export_state(&self) -> Msm6295State {
        Msm6295State {
            pin7_high: self.pin7_high,
            pending_sample: self.pending_sample,
            voices: self.voices,
            decoder_clock_accumulator: self.decoder_clock_accumulator,
            output_cycle_remainder: self.output_cycle_remainder,
            history: self.history,
            queued_samples: self.queued_samples.iter().copied().collect(),
        }
    }

    #[cfg(test)]
    pub(super) fn export_state_into(&self, state: &mut Msm6295State) {
        state.pin7_high = self.pin7_high;
        state.pending_sample = self.pending_sample;
        state.voices = self.voices;
        state.decoder_clock_accumulator = self.decoder_clock_accumulator;
        state.output_cycle_remainder = self.output_cycle_remainder;
        state.history = self.history;
        state.queued_samples.clear();
        state
            .queued_samples
            .extend(self.queued_samples.iter().copied());
    }

    pub(super) fn import_state(&mut self, state: &Msm6295State) -> Result<(), String> {
        self.validate_state(state)?;
        self.pin7_high = state.pin7_high;
        self.pending_sample = state.pending_sample;
        self.voices = state.voices;
        self.decoder_clock_accumulator = state.decoder_clock_accumulator;
        self.output_cycle_remainder = state.output_cycle_remainder;
        self.history = state.history;
        self.queued_samples.clear();
        self.queued_samples
            .extend(state.queued_samples.iter().copied());
        Ok(())
    }

    pub(super) fn validate_state(&self, state: &Msm6295State) -> Result<(), String> {
        if state.pending_sample.is_some_and(|sample| sample > 0x7F) {
            return Err("CPS sound state has an invalid pending OKI sample".to_string());
        }
        let decoder_period = self.decoder_period_units_for(state.pin7_high);
        if state.decoder_clock_accumulator >= decoder_period.unwrap_or(1)
            || (decoder_period.is_none() && state.decoder_clock_accumulator != 0)
        {
            return Err("CPS sound state has an invalid OKI decoder clock".to_string());
        }
        if self.timebase_hz == 0 || state.output_cycle_remainder >= u64::from(self.timebase_hz) {
            return Err("CPS sound state has an invalid OKI output clock".to_string());
        }
        let max_queued_samples = self.max_queued_samples();
        if state.queued_samples.len() > max_queued_samples
            || state
                .queued_samples
                .iter()
                .any(|sample| !within(*sample, OKI_STREAM_PEAK * MAX_GAIN))
        {
            return Err("CPS sound state has an invalid OKI PCM queue".to_string());
        }
        if !state
            .history
            .iter()
            .all(|sample| within(*sample, OKI_STREAM_PEAK))
        {
            return Err("CPS sound state has an invalid OKI stream history".to_string());
        }
        for (index, voice) in state.voices.iter().enumerate() {
            self.validate_voice(index, voice)?;
        }
        Ok(())
    }

    pub(super) fn validate_elapsed_cycles(
        &self,
        state: &Msm6295State,
        elapsed_cycles: u64,
    ) -> Result<(), String> {
        if self.timebase_hz == 0 {
            return Err("CPS sound runtime has an invalid OKI timebase".to_string());
        }
        let timebase = u128::from(self.timebase_hz);
        let expected = (u128::from(elapsed_cycles) * u128::from(self.sample_rate)) % timebase;
        if u128::from(state.output_cycle_remainder) != expected {
            return Err("CPS sound state OKI output clock does not match elapsed time".to_string());
        }
        Ok(())
    }

    fn validate_voice(&self, index: usize, voice: &Voice) -> Result<(), String> {
        let invalid_parameters =
            || format!("CPS sound state has invalid OKI voice {index} parameters");
        if !(OKI_SIGNAL_MIN..=OKI_SIGNAL_MAX).contains(&voice.signal)
            || voice.step_index > OKI_MAX_STEP_INDEX
            || usize::from(voice.volume_index) >= OKI_VOLUME_TABLE.len()
        {
            return Err(invalid_parameters());
        }

        if voice.nibble_count == 0 {
            if *voice != Voice::default() {
                return Err(invalid_parameters());
            }
            return Ok(());
        }
        if voice.nibble_count < 4
            || !voice.nibble_count.is_multiple_of(2)
            || voice.nibble_index > voice.nibble_count
            || (voice.playing && voice.nibble_index >= voice.nibble_count)
            || (voice.nibble_index == 0
                && (voice.signal != 0 || voice.step_index != 0 || voice.holding_output))
            || (voice.playing && voice.nibble_index > 0 && !voice.holding_output)
            || (!voice.playing && voice.holding_output && voice.nibble_index != voice.nibble_count)
        {
            return Err(invalid_parameters());
        }
        if voice.playing && self.decoder_period_units().is_none() {
            return Err(invalid_parameters());
        }

        let base_offset = usize::try_from(voice.base_offset).map_err(|_| invalid_parameters())?;
        let byte_count =
            usize::try_from(voice.nibble_count / 2).map_err(|_| invalid_parameters())?;
        let Some(end) = base_offset
            .checked_add(byte_count)
            .and_then(|exclusive| exclusive.checked_sub(1))
        else {
            return Err(invalid_parameters());
        };
        if base_offset > OKI_ADDRESS_MASK
            || end > OKI_ADDRESS_MASK
            || self.rom_byte(base_offset).is_none()
            || self.rom_byte(end).is_none()
        {
            return Err(format!(
                "CPS sound state has an invalid OKI voice {index} ROM range"
            ));
        }
        Ok(())
    }

    fn rom_byte(&self, address: usize) -> Option<u8> {
        if address > OKI_ADDRESS_MASK {
            return None;
        }
        self.rom_start
            .checked_add(address)
            .and_then(|physical| self.rom.get(physical))
            .copied()
    }

    fn read_u24(&self, address: usize) -> Option<usize> {
        Some(
            (usize::from(self.rom_byte(address)?) << 16)
                | (usize::from(self.rom_byte(address.checked_add(1)?)?) << 8)
                | usize::from(self.rom_byte(address.checked_add(2)?)?),
        )
    }

    fn sample_range(&self, sample: u8) -> Option<(usize, usize)> {
        let table = usize::from(sample).checked_mul(8)?;
        let start = self.read_u24(table)? & OKI_ADDRESS_MASK;
        let end = self.read_u24(table.checked_add(3)?)? & OKI_ADDRESS_MASK;
        if start >= end || self.rom_byte(start).is_none() || self.rom_byte(end).is_none() {
            return None;
        }
        Some((start, end))
    }

    pub(super) fn set_pin7(&mut self, high: bool) {
        self.pin7_high = high;
        if let Some(period) = self.decoder_period_units() {
            while self.decoder_clock_accumulator >= period {
                self.decoder_clock_accumulator -= period;
                self.clock_decoder();
            }
        } else {
            self.decoder_clock_accumulator = 0;
        }
    }

    pub(super) fn read_status(&self) -> u8 {
        self.voices
            .iter()
            .enumerate()
            .filter(|(_, voice)| voice.playing)
            .fold(0xF0, |status, (index, _)| status | (1 << index))
    }

    fn decoder_period_units_for(&self, pin7_high: bool) -> Option<u64> {
        let divisor = if pin7_high {
            OKI_PIN7_HIGH_DIVISOR
        } else {
            OKI_PIN7_LOW_DIVISOR
        };
        (self.sample_rate != 0).then(|| divisor * u64::from(self.sample_rate))
    }

    fn decoder_period_units(&self) -> Option<u64> {
        self.decoder_period_units_for(self.pin7_high)
    }

    fn max_queued_samples(&self) -> usize {
        usize::try_from(self.sample_rate)
            .unwrap_or(usize::MAX)
            .saturating_mul(MAX_QUEUED_AUDIO_SECONDS)
    }

    fn start_voices(&mut self, sample: u8, command: u8) {
        let Some((start, end)) = self.sample_range(sample) else {
            return;
        };
        if self.decoder_period_units().is_none() {
            return;
        }

        let voice_mask = command >> 4;
        let Ok(base_offset) = u32::try_from(start) else {
            return;
        };
        let Some(nibble_count) = end
            .checked_sub(start)
            .and_then(|distance| distance.checked_add(1))
            .and_then(|bytes| bytes.checked_mul(2))
        else {
            return;
        };
        let Ok(nibble_count) = u32::try_from(nibble_count) else {
            return;
        };
        for index in 0..OKI_VOICE_COUNT {
            if voice_mask & (1 << index) != 0 && !self.voices[index].playing {
                self.voices[index] = Voice {
                    playing: true,
                    base_offset,
                    nibble_index: 0,
                    nibble_count,
                    signal: 0,
                    step_index: 0,
                    volume_index: command & 0x0F,
                    holding_output: false,
                };
            }
        }
    }

    pub fn write_command(&mut self, command: u8) {
        if let Some(sample) = self.pending_sample.take() {
            self.start_voices(sample, command);
        } else if command & 0x80 != 0 {
            self.pending_sample = Some(command & 0x7F);
        } else {
            let stop_mask = command >> 3;
            for index in 0..OKI_VOICE_COUNT {
                if stop_mask & (1 << index) != 0 {
                    self.voices[index].playing = false;
                    self.voices[index].holding_output = false;
                }
            }
        }
    }

    pub(super) fn active_voice_count(&self) -> usize {
        self.voices.iter().filter(|voice| voice.playing).count()
    }

    fn clock_voice(&mut self, index: usize) -> bool {
        let voice = self.voices[index];
        if !voice.playing || voice.nibble_index >= voice.nibble_count {
            return false;
        }
        let (Ok(base_offset), Ok(nibble_offset)) = (
            usize::try_from(voice.base_offset),
            usize::try_from(voice.nibble_index / 2),
        ) else {
            self.voices[index].playing = false;
            return false;
        };
        let Some(address) = base_offset.checked_add(nibble_offset) else {
            self.voices[index].playing = false;
            return false;
        };
        let Some(byte) = self.rom_byte(address) else {
            self.voices[index].playing = false;
            return false;
        };
        let nibble = if voice.nibble_index.is_multiple_of(2) {
            byte >> 4
        } else {
            byte & 0x0F
        };

        let voice = &mut self.voices[index];
        voice.clock_adpcm(nibble);
        let Some(next_nibble) = voice.nibble_index.checked_add(1) else {
            voice.playing = false;
            voice.holding_output = false;
            return false;
        };
        voice.nibble_index = next_nibble;
        voice.holding_output = true;
        if voice.nibble_index >= voice.nibble_count {
            voice.playing = false;
        }
        true
    }

    fn clock_decoder(&mut self) {
        for index in 0..OKI_VOICE_COUNT {
            if self.voices[index].playing {
                self.clock_voice(index);
            } else {
                self.voices[index].holding_output = false;
            }
        }
    }

    /// The stream sample of the decoder tick that just ran.
    fn stream_sample(&self) -> f32 {
        self.voices
            .iter()
            .filter(|voice| voice.holding_output)
            .map(|voice| f32::from(voice.signal) * voice.volume() / 2048.0)
            .sum::<f32>()
    }

    fn next_output_sample(&mut self) -> f32 {
        let Some(period) = self.decoder_period_units() else {
            return 0.0;
        };
        self.decoder_clock_accumulator = self
            .decoder_clock_accumulator
            .saturating_add(MSM6295_CLOCK_HZ);
        while self.decoder_clock_accumulator >= period {
            self.decoder_clock_accumulator -= period;
            self.clock_decoder();
            self.history.rotate_left(1);
            self.history[HISTORY_LEN - 1] = self.stream_sample();
        }
        let phase = self.decoder_clock_accumulator as f64 / period as f64;
        interpolate(&self.history, phase as f32)
    }

    fn queue_output_samples(&mut self, count: usize) {
        let max_queued_samples = self.max_queued_samples();
        for _ in 0..count {
            let sample = self.next_output_sample();
            if max_queued_samples == 0 {
                continue;
            }
            if self.queued_samples.len() == max_queued_samples {
                self.queued_samples.pop_front();
            }
            self.queued_samples.push_back(sample);
        }
    }

    pub(super) fn advance_cycles(&mut self, cycles: u32) {
        if cycles == 0 || self.sample_rate == 0 || self.timebase_hz == 0 {
            return;
        }
        let scaled = self
            .output_cycle_remainder
            .saturating_add(u64::from(cycles) * u64::from(self.sample_rate));
        let timebase = u64::from(self.timebase_hz);
        self.output_cycle_remainder = scaled % timebase;
        let output_count = usize::try_from(scaled / timebase).unwrap_or(usize::MAX);
        self.queue_output_samples(output_count);
    }

    /// Writes the queued output samples (stream units) into `output`, zero
    /// past the queue, and counts the nonzero ones.
    pub(super) fn write_samples(&mut self, output: &mut [f32]) -> usize {
        let mut nonzero_sample_count = 0;
        for output_sample in output {
            *output_sample = self.queued_samples.pop_front().unwrap_or(0.0);
            if *output_sample != 0.0 {
                nonzero_sample_count += 1;
            }
        }
        nonzero_sample_count
    }

    #[cfg(test)]
    pub fn generate_samples(&mut self, count: usize) -> Vec<f32> {
        self.queue_output_samples(count);
        let mut output = vec![0.0; count];
        self.write_samples(&mut output);
        output
    }
}

fn within(sample: f32, peak: f32) -> bool {
    sample.is_finite() && (-peak..=peak).contains(&sample)
}

#[cfg(test)]
mod tests;
