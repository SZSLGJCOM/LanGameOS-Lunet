use super::*;

const MAX_MSM6295_STATE_BYTES: usize = 1024 * 1024;

const SAMPLE_START: usize = 0x100;

fn write_u24(rom: &mut [u8], offset: usize, value: usize) {
    rom[offset] = ((value >> 16) & 0xFF) as u8;
    rom[offset + 1] = ((value >> 8) & 0xFF) as u8;
    rom[offset + 2] = (value & 0xFF) as u8;
}

fn sample_rom_at(start: usize, data: &[u8]) -> Vec<u8> {
    assert!(data.len() >= 2);
    let end = start + data.len() - 1;
    let mut rom = vec![0; (end + 1).max(0x400)];
    write_u24(&mut rom, 0, start);
    write_u24(&mut rom, 3, end);
    rom[start..=end].copy_from_slice(data);
    rom
}

fn sample_rom(data: &[u8]) -> Vec<u8> {
    sample_rom_at(SAMPLE_START, data)
}

fn start_sample(oki: &mut Msm6295, voice_mask: u8, volume: u8) {
    oki.write_command(0x80);
    oki.write_command((voice_mask << 4) | (volume & 0x0F));
}

#[test]
fn two_byte_start_and_stop_commands_follow_chip_bit_layout() {
    let mut oki = Msm6295::new(sample_rom(&[0x77; 4]), 44_100);

    oki.write_command(0x80);
    assert_eq!(oki.read_status(), 0xF0);
    assert_eq!(oki.active_voice_count(), 0);
    assert_eq!(oki.export_state().pending_sample, Some(0));

    oki.write_command(0x10);
    assert_eq!(oki.read_status(), 0xF1);
    oki.write_command(0x00);
    assert_eq!(oki.read_status(), 0xF1);
    oki.write_command(0x08);
    assert_eq!(oki.read_status(), 0xF0);
}

#[test]
fn one_start_transaction_can_address_all_four_independent_voices() {
    let mut oki = Msm6295::new(sample_rom(&[0x77; 16]), 44_100);
    start_sample(&mut oki, 0x0F, 0);
    assert_eq!(oki.read_status(), 0xFF);
    assert_eq!(oki.active_voice_count(), 4);

    oki.write_command(0x28);
    assert_eq!(oki.read_status(), 0xFA);
    oki.write_command(0x50);
    assert_eq!(oki.read_status(), 0xF0);
}

#[test]
fn pending_start_always_consumes_the_next_byte() {
    let mut oki = Msm6295::new(sample_rom(&[0x77; 4]), 44_100);
    oki.write_command(0x80);
    oki.write_command(0x81);

    assert_eq!(oki.read_status(), 0xF8);
    assert_eq!(oki.export_state().pending_sample, None);
    assert_eq!(oki.export_state().voices[3].volume_index, 1);
}

#[test]
fn sample_table_uses_three_byte_inclusive_addresses() {
    let start = 0x1_0020;
    let mut oki = Msm6295::new(sample_rom_at(start, &[0x12, 0x34, 0x56]), 44_100);
    start_sample(&mut oki, 1, 0);

    let voice = oki.export_state().voices[0];
    assert_eq!(voice.base_offset, u32::try_from(start).unwrap());
    assert_eq!(voice.nibble_count, 6);
}

#[test]
fn truncated_reversed_and_unmapped_sample_tables_do_not_start() {
    let mut truncated = Msm6295::new(vec![0; 5], 44_100);
    start_sample(&mut truncated, 1, 0);
    assert_eq!(truncated.active_voice_count(), 0);
    assert_eq!(truncated.export_state().pending_sample, None);

    let mut reversed_rom = vec![0; 0x400];
    write_u24(&mut reversed_rom, 0, 0x120);
    write_u24(&mut reversed_rom, 3, 0x110);
    let mut reversed = Msm6295::new(reversed_rom, 44_100);
    start_sample(&mut reversed, 1, 0);
    assert_eq!(reversed.active_voice_count(), 0);

    let mut unmapped_rom = vec![0; 0x400];
    write_u24(&mut unmapped_rom, 0, 0x3_FFFE);
    write_u24(&mut unmapped_rom, 3, 0x3_FFFF);
    let mut unmapped = Msm6295::new(unmapped_rom, 44_100);
    start_sample(&mut unmapped, 1, 0);
    assert_eq!(unmapped.active_voice_count(), 0);
}

