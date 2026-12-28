use super::*;
use lgemu_ym2151::Ym2151;
use lgemu_z80::Z80Bus;

const SAMPLE_RATE: u32 = 44_100;
const SAMPLE_START: usize = 0x100;
const MAX_SOUND_STATE_BYTES: usize = 1024 * 1024;
pub(super) const YM_TIMER_A_STATUS: u8 = 0x01;
pub(super) const YM_TIMER_A_LOAD_AND_ENABLE: u8 = 0x05;

fn shared(bytes: Vec<u8>) -> Arc<[u8]> {
    Arc::from(bytes)
}

pub(super) fn blank_sound() -> CpsSound {
    CpsSound::from_roms(shared(vec![0; 0x18_000]), shared(Vec::new()), SAMPLE_RATE)
}

pub(super) fn sound_with_program(program: &[u8]) -> CpsSound {
    let mut audio_rom = vec![0; 0x18_000];
    audio_rom[..program.len()].copy_from_slice(program);
    CpsSound::from_roms(shared(audio_rom), shared(Vec::new()), SAMPLE_RATE)
}

fn write_u24(bytes: &mut [u8], offset: usize, value: usize) {
    bytes[offset] = ((value >> 16) & 0xff) as u8;
    bytes[offset + 1] = ((value >> 8) & 0xff) as u8;
    bytes[offset + 2] = (value & 0xff) as u8;
}

pub(super) fn sample_rom(data: &[u8]) -> Arc<[u8]> {
    assert!(data.len() >= 2);
    let end = SAMPLE_START + data.len() - 1;
    let mut rom = vec![0; (end + 1).max(0x400)];
    write_u24(&mut rom, 0, SAMPLE_START);
    write_u24(&mut rom, 3, end);
    rom[SAMPLE_START..=end].copy_from_slice(data);
    shared(rom)
}

fn assert_state_rejected_transactionally(
    mut sound: CpsSound,
    mutate: impl FnOnce(&mut CpsSoundState),
    expected: &str,
) {
    sound.step_cycles(64);
    let before =
        crate::serde_helpers::encode_bounded::<MAX_SOUND_STATE_BYTES, _>(&sound.export_state())
            .unwrap();
    let mut invalid = sound.export_state();
    mutate(&mut invalid);
    let error = sound.import_state(&invalid).unwrap_err();
    assert!(error.contains(expected), "{error}");
    assert_eq!(
        crate::serde_helpers::encode_bounded::<MAX_SOUND_STATE_BYTES, _>(&sound.export_state())
            .unwrap(),
        before
    );
}

#[test]
fn exact_frame_budget_and_reset_vector_execute_on_the_z80() {
    assert_eq!(Z80_CYCLES_PER_FRAME, 60_022);

    let mut program = vec![0; 0x20];
    program[0..3].copy_from_slice(&[0xc3, 0x10, 0x00]);
    program[0x10..0x12].copy_from_slice(&[0x00, 0x76]);
    let mut sound = sound_with_program(&program);

    assert_eq!(sound.pc(), 0);
    assert_eq!(sound.step_cycles(64), 64);
    assert_eq!(sound.pc(), 0x12);
    assert_eq!(sound.cycle_count_for_test(), 64);
}

#[test]
fn z80_memory_map_uses_fixed_banked_ram_and_open_bus_regions() {
    let mut audio_rom = vec![0; 0x18_000];
    audio_rom[0] = 0x11;
    audio_rom[0x7fff] = 0x22;
    audio_rom[0x10_000] = 0x33;
    audio_rom[0x13_fff] = 0x44;
    audio_rom[0x14_000] = 0x55;
    audio_rom[0x17_fff] = 0x66;
    let mut memory = Z80Memory::new(shared(audio_rom), shared(Vec::new()), SAMPLE_RATE);

    assert_eq!(memory.read_byte(0x0000), 0x11);
    assert_eq!(memory.read_byte(0x7fff), 0x22);
    assert_eq!(memory.read_byte(0x8000), 0x33);
    assert_eq!(memory.read_byte(0xbfff), 0x44);
    memory.write_byte(0xf004, 0x03);
    assert_eq!(memory.read_byte(0x8000), 0x55);
    assert_eq!(memory.read_byte(0xbfff), 0x66);

    memory.write_byte(0xd000, 0xa5);
    memory.write_byte(0xd7ff, 0x5a);
    assert_eq!(memory.read_byte(0xd000), 0xa5);
    assert_eq!(memory.read_byte(0xd7ff), 0x5a);
    assert_eq!(memory.read_byte(0xc000), 0xff);
    assert_eq!(memory.read_byte(0xd800), 0xff);

    memory.write_byte(0x0000, 0xee);
    assert_eq!(memory.read_byte(0x0000), 0x11);
    memory.output_port(0xf004, 0).unwrap();
    assert_eq!(memory.audio_bank, 1);
    assert_eq!(memory.input_port(0xf001).unwrap(), 0xff);
}

