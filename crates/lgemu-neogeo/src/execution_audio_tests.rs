use super::NeoGeoMvsExecutionProbe;
use crate::{
    MVS_AUDIO_BIOS_VISIBLE_BYTES, MVS_MAIN_BIOS_VISIBLE_BYTES, NeoGeoMvsBoardWiring,
    NeoGeoMvsExecutableMedia,
};
use lgemu_z80::Z80StepKind;

pub(super) fn probe(program: &[u8]) -> NeoGeoMvsExecutionProbe {
    let mut audio = vec![0; 0x10000];
    audio[..program.len()].copy_from_slice(program);
    let media = NeoGeoMvsExecutableMedia::synthetic(
        vec![0; 0x100000],
        audio,
        vec![0; MVS_MAIN_BIOS_VISIBLE_BYTES],
        vec![0; MVS_AUDIO_BIOS_VISIBLE_BYTES],
    )
    .unwrap();
    NeoGeoMvsExecutionProbe::new(NeoGeoMvsBoardWiring::new(media)).unwrap()
}

fn writes(program: &mut Vec<u8>, registers: &[(u8, u8)]) {
    for &(address, value) in registers {
        program.extend_from_slice(&[0x3e, address, 0xd3, 4, 0x3e, value, 0xd3, 5]);
    }
}

#[test]
fn z80_program_reaches_sound_registers_and_drains_real_pcm() {
    let mut program = Vec::new();
    writes(&mut program, &[(0, 60), (7, 0x3e), (8, 15)]);
    program.push(0x76);
    let mut machine = probe(&program);
    let mut clocks = 0u64;
    while clocks < 40_000 {
        clocks += u64::from(machine.step_audio_cpu().unwrap().t_states);
    }
    let samples = machine.drain_audio_samples();
    assert_eq!(samples.len(), (clocks * 44_100 / 4_000_000) as usize * 2);
    assert!(samples.iter().any(|sample| *sample > 0.0));
    assert!(
        samples
            .as_chunks::<2>()
            .0
            .iter()
            .all(|sample| sample[0] == sample[1])
    );
    assert!(machine.drain_audio_samples().is_empty());
}

#[test]
fn ym_timer_enters_the_z80_interrupt_vector() {
    let mut program = vec![0x31, 0xff, 0xff, 0xed, 0x56, 0xfb, 0x00]; // LD SP; IM 1; EI; NOP
    writes(&mut program, &[(0x24, 255), (0x25, 3), (0x27, 5)]);
    program.push(0x76);
    let mut machine = probe(&program);
    let mut entered = false;
    for _ in 0..100 {
        let step = machine.step_audio_cpu().unwrap();
        if matches!(step.kind, Z80StepKind::MaskableInterrupt { .. }) {
            assert_eq!(step.pc_after, 0x38);
            entered = true;
            break;
        }
    }
    assert!(
        entered,
        "YM2610 IRQ must reach the actual Z80, including its acknowledge bus"
    );
}

#[test]
fn machine_clone_keeps_audio_time_and_isolates_shared_board_latches() {
    let mut program = Vec::new();
    writes(&mut program, &[(0, 40), (7, 0x3e), (8, 15)]);
    program.push(0x76);
    let mut original = probe(&program);
    for _ in 0..1000 {
        original.step_audio_cpu().unwrap();
    }
    original.wiring.publish_audio_command(0x21);
    original.wiring.set_audio_nmi_enabled(true);
    let mut fork = original.clone();
    assert_eq!(fork.audio_cpu.state().pc, original.audio_cpu.state().pc);
    assert_eq!(
        fork.wiring.sound_command_snapshot(),
        original.wiring.sound_command_snapshot()
    );
    assert_eq!(fork.drain_audio_samples(), original.drain_audio_samples());
    // Both copied CPU buses must see their branch's latches, without touching
    // the original wiring. Exercise the actual Z80 command port.
    fork.wiring.publish_audio_command(0x42);
    use lgemu_z80::Z80Bus;
    assert_eq!(fork.audio_bus.input_port(0).unwrap(), 0x42);
    assert_eq!(original.wiring.sound_command_snapshot().value, 0x21);
    fork.wiring
        .set_input_word(crate::NeoGeoMvsInputPort::PlayerOne, 0x1234);
    use lgemu_m68k::M68kBus;
    assert_eq!(fork.main_bus.read16(0x300000).unwrap(), 0x1234);
    assert_ne!(original.wiring.input_snapshot().player_one, 0x1234);
    // Restore equal external state, then verify exact continued PCM.
    original.wiring.acknowledge_audio_command();
    fork.wiring.set_audio_nmi_enabled(false);
    original.wiring.set_audio_nmi_enabled(false);
    for _ in 0..1000 {
        assert_eq!(
            fork.step_audio_cpu().unwrap(),
            original.step_audio_cpu().unwrap()
        );
    }
    assert_eq!(fork.drain_audio_samples(), original.drain_audio_samples());
}
