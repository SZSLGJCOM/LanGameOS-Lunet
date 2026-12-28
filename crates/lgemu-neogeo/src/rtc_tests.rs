use super::*;

fn pulse(rtc: &mut NeoGeoMvsRtc, data: bool) {
    let bit = u8::from(data);
    rtc.write_control(bit);
    rtc.write_control(bit | 2);
    rtc.write_control(bit);
}

fn strobe(rtc: &mut NeoGeoMvsRtc) {
    rtc.write_control(4);
    rtc.write_control(0);
}

fn command(rtc: &mut NeoGeoMvsRtc, value: u8) {
    for bit in 0..4 {
        pulse(rtc, value >> bit & 1 != 0);
    }
    strobe(rtc);
}

fn read_shift_register(rtc: &mut NeoGeoMvsRtc) -> NeoGeoMvsRtcTime {
    let mut bytes = [0_u8; 6];
    for index in 0..48 {
        if rtc.data_out() {
            bytes[index / 8] |= 1 << (index % 8);
        }
        pulse(rtc, false);
    }
    bytes
}

#[test]
fn time_read_then_shift_streams_the_calendar_lsb_first() {
    let mut rtc = NeoGeoMvsRtc::default();
    command(&mut rtc, MODE_TIME_READ);
    command(&mut rtc, MODE_SHIFT);
    assert_eq!(read_shift_register(&mut rtc), MVS_RTC_DEFAULT_TIME);
}

#[test]
fn serial_time_set_loads_48_data_bits_followed_by_the_command() {
    let mut rtc = NeoGeoMvsRtc::default();
    let wanted: NeoGeoMvsRtcTime = [0x45, 0x30, 0x12, 0x24, 0x63, 0x99];
    command(&mut rtc, MODE_SHIFT);
    for index in 0..48 {
        pulse(&mut rtc, wanted[index / 8] >> (index % 8) & 1 != 0);
    }
    command(&mut rtc, MODE_TIME_SET);
    assert_eq!(rtc.time(), wanted);
}

#[test]
fn calendar_carries_through_year_end_and_weekday() {
    let mut rtc = NeoGeoMvsRtc::with_time([0x59, 0x59, 0x23, 0x31, 0xc3, 0x26]);
    rtc.advance(MVS_RTC_INPUT_CLOCK_HZ);
    assert_eq!(rtc.time(), [0x00, 0x00, 0x00, 0x01, 0x14, 0x27]);

    let mut leap = NeoGeoMvsRtc::with_time([0x59, 0x59, 0x23, 0x28, 0x26, 0x28]);
    leap.advance(MVS_RTC_INPUT_CLOCK_HZ);
    assert_eq!(leap.time(), [0x00, 0x00, 0x00, 0x29, 0x20, 0x28]);
    leap.advance(MVS_RTC_INPUT_CLOCK_HZ * 86_400);
    assert_eq!(leap.time(), [0x00, 0x00, 0x00, 0x01, 0x31, 0x28]);
}

#[test]
fn tp_and_one_hertz_data_out_follow_the_input_clock() {
    let mut rtc = NeoGeoMvsRtc::default();
    let half = MVS_RTC_INPUT_CLOCK_HZ / 128;
    assert!(rtc.tp());
    rtc.advance(half);
    assert!(!rtc.tp());
    rtc.advance(half);
    assert!(rtc.tp());

    assert!(rtc.data_out());
    rtc.advance(MVS_RTC_INPUT_CLOCK_HZ / 2);
    assert!(!rtc.data_out());

    command(&mut rtc, 0x7);
    rtc.advance(MVS_RTC_INPUT_CLOCK_HZ / 8192);
    assert!(!rtc.tp());
}

#[test]
fn interval_timer_can_be_stopped_and_reset() {
    let mut rtc = NeoGeoMvsRtc::default();
    command(&mut rtc, MODE_TP_1S);
    rtc.advance(MVS_RTC_INPUT_CLOCK_HZ / 2);
    assert!(!rtc.tp());
    command(&mut rtc, MODE_INTERVAL_STOP);
    rtc.advance(MVS_RTC_INPUT_CLOCK_HZ / 2);
    assert!(!rtc.tp());
    command(&mut rtc, MODE_INTERVAL_RESET);
    assert!(rtc.tp());
    assert!(rtc.valid_state());
}
