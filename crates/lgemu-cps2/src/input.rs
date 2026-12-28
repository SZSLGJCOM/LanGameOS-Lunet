//! CPS-2 cabinet input layouts.
//!
//! CPS-2 board input words are shared by several cabinet configurations.  A
//! layout is therefore part of a selected board profile, rather than an
//! assumption made by a generic player-number offset.

use crate::bus::Cps2InputPorts;

/// Physical cabinet wiring exposed by a selected CPS-2 set profile.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum Cps2InputLayout {
    /// Two joysticks with one action button per player.
    TwoPlayerOneButton,
    /// Two one-button panels with an alternate pair of absolute paddle inputs.
    ///
    /// The CPS-2 board selects the digital or paddle word through its EEPROM
    /// output latch; Puzz Loop 2 uses this wiring.
    TwoPlayerOneButtonWithPaddles,
    /// Two joysticks with two action buttons per player.
    TwoPlayerTwoButtons,
    /// Two joysticks with three action buttons per player.
    TwoPlayerThreeButtons,
    /// Two joysticks with six action buttons per player.
    TwoPlayerSixButtons,
    /// One joystick with two action buttons and two cabinet coin slots.
    OnePlayerTwoButtons,
    /// One joystick with three action buttons and two cabinet coin slots.
    OnePlayerThreeButtons,
    /// Two four-answer quiz panels. Direction lines carry the four answers.
    QuizFourButtons,
    /// Four joysticks with four buttons each (MAME `cps2_4p4b`, e.g. ddtod/ddsom):
    /// P1/P2 on IN0, P3/P4 on IN1, START3/4 and COIN3/4 on IN2.
    FourPlayerFourButtons,
    /// Four joysticks with two buttons each (MAME `cps2_4p2b`, e.g. batcir).
    FourPlayerTwoButtons,
    /// Three joysticks with three buttons each (MAME `cps2_3p3b`, e.g. avsp/armwar).
    ThreePlayerThreeButtons,
    /// Two three-button panels plus two rotary spinners (MAME `ecofghtr`,
    /// "Use Spinners: Yes"). IN1 bit 4 is held low to select spinner mode and
    /// IN0 is multiplexed with the dial values through EEPROM output bit 8.
    TwoPlayerThreeButtonsWithSpinners,
}

impl Cps2InputLayout {
    pub const fn players(self) -> u8 {
        match self {
            Self::OnePlayerTwoButtons | Self::OnePlayerThreeButtons => 1,
            Self::ThreePlayerThreeButtons => 3,
            Self::FourPlayerFourButtons | Self::FourPlayerTwoButtons => 4,
            _ => 2,
        }
    }

    pub const fn action_buttons_per_player(self) -> u8 {
        match self {
            Self::TwoPlayerOneButton | Self::TwoPlayerOneButtonWithPaddles => 1,
            Self::TwoPlayerTwoButtons => 2,
            Self::TwoPlayerThreeButtons | Self::TwoPlayerThreeButtonsWithSpinners => 3,
            Self::TwoPlayerSixButtons => 6,
            Self::OnePlayerTwoButtons => 2,
            Self::OnePlayerThreeButtons => 3,
            Self::QuizFourButtons => 4,
            Self::FourPlayerFourButtons => 4,
            Self::FourPlayerTwoButtons => 2,
            Self::ThreePlayerThreeButtons => 3,
        }
    }

    pub const fn coin_slots(self) -> u8 {
        2
    }

    /// Whether IN0 may switch between joystick wiring and two absolute
    /// paddle values through the board's EEPROM output latch.
    pub const fn uses_paddle_dials(self) -> bool {
        matches!(self, Self::TwoPlayerOneButtonWithPaddles)
    }

    /// Whether IN0 is multiplexed with two relative spinners (Eco Fighters).
    /// The host feeds them through `player1_paddle`/`player2_paddle`; the
    /// signed per-frame change of those eight-bit values turns the dial.
    pub const fn uses_spinner_dials(self) -> bool {
        matches!(self, Self::TwoPlayerThreeButtonsWithSpinners)
    }
}

