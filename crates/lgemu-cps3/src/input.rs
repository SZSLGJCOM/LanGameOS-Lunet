//! CPS-3 cabinet controls mapped to the board's active-low input ports.
//!
//! CPS-3 exposes the primary and extended controls as two 32-bit active-low
//! values. Keeping the mapping here prevents callers from scattering raw bit
//! masks through host session code while leaving the existing low-level port
//! API available for hardware research.

/// One player's standard CPS-3 cabinet controls.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Cps3CabinetButtons {
    pub up: bool,
    pub down: bool,
    pub left: bool,
    pub right: bool,
    pub button1: bool,
    pub button2: bool,
    pub button3: bool,
    pub button4: bool,
    pub button5: bool,
    pub button6: bool,
    pub start: bool,
    pub coin: bool,
}

/// Board-neutral host input for the standard two-player CPS-3 cabinet.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Cps3CabinetInput {
    pub player1: Cps3CabinetButtons,
    pub player2: Cps3CabinetButtons,
    pub service: bool,
    pub test: bool,
}

/// The exact active-low values presented to the CPS-3 `INPUTS` and `EXTRA` ports.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, langameos_codec::SchemaWrite, langameos_codec::SchemaRead,
)]
#[wincode(crate = "langameos_codec::__wincode")]
pub struct Cps3InputPorts {
    inputs: u32,
    extra_inputs: u32,
}

impl Cps3InputPorts {
    /// All controls released, matching the board's electrical idle level.
    pub const fn released() -> Self {
        Self {
            inputs: u32::MAX,
            extra_inputs: u32::MAX,
        }
    }

    pub const fn inputs(self) -> u32 {
        self.inputs
    }

    pub const fn extra_inputs(self) -> u32 {
        self.extra_inputs
    }
}

impl Default for Cps3InputPorts {
    fn default() -> Self {
        Self::released()
    }
}

impl Cps3CabinetInput {
    /// Maps host controls onto the CPS-3 `INPUTS` and `EXTRA` bit layout.
    pub fn to_active_low_ports(self) -> Cps3InputPorts {
        let mut ports = Cps3InputPorts::released();
        apply_player_inputs(&mut ports, self.player1, 0);
        apply_player_inputs(&mut ports, self.player2, 8);

        clear_when_pressed(&mut ports.inputs, 1 << 16, self.service);
        clear_when_pressed(&mut ports.inputs, 1 << 17, self.test);
        clear_when_pressed(&mut ports.inputs, 1 << 24, self.player1.coin);
        clear_when_pressed(&mut ports.inputs, 1 << 25, self.player2.coin);
        clear_when_pressed(&mut ports.inputs, 1 << 26, self.player2.button6);
        clear_when_pressed(&mut ports.inputs, 1 << 28, self.player1.start);
        clear_when_pressed(&mut ports.inputs, 1 << 29, self.player2.start);

        clear_when_pressed(&mut ports.extra_inputs, 1 << 17, self.player1.button6);
        clear_when_pressed(&mut ports.extra_inputs, 1 << 18, self.player1.button5);
        clear_when_pressed(&mut ports.extra_inputs, 1 << 19, self.player1.button4);
        clear_when_pressed(&mut ports.extra_inputs, 1 << 20, self.player2.button4);
        clear_when_pressed(&mut ports.extra_inputs, 1 << 21, self.player2.button5);
        ports
    }
}

fn apply_player_inputs(ports: &mut Cps3InputPorts, input: Cps3CabinetButtons, shift: u32) {
    clear_when_pressed(&mut ports.inputs, 1 << shift, input.up);
    clear_when_pressed(&mut ports.inputs, 1 << (shift + 1), input.down);
    clear_when_pressed(&mut ports.inputs, 1 << (shift + 2), input.left);
    clear_when_pressed(&mut ports.inputs, 1 << (shift + 3), input.right);
    clear_when_pressed(&mut ports.inputs, 1 << (shift + 4), input.button1);
    clear_when_pressed(&mut ports.inputs, 1 << (shift + 5), input.button2);
    clear_when_pressed(&mut ports.inputs, 1 << (shift + 6), input.button3);
}

fn clear_when_pressed(port: &mut u32, mask: u32, pressed: bool) {
    if pressed {
        *port &= !mask;
    }
}

#[cfg(test)]
mod tests {
    use super::{Cps3CabinetButtons, Cps3CabinetInput, Cps3InputPorts};

    #[test]
    fn released_cabinet_preserves_both_active_low_ports() {
        assert_eq!(
            Cps3CabinetInput::default().to_active_low_ports(),
            Cps3InputPorts::released()
        );
    }

    #[test]
    fn standard_two_player_six_button_cabinet_uses_the_board_bit_layout() {
        let pressed = Cps3CabinetButtons {
            up: true,
            down: true,
            left: true,
            right: true,
            button1: true,
            button2: true,
            button3: true,
            button4: true,
            button5: true,
            button6: true,
            start: true,
            coin: true,
        };
        let ports = Cps3CabinetInput {
            player1: pressed,
            player2: pressed,
            service: true,
            test: true,
        }
        .to_active_low_ports();

        let inputs_pressed = (0..=6).fold(0_u32, |mask, bit| mask | (1 << bit))
            | (8..=14).fold(0_u32, |mask, bit| mask | (1 << bit))
            | (1 << 16)
            | (1 << 17)
            | (1 << 24)
            | (1 << 25)
            | (1 << 26)
            | (1 << 28)
            | (1 << 29);
        let extra_pressed = (1 << 17) | (1 << 18) | (1 << 19) | (1 << 20) | (1 << 21);
        assert_eq!(ports.inputs(), !inputs_pressed);
        assert_eq!(ports.extra_inputs(), !extra_pressed);
    }

    #[test]
    fn player_one_and_two_extended_button_lanes_remain_distinct() {
        let ports = Cps3CabinetInput {
            player1: Cps3CabinetButtons {
                button4: true,
                ..Cps3CabinetButtons::default()
            },
            player2: Cps3CabinetButtons {
                button6: true,
                ..Cps3CabinetButtons::default()
            },
            ..Cps3CabinetInput::default()
        }
        .to_active_low_ports();

        assert_eq!(ports.inputs(), !(1 << 26));
        assert_eq!(ports.extra_inputs(), !(1 << 19));
    }
}
