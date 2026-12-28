use super::*;

fn firmware_with_words(words: &[(usize, i16)]) -> Cps2QSoundDspFirmware {
    let mut bytes = vec![0; CPS2_QSOUND_DSP_REGION_BYTES];
    for &(address, value) in words {
        bytes[address * 2..address * 2 + 2].copy_from_slice(&(value as u16).to_le_bytes());
    }
    Cps2QSoundDspFirmware::from_dump_bytes(&bytes).unwrap()
}

#[test]
fn firmware_normalizes_region_and_full_dump_without_exposing_bytes() {
    let mut region = vec![0; CPS2_QSOUND_DSP_REGION_BYTES];
    region[0x20..0x22].copy_from_slice(&0x1234_u16.to_le_bytes());
    let normalized = Cps2QSoundDspFirmware::from_dump_bytes(&region).unwrap();
    assert_eq!(normalized.read(0x10), 0x1234);

    let mut dump = vec![0xaa; CPS2_QSOUND_DSP_DUMP_BYTES];
    dump[..region.len()].copy_from_slice(&region);
    let normalized_dump = Cps2QSoundDspFirmware::from_dump_bytes(&dump).unwrap();
    assert_eq!(normalized_dump.read(0x10), 0x1234);
    let debug = format!("{normalized_dump:?}");
    assert!(!debug.contains("1234"));
    assert!(debug.len() < 128);
}

#[test]
fn firmware_rejects_ambiguous_lengths() {
    let error = Cps2QSoundDspFirmware::from_dump_bytes(&[0; 17]).unwrap_err();
    assert_eq!(error, Cps2QSoundFirmwareError::InvalidLength { bytes: 17 });
}

#[test]
fn reset_boots_busy_and_normal_state_acknowledges_host_writes() {
    let firmware = firmware_with_words(&[]);
    let mut device = Cps2QSoundHle::new(firmware, Arc::from([]));
    assert!(!device.ready());

    for _ in 0..4 {
        device.render_sample();
        assert!(!device.ready());
    }
    device.render_sample();
    assert!(device.ready());

    device.write_host_byte(0, 0x12);
    device.write_host_byte(1, 0x34);
    device.write_host_byte(2, 0x56);
    assert!(!device.ready());
    device.render_sample();
    assert!(device.ready());
}

#[test]
fn configured_pcm_voice_produces_bounded_stereo_samples() {
    let pan = usize::from(DATA_PAN_TABLE + 0x10);
    let firmware = firmware_with_words(&[
        (pan, -0x4000),
        (pan + usize::from(PAN_CHANNEL_OFFSET), -0x4000),
    ]);
    let mut device = Cps2QSoundHle::new(firmware, Arc::from([0x40_u8]));
    for _ in 0..5 {
        device.render_sample();
    }

    device.write_register(0x78, 0x8000); // Voice 15 bank applies to voice 0.
    device.write_register(0x01, 0);
    device.write_register(0x02, 0);
    device.write_register(0x04, 0);
    device.write_register(0x05, 1);
    device.write_register(0x06, 0x4000);
    let mut output = vec![[0; OUTPUT_CHANNELS]; 64];
    device.render_samples(&mut output);

    assert_eq!(output.len(), 64);
    assert!(output.iter().any(|sample| sample[0] != 0));
    assert!(output.iter().any(|sample| sample[1] != 0));
    assert!(
        output
            .iter()
            .flatten()
            .all(|&sample| (-0x7fff..=0x7fff).contains(&sample))
    );
}

#[test]
fn guest_pan_registers_wrap_inside_the_twelve_bit_firmware_address_space() {
    let firmware = firmware_with_words(&[]);
    let mut device = Cps2QSoundHle::new(firmware, Arc::from([]));
    for _ in 0..5 {
        device.render_sample();
    }
    for address in 0x80..=0x92 {
        device.write_register(address, u16::MAX);
    }

    assert_eq!(device.render_sample(), [0, 0]);
    assert!(device.ready());
}

#[test]
fn sample_reads_use_the_twenty_four_bit_device_space_and_region_mirroring() {
    assert_eq!(read_sample_byte(&[0x5a, 0, 0, 0], 0x0040, 0), 0x5a00);
    assert_eq!(read_sample_byte(&[0x5a, 0, 0], 0, 3), 0);
}

