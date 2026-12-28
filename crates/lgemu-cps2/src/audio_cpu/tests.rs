use super::*;
use crate::bus::Cps2Bus;
use crate::qsound::Cps2QSoundDspFirmware;
use crate::regions::Cps2ProgramProtection;

fn board_media(program: Vec<u8>) -> Cps2BoardMedia {
    Cps2BoardMedia {
        selected_set_id: "audio-probe".to_owned(),
        program_protection: Cps2ProgramProtection::EncryptedOpcodes,
        main_cpu_data: Arc::from([]),
        main_cpu_opcodes: None,
        graphics: Arc::from([]),
        audio_cpu: program.into(),
        qsound_samples: Arc::from([]),
        identity_sha256: [0x5a; 32],
    }
}

fn test_qsound_firmware() -> Cps2QSoundDspFirmware {
    Cps2QSoundDspFirmware::from_dump_bytes(&vec![0; crate::CPS2_QSOUND_DSP_REGION_BYTES]).unwrap()
}

#[test]
fn bus_maps_fixed_banked_and_two_qsound_ram_windows_without_a_qsound_dsp() {
    let mut program = vec![0xff; 0x18000];
    program[0x0012] = 0x11;
    program[0x10012] = 0x22;
    program[0x14012] = 0x33;
    let mut bus = Cps2AudioCpuBus::new_internal(program.into(), Cps2QSoundSharedRam::new(), None);

    assert_eq!(bus.read_memory(0x0012).unwrap(), 0x11);
    assert_eq!(bus.read_memory(0x8012).unwrap(), 0x22);
    bus.write_memory(0xd003, 1).unwrap();
    assert_eq!(bus.read_memory(0x8012).unwrap(), 0x33);
    assert_eq!(bus.read_memory(0xd007).unwrap(), 0x80);
    bus.write_memory(0xc123, 0x44).unwrap();
    bus.write_memory(0xf123, 0x55).unwrap();
    assert_eq!(bus.read_memory(0xc123).unwrap(), 0x44);
    assert_eq!(bus.read_memory(0xf123).unwrap(), 0x55);
    assert_eq!(bus.read_memory(0xe123).unwrap(), 0xff);

    bus.write_memory(0xd000, 0x12).unwrap();
    bus.write_memory(0xd001, 0x34).unwrap();
    bus.write_memory(0xd002, 0x56).unwrap();
    assert_eq!(bus.read_memory(0xd007).unwrap(), 0x00);
    bus.write_memory(0xd003, 0x81).unwrap();
    assert_eq!(bus.rom_bank, 1);
    assert_eq!(bus.read_memory(0xd007).unwrap(), 0x00);
    assert_eq!(bus.read_memory(0xd107).unwrap(), 0xff);
}

#[test]
fn mvsc_audio_backing_returns_open_bus_after_its_final_loaded_bank() {
    // The mvsc physical profile contains loaded bytes through 0x47fff. Its
    // MAME-sized audio aperture is larger, but allocating that tail as zeroes
    // would fabricate ROM data for banks 14 and 15.
    let mut program = vec![0xff; 0x48000];
    program[0x47fff] = 0x6b;
    let mut bus = Cps2AudioCpuBus::new_internal(program.into(), Cps2QSoundSharedRam::new(), None);

    bus.write_memory(0xd003, 13).unwrap();
    assert_eq!(bus.read_memory(0xbfff).unwrap(), 0x6b);

    bus.write_memory(0xd003, 14).unwrap();
    assert_eq!(bus.read_memory(0x8000).unwrap(), 0xff);
}

