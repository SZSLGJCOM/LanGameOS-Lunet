//! Scanline scheduler, LSPC interrupt delivery, and frame composition.

use super::NeoGeoMvsExecutionProbe;
use crate::{
    MVS_AUDIO_BIOS_VISIBLE_BYTES, MVS_MAIN_BIOS_VISIBLE_BYTES,
    MVS_MAIN_CPU_MAIN_BIOS_START_ADDRESS, NeoGeoMvsBoardWiring, NeoGeoMvsExecutableMedia,
    NeoGeoMvsPaletteOutputMode, decode_mvs_palette_word,
};
use lgemu_m68k::{LEGACY_AUTOVECTOR_ENTRY_CYCLES, M68kIrqEntryTiming, autovector_entry_cycles};

const ENTRY: usize = 0x400;
const HANDLER: usize = 0x500;

fn put_words(bios: &mut [u8], at: usize, words: &[u16]) {
    for (index, word) in words.iter().enumerate() {
        bios[at + index * 2..at + index * 2 + 2].copy_from_slice(&word.to_be_bytes());
    }
}

fn put_long(bios: &mut [u8], at: usize, value: u32) {
    bios[at..at + 4].copy_from_slice(&value.to_be_bytes());
}

/// BIOS that sets the backdrop colour, acknowledges the cold-boot IRQ,
/// unmasks interrupts and spins; the IRQ1 handler counts in D7 and acks.
/// D6 counts entries through the reset vector.
fn vblank_counting_probe() -> NeoGeoMvsExecutionProbe {
    probe_with_watchdog_kicks(true)
}

fn probe_with_watchdog_kicks(kick: bool) -> NeoGeoMvsExecutionProbe {
    let base = MVS_MAIN_CPU_MAIN_BIOS_START_ADDRESS;
    let mut bios = vec![0; MVS_MAIN_BIOS_VISIBLE_BYTES];
    put_long(&mut bios, 0, 0x0010_f000);
    put_long(&mut bios, 4, base + ENTRY as u32);
    for vector in 25..=27 {
        put_long(&mut bios, vector * 4, base + HANDLER as u32);
    }
    put_words(
        &mut bios,
        ENTRY,
        &[
            0x5246, // addq.w #1,d6 (reset-entry count)
            0x33fc, 0x7fff, 0x0040, 0x1ffe, // move.w #$7fff,$401ffe (backdrop)
            0x33fc, 0x0007, 0x003c, 0x000c, // move.w #7,$3c000c (ack all)
            0x46fc, 0x2000, // move.w #$2000,sr
            0x60fe, // bra.s *
        ],
    );
    put_words(
        &mut bios,
        HANDLER,
        &[
            0x5247, // addq.w #1,d7
            0x33fc,
            0x0004,
            0x003c,
            0x000c, // move.w #4,$3c000c (ack vblank)
            // move.b d0,$300001 (watchdog kick) or three NOPs
            if kick { 0x13c0 } else { 0x4e71 },
            if kick { 0x0030 } else { 0x4e71 },
            if kick { 0x0001 } else { 0x4e71 },
            0x4e73, // rte
        ],
    );
    let mut audio_program = vec![0; 0x01_0000];
    audio_program[0] = 0x18;
    audio_program[1] = 0xfe;
    let media = NeoGeoMvsExecutableMedia::synthetic(
        vec![0; 0x10_0000],
        audio_program,
        bios,
        vec![0; MVS_AUDIO_BIOS_VISIBLE_BYTES],
    )
    .unwrap();
    let mut probe = NeoGeoMvsExecutionProbe::new(NeoGeoMvsBoardWiring::new(media)).unwrap();
    probe.apply_main_cpu_reset().unwrap();
    probe
}

#[test]
fn vblank_irq_reaches_the_guest_handler_once_per_frame() {
    let mut probe = vblank_counting_probe();
    for _ in 0..3 {
        probe.run_frame().unwrap();
    }
    assert_eq!(probe.main_cpu().d[7] & 0xffff, 3);
    assert_eq!(probe.video_registers().lspc().pending_irq_level(), 0);
}

#[test]
fn frame_time_matches_264_scanlines_of_768_main_clocks() {
    let mut probe = vblank_counting_probe();
    let summary = probe.run_frame().unwrap();
    let frame = 264 * 768;
    assert!(summary.main_cycles >= frame && summary.main_cycles < frame + 64);
}

#[test]
fn transparent_layers_show_the_backdrop_palette_entry() {
    let mut probe = vblank_counting_probe();
    probe.run_frame().unwrap();
    probe.run_frame().unwrap();
    let expected = decode_mvs_palette_word(0x7fff, NeoGeoMvsPaletteOutputMode::Normal);
    let pixel = &probe.framebuffer_rgba()[..4];
    assert_eq!(pixel, &[expected.red, expected.green, expected.blue, 0xff]);
    assert_ne!(expected.red, 0, "backdrop must not be the black default");
}

#[test]
fn unkicked_watchdog_resets_the_board_on_the_eighth_vblank() {
    let mut probe = probe_with_watchdog_kicks(false);
    for _ in 0..7 {
        probe.run_frame().unwrap();
    }
    assert_eq!(probe.main_cpu().d[6] & 0xffff, 1);
    probe.run_frame().unwrap();
    assert_eq!(
        probe.main_cpu().d[6] & 0xffff,
        2,
        "watchdog must re-enter reset"
    );
}

