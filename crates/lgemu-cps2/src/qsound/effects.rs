const MAX_FILTER_TAPS: usize = 95;
const DELAY_LINE_SAMPLES: usize = 51;
const ECHO_LINE_SAMPLES: usize = 1024;

#[derive(Clone, Copy, Debug, Default, serde::Serialize, serde::Deserialize)]
pub(super) struct PcmVoice {
    pub(super) bank: u16,
    pub(super) address: i16,
    pub(super) phase: u16,
    pub(super) rate: u16,
    pub(super) loop_length: i16,
    pub(super) end_address: i16,
    pub(super) volume: i16,
    pub(super) echo: i16,
}

impl PcmVoice {
    pub(super) fn render(
        &mut self,
        read_sample: impl FnOnce(u16, i16) -> i16,
        echo_output: &mut i32,
    ) -> i16 {
        let output = ((i32::from(self.volume) * i32::from(read_sample(self.bank, self.address)))
            >> 14) as i16;
        *echo_output = echo_output.wrapping_add(
            i32::from(output)
                .wrapping_mul(i32::from(self.echo))
                .wrapping_shl(2),
        );

        let packed_position = (i32::from(self.address) << 12) | i32::from(self.phase >> 4);
        let mut next = i32::from(self.rate).wrapping_add(packed_position);
        if (next >> 12) >= i32::from(self.end_address) {
            next = next.wrapping_sub(i32::from(self.loop_length) << 12);
        }
        next = next.clamp(-0x0800_0000, 0x07ff_ffff);
        self.address = (next >> 12) as i16;
        self.phase = next.wrapping_shl(4) as u16;
        output
    }
}

#[derive(Clone, Copy, Debug, Default, serde::Serialize, serde::Deserialize)]
pub(super) struct AdpcmVoice {
    pub(super) start_address: u16,
    pub(super) end_address: u16,
    pub(super) bank: u16,
    pub(super) volume: i16,
    pub(super) start_flag: u16,
    current_volume: i16,
    step_size: i16,
    current_address: u16,
}

impl AdpcmVoice {
    pub(super) fn valid_state(&self) -> bool {
        (0..=2000).contains(&self.step_size)
    }
    pub(super) fn render(
        &mut self,
        read_sample: impl FnOnce(u16, i16) -> i16,
        step_multiplier: impl FnOnce(i8) -> u16,
        mut current_sample: i16,
        nibble: u8,
    ) -> i16 {
        let step = if nibble == 0 {
            if self.current_address == self.end_address {
                self.current_volume = 0;
            }
            if self.start_flag != 0 {
                current_sample = 0;
                self.start_flag = 0;
                self.step_size = 10;
                self.current_volume = self.volume;
                self.current_address = self.start_address;
            }
            let sample_byte = (read_sample(self.bank, self.current_address as i16) >> 8) as i8;
            sample_byte >> 4
        } else {
            let sample_byte = (read_sample(self.bank, self.current_address as i16) >> 8) as i8;
            self.current_address = self.current_address.wrapping_add(1);
            (sample_byte << 4) >> 4
        };

        let magnitude = 1 + i32::from(step).wrapping_shl(1).abs();
        let mut delta = (magnitude * i32::from(self.step_size)) >> 1;
        if step <= 0 {
            delta = -delta;
        }
        delta = (delta + i32::from(current_sample)).clamp(i32::from(i16::MIN), i32::from(i16::MAX));

        let next_step =
            i32::from(step_multiplier(step)).wrapping_mul(i32::from(self.step_size)) >> 6;
        self.step_size = next_step.clamp(1, 2000) as i16;
        (delta.wrapping_mul(i32::from(self.current_volume)) >> 16) as i16
    }
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub(super) struct Fir {
    tap_count: usize,
    delay_position: usize,
    pub(super) table_position: u16,
    #[serde(with = "langameos_codec::serde_array")]
    taps: [i16; MAX_FILTER_TAPS],
    #[serde(with = "langameos_codec::serde_array")]
    delay_line: [i16; MAX_FILTER_TAPS],
}

impl Default for Fir {
    fn default() -> Self {
        Self {
            tap_count: 0,
            delay_position: 0,
            table_position: 0,
            taps: [0; MAX_FILTER_TAPS],
            delay_line: [0; MAX_FILTER_TAPS],
        }
    }
}

impl Fir {
    pub(super) fn valid_state(&self) -> bool {
        (self.tap_count == 0 || (2..=MAX_FILTER_TAPS).contains(&self.tap_count))
            && self.delay_position < self.tap_count.saturating_sub(1).max(1)
    }
    pub(super) fn load_taps(&mut self, count: usize, read: impl Fn(u16) -> u16) {
        debug_assert!((2..=MAX_FILTER_TAPS).contains(&count));
        self.delay_position = 0;
        self.tap_count = count;
        for index in 0..count {
            self.taps[index] = read(self.table_position.wrapping_add(index as u16)) as i16;
        }
    }

