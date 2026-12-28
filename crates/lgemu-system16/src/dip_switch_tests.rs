use super::System16ExecutionProbe;
use crate::media::{System16DipSwitches, System16ProductMedia};
use lgemu_m68k::M68kBus;

fn rom_free_system16a_probe() -> System16ExecutionProbe {
    System16ExecutionProbe::try_new(System16ProductMedia::default())
        .expect("empty System 16A media is runnable")
}

#[test]
fn public_dip_switch_api_updates_system16a_io_ports() {
    let mut probe = rom_free_system16a_probe();
    assert_eq!(
        probe.dip_switches(),
        System16DipSwitches {
            dsw1: 0xff,
            dsw2: 0xff,
        }
    );
    assert_eq!(probe.main_bus().read8(0xc4_2001).unwrap(), 0xff);
    assert_eq!(probe.main_bus().read8(0xc4_2003).unwrap(), 0xff);

    probe.set_dip_switches(System16DipSwitches {
        dsw1: 0x12,
        dsw2: 0x34,
    });
    assert_eq!(
        probe.dip_switches(),
        System16DipSwitches {
            dsw1: 0x12,
            dsw2: 0x34,
        }
    );
    assert_eq!(probe.main_bus().read8(0xc4_2001).unwrap(), 0x12);
    assert_eq!(probe.main_bus().read8(0xc4_2003).unwrap(), 0x34);
    assert_eq!(
        probe.main_bus().read8(0xfc_6003).unwrap(),
        0x34,
        "16A I/O mirror must see the same DSW2 byte"
    );
}