#[test]
fn kicked_watchdog_never_resets() {
    let mut probe = probe_with_watchdog_kicks(true);
    for _ in 0..20 {
        probe.run_frame().unwrap();
    }
    assert_eq!(probe.main_cpu().d[6] & 0xffff, 1);
    assert_eq!(probe.main_cpu().d[7] & 0xffff, 20);
}

/// BIOS whose idle loop is `stop #$2000; addq.w #1,d5; bra loop`. The vblank
/// handler counts in D7, so D5 must advance once per accepted interrupt: the
/// instruction after STOP only runs after the handler returns.
fn stop_idle_probe() -> NeoGeoMvsExecutionProbe {
    let base = MVS_MAIN_CPU_MAIN_BIOS_START_ADDRESS;
    let mut bios = vec![0; MVS_MAIN_BIOS_VISIBLE_BYTES];
    put_long(&mut bios, 0, 0x0010_f000);
    put_long(&mut bios, 4, base + ENTRY as u32);
    for vector in 25..=27 {
        put_long(&mut bios, vector * 4, base + HANDLER as u32);
    }
    put_words(
        &mut bios,
        ENTRY,
        &[
            0x33fc, 0x0007, 0x003c, 0x000c, // move.w #7,$3c000c (ack all)
            0x4e72, 0x2000, // loop: stop #$2000
            0x5245, // addq.w #1,d5
            0x60f8, // bra.s loop
        ],
    );
    put_words(
        &mut bios,
        HANDLER,
        &[
            0x5247, // addq.w #1,d7
            0x33fc, 0x0004, 0x003c, 0x000c, // move.w #4,$3c000c (ack vblank)
            0x13c0, 0x0030, 0x0001, // move.b d0,$300001 (watchdog kick)
            0x4e73, // rte
        ],
    );
    let mut audio_program = vec![0; 0x01_0000];
    audio_program[0] = 0x18;
    audio_program[1] = 0xfe;
    let media = NeoGeoMvsExecutableMedia::synthetic(
        vec![0; 0x10_0000],
        audio_program,
        bios,
        vec![0; MVS_AUDIO_BIOS_VISIBLE_BYTES],
    )
    .unwrap();
    let mut probe = NeoGeoMvsExecutionProbe::new(NeoGeoMvsBoardWiring::new(media)).unwrap();
    probe.apply_main_cpu_reset().unwrap();
    probe
}

#[test]
fn stop_executes_nothing_until_an_unmasked_interrupt_arrives() {
    let mut probe = stop_idle_probe();
    for _ in 0..5 {
        let summary = probe.run_frame().unwrap();
        let frame = 264 * 768;
        // STOP idling keeps the 768-clock scanline pitch (per-frame carry
        // may shift a few clocks either way).
        assert!(
            summary.main_cycles.abs_diff(frame) < 64,
            "{}",
            summary.main_cycles
        );
    }
    let handled = probe.main_cpu().d[7] & 0xffff;
    let resumed = probe.main_cpu().d[5] & 0xffff;
    assert_eq!(handled, 5, "one vblank IRQ per frame must still be taken");
    assert_eq!(
        resumed, handled,
        "the instruction after STOP may only run after each handler returns"
    );
}

#[test]
fn stop_with_masked_interrupt_keeps_waiting() {
    // SR mask 7 blocks IRQ1-3, so the CPU must stay stopped forever.
    let mut probe = stop_idle_probe();
    probe.run_frame().unwrap();
    let before = probe.main_cpu().d[5] & 0xffff;
    probe.main_cpu_mut_for_test().sr = 0x2700;
    for _ in 0..3 {
        probe.run_frame().unwrap();
    }
    assert_eq!(probe.main_cpu().d[5] & 0xffff, before);
}

/// The cold-boot IRQ3 is a VPA autovector (MAME `neogeo` keeps the default
/// autovector CPU space), so its entry waits for the E clock: MAME 0.289
/// mslug, 120 vblank entries, all equal to `autovector_entry_cycles`.
#[test]
fn irq_entry_waits_for_the_e_clock_unless_switched_off() {
    let mut probe = vblank_counting_probe();
    probe.main_cpu_mut_for_test().sr = 0x2000;
    assert_eq!(probe.video_registers().lspc().pending_irq_level(), 3);
    for accept in [0_u64, 3, 6, 9] {
        let mut legacy = probe.clone();
        legacy.irq_entry = M68kIrqEntryTiming::new(false);
        let mut e_clock = probe.clone();
        e_clock.irq_entry = M68kIrqEntryTiming::new(true);
        let legacy_cycles = legacy.step_main_cpu_with_interrupts(accept).unwrap();
        let e_clock_cycles = e_clock.step_main_cpu_with_interrupts(accept).unwrap();
        let handler = legacy_cycles - LEGACY_AUTOVECTOR_ENTRY_CYCLES;
        assert_eq!(
            e_clock_cycles,
            handler + autovector_entry_cycles(accept),
            "p{accept}"
        );
    }
}