#[test]
fn adpcm_predictor_and_step_index_match_approved_reference_sequence() {
    let mut voice = Voice::default();
    let nibbles = [0, 1, 2, 7, 8, 15, 4, 5, 6, 3];
    let expected = [
        (2, 0),
        (8, 0),
        (18, 0),
        (48, 8),
        (44, 7),
        (-12, 15),
        (62, 17),
        (172, 21),
        (363, 27),
        (545, 26),
    ];

    for (nibble, (signal, step_index)) in nibbles.into_iter().zip(expected) {
        assert_eq!(voice.clock_adpcm(nibble), signal);
        assert_eq!(voice.step_index, step_index);
    }
}

#[test]
fn decoder_reads_high_nibble_before_low_nibble() {
    let mut oki = Msm6295::new(sample_rom(&[0x17, 0x00]), 44_100);
    start_sample(&mut oki, 1, 0);

    assert!(oki.clock_voice(0));
    assert_eq!(oki.export_state().voices[0].signal, 6);
    assert!(oki.clock_voice(0));
    assert_eq!(oki.export_state().voices[0].signal, 36);
}

#[test]
fn pin7_changes_decode_rate_without_rewriting_voice_state() {
    let rom = sample_rom(&[0x77; 64]);
    let mut high = Msm6295::new(rom.clone(), 44_100);
    let mut low = Msm6295::new(rom, 44_100);
    low.set_pin7(false);
    start_sample(&mut high, 1, 0);
    start_sample(&mut low, 1, 0);

    high.advance_cycles(5_000);
    low.advance_cycles(5_000);

    assert!(high.export_state().voices[0].nibble_index > low.export_state().voices[0].nibble_index);
    assert!(high.decoder_period_units().unwrap() < low.decoder_period_units().unwrap());
    assert!(!low.export_state().pin7_high);
}

#[test]
fn pin7_change_consumes_existing_phase_once() {
    let mut oki = Msm6295::new(sample_rom(&[0x77; 64]), 44_100);
    oki.set_pin7(false);
    start_sample(&mut oki, 1, 0);
    oki.queue_output_samples(6);
    assert_eq!(oki.export_state().voices[0].nibble_index, 0);

    oki.set_pin7(true);
    assert_eq!(oki.export_state().voices[0].nibble_index, 1);
    oki.queue_output_samples(1);
    assert_eq!(oki.export_state().voices[0].nibble_index, 1);
}

#[test]
fn chip_time_completes_short_voice_before_pcm_is_pulled() {
    let mut oki = Msm6295::new(sample_rom(&[0x77; 2]), 44_100);
    start_sample(&mut oki, 1, 0);
    assert_eq!(oki.read_status(), 0xF1);

    oki.advance_cycles(3_000);

    assert_eq!(oki.read_status(), 0xF0);
    assert_eq!(oki.export_state().voices[0].nibble_index, 4);
    assert!(!oki.queued_samples.is_empty());
    let voice_before_pull = oki.export_state().voices[0];
    let mut output = vec![0.0; oki.queued_samples.len()];
    assert!(oki.write_samples(&mut output) > 0);
    assert_eq!(oki.export_state().voices[0], voice_before_pull);
}