#[test]
fn research_bank_recorder_preserves_z80_execution_and_records_a_mapped_bank_read() {
    let program = [
        0x3e, 0x03, // LD A,03: raw value selects bank 1
        0x32, 0x04, 0xf0, // LD (F004),A
        0xc3, 0x00, 0x80, // JP 8000
    ];
    let mut audio_rom = vec![0; 0x18_000];
    audio_rom[..program.len()].copy_from_slice(&program);
    audio_rom[0x14_000] = 0x76; // HALT at bank 1's window base

    let mut ordinary = CpsSound::from_roms(shared(audio_rom), shared(Vec::new()), SAMPLE_RATE);
    let mut observed = ordinary.clone();
    let ordinary_evidence = ordinary.step_cycles_with_evidence(64);
    let mut recorder = CpsResearchZ80AudioBankRecorder::default();
    let observed_evidence =
        observed.step_cycles_with_research_z80_audio_bank_recorder(64, &mut recorder);

    assert_eq!(observed_evidence, ordinary_evidence);
    assert_eq!(
        crate::serde_helpers::encode_bounded::<MAX_SOUND_STATE_BYTES, _>(&observed.export_state())
            .unwrap(),
        crate::serde_helpers::encode_bounded::<MAX_SOUND_STATE_BYTES, _>(&ordinary.export_state())
            .unwrap()
    );

    let observation = recorder.snapshot();
    assert_eq!(observation.f004_write_count, 1);
    assert_eq!(
        observation.f004_writes,
        vec![CpsResearchZ80AudioBankWriteObservation {
            raw_value: 0x03,
            previous_bank: 0,
            selected_bank: 1,
        }]
    );
    assert_eq!(observation.bank_window_pc_entry_count, 1);
    assert_eq!(observation.bank_window_pc_entries, vec![0x8000]);
    assert!(observation.banked_rom_read_count > 0);
    assert_eq!(observation.banked_rom_miss_count, 0);
    assert_eq!(
        observation.banked_rom_reads.first(),
        Some(&CpsResearchZ80BankedReadObservation {
            address: 0x8000,
            bank: 1,
            source_offset: 0x14_000,
            missing: false,
        })
    );
}

#[test]
fn research_bank_recorder_marks_selected_source_outside_the_audio_image() {
    let program = [
        0x3e, 0x03, // LD A,03: raw value selects bank 1
        0x32, 0x04, 0xf0, // LD (F004),A
        0xc3, 0x00, 0x80, // JP 8000
    ];
    let mut audio_rom = vec![0; 0x14_000];
    audio_rom[..program.len()].copy_from_slice(&program);
    let mut sound = CpsSound::from_roms(shared(audio_rom), shared(Vec::new()), SAMPLE_RATE);
    let mut recorder = CpsResearchZ80AudioBankRecorder::default();

    sound.step_cycles_with_research_z80_audio_bank_recorder(64, &mut recorder);

    let observation = recorder.snapshot();
    assert!(observation.banked_rom_read_count > 0);
    assert!(observation.banked_rom_miss_count > 0);
    assert_eq!(
        observation.banked_rom_reads.first(),
        Some(&CpsResearchZ80BankedReadObservation {
            address: 0x8000,
            bank: 1,
            source_offset: 0x14_000,
            missing: true,
        })
    );
}