/// Drives the same guest register program through both table sources.
fn drive_guest_program(device: &mut Cps2QSoundHle) -> (Vec<bool>, Vec<[i16; OUTPUT_CHANNELS]>) {
    let mut ready = Vec::new();
    let mut output = Vec::new();
    for sample in 0..600_u32 {
        if sample == 8 {
            // Voice 0 loops a two-byte waveform; voice 3 plays panned hard right.
            for (register, value) in [
                (0x78, 0x8000),
                (0x01, 0),
                (0x02, 0x1000),
                (0x04, 4),
                (0x05, 4),
                (0x06, 0x3000),
                (0x80, DATA_PAN_TABLE + 0x10),
                (0x10, 0x8000),
                (0x19, 1),
                (0x1a, 0x0400),
                (0x1c, 2),
                (0x1d, 3),
                (0x1e, 0x2000),
                (0x83, DATA_PAN_TABLE + 0x20),
                (0xbd, 0x1000),
                (0x93, 0x2000),
                (0xd9, DELAY_BASE_MODE_1 + 64),
            ] {
                device.write_host_byte(0, (value >> 8) as u8);
                device.write_host_byte(1, value as u8);
                device.write_host_byte(2, register);
                ready.push(device.ready());
            }
        }
        output.push(device.render_sample());
        ready.push(device.ready());
    }
    (ready, output)
}

fn builtin_device() -> Cps2QSoundHle {
    Cps2QSoundHle::new(
        Cps2QSoundProgram::Builtin,
        Arc::from([0x60_u8, 0xa0, 0x20, 0xe0]),
    )
}

#[test]
fn builtin_tables_keep_the_firmware_ready_cadence_and_command_handling() {
    let firmware = firmware_with_words(&[]);
    let mut firmware_device = Cps2QSoundHle::new(firmware, Arc::from([0x60_u8, 0xa0, 0x20, 0xe0]));
    let mut builtin = builtin_device();
    assert_eq!(builtin.mode(), Cps2QSoundMode::Builtin);
    assert_eq!(firmware_device.mode(), Cps2QSoundMode::Firmware);
    let (firmware_ready, _) = drive_guest_program(&mut firmware_device);
    let (builtin_ready, _) = drive_guest_program(&mut builtin);
    assert_eq!(builtin_ready, firmware_ready);
    // Boot is busy for exactly four samples, then each host write clears ready
    // until the next rendered sample, as in the firmware path.
    assert_eq!(&builtin_ready[..5], &[false, false, false, false, true]);
}

#[test]
fn builtin_output_is_audible_panned_bounded_and_deterministic() {
    let mut first = builtin_device();
    let mut second = builtin_device();
    let (_, first_output) = drive_guest_program(&mut first);
    let (_, second_output) = drive_guest_program(&mut second);
    assert_eq!(first_output, second_output);
    assert!(first_output.iter().any(|sample| sample[0] != 0));
    assert!(first_output.iter().any(|sample| sample[1] != 0));
    assert!(first_output.iter().any(|sample| sample[0] != sample[1]));
    assert!(
        first_output
            .iter()
            .flatten()
            .all(|&sample| (-0x7fff..=0x7fff).contains(&sample))
    );
}

#[test]
fn builtin_hard_pan_routes_a_voice_to_one_channel_only() {
    let mut device = Cps2QSoundHle::new(Cps2QSoundProgram::Builtin, Arc::from([0x40_u8]));
    for _ in 0..5 {
        device.render_sample();
    }
    for (register, value) in [
        (0x78, 0x8000),
        (0x01, 0),
        (0x02, 0),
        (0x04, 0),
        (0x05, 1),
        (0x06, 0x4000),
    ] {
        device.write_register(register, value);
    }
    device.write_register(0x80, DATA_PAN_TABLE);
    let left = device.render_sample();
    assert!(left[0] > 0 && left[1] == 0, "{left:?}");
    device.write_register(0x80, DATA_PAN_TABLE + 0x20);
    let right = device.render_sample();
    assert!(right[0] == 0 && right[1] > 0, "{right:?}");
    assert_eq!(left[0], right[1]);
}

#[test]
fn builtin_clone_mid_stream_replays_identically() {
    let mut device = builtin_device();
    let _ = drive_guest_program(&mut device);
    let mut checkpoint = device.clone();
    for _ in 0..512 {
        assert_eq!(checkpoint.render_sample(), device.render_sample());
    }
    assert!(checkpoint.shares_program_with(&device));
    let firmware = firmware_with_words(&[]);
    assert!(!Cps2QSoundHle::new(firmware, Arc::from([])).shares_program_with(&device));
}

#[test]
fn clone_replays_device_state_deterministically() {
    let firmware = firmware_with_words(&[]);
    let mut device = Cps2QSoundHle::new(firmware, Arc::from([]));
    for _ in 0..9 {
        device.render_sample();
    }
    let mut checkpoint = device.clone();
    let expected = device.render_sample();
    assert_eq!(checkpoint.render_sample(), expected);
    assert_eq!(checkpoint.ready(), device.ready());
}
