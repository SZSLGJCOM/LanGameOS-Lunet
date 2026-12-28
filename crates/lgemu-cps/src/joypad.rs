use crate::input::ArcadeButtons;
use crate::romdb::CpsExtraButtonProfile;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InputState {
    player1: ArcadeButtons,
    player2: ArcadeButtons,
}

impl InputState {
    pub fn new() -> Self {
        Self {
            player1: ArcadeButtons::default(),
            player2: ArcadeButtons::default(),
        }
    }

    pub fn set_frame_input(&mut self, input: crate::input::CpsFrameInput) {
        self.player1 = input.player1;
        self.player2 = input.player2;
    }

    /// CPS-1 `IN1`: player 1 occupies the low byte and player 2 the high byte.
    pub fn read_players(&self, wiring: CpsExtraButtonProfile) -> u16 {
        u16::from(pack_player(self.player1, wiring))
            | (u16::from(pack_player(self.player2, wiring)) << 8)
    }

    /// CPS-1 `IN0`, returned through the first DIP/system word at `0x800018`.
    pub fn read_system(&self, wiring: CpsExtraButtonProfile) -> u8 {
        let mut value = 0xff;
        set_active_low(&mut value, 0, self.player1.coin);
        set_active_low(&mut value, 1, self.player2.coin);
        set_active_low(&mut value, 4, self.player1.start);
        set_active_low(&mut value, 5, self.player2.start);
        if matches!(wiring, CpsExtraButtonProfile::ChangerSixButtons) {
            // The CPS Changer pad shares the coin lines with button 5 and drives button 6 on
            // the two otherwise unused high bits.
            set_active_low(&mut value, 0, self.player1.mk);
            set_active_low(&mut value, 1, self.player2.mk);
            set_active_low(&mut value, 6, self.player1.hk);
            set_active_low(&mut value, 7, self.player2.hk);
        }
        value
    }

    /// SF2 `IN2`: the three kick buttons for both players. Other wirings leave the port idle.
    pub fn read_extra_buttons(&self, wiring: CpsExtraButtonProfile) -> u8 {
        if !matches!(wiring, CpsExtraButtonProfile::ThreeButtonsPerPlayer) {
            return 0xff;
        }
        let mut value = 0xff;
        set_active_low(&mut value, 0, self.player1.lk);
        set_active_low(&mut value, 1, self.player1.mk);
        set_active_low(&mut value, 2, self.player1.hk);
        set_active_low(&mut value, 4, self.player2.lk);
        set_active_low(&mut value, 5, self.player2.mk);
        set_active_low(&mut value, 6, self.player2.hk);
        value
    }
}

impl Default for InputState {
    fn default() -> Self {
        Self::new()
    }
}

fn pack_player(buttons: ArcadeButtons, wiring: CpsExtraButtonProfile) -> u8 {
    let mut value = 0xff;
    set_active_low(&mut value, 0, buttons.right);
    set_active_low(&mut value, 1, buttons.left);
    set_active_low(&mut value, 2, buttons.down);
    set_active_low(&mut value, 3, buttons.up);
    set_active_low(&mut value, 4, buttons.lp);
    set_active_low(&mut value, 5, buttons.mp);
    set_active_low(&mut value, 6, buttons.hp);
    if matches!(
        wiring,
        CpsExtraButtonProfile::FourthButtonInPlayerByte | CpsExtraButtonProfile::ChangerSixButtons
    ) {
        set_active_low(&mut value, 7, buttons.lk);
    }
    value
}

fn set_active_low(value: &mut u8, bit: u8, active: bool) {
    if active {
        *value &= !(1 << bit);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::CpsFrameInput;

    const SF2: CpsExtraButtonProfile = CpsExtraButtonProfile::ThreeButtonsPerPlayer;

    #[test]
    fn neutral_inputs_are_all_inactive_high() {
        let input = InputState::new();
        assert_eq!(input.read_players(SF2), 0xffff);
        assert_eq!(input.read_system(SF2), 0xff);
        assert_eq!(input.read_extra_buttons(SF2), 0xff);
    }

    #[test]
    fn players_share_the_real_in1_word() {
        let mut input = InputState::new();
        input.set_frame_input(CpsFrameInput {
            player1: ArcadeButtons {
                right: true,
                lp: true,
                hp: true,
                ..ArcadeButtons::default()
            },
            player2: ArcadeButtons {
                left: true,
                mp: true,
                ..ArcadeButtons::default()
            },
        });

        let players = input.read_players(SF2);
        assert_eq!(players & 0x0051, 0);
        assert_eq!(players & 0x2200, 0);
        assert_ne!(players & 0x0080, 0);
        assert_ne!(players & 0x8000, 0);
    }

    #[test]
    fn coin_and_start_lines_use_system_port() {
        let mut input = InputState::new();
        input.set_frame_input(CpsFrameInput {
            player1: ArcadeButtons {
                coin: true,
                ..ArcadeButtons::default()
            },
            player2: ArcadeButtons {
                start: true,
                ..ArcadeButtons::default()
            },
        });

        assert_eq!(input.read_system(SF2) & 0x21, 0);
        assert_eq!(input.read_players(SF2), 0xffff);
    }

    #[test]
    fn kicks_use_sf2_extra_button_port() {
        let mut input = InputState::new();
        input.set_frame_input(CpsFrameInput {
            player1: ArcadeButtons {
                lk: true,
                hk: true,
                ..ArcadeButtons::default()
            },
            player2: ArcadeButtons {
                mk: true,
                ..ArcadeButtons::default()
            },
        });

        assert_eq!(input.read_extra_buttons(SF2) & 0x25, 0);
        assert_eq!(input.read_players(SF2), 0xffff);
    }

    #[test]
    fn cloned_input_state_is_independent() {
        let original = InputState::new();
        let mut cloned = original.clone();
        cloned.set_frame_input(CpsFrameInput {
            player1: ArcadeButtons {
                up: true,
                coin: true,
                hk: true,
                ..ArcadeButtons::default()
            },
            ..CpsFrameInput::default()
        });

        assert_eq!(original.read_players(SF2), 0xffff);
        assert_eq!(original.read_system(SF2), 0xff);
        assert_eq!(original.read_extra_buttons(SF2), 0xff);
        assert_ne!(cloned, original);
    }

    #[test]
    fn quiz_fourth_button_uses_bit_seven_of_each_player_byte() {
        let mut input = InputState::new();
        input.set_frame_input(CpsFrameInput {
            player1: ArcadeButtons {
                lk: true,
                ..ArcadeButtons::default()
            },
            player2: ArcadeButtons {
                lk: true,
                ..ArcadeButtons::default()
            },
        });
        let quiz = CpsExtraButtonProfile::FourthButtonInPlayerByte;

        assert_eq!(input.read_players(quiz), 0x7f7f);
        assert_eq!(input.read_extra_buttons(quiz), 0xff);
        assert_eq!(input.read_players(SF2), 0xffff);
    }

    #[test]
    fn changer_pad_drives_buttons_five_and_six_on_the_system_port() {
        let mut input = InputState::new();
        input.set_frame_input(CpsFrameInput {
            player1: ArcadeButtons {
                mk: true,
                ..ArcadeButtons::default()
            },
            player2: ArcadeButtons {
                lk: true,
                hk: true,
                ..ArcadeButtons::default()
            },
        });
        let changer = CpsExtraButtonProfile::ChangerSixButtons;

        assert_eq!(input.read_system(changer), 0x7e);
        assert_eq!(input.read_players(changer), 0x7fff);
        assert_eq!(input.read_system(SF2), 0xff);
    }
}