#[test]
fn qsound_shared_window_is_visible_to_the_main_and_audio_cpu_buses() {
    let shared_ram = Cps2QSoundSharedRam::new();
    let program: Arc<[u8]> = vec![0xff; 8].into();
    let mut main_bus =
        Cps2Bus::new_with_qsound_shared(Arc::clone(&program), program, shared_ram.shared_handle())
            .unwrap();
    let mut audio_bus = Cps2AudioCpuBus::new_internal(
        Arc::from(vec![0; CPS2_AUDIO_MINIMUM_ROM_BYTES]),
        shared_ram.shared_handle(),
        None,
    );

    main_bus.write_data8(0x618001, 0x5a);
    assert_eq!(audio_bus.read_memory(0xc000).unwrap(), 0x5a);

    audio_bus.write_memory(0xcfff, 0x77).unwrap();
    assert_eq!(main_bus.read_data8(0x619fff), 0x77);

    audio_bus.write_memory(0xffff, 0x11).unwrap();
    assert_eq!(audio_bus.read_memory(0xffff).unwrap(), 0x11);
    assert_eq!(main_bus.read_data8(0x619fff), 0x77);
}

#[test]
fn self_authored_program_reaches_the_qsound_frontend_and_halts() {
    let mut program = vec![0xff; 0x18000];
    let fixture = [
        0x31, 0xff, 0xcf, // LD SP,$CFFF
        0x3e, 0x12, // LD A,$12
        0x32, 0x00, 0xd0, // LD ($D000),A
        0x3e, 0x34, // LD A,$34
        0x32, 0x01, 0xd0, // LD ($D001),A
        0x3e, 0x56, // LD A,$56
        0x32, 0x02, 0xd0, // LD ($D002),A
        0x3e, 0x81, // LD A,$81 (bank 1; upper bits are not a reset control)
        0x32, 0x03, 0xd0, // LD ($D003),A
        0x76, // HALT
    ];
    program[..fixture.len()].copy_from_slice(&fixture);
    let media = board_media(program);
    let mut probe = Cps2AudioCpuExecutionProbe::new(&media).unwrap();

    let summary = probe.run_frame().unwrap();

    assert_eq!(summary.frame, 1);
    assert_eq!(
        summary.scheduled_t_states,
        CPS2_AUDIO_CPU_T_STATES_PER_FRAME
    );
    assert!(summary.halted);
    assert_eq!(summary.rom_bank, 1);
    assert_eq!(summary.qsound_commands, 1);
    assert_eq!(summary.total_qsound_commands, 1);
    assert_eq!(summary.interrupt_edges_scheduled, 4);
    assert_eq!(summary.interrupts_accepted, 0);
    assert_eq!(
        probe.last_qsound_register_write(),
        Some(Cps2QSoundRegisterWrite {
            address: 0x56,
            value: 0x1234,
        })
    );
    assert!(!probe.qsound_dsp_ready());
    assert!(summary.executed_t_states >= summary.scheduled_t_states);
    assert!(summary.executed_t_states <= CPS2_AUDIO_CPU_MAX_T_STATES_PER_FRAME);
    assert!(summary.steps <= CPS2_AUDIO_CPU_MAX_STEPS_PER_FRAME);
}

