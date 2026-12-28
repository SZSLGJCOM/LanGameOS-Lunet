use super::{ArcadeCabinetButtons, ArcadeCabinetFrameInput};
use lgemu_neogeo::NeoGeoMvsInputSnapshot;

/// Standard MVS edge connector: player controls occupy the high byte;
/// starts occupy system bits 8/10 and coin slots occupy audio/coin bits 0/1.
/// Preserve DIP, cabinet sense, RTC and all other device-owned input lines.
pub(super) fn latch(
    input: ArcadeCabinetFrameInput,
    mut ports: NeoGeoMvsInputSnapshot,
) -> NeoGeoMvsInputSnapshot {
    ports.player_one = (ports.player_one & 0x00ff) | (u16::from(player(input.player1)) << 8);
    ports.player_two = (ports.player_two & 0x00ff) | (u16::from(player(input.player2)) << 8);
    ports.audio_coin = (ports.audio_coin | 0x0003)
        & !(u16::from(input.player1.coin) | (u16::from(input.player2.coin) << 1));
    ports.system = (ports.system | 0x0500)
        & !((u16::from(input.player1.start) << 8) | (u16::from(input.player2.start) << 10));
    ports
}

fn player(input: ArcadeCabinetButtons) -> u8 {
    !(u8::from(input.up)
        | (u8::from(input.down) << 1)
        | (u8::from(input.left) << 2)
        | (u8::from(input.right) << 3)
        | (u8::from(input.action1) << 4)
        | (u8::from(input.action2) << 5)
        | (u8::from(input.action3) << 6)
        | (u8::from(input.action4) << 7))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn product_bridge_cabinet_ports_receive_active_low_controls_and_preserve_device_bits() {
        let idle = NeoGeoMvsInputSnapshot {
            player_one: 0xff5a,
            player_two: 0xff3c,
            test: 0xffc0,
            audio_coin: 0x7e9f,
            system: 0xbfff,
        };
        let pressed = latch(
            ArcadeCabinetFrameInput {
                player1: ArcadeCabinetButtons {
                    up: true,
                    action1: true,
                    coin: true,
                    start: true,
                    ..Default::default()
                },
                player2: ArcadeCabinetButtons {
                    right: true,
                    action4: true,
                    coin: true,
                    start: true,
                    ..Default::default()
                },
                ..Default::default()
            },
            idle,
        );
        assert_eq!(pressed.player_one, 0xee5a);
        assert_eq!(pressed.player_two, 0x773c);
        assert_eq!(pressed.audio_coin, 0x7e9c);
        assert_eq!(pressed.system, 0xbaff);
        assert_eq!(pressed.test, idle.test);
        assert_eq!(latch(ArcadeCabinetFrameInput::default(), pressed), idle);
    }
}
