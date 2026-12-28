//! CPS-2 digital volume port (0x804030) power-on state, checked against MAME.
//!
//! MAME `src/mame/capcom/cps2.cpp`:
//! - 10873-10876 `init_digital_volume`: `m_cps2digitalvolumelevel = 39; // maximum`.
//! - 1173-1183 `cps2_qsound_volume_r`: returns `cps2_vol_states[m_cps2digitalvolumelevel]`,
//!   where index 0 is `0xf010` (minimum) and index 39 is `0xe021` (maximum).
//! - 1169-1170: QSound output gain is `level / 39.0`, so level 39 is unity gain.
use lgemu_cps2::Cps2InputPorts;

/// MAME cps2.cpp:1177-1180 `cps2_vol_states[0]` and `[39]`.
const MAME_CPS2_VOLUME_STATE_MIN: u16 = 0xf010;
const MAME_CPS2_VOLUME_STATE_MAX: u16 = 0xe021;

#[test]
fn digital_volume_powers_on_at_mame_maximum_level_39() {
    let ports = Cps2InputPorts::default();
    assert_ne!(
        ports.volume_network, MAME_CPS2_VOLUME_STATE_MIN,
        "0xf010 is MAME level 0 (minimum volume), not the power-on maximum"
    );
    assert_eq!(ports.volume_network, MAME_CPS2_VOLUME_STATE_MAX);
}