#[test]
fn firmware_connected_frontend_drives_one_hle_ready_busy_lifecycle() {
    let mut program = vec![0xff; 0x18000];
    let fixture = [
        0x3e, 0x12, // LD A,$12
        0x32, 0x00, 0xd0, // LD ($D000),A
        0x3e, 0x34, // LD A,$34
        0x32, 0x01, 0xd0, // LD ($D001),A
        0x3e, 0x56, // LD A,$56
        0x32, 0x02, 0xd0, // LD ($D002),A
        0x3a, 0x07, 0xd0, // LD A,($D007), observed before HLE time advances
        0x32, 0x00, 0xc0, // LD ($C000),A
        0x76, // HALT
    ];
    program[..fixture.len()].copy_from_slice(&fixture);
    let mut media = board_media(program);
    media.qsound_samples = Arc::from([0x40_u8]);
    let mut probe =
        Cps2AudioCpuExecutionProbe::new_with_qsound_firmware(&media, test_qsound_firmware())
            .unwrap();

    assert!(!probe.qsound_dsp_ready());
    let plan = probe.next_qsound_frame_plan().unwrap();
    assert_eq!(plan.sample_frames, 403);
    let mut output = vec![[0_i16; CPS2_QSOUND_STEREO_CHANNELS]; plan.sample_frames];
    let summary = probe.run_frame_with_qsound_output(&mut output).unwrap();

    assert_eq!(summary.qsound_commands, 1);
    assert_eq!(summary.qsound_sample_frames, 403);
    assert_eq!(summary.total_qsound_sample_frames, 403);
    assert_eq!(
        probe.last_qsound_register_write(),
        Some(Cps2QSoundRegisterWrite {
            address: 0x56,
            value: 0x1234,
        })
    );
    assert_eq!(
        probe.last_main_audio_qsound_ram_write(),
        Some(Cps2AudioCpuQSoundRamWrite {
            address: 0xc000,
            value: 0,
        })
    );
    assert!(probe.qsound_dsp_ready());
}

#[test]
fn qsound_frame_phase_uses_twelve_403_sample_frames_then_one_404_sample_frame() {
    let mut program = vec![0xff; 0x18000];
    program[0] = 0x76; // HALT
    let media = board_media(program);
    let mut probe =
        Cps2AudioCpuExecutionProbe::new_with_qsound_firmware(&media, test_qsound_firmware())
            .unwrap();

    let misuse = probe.run_frame().unwrap_err();
    assert!(misuse.contains("run_frame_with_qsound_output"), "{misuse}");
    assert_eq!(probe.frame(), 0);
    assert!(probe.fault_reason().is_none());

    let mut too_short = vec![[0x1234_i16, -0x1234_i16]; 402];
    let unchanged = too_short.clone();
    let size_error = probe
        .run_frame_with_qsound_output(&mut too_short)
        .unwrap_err();
    assert!(size_error.contains("requires exactly 403"), "{size_error}");
    assert_eq!(too_short, unchanged);
    assert_eq!(probe.frame(), 0);
    assert!(probe.fault_reason().is_none());

    for frame in 1..=13 {
        let plan = probe.next_qsound_frame_plan().unwrap();
        let expected_samples = if frame == 13 { 404 } else { 403 };
        assert_eq!(plan.sample_frames, expected_samples);
        let mut output = vec![[0_i16; CPS2_QSOUND_STEREO_CHANNELS]; plan.sample_frames];
        let summary = probe.run_frame_with_qsound_output(&mut output).unwrap();
        assert_eq!(summary.frame, frame);
        assert_eq!(summary.qsound_sample_frames, expected_samples as u32);
    }

    let plan = probe.next_qsound_frame_plan().unwrap();
    assert_eq!(plan.sample_frames, 403);
    assert_eq!(probe.total_qsound_sample_frames, 5_240);
    assert_eq!(probe.qsound_sample_phase_numerator, 0);
}

#[test]
fn qsound_frame_phase_carries_nonzero_cpu_cycle_debt_without_losing_samples() {
    let program = vec![0x03; 0x18000]; // INC BC: six T-states, so one frame overshoots.
    let media = board_media(program);
    let mut probe =
        Cps2AudioCpuExecutionProbe::new_with_qsound_firmware(&media, test_qsound_firmware())
            .unwrap();

    let first_plan = probe.next_qsound_frame_plan().unwrap();
    let mut first_output = vec![[0_i16; CPS2_QSOUND_STEREO_CHANNELS]; first_plan.sample_frames];
    let first = probe
        .run_frame_with_qsound_output(&mut first_output)
        .unwrap();
    assert!(first.executed_t_states > first.scheduled_t_states);
    assert_eq!(
        first.qsound_sample_frames as usize,
        first_plan.sample_frames
    );
    assert_eq!(
        first.qsound_sample_phase_numerator,
        first_plan.phase_numerator_after_frame
    );

    let second_plan = probe.next_qsound_frame_plan().unwrap();
    let mut second_output = vec![[0_i16; CPS2_QSOUND_STEREO_CHANNELS]; second_plan.sample_frames];
    let second = probe
        .run_frame_with_qsound_output(&mut second_output)
        .unwrap();
    assert!(second.executed_t_states < second.scheduled_t_states);
    assert_eq!(
        second.qsound_sample_frames as usize,
        second_plan.sample_frames
    );
    assert_eq!(
        second.qsound_sample_phase_numerator,
        second_plan.phase_numerator_after_frame
    );
    assert_eq!(
        second.total_qsound_sample_frames,
        u64::try_from(first_plan.sample_frames + second_plan.sample_frames).unwrap()
    );
}

#[test]
fn wired_checkpoint_replays_hle_output_phase_and_rejects_other_firmware_backing() {
    let mut program = vec![0xff; 0x18000];
    program[0] = 0x76; // HALT
    let media = board_media(program);
    let firmware = test_qsound_firmware();
    let mut probe =
        Cps2AudioCpuExecutionProbe::new_with_qsound_firmware(&media, firmware.clone()).unwrap();

    let first_plan = probe.next_qsound_frame_plan().unwrap();
    let mut first_output = vec![[0_i16; CPS2_QSOUND_STEREO_CHANNELS]; first_plan.sample_frames];
    probe
        .run_frame_with_qsound_output(&mut first_output)
        .unwrap();
    let checkpoint = probe.checkpoint().unwrap();

    let expected_plan = probe.next_qsound_frame_plan().unwrap();
    let mut expected_output =
        vec![[0_i16; CPS2_QSOUND_STEREO_CHANNELS]; expected_plan.sample_frames];
    let expected_summary = probe
        .run_frame_with_qsound_output(&mut expected_output)
        .unwrap();

    probe.restore_checkpoint(&checkpoint).unwrap();
    assert_eq!(probe.next_qsound_frame_plan().unwrap(), expected_plan);
    let mut replayed_output =
        vec![[0_i16; CPS2_QSOUND_STEREO_CHANNELS]; expected_plan.sample_frames];
    let replayed_summary = probe
        .run_frame_with_qsound_output(&mut replayed_output)
        .unwrap();
    assert_eq!(replayed_summary, expected_summary);
    assert_eq!(replayed_output, expected_output);

    let mut other =
        Cps2AudioCpuExecutionProbe::new_with_qsound_firmware(&media, test_qsound_firmware())
            .unwrap();
    let error = other.restore_checkpoint(&checkpoint).unwrap_err();
    assert!(
        error.contains("different QSound firmware binding"),
        "{error}"
    );
    assert_eq!(other.frame(), 0);
}

#[test]
fn in_memory_checkpoint_replays_audio_fixture_deterministically() {
    let mut program = vec![0x00; 0x18000]; // NOP stream
    program[0x10000] = 0x00;
    let media = board_media(program);
    let mut probe = Cps2AudioCpuExecutionProbe::new(&media).unwrap();
    assert_eq!(probe.lifecycle(), Cps2AudioCpuProbeLifecycle::ResetApplied);
    let first = probe.run_frame().unwrap();
    assert_eq!(first.scheduled_t_states, CPS2_AUDIO_CPU_T_STATES_PER_FRAME);
    let checkpoint = probe.checkpoint().unwrap();

    let expected = probe.run_frame().unwrap();
    assert_eq!(probe.lifecycle(), Cps2AudioCpuProbeLifecycle::FrameBoundary);
    probe.restore_checkpoint(&checkpoint).unwrap();
    assert_eq!(probe.frame(), 1);
    let replayed = probe.run_frame().unwrap();

    assert_eq!(expected, replayed);
    assert_eq!(
        expected.scheduled_t_states,
        CPS2_AUDIO_CPU_T_STATES_PER_FRAME
    );
}