#[test]
fn pcm_evidence_counts_real_nonzero_output_not_commands() {
    let rom = sample_rom(&[0x77; 32]);
    let mut audible = Msm6295::new(rom.clone(), 44_100);
    let mut silent_volume = Msm6295::new(rom, 44_100);
    start_sample(&mut audible, 1, 0);
    start_sample(&mut silent_volume, 1, 9);

    let mut audible_output = [0.0; 16];
    let mut silent_output = [0.0; 16];
    audible.queue_output_samples(audible_output.len());
    silent_volume.queue_output_samples(silent_output.len());
    assert!(audible.write_samples(&mut audible_output) > 0);
    assert_eq!(silent_volume.write_samples(&mut silent_output), 0);
    assert_eq!(silent_volume.active_voice_count(), 1);
    assert!(silent_output.iter().all(|sample| *sample == 0.0));
}

#[test]
fn playback_finishes_at_inclusive_table_end() {
    let mut oki = Msm6295::new(sample_rom(&[0x11, 0x11]), 44_100);
    start_sample(&mut oki, 1, 0);
    oki.generate_samples(64);

    let voice = oki.export_state().voices[0];
    assert!(!voice.playing);
    assert_eq!(voice.nibble_index, 4);
    assert_eq!(oki.read_status(), 0xF0);
}

#[test]
fn clone_and_save_state_share_rom_but_keep_transactional_runtime() {
    let mut source = Msm6295::new(sample_rom(&[0x77; 16]), 44_100);
    start_sample(&mut source, 0b0101, 2);
    source.queue_output_samples(12);
    let state = source.export_state();
    let encoded =
        crate::serde_helpers::encode_bounded::<MAX_MSM6295_STATE_BYTES, _>(&state).unwrap();
    let decoded: Msm6295State =
        crate::serde_helpers::decode_bounded::<MAX_MSM6295_STATE_BYTES, _>(&encoded).unwrap();

    let mut reusable = state.clone();
    let queue_pointer = reusable.queued_samples.as_ptr();
    source.export_state_into(&mut reusable);
    assert_eq!(reusable.queued_samples.as_ptr(), queue_pointer);
    assert_eq!(reusable, state);

    let cloned = source.clone();
    assert!(Arc::ptr_eq(&source.rom, &cloned.rom));
    assert_eq!(cloned.export_state(), state);

    let mut target = Msm6295::new(sample_rom(&[0x88; 16]), 44_100);
    let target_rom = Arc::clone(&target.rom);
    target.import_state(&decoded).unwrap();
    assert!(Arc::ptr_eq(&target_rom, &target.rom));
    assert_eq!(target.export_state(), state);
}

#[test]
fn invalid_state_is_rejected_without_partial_mutation() {
    let mut oki = Msm6295::new(sample_rom(&[0x77; 16]), 44_100);
    start_sample(&mut oki, 1, 0);
    oki.generate_samples(8);
    let before = oki.export_state();

    let mut invalid_pending = before.clone();
    invalid_pending.pending_sample = Some(0x80);
    let mut invalid_decoder_clock = before.clone();
    invalid_decoder_clock.decoder_clock_accumulator =
        oki.decoder_period_units().expect("nonzero sample rate");
    let mut invalid_output_clock = before.clone();
    invalid_output_clock.output_cycle_remainder = u64::from(oki.timebase_hz);
    let mut invalid_queue = before.clone();
    invalid_queue.queued_samples.push(f32::NAN);
    let mut invalid_step = before.clone();
    invalid_step.voices[0].step_index = 49;
    let mut invalid_signal = before.clone();
    invalid_signal.voices[0].signal = 2048;
    let mut invalid_cursor = before.clone();
    invalid_cursor.voices[0].nibble_index = invalid_cursor.voices[0].nibble_count + 1;

    for invalid in [
        invalid_pending,
        invalid_decoder_clock,
        invalid_output_clock,
        invalid_queue,
        invalid_step,
        invalid_signal,
        invalid_cursor,
    ] {
        assert!(oki.import_state(&invalid).is_err());
        assert_eq!(oki.export_state(), before);
    }
}

#[test]
fn pcm_queue_is_bounded_and_oversized_saved_state_is_rejected() {
    let mut newest_wins = Msm6295::new(Vec::new(), 1);
    newest_wins.queued_samples.extend([0.25, -0.5]);
    newest_wins.queue_output_samples(1);
    assert_eq!(
        newest_wins
            .queued_samples
            .iter()
            .copied()
            .collect::<Vec<_>>(),
        [-0.5, 0.0]
    );

    let mut oki = Msm6295::new(Vec::new(), 100);
    let maximum = oki.max_queued_samples();
    oki.queue_output_samples(maximum + 17);
    assert_eq!(oki.queued_samples.len(), maximum);
    oki.validate_state(&oki.export_state()).unwrap();

    let before = oki.export_state();
    let mut oversized = before.clone();
    oversized.queued_samples.push(0.0);
    assert!(oki.import_state(&oversized).is_err());
    assert_eq!(oki.export_state(), before);
}

#[test]
fn empty_rom_and_zero_output_rate_consume_commands_without_phantom_voices() {
    let mut empty = Msm6295::new(Vec::new(), 44_100);
    start_sample(&mut empty, 1, 0);
    assert_eq!(empty.active_voice_count(), 0);
    empty.validate_state(&empty.export_state()).unwrap();

    let mut zero_rate = Msm6295::new(sample_rom(&[0x77; 4]), 0);
    start_sample(&mut zero_rate, 1, 0);
    assert_eq!(zero_rate.active_voice_count(), 0);
    zero_rate.validate_state(&zero_rate.export_state()).unwrap();
}

#[test]
fn rom_offset_is_applied_without_copying_rom() {
    let prefix = 0x80;
    let sample = sample_rom(&[0x77; 4]);
    let mut combined = vec![0; prefix + sample.len()];
    combined[prefix..].copy_from_slice(&sample);
    let shared: Arc<[u8]> = Arc::from(combined);
    let mut oki = Msm6295::from_shared_rom(Arc::clone(&shared), prefix, 44_100, 3_579_545);
    start_sample(&mut oki, 1, 0);

    assert_eq!(oki.active_voice_count(), 1);
    assert!(Arc::ptr_eq(&shared, &oki.rom));
    assert!(oki.generate_samples(32).iter().any(|sample| *sample != 0.0));
}

#[test]
fn serialized_runtime_state_excludes_rom_bytes() {
    let short = Msm6295::new(vec![0x11; 0x400], 44_100);
    let long = Msm6295::new(vec![0x22; 0x80_000], 44_100);
    assert_eq!(
        crate::serde_helpers::encode_bounded::<MAX_MSM6295_STATE_BYTES, _>(&short.export_state())
            .unwrap(),
        crate::serde_helpers::encode_bounded::<MAX_MSM6295_STATE_BYTES, _>(&long.export_state())
            .unwrap()
    );
}

#[test]
fn output_interpolates_between_decoder_ticks_after_mame_latency() {
    // A run of `7` nibbles ramps the stream up by a larger step every tick
    // (132 us, 5.8 output samples at 44.1 kHz) until the 2047 ceiling.
    let mut oki = Msm6295::new(sample_rom(&[0x77; 64]), 44_100);
    start_sample(&mut oki, 1, 0);
    let output = oki.generate_samples(64);

    // MAME's resampler reads the four samples before the newest one, so the
    // first voice sample shows two ticks late, entering as the outer point
    // with its small negative weight.
    let first = output.iter().position(|sample| *sample != 0.0).unwrap();
    assert!((10..=13).contains(&first), "{first} {output:?}");
    assert!(output[first] < 0.0, "{output:?}");
    // Between ticks the output moves along the curve instead of holding the
    // newest tick's value.
    let ramp = &output[first + 8..first + 32];
    assert!(ramp.windows(2).all(|pair| pair[1] > pair[0]), "{ramp:?}");
}