#[test]
fn latch_reads_preserve_data_and_count_each_real_notification_once() {
    let mut sound = blank_sound();

    assert_eq!(sound.memory.read_byte(0xf008), 0);
    assert_eq!(sound.sound_latch_consumptions(), (0, 0));

    sound.notify_sound_latch(0);
    sound.notify_sound_latch2(0x7a);
    assert!(!sound.cpu.state().non_maskable_interrupt_pending);
    assert_eq!(sound.memory.read_byte(0xf008), 0);
    assert_eq!(sound.memory.read_byte(0xf008), 0);
    assert_eq!(sound.memory.read_byte(0xf00a), 0x7a);
    assert_eq!(sound.memory.read_byte(0xf00a), 0x7a);
    assert_eq!(sound.sound_latch_consumptions(), (1, 1));

    sound.notify_sound_latch(0x42);
    assert_eq!(sound.memory.read_byte(0xf008), 0x42);
    assert_eq!(sound.memory.read_byte(0xf008), 0x42);
    assert_eq!(sound.sound_latch_consumptions(), (2, 1));
}

#[test]
fn z80_program_consumes_both_latches_without_an_nmi() {
    let program = [
        0x3a, 0x08, 0xf0, // LD A,(F008)
        0x32, 0x00, 0xd0, // LD (D000),A
        0x3a, 0x0a, 0xf0, // LD A,(F00A)
        0x32, 0x01, 0xd0, // LD (D001),A
        0x76, // HALT
    ];
    let mut sound = sound_with_program(&program);
    sound.notify_sound_latch(0x35);
    sound.notify_sound_latch2(0x79);

    sound.step_cycles(160);

    assert_eq!(sound.memory.read_byte(0xd000), 0x35);
    assert_eq!(sound.memory.read_byte(0xd001), 0x79);
    assert_eq!(sound.sound_latch_consumptions(), (1, 1));
    assert!(!sound.cpu.state().non_maskable_interrupt_pending);
}

#[test]
fn oki_f002_uses_two_byte_commands_and_produces_bounded_pcm() {
    let mut sound = CpsSound::from_roms(
        shared(vec![0; 0x18_000]),
        sample_rom(&[0x77; 32]),
        SAMPLE_RATE,
    );
    assert_eq!(sound.memory.read_byte(0xf002), 0xf0);
    assert_eq!(sound.memory.read_byte(0xf003), 0xff);

    sound.memory.write_byte(0xf002, 0x80);
    assert_eq!(sound.memory.read_byte(0xf002), 0xf0);
    sound.memory.write_byte(0xf002, 0x10);
    assert_eq!(sound.memory.read_byte(0xf002), 0xf1);
    assert_eq!(sound.active_oki_voice_count(), 1);
    sound.step_cycles(3_000);

    let mut samples = Vec::new();
    sound.begin_frame(64, 0);
    let evidence = sound.write_samples(&mut samples);
    assert_eq!(evidence.ym_nonzero_samples, 0);
    assert!(evidence.oki_nonzero_samples > 0);
    assert!(samples.iter().any(|sample| sample.abs() > 0.0));
    assert!(
        samples
            .iter()
            .all(|sample| sample.is_finite() && (-1.0..=1.0).contains(sample))
    );
}

#[test]
fn oki_status_advances_on_sound_time_and_pcm_pull_never_decodes_twice() {
    let mut sound = CpsSound::from_roms(
        shared(vec![0; 0x18_000]),
        sample_rom(&[0x77; 2]),
        SAMPLE_RATE,
    );
    sound.memory.write_byte(0xf002, 0x80);
    sound.memory.write_byte(0xf002, 0x10);
    assert_eq!(sound.memory.read_byte(0xf002), 0xf1);

    sound.step_cycles(3_000);

    assert_eq!(sound.memory.read_byte(0xf002), 0xf0);
    assert_eq!(sound.active_oki_voice_count(), 0);
    let samples = sound.generate_samples(64);
    assert!(samples.iter().any(|sample| *sample != 0.0));
    assert!(
        sound
            .generate_samples(64)
            .iter()
            .all(|sample| sample.to_bits() == 0)
    );
    assert_eq!(sound.memory.read_byte(0xf002), 0xf0);
}

#[test]
fn z80_f002_poll_observes_time_through_the_previous_instruction() {
    let program = [
        0x3e, 0x80, // LD A,80: select sample 0
        0x32, 0x02, 0xf0, // LD (F002),A
        0x3e, 0x10, // LD A,10: start voice 0 at volume 0
        0x32, 0x02, 0xf0, // LD (F002),A
        0x3a, 0x02, 0xf0, // poll: LD A,(F002)
        0xe6, 0x01, // AND 1
        0x20, 0xf9, // JR NZ,poll
        0x3e, 0x5a, // LD A,5A
        0x32, 0x00, 0xd0, // LD (D000),A
        0x76, // HALT
    ];
    let mut audio_rom = vec![0; 0x18_000];
    audio_rom[..program.len()].copy_from_slice(&program);
    let mut sound = CpsSound::from_roms(shared(audio_rom), sample_rom(&[0x77; 2]), SAMPLE_RATE);

    let step = sound.step_cycles_with_evidence(5_000);

    assert_eq!(step.oki_active_voice_peak, 1);
    assert_eq!(sound.memory.read_byte(0xd000), 0x5a);
    assert_eq!(sound.memory.read_byte(0xf002), 0xf0);
    assert_eq!(sound.active_oki_voice_count(), 0);
}

#[test]
fn zero_length_render_reuses_output_storage_without_advancing_chips() {
    let mut sound = blank_sound();
    let before =
        crate::serde_helpers::encode_bounded::<MAX_SOUND_STATE_BYTES, _>(&sound.export_state())
            .unwrap();
    let mut output = Vec::with_capacity(128);
    let pointer = output.as_ptr();
    sound.begin_frame(0, 0);
    let evidence = sound.write_samples(&mut output);

    assert_eq!(evidence, SoundMixEvidence::default());
    assert!(output.is_empty());
    assert_eq!(output.capacity(), 128);
    assert_eq!(output.as_ptr(), pointer);
    assert_eq!(
        crate::serde_helpers::encode_bounded::<MAX_SOUND_STATE_BYTES, _>(&sound.export_state())
            .unwrap(),
        before
    );
}

#[test]
fn clone_isolates_runtime_but_shares_immutable_audio_rom() {
    let mut source = blank_sound();
    source.notify_sound_latch(0x55);
    source.memory.write_byte(0xd000, 0x11);
    let mut cloned = source.clone();

    assert!(Arc::ptr_eq(
        &source.memory.audio_rom,
        &cloned.memory.audio_rom
    ));
    assert_eq!(cloned.memory.read_byte(0xf008), 0x55);
    cloned.memory.write_byte(0xd000, 0x22);

    assert_eq!(cloned.sound_latch_consumptions(), (1, 0));
    assert_eq!(source.sound_latch_consumptions(), (0, 0));
    assert_eq!(source.memory.read_byte(0xd000), 0x11);
    assert_eq!(cloned.memory.read_byte(0xd000), 0x22);
}