#[test]
fn z80_reset_line_holds_execution_then_releases_from_the_reset_vector() {
    let media = board_media(vec![0x00; CPS2_AUDIO_MINIMUM_ROM_BYTES]);
    let mut probe = Cps2AudioCpuExecutionProbe::new(&media).unwrap();

    let held = probe.run_frame_guarded(true, None).unwrap();
    assert_eq!(held.frame, 1);
    assert_eq!(held.executed_t_states, 0);
    assert_eq!(held.steps, 0);
    assert_eq!(held.pc, 0);
    assert!(probe.reset_asserted());
    assert_eq!(probe.lifecycle(), Cps2AudioCpuProbeLifecycle::ResetAsserted);

    let checkpoint = probe.checkpoint().unwrap();
    let released = probe.run_frame_guarded(false, None).unwrap();
    assert_eq!(released.frame, 2);
    assert!(released.executed_t_states >= CPS2_AUDIO_CPU_T_STATES_PER_FRAME);
    assert!(!probe.reset_asserted());
    assert_eq!(probe.lifecycle(), Cps2AudioCpuProbeLifecycle::FrameBoundary);

    probe.restore_checkpoint(&checkpoint).unwrap();
    assert!(probe.reset_asserted());
    let replayed = probe.run_frame_guarded(false, None).unwrap();
    assert_eq!(released, replayed);
}

#[test]
fn undersized_audio_region_is_rejected_before_cpu_execution() {
    let media = board_media(vec![0; CPS2_AUDIO_MINIMUM_ROM_BYTES - 1]);

    let error = Cps2AudioCpuExecutionProbe::new(&media).unwrap_err();

    assert!(error.contains("requires at least 0x14000 bytes"), "{error}");
}

#[test]
fn failed_frame_faults_the_probe_and_prevents_partial_state_reuse() {
    let mut program = vec![0x00; CPS2_AUDIO_MINIMUM_ROM_BYTES];
    // LD (0xd002),A after one sample interval; the exhausted command counter faults the bus.
    program[100..103].copy_from_slice(&[0x32, 0x02, 0xd0]);
    let media = board_media(program);
    let mut probe =
        Cps2AudioCpuExecutionProbe::new_with_qsound_firmware(&media, test_qsound_firmware())
            .unwrap();
    probe.bus.qsound.command_writes = u64::MAX;
    let plan = probe.next_qsound_frame_plan().unwrap();
    let mut output = vec![[0x1234_i16, -0x1234_i16]; plan.sample_frames];
    let unchanged = output.clone();

    let first_error = probe.run_frame_with_qsound_output(&mut output).unwrap_err();
    assert!(
        first_error.contains("QSound front-end command counter overflow"),
        "{first_error}"
    );
    assert!(probe.fault_reason().is_some());
    assert_eq!(output, unchanged);
    assert_eq!(probe.lifecycle(), Cps2AudioCpuProbeLifecycle::TerminalFault);
    assert!(probe.checkpoint().is_err());

    let second_error = probe.run_frame_with_qsound_output(&mut output).unwrap_err();
    assert!(
        second_error.contains("terminal fault state"),
        "{second_error}"
    );
    assert!(second_error.contains(&first_error), "{second_error}");
    assert_eq!(probe.frame(), 0);
}

#[test]
fn probe_debug_reports_state_without_dumping_the_audio_rom() {
    let media = board_media(vec![0x5a; CPS2_AUDIO_MINIMUM_ROM_BYTES]);
    let probe = Cps2AudioCpuExecutionProbe::new(&media).unwrap();

    let rendered = format!("{probe:?}");

    assert!(rendered.contains("audio_cpu_bytes: 81920"), "{rendered}");
    assert!(rendered.contains("frame: 0"), "{rendered}");
    assert!(rendered.len() < 512, "debug output is unexpectedly large");
}
