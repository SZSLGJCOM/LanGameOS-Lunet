//! Exact behaviour of MAME `sega_315_5296_device` (sega/315_5296.cpp) as wired in
//! `segas18.cpp` (`SEGA_315_5296(config, m_io, 16000000)`).

use super::*;

/// Input callback that tags each port: port `n` reads `0xa0 | n`.
fn tagged(port: usize) -> u8 {
    0xa0 | port as u8
}

fn write(chip: &mut Sega315_5296, offset: u32, data: u8) -> Vec<Sega315_5296Output> {
    let mut events = Vec::new();
    chip.write(offset, data, |event| events.push(event));
    events
}

fn read(chip: &Sega315_5296, offset: u32) -> u8 {
    chip.read(offset, tagged)
}

#[test]
fn reset_sets_all_ports_to_input_and_drives_every_output_low() {
    let mut chip = Sega315_5296::default();
    write(&mut chip, 0x0f, 0xff);
    write(&mut chip, 0x03, 0x5a);
    write(&mut chip, 0x0e, 0x07);
    let mut events = Vec::new();
    chip.reset(|event| events.push(event));
    let mut expected: Vec<_> = (0..8)
        .map(|port| Sega315_5296Output::Port { port, data: 0 })
        .collect();
    expected.extend((0..3).map(|pin| Sega315_5296Output::Cnt { pin, level: false }));
    assert_eq!(events, expected);
    assert_eq!(read(&chip, 0x0d), 0x00);
    assert_eq!(read(&chip, 0x0c), 0x00);
    assert_eq!(chip.output_latch(3), 0x00);
    assert_eq!(read(&chip, 0x03), 0xa3);
}

#[test]
fn input_ports_read_the_port_callback_and_mirror_every_64_bytes() {
    let chip = Sega315_5296::default();
    for offset in 0..8 {
        assert_eq!(read(&chip, offset), 0xa0 | offset as u8);
        assert_eq!(read(&chip, offset + 0x40), 0xa0 | offset as u8);
        assert_eq!(read(&chip, offset + 0x1c0), 0xa0 | offset as u8);
    }
}

#[test]
fn sega_protection_registers_and_unmapped_offsets() {
    let chip = Sega315_5296::default();
    assert_eq!([8, 9, 10, 11].map(|offset| read(&chip, offset)), *b"SEGA");
    assert_eq!(read(&chip, 0x48), b'S');
    for offset in 0x10..0x40 {
        assert_eq!(read(&chip, offset), 0xff, "offset {offset:#x}");
    }
}

#[test]
fn port_write_while_input_latches_silently_and_direction_change_publishes_it() {
    let mut chip = Sega315_5296::default();
    assert_eq!(write(&mut chip, 0x03, 0x5a), []);
    assert_eq!(chip.output_latch(3), 0x5a);
    assert_eq!(read(&chip, 0x03), 0xa3);

    // Only changed direction bits refresh; an output port publishes its latch.
    assert_eq!(
        write(&mut chip, 0x0f, 0x08),
        [Sega315_5296Output::Port {
            port: 3,
            data: 0x5a
        }]
    );
    assert_eq!(read(&chip, 0x03), 0x5a);
    assert_eq!(read(&chip, 0x0d), 0x08);
    assert_eq!(read(&chip, 0x0f), 0x08);
    assert_eq!(write(&mut chip, 0x0f, 0x08), []);

    assert_eq!(
        write(&mut chip, 0x03, 0x81),
        [Sega315_5296Output::Port {
            port: 3,
            data: 0x81
        }]
    );

    // Switching D back to input and H to output: D drives 0, H its latch 0.
    assert_eq!(
        write(&mut chip, 0x0f, 0x80),
        [
            Sega315_5296Output::Port { port: 3, data: 0 },
            Sega315_5296Output::Port { port: 7, data: 0 },
        ]
    );
    assert_eq!(read(&chip, 0x03), 0xa3);
    assert_eq!(chip.output_latch(3), 0x81);
}

#[test]
fn cnt_register_drives_pins_from_bits_0_to_2_and_reads_at_c_and_e() {
    let mut chip = Sega315_5296::default();
    assert_eq!(
        write(&mut chip, 0x0e, 0xfa),
        [
            Sega315_5296Output::Cnt {
                pin: 0,
                level: false
            },
            Sega315_5296Output::Cnt {
                pin: 1,
                level: true
            },
            Sega315_5296Output::Cnt {
                pin: 2,
                level: false
            },
        ]
    );
    assert_eq!(read(&chip, 0x0c), 0xfa);
    assert_eq!(read(&chip, 0x0e), 0xfa);
    assert_eq!(read(&chip, 0x4e), 0xfa);
}

#[test]
fn read_only_and_unmapped_writes_are_ignored() {
    let mut chip = Sega315_5296::default();
    for offset in [0x08, 0x09, 0x0a, 0x0b, 0x0c, 0x0d, 0x10, 0x3f] {
        assert_eq!(write(&mut chip, offset, 0xff), [], "offset {offset:#x}");
    }
    assert_eq!(read(&chip, 0x0c), 0x00);
    assert_eq!(read(&chip, 0x0d), 0x00);
    // 0x4f mirrors the direction register.
    assert_eq!(
        write(&mut chip, 0x4f, 0x01),
        [Sega315_5296Output::Port { port: 0, data: 0 }]
    );
    assert_eq!(read(&chip, 0x0d), 0x01);
}

#[test]
fn ddr_override_mask_forces_input_reads_but_keeps_output_writes() {
    let mut chip = Sega315_5296::with_ddr_override(0xfe);
    write(&mut chip, 0x0f, 0x03);
    assert_eq!(
        write(&mut chip, 0x00, 0x11),
        [Sega315_5296Output::Port {
            port: 0,
            data: 0x11
        }]
    );
    write(&mut chip, 0x01, 0x22);
    assert_eq!(read(&chip, 0x00), 0xa0);
    assert_eq!(read(&chip, 0x01), 0x22);
}