    pub(super) fn apply(&mut self, input: i16) -> i32 {
        if self.tap_count < 2 {
            return 0;
        }
        let history_length = self.tap_count - 1;
        let mut output = 0_i32;
        if self.delay_position < history_length {
            // One full turn of the circular history from `delay_position`: the
            // oldest samples first, then the wrapped ones, in the same order
            // and back at the same position.
            let (wrapped, oldest) = self.delay_line[..history_length].split_at(self.delay_position);
            for (&tap, &sample) in self.taps.iter().zip(oldest.iter().chain(wrapped)) {
                output = output.wrapping_sub(
                    i32::from(tap)
                        .wrapping_mul(i32::from(sample))
                        .wrapping_shl(2),
                );
            }
        } else {
            for tap in 0..history_length {
                output = output.wrapping_sub(
                    i32::from(self.taps[tap])
                        .wrapping_mul(i32::from(self.delay_line[self.delay_position]))
                        .wrapping_shl(2),
                );
                self.delay_position += 1;
                if self.delay_position >= history_length {
                    self.delay_position = 0;
                }
            }
        }
        output = output.wrapping_sub(
            i32::from(self.taps[history_length])
                .wrapping_mul(i32::from(input))
                .wrapping_shl(2),
        );
        self.delay_line[self.delay_position] = input;
        self.delay_position += 1;
        if self.delay_position >= history_length {
            self.delay_position = 0;
        }
        output
    }
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub(super) struct Delay {
    pub(super) delay: i16,
    pub(super) volume: i16,
    write_position: usize,
    read_position: usize,
    #[serde(with = "langameos_codec::serde_array")]
    delay_line: [i16; DELAY_LINE_SAMPLES],
}

impl Default for Delay {
    fn default() -> Self {
        Self {
            delay: 0,
            volume: 0,
            write_position: 0,
            read_position: 0,
            delay_line: [0; DELAY_LINE_SAMPLES],
        }
    }
}

impl Delay {
    pub(super) fn valid_state(&self) -> bool {
        self.write_position < DELAY_LINE_SAMPLES && self.read_position < DELAY_LINE_SAMPLES
    }
    pub(super) fn apply(&mut self, input: i32) -> i32 {
        // Indexing first bounds both positions below the line length, so a
        // compare-and-reset is the same wrap as the remainder.
        self.delay_line[self.write_position] = (input >> 16) as i16;
        self.write_position += 1;
        if self.write_position == DELAY_LINE_SAMPLES {
            self.write_position = 0;
        }
        let output = i32::from(self.delay_line[self.read_position]) * i32::from(self.volume);
        self.read_position += 1;
        if self.read_position == DELAY_LINE_SAMPLES {
            self.read_position = 0;
        }
        output
    }

    pub(super) fn update_read_position(&mut self) {
        let position = self.write_position as i32 - i32::from(self.delay);
        self.read_position = position.rem_euclid(DELAY_LINE_SAMPLES as i32) as usize;
    }
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub(super) struct Echo {
    pub(super) end_position: u16,
    pub(super) feedback: i16,
    length: usize,
    last_sample: i16,
    #[serde(with = "langameos_codec::serde_array")]
    delay_line: [i16; ECHO_LINE_SAMPLES],
    delay_position: usize,
}

impl Default for Echo {
    fn default() -> Self {
        Self {
            end_position: 0,
            feedback: 0,
            length: 0,
            last_sample: 0,
            delay_line: [0; ECHO_LINE_SAMPLES],
            delay_position: 0,
        }
    }
}

impl Echo {
    pub(super) fn valid_state(&self) -> bool {
        self.length <= ECHO_LINE_SAMPLES && self.delay_position < ECHO_LINE_SAMPLES
    }
    pub(super) fn set_length(&mut self, value: i16) {
        self.length = usize::from(value.clamp(0, ECHO_LINE_SAMPLES as i16) as u16);
    }

    pub(super) fn apply(&mut self, input: i32) -> i16 {
        let delayed = self.delay_line[self.delay_position];
        let averaged = (i32::from(delayed) + i32::from(self.last_sample)) >> 1;
        self.last_sample = delayed;
        let next = input.wrapping_add(
            averaged
                .wrapping_mul(i32::from(self.feedback))
                .wrapping_shl(2),
        );
        self.delay_line[self.delay_position] = (next >> 16) as i16;
        self.delay_position += 1;
        if self.length == 0 || self.delay_position >= self.length {
            self.delay_position = 0;
        }
        averaged as i16
    }
}

#[cfg(test)]
mod tests {
    use super::Echo;

    #[test]
    fn echo_length_shrink_uses_the_current_cursor_for_one_sample_before_wrapping() {
        let mut echo = Echo::default();
        echo.set_length(4);
        echo.delay_position = 3;
        echo.delay_line[3] = 100;

        echo.set_length(1);

        assert_eq!(echo.apply(0), 50);
        assert_eq!(echo.delay_position, 0);
    }
}