/// One player's host-facing cabinet controls.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Cps2ExecutionProbePlayerInput {
    pub up: bool,
    pub down: bool,
    pub left: bool,
    pub right: bool,
    pub button_1: bool,
    pub button_2: bool,
    pub button_3: bool,
    pub button_4: bool,
    pub button_5: bool,
    pub button_6: bool,
    pub coin: bool,
    pub start: bool,
}

/// Player 3/4 controls for three- and four-player cabinets. Kept separate from
/// [`Cps2ExecutionProbeInput`] so existing two-player callers are unchanged.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Cps2ExtraPlayersInput {
    pub player3: Cps2ExecutionProbePlayerInput,
    pub player4: Cps2ExecutionProbePlayerInput,
}

/// Host input latched at the beginning of one execution-probe frame.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Cps2ExecutionProbeInput {
    pub player1: Cps2ExecutionProbePlayerInput,
    pub player2: Cps2ExecutionProbePlayerInput,
    /// Absolute P1 paddle position for a selected paddle-capable cabinet.
    ///
    /// This is not active-low: it is the board-visible eight-bit dial value.
    pub player1_paddle: u8,
    /// Absolute P2 paddle position for a selected paddle-capable cabinet.
    ///
    /// This is not active-low: it is the board-visible eight-bit dial value.
    pub player2_paddle: u8,
    pub service_credit: bool,
}

impl Cps2ExecutionProbeInput {
    /// Maps the standard two-player, six-button cabinet wiring.
    pub fn to_input_ports(self) -> Cps2InputPorts {
        self.to_input_ports_with_layout(Cps2InputLayout::TwoPlayerSixButtons)
    }

    /// Maps this host input to active-low CPS-2 input words for `layout`.
    pub fn to_input_ports_with_layout(self, layout: Cps2InputLayout) -> Cps2InputPorts {
        self.to_input_ports_with_layout_and_extra_players(layout, Cps2ExtraPlayersInput::default())
    }

    /// Maps host input, including players 3/4 for multi-player cabinets.
    pub fn to_input_ports_with_layout_and_extra_players(
        self,
        layout: Cps2InputLayout,
        extra: Cps2ExtraPlayersInput,
    ) -> Cps2InputPorts {
        let mut ports = Cps2InputPorts::default();
        match layout {
            Cps2InputLayout::TwoPlayerOneButton
            | Cps2InputLayout::TwoPlayerOneButtonWithPaddles => {
                map_two_player_one_button(&mut ports, self)
            }
            Cps2InputLayout::TwoPlayerTwoButtons => map_two_player_two_buttons(&mut ports, self),
            Cps2InputLayout::TwoPlayerThreeButtons => {
                map_two_player_three_buttons(&mut ports, self)
            }
            Cps2InputLayout::TwoPlayerThreeButtonsWithSpinners => {
                map_two_player_three_buttons(&mut ports, self);
                // MAME ecofghtr IN1 0x10 = 0: "Use Spinners: Yes" (default).
                ports.input1 &= !0x0010;
            }
            Cps2InputLayout::TwoPlayerSixButtons => map_two_player_six_buttons(&mut ports, self),
            Cps2InputLayout::OnePlayerTwoButtons => map_one_player_two_buttons(&mut ports, self),
            Cps2InputLayout::OnePlayerThreeButtons => {
                map_one_player_three_buttons(&mut ports, self)
            }
            Cps2InputLayout::QuizFourButtons => map_quiz_four_buttons(&mut ports, self),
            Cps2InputLayout::FourPlayerFourButtons => {
                map_multi_player(&mut ports, self, extra, 4, 4)
            }
            Cps2InputLayout::FourPlayerTwoButtons => {
                map_multi_player(&mut ports, self, extra, 4, 2)
            }
            Cps2InputLayout::ThreePlayerThreeButtons => {
                map_multi_player(&mut ports, self, extra, 3, 3)
            }
        }
        map_common_cabinet_controls(&mut ports, self, layout.players() >= 2);
        ports
    }

    pub const fn paddle_positions(self) -> [u8; 2] {
        [self.player1_paddle, self.player2_paddle]
    }
}

fn map_two_player_one_button(ports: &mut Cps2InputPorts, input: Cps2ExecutionProbeInput) {
    map_directional_one_button_player(ports, input.player1, 0);
    map_directional_one_button_player(ports, input.player2, 8);
}

fn map_two_player_two_buttons(ports: &mut Cps2InputPorts, input: Cps2ExecutionProbeInput) {
    map_directional_two_button_player(ports, input.player1, 0);
    map_directional_two_button_player(ports, input.player2, 8);
}

fn map_two_player_three_buttons(ports: &mut Cps2InputPorts, input: Cps2ExecutionProbeInput) {
    map_directional_three_button_player(ports, input.player1, 0);
    map_directional_three_button_player(ports, input.player2, 8);
}

fn map_two_player_six_buttons(ports: &mut Cps2InputPorts, input: Cps2ExecutionProbeInput) {
    map_directional_three_button_player(ports, input.player1, 0);
    map_directional_three_button_player(ports, input.player2, 8);

    set_active_low(&mut ports.input1, 0, input.player1.button_4);
    set_active_low(&mut ports.input1, 1, input.player1.button_5);
    set_active_low(&mut ports.input1, 2, input.player1.button_6);
    set_active_low(&mut ports.input1, 4, input.player2.button_4);
    set_active_low(&mut ports.input1, 5, input.player2.button_5);
    set_active_low(&mut ports.input2, 14, input.player2.button_6);
}

/// MAME `cps2_4p4b` family: each player byte is R,L,D,U,B1,B2,B3,B4 (active low);
/// P1 IN0 low, P2 IN0 high, P3 IN1 low, P4 IN1 high; START3/4 IN2 bits 10/11,
/// COIN3/4 IN2 bits 14/15.
fn map_multi_player(
    ports: &mut Cps2InputPorts,
    input: Cps2ExecutionProbeInput,
    extra: Cps2ExtraPlayersInput,
    players: u8,
    buttons: u8,
) {
    map_player_byte(&mut ports.input0, input.player1, 0, buttons);
    map_player_byte(&mut ports.input0, input.player2, 8, buttons);
    map_player_byte(&mut ports.input1, extra.player3, 0, buttons);
    set_active_low(&mut ports.input2, 10, extra.player3.start);
    set_active_low(&mut ports.input2, 14, extra.player3.coin);
    if players >= 4 {
        map_player_byte(&mut ports.input1, extra.player4, 8, buttons);
        set_active_low(&mut ports.input2, 11, extra.player4.start);
        set_active_low(&mut ports.input2, 15, extra.player4.coin);
    }
}

fn map_player_byte(word: &mut u16, input: Cps2ExecutionProbePlayerInput, lane: u8, buttons: u8) {
    set_active_low(word, lane, input.right);
    set_active_low(word, lane + 1, input.left);
    set_active_low(word, lane + 2, input.down);
    set_active_low(word, lane + 3, input.up);
    let pressed = [
        input.button_1,
        input.button_2,
        input.button_3,
        input.button_4,
    ];
    for (index, pressed) in pressed.into_iter().take(usize::from(buttons)).enumerate() {
        set_active_low(word, lane + 4 + index as u8, pressed);
    }
}

fn map_quiz_four_buttons(ports: &mut Cps2InputPorts, input: Cps2ExecutionProbeInput) {
    map_quiz_player(ports, input.player1, 0);
    map_quiz_player(ports, input.player2, 8);
}

fn map_one_player_two_buttons(ports: &mut Cps2InputPorts, input: Cps2ExecutionProbeInput) {
    map_directional_two_button_player(ports, input.player1, 0);
}

fn map_one_player_three_buttons(ports: &mut Cps2InputPorts, input: Cps2ExecutionProbeInput) {
    map_directional_three_button_player(ports, input.player1, 0);
}

fn map_directional_one_button_player(
    ports: &mut Cps2InputPorts,
    input: Cps2ExecutionProbePlayerInput,
    lane: u8,
) {
    set_active_low(&mut ports.input0, lane, input.right);
    set_active_low(&mut ports.input0, lane + 1, input.left);
    set_active_low(&mut ports.input0, lane + 2, input.down);
    set_active_low(&mut ports.input0, lane + 3, input.up);
    set_active_low(&mut ports.input0, lane + 4, input.button_1);
}

fn map_directional_two_button_player(
    ports: &mut Cps2InputPorts,
    input: Cps2ExecutionProbePlayerInput,
    lane: u8,
) {
    set_active_low(&mut ports.input0, lane, input.right);
    set_active_low(&mut ports.input0, lane + 1, input.left);
    set_active_low(&mut ports.input0, lane + 2, input.down);
    set_active_low(&mut ports.input0, lane + 3, input.up);
    set_active_low(&mut ports.input0, lane + 4, input.button_1);
    set_active_low(&mut ports.input0, lane + 5, input.button_2);
}

fn map_directional_three_button_player(
    ports: &mut Cps2InputPorts,
    input: Cps2ExecutionProbePlayerInput,
    lane: u8,
) {
    set_active_low(&mut ports.input0, lane, input.right);
    set_active_low(&mut ports.input0, lane + 1, input.left);
    set_active_low(&mut ports.input0, lane + 2, input.down);
    set_active_low(&mut ports.input0, lane + 3, input.up);
    set_active_low(&mut ports.input0, lane + 4, input.button_1);
    set_active_low(&mut ports.input0, lane + 5, input.button_2);
    set_active_low(&mut ports.input0, lane + 6, input.button_3);
}

fn map_quiz_player(ports: &mut Cps2InputPorts, input: Cps2ExecutionProbePlayerInput, lane: u8) {
    set_active_low(&mut ports.input0, lane, input.button_4);
    set_active_low(&mut ports.input0, lane + 1, input.button_3);
    set_active_low(&mut ports.input0, lane + 2, input.button_2);
    set_active_low(&mut ports.input0, lane + 3, input.button_1);
}

fn map_common_cabinet_controls(
    ports: &mut Cps2InputPorts,
    input: Cps2ExecutionProbeInput,
    has_second_start: bool,
) {
    // IN2 keeps EEPROM/test/service signalling in its low byte. Cabinet start
    // and coin lines occupy the high byte.
    set_active_low(&mut ports.input2, 12, input.player1.coin);
    set_active_low(&mut ports.input2, 13, input.player2.coin);
    set_active_low(&mut ports.input2, 2, input.service_credit);
    set_active_low(&mut ports.input2, 8, input.player1.start);
    if has_second_start {
        set_active_low(&mut ports.input2, 9, input.player2.start);
    }
}

fn set_active_low(word: &mut u16, bit: u8, pressed: bool) {
    if pressed {
        *word &= !(1_u16 << bit);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all_pressed() -> Cps2ExecutionProbePlayerInput {
        Cps2ExecutionProbePlayerInput {
            up: true,
            down: true,
            left: true,
            right: true,
            button_1: true,
            button_2: true,
            button_3: true,
            button_4: true,
            button_5: true,
            button_6: true,
            coin: true,
            start: true,
        }
    }

    #[test]
    fn four_player_four_button_layout_matches_mame_cps2_4p4b() {
        let p1 = Cps2ExecutionProbeInput {
            player1: Cps2ExecutionProbePlayerInput {
                button_4: true,
                ..Default::default()
            },
            ..Default::default()
        }
        .to_input_ports_with_layout(Cps2InputLayout::FourPlayerFourButtons);
        // BUTTON4 P1 is IN0 0x0080 (not the six-button IN1 0x0001 line).
        assert_eq!(p1.input0, 0xff7f);
        assert_eq!(p1.input1, 0xffff);

        let extra = Cps2ExtraPlayersInput {
            player3: all_pressed(),
            player4: all_pressed(),
        };
        let ports = Cps2ExecutionProbeInput::default()
            .to_input_ports_with_layout_and_extra_players(
                Cps2InputLayout::FourPlayerFourButtons,
                extra,
            );
        assert_eq!(ports.input0, 0xffff);
        assert_eq!(ports.input1, 0x0000);
        // START3 0x0400, START4 0x0800, COIN3 0x4000, COIN4 0x8000.
        assert_eq!(ports.input2 & 0xcc00, 0);
        assert_eq!(ports.input2 & 0x3300, 0x3300);
    }

    #[test]
    fn four_player_two_button_and_three_player_layouts_mask_unwired_lines() {
        let extra = Cps2ExtraPlayersInput {
            player3: all_pressed(),
            player4: all_pressed(),
        };
        let two = Cps2ExecutionProbeInput {
            player1: all_pressed(),
            ..Default::default()
        }
        .to_input_ports_with_layout_and_extra_players(Cps2InputLayout::FourPlayerTwoButtons, extra);
        assert_eq!(two.input0, 0xffc0);
        assert_eq!(two.input1, 0xc0c0);

        let three = Cps2ExecutionProbeInput::default()
            .to_input_ports_with_layout_and_extra_players(
                Cps2InputLayout::ThreePlayerThreeButtons,
                extra,
            );
        assert_eq!(three.input1, 0xff80);
        assert_eq!(three.input2 & 0x0400, 0, "START3 wired");
        assert_eq!(three.input2 & 0x0800, 0x0800, "START4 not wired");
        assert_eq!(three.input2 & 0x8000, 0x8000, "COIN4 not wired");
    }

    #[test]
    fn six_button_layout_uses_the_second_player_sixth_button_line() {
        let ports = Cps2ExecutionProbeInput {
            player2: Cps2ExecutionProbePlayerInput {
                button_4: true,
                button_5: true,
                button_6: true,
                ..Cps2ExecutionProbePlayerInput::default()
            },
            ..Cps2ExecutionProbeInput::default()
        }
        .to_input_ports();

        assert_eq!(ports.input1 & 0x0030, 0);
        assert_eq!(ports.input2 & (1 << 14), 0);
        assert_ne!(ports.input1 & (1 << 8), 0);
    }

    #[test]
    fn two_button_layout_leaves_unwired_third_and_extra_button_lines_inactive() {
        let ports = Cps2ExecutionProbeInput {
            player1: Cps2ExecutionProbePlayerInput {
                right: true,
                button_1: true,
                button_2: true,
                button_3: true,
                button_4: true,
                ..Cps2ExecutionProbePlayerInput::default()
            },
            player2: Cps2ExecutionProbePlayerInput {
                left: true,
                button_1: true,
                button_2: true,
                button_3: true,
                button_6: true,
                ..Cps2ExecutionProbePlayerInput::default()
            },
            ..Cps2ExecutionProbeInput::default()
        }
        .to_input_ports_with_layout(Cps2InputLayout::TwoPlayerTwoButtons);

        assert_eq!(ports.input0 & 0x3231, 0);
        assert_ne!(ports.input0 & ((1 << 6) | (1 << 14)), 0);
        assert_eq!(ports.input1, 0xffff);
        assert_ne!(ports.input2 & (1 << 14), 0);
    }

    #[test]
    fn quiz_layout_places_answers_on_the_direction_lines() {
        let ports = Cps2ExecutionProbeInput {
            player1: Cps2ExecutionProbePlayerInput {
                button_1: true,
                button_4: true,
                ..Cps2ExecutionProbePlayerInput::default()
            },
            player2: Cps2ExecutionProbePlayerInput {
                button_2: true,
                button_3: true,
                ..Cps2ExecutionProbePlayerInput::default()
            },
            ..Cps2ExecutionProbeInput::default()
        }
        .to_input_ports_with_layout(Cps2InputLayout::QuizFourButtons);

        assert_eq!(ports.input0 & ((1 << 0) | (1 << 3)), 0);
        assert_eq!(ports.input0 & ((1 << 9) | (1 << 10)), 0);
        assert_ne!(ports.input0 & (1 << 4), 0);
        assert_ne!(ports.input0 & (1 << 12), 0);
    }

    #[test]
    fn one_player_three_button_layout_ignores_second_player_start_and_controls() {
        let input = Cps2ExecutionProbeInput {
            player1: Cps2ExecutionProbePlayerInput {
                right: true,
                button_1: true,
                button_2: true,
                button_3: true,
                coin: true,
                start: true,
                ..Cps2ExecutionProbePlayerInput::default()
            },
            player2: Cps2ExecutionProbePlayerInput {
                left: true,
                button_1: true,
                button_2: true,
                button_3: true,
                coin: true,
                start: true,
                ..Cps2ExecutionProbePlayerInput::default()
            },
            ..Cps2ExecutionProbeInput::default()
        };

        let ports = input.to_input_ports_with_layout(Cps2InputLayout::OnePlayerThreeButtons);

        assert_eq!(ports.input0 & 0x0071, 0);
        assert_ne!(ports.input0 & 0x7f00, 0);
        assert_eq!(ports.input2 & ((1 << 8) | (1 << 12) | (1 << 13)), 0);
        assert_ne!(ports.input2 & (1 << 9), 0);
        assert_eq!(Cps2InputLayout::OnePlayerThreeButtons.players(), 1);
        assert_eq!(
            Cps2InputLayout::OnePlayerThreeButtons.action_buttons_per_player(),
            3
        );
    }

    #[test]
    fn paddle_layout_preserves_one_button_digital_wiring_and_paddle_positions() {
        let input = Cps2ExecutionProbeInput {
            player1: Cps2ExecutionProbePlayerInput {
                button_1: true,
                ..Cps2ExecutionProbePlayerInput::default()
            },
            player2: Cps2ExecutionProbePlayerInput {
                left: true,
                button_1: true,
                ..Cps2ExecutionProbePlayerInput::default()
            },
            player1_paddle: 0x25,
            player2_paddle: 0xd2,
            ..Cps2ExecutionProbeInput::default()
        };

        let ports =
            input.to_input_ports_with_layout(Cps2InputLayout::TwoPlayerOneButtonWithPaddles);

        assert_eq!(ports.input0 & ((1 << 4) | (1 << 9) | (1 << 12)), 0);
        assert_eq!(input.paddle_positions(), [0x25, 0xd2]);
        assert!(Cps2InputLayout::TwoPlayerOneButtonWithPaddles.uses_paddle_dials());
        assert!(!Cps2InputLayout::TwoPlayerOneButtonWithPaddles.uses_spinner_dials());
    }

    #[test]
    fn ecofghtr_spinner_layout_selects_mame_use_spinners_yes() {
        let layout = Cps2InputLayout::TwoPlayerThreeButtonsWithSpinners;
        assert!(layout.uses_spinner_dials());
        assert_eq!(layout.players(), 2);
        assert_eq!(layout.action_buttons_per_player(), 3);
        let mut input = Cps2ExecutionProbeInput::default();
        input.player1.button_1 = true;
        let spin = input.to_input_ports_with_layout(layout);
        let plain = input.to_input_ports_with_layout(Cps2InputLayout::TwoPlayerThreeButtons);
        assert_eq!(spin.input0, plain.input0);
        assert_eq!(spin.input1 & 0x0010, 0, "IN1 0x10 low = Use Spinners: Yes");
        assert_eq!(plain.input1 & 0x0010, 0x0010);
        assert_eq!(spin.input1 | 0x0010, plain.input1);
    }
}