#[test]
fn save_load_roundtrip_preserves_pending_latches_timers_oki_and_elapsed_time() {
    let oki_rom = sample_rom(&[0x77; 64]);
    let mut source =
        CpsSound::from_roms(shared(vec![0; 0x18_000]), Arc::clone(&oki_rom), SAMPLE_RATE);
    source.notify_sound_latch(0);
    source.notify_sound_latch2(0x88);
    assert_eq!(source.memory.read_byte(0xf008), 0);
    source.memory.write_byte(0xf004, 1);
    source.memory.ym.write(0x10, 0xff);
    source.memory.ym.write(0x11, 0x03);
    source.memory.ym.write(0x14, YM_TIMER_A_LOAD_AND_ENABLE);
    source.memory.oki.write_command(0x80);
    source.memory.oki.write_command(0x10);
    source.step_cycles(16);

    let encoded =
        crate::serde_helpers::encode_bounded::<MAX_SOUND_STATE_BYTES, _>(&source.export_state())
            .unwrap();
    let decoded: CpsSoundState =
        crate::serde_helpers::decode_bounded::<MAX_SOUND_STATE_BYTES, _>(&encoded).unwrap();
    let mut restored = CpsSound::from_roms(
        shared(vec![0xff; 0x18_000]),
        Arc::clone(&oki_rom),
        SAMPLE_RATE,
    );
    restored.import_state(&decoded).unwrap();

    assert_eq!(
        crate::serde_helpers::encode_bounded::<MAX_SOUND_STATE_BYTES, _>(&restored.export_state())
            .unwrap(),
        encoded
    );
    assert_eq!(restored.sound_latch_consumptions(), (1, 0));
    assert_eq!(restored.memory.read_byte(0xf00a), 0x88);
    assert_eq!(restored.sound_latch_consumptions(), (1, 1));
    assert_eq!(restored.memory.audio_bank, 1);
    assert_eq!(restored.cycle_count_for_test(), 16);
    assert_eq!(restored.active_oki_voice_count(), 1);
}

#[test]
fn in_place_checkpoint_capture_reuses_owned_buffers() {
    let mut sound = blank_sound();
    let mut state = sound.export_state();
    let identity = state.buffer_identity();

    sound.notify_sound_latch(0x44);
    sound.step_cycles(32);
    sound.export_state_into(&mut state);

    assert_eq!(state.buffer_identity(), identity);
    assert_eq!(
        crate::serde_helpers::encode_bounded::<MAX_SOUND_STATE_BYTES, _>(&state).unwrap(),
        crate::serde_helpers::encode_bounded::<MAX_SOUND_STATE_BYTES, _>(&sound.export_state())
            .unwrap()
    );
}

#[test]
fn invalid_sound_state_is_rejected_transactionally() {
    assert_state_rejected_transactionally(
        blank_sound(),
        |state| state.io.work_ram.clear(),
        "work RAM",
    );
    assert_state_rejected_transactionally(
        blank_sound(),
        |state| state.io.audio_bank = 2,
        "audio ROM bank",
    );
    assert_state_rejected_transactionally(
        blank_sound(),
        |state| state.sample_rate = 48_000,
        "sample rate",
    );
    assert_state_rejected_transactionally(
        blank_sound(),
        |state| state.elapsed_cycles = 0,
        "elapsed cycles",
    );
    assert_state_rejected_transactionally(
        blank_sound(),
        |state| state.cpu.non_maskable_interrupt_pending = true,
        "unsupported NMI",
    );
    assert_state_rejected_transactionally(
        blank_sound(),
        |state| {
            state.cpu.iff1 = true;
            state.cpu.interrupt_mode = InterruptMode::Mode0;
            state.cpu.maskable_interrupt_pending = true;
        },
        "unsupported interrupt mode",
    );
    assert_state_rejected_transactionally(
        blank_sound(),
        |state| state.io.ym = Ym2151::new(48_000),
        "YM2151 state sample rate",
    );
    assert_state_rejected_transactionally(
        blank_sound(),
        |state| state.io.oki.output_cycle_remainder = 0,
        "does not match elapsed time",
    );
    assert_state_rejected_transactionally(
        blank_sound(),
        |state| state.io.ym = Ym2151::with_clock(SAMPLE_RATE, 4_000_000),
        "chip clock",
    );
}

#[test]
fn serialized_sound_state_size_is_independent_of_rom_size() {
    let small = CpsSound::from_roms(shared(vec![0; 0x100]), shared(vec![0; 0x100]), SAMPLE_RATE);
    let large = CpsSound::from_roms(
        shared(vec![0; 0x18_000]),
        shared(vec![0; 0x80_000]),
        SAMPLE_RATE,
    );

    assert_eq!(
        crate::serde_helpers::encoded_size_bounded::<MAX_SOUND_STATE_BYTES, _>(
            &small.export_state()
        )
        .unwrap(),
        crate::serde_helpers::encoded_size_bounded::<MAX_SOUND_STATE_BYTES, _>(
            &large.export_state()
        )
        .unwrap()
    );
}
