//! Expectations derived from MAME rf5c68.cpp.
use super::*;

fn chip_with_wave(bytes: &[(u16, u8)]) -> Rf5c68 {
    let mut chip = Rf5c68::new();
    chip.write(0x07, 0x00); // wbank 0, chip disabled
    for &(addr, value) in bytes {
        chip.write(0x07, ((addr >> 12) as u8) & 0x0f);
        chip.mem_write(addr & 0x0fff, value);
    }
    chip
}

#[test]
fn disabled_chip_is_silent() {
    let mut chip = Rf5c68::new();
    assert_eq!(chip.tick(), (0, 0));
}

#[test]
fn positive_sample_uses_pan_times_envelope_and_ten_bit_output() {
    let mut chip = chip_with_wave(&[(0x1000, 0xc0), (0x1001, 0xff)]);
    chip.write(0x07, 0xc0); // enable, select channel 0
    chip.write(0x00, 0xff); // env
    chip.write(0x01, 0x3f); // left 0xf, right 0x3
    chip.write(0x02, 0x00);
    chip.write(0x03, 0x08); // step 0x0800 = one byte per sample
    chip.write(0x06, 0x10); // start page 0x10 -> byte 0x1000
    chip.write(0x08, 0xfe); // channel 0 on
    let (l, r) = chip.tick();
    let lv = 0xf * 0xff;
    let rv = 0x3 * 0xff;
    assert_eq!(l, ((0x40 * lv) >> 5) & !0x3f);
    assert_eq!(r, ((0x40 * rv) >> 5) & !0x3f);
    assert_eq!(chip.read(0x01), 0x10, "address high byte after one step");
}

#[test]
fn loop_marker_restarts_at_loop_start() {
    let mut chip = chip_with_wave(&[(0x2000, 0x10), (0x2001, 0xff), (0x0300, 0x90)]);
    chip.write(0x07, 0xc0);
    chip.write(0x00, 0xff);
    chip.write(0x01, 0xff);
    chip.write(0x03, 0x08);
    chip.write(0x04, 0x00);
    chip.write(0x05, 0x03); // loop start 0x0300
    chip.write(0x06, 0x20);
    chip.write(0x08, 0xfe);
    let first = chip.tick();
    assert_eq!(first.0, -1920, "0x10 is magnitude 0x10, negative");
    let second = chip.tick();
    let v = 0xf * 0xff;
    assert_eq!(second.0, ((0x10 * v) >> 5) & !0x3f);
}