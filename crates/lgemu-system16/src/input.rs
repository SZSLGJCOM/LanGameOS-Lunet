//! System 16A/16B cabinet controls (MAME `segas16a.cpp` `system16a_generic`
//! and `segas16b.cpp` `system16b_generic` `INPUT_PORTS`; Shinobi, Altered
//! Beast and Golden Axe only modify the DIP switch banks).
//!
//! Every control is active low. The coin mechanism closes its switch for a
//! fixed pulse per inserted coin, so a one-frame host tap is still seen by the
//! game's coin debounce and a held coin key inserts one coin, not a stream.

/// Frames a coin switch stays closed per coin: 4 frames (~67 ms), in the range
/// of a real coin mechanism's pulse and several VBLANK input samples long.
pub const SYSTEM16_COIN_PULSE_FRAMES: u8 = 4;

/// One player's panel: 8-way joystick, three buttons, start and a coin slot.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct System16PlayerInput {
    pub up: bool,
    pub down: bool,
    pub left: bool,
    pub right: bool,
    pub button1: bool,
    pub button2: bool,
    pub button3: bool,
    pub start: bool,
    pub coin: bool,
}

/// Host input latched at the start of one frame.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct System16FrameInput {
    pub player1: System16PlayerInput,
    pub player2: System16PlayerInput,
    /// `PORT_SERVICE_NO_TOGGLE` test switch.
    pub test: bool,
    /// `IPT_SERVICE1` service credit.
    pub service: bool,
}

/// Board-visible input bytes (active low) read at `standard_io` 0x1000.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct System16InputPorts {
    /// `SERVICE`: D0 coin 1, D1 coin 2, D2 test, D3 service, D4 start 1, D5 start 2.
    pub service: u8,
    /// `P1`: D0 button 3, D1 button 1, D2 button 2, D4 down, D5 up, D6 right, D7 left.
    pub player1: u8,
    /// `P2`: the `P1` layout for player 2.
    pub player2: u8,
}

impl Default for System16InputPorts {
    fn default() -> Self {
        Self {
            service: 0xff,
            player1: 0xff,
            player2: 0xff,
        }
    }
}

/// `sysports[] = { "SERVICE", "P1", "UNUSED", "P2" }` at word `offset & 3`.
impl System16InputPorts {
    pub(crate) const fn port(&self, word: usize) -> u8 {
        match word & 3 {
            0 => self.service,
            1 => self.player1,
            3 => self.player2,
            // `UNUSED`: PORT_BIT( 0xff, IP_ACTIVE_LOW, IPT_UNUSED ).
            _ => 0xff,
        }
    }
}

/// Coin switch pulses for both slots.
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
pub(crate) struct CoinMechanisms {
    slots: [CoinPulse; 2],
}

#[derive(Debug, Clone, Copy, Default, serde::Serialize, serde::Deserialize)]
struct CoinPulse {
    host_pressed: bool,
    frames_left: u8,
}

impl CoinPulse {
    /// A released-to-pressed host edge starts one pulse; the switch reads
    /// closed while the pulse lasts, whatever the host does meanwhile.
    fn next_frame(&mut self, pressed: bool) -> bool {
        if pressed && !self.host_pressed {
            self.frames_left = SYSTEM16_COIN_PULSE_FRAMES;
        }
        self.host_pressed = pressed;
        let closed = self.frames_left > 0;
        self.frames_left = self.frames_left.saturating_sub(1);
        closed
    }
}

impl CoinMechanisms {
    /// Advances the coin pulses one frame and returns the board input bytes.
    pub(crate) fn frame_ports(&mut self, input: &System16FrameInput) -> System16InputPorts {
        self.panel_ports(input, |p| [p.button3, p.button1, p.button2])
    }

    /// The System 18 315-5296 wires the three actions in numerical order.
    pub(crate) fn system18_ports(&mut self, input: &System16FrameInput) -> System16InputPorts {
        self.panel_ports(input, |p| [p.button1, p.button2, p.button3])
    }

    fn panel_ports(
        &mut self,
        input: &System16FrameInput,
        buttons: fn(&System16PlayerInput) -> [bool; 3],
    ) -> System16InputPorts {
        let coin1 = self.slots[0].next_frame(input.player1.coin);
        let coin2 = self.slots[1].next_frame(input.player2.coin);
        let service = active_low(&[
            coin1,
            coin2,
            input.test,
            input.service,
            input.player1.start,
            input.player2.start,
        ]);
        System16InputPorts {
            service,
            player1: player_port(&input.player1, buttons(&input.player1)),
            player2: player_port(&input.player2, buttons(&input.player2)),
        }
    }
}

fn player_port(player: &System16PlayerInput, buttons: [bool; 3]) -> u8 {
    active_low(&[
        buttons[0],
        buttons[1],
        buttons[2],
        false,
        player.down,
        player.up,
        player.right,
        player.left,
    ])
}

/// Bit `n` is 0 when `pressed[n]`; unlisted bits read released (1).
fn active_low(pressed: &[bool]) -> u8 {
    pressed.iter().enumerate().fold(
        0xff,
        |port, (bit, &down)| if down { port & !(1 << bit) } else { port },
    )
}

impl CoinMechanisms {
    pub(crate) fn validate_state(&self) -> Result<(), String> {
        if self
            .slots
            .iter()
            .any(|slot| slot.frames_left > SYSTEM16_COIN_PULSE_FRAMES)
        {
            return Err("System16 coin pulse exceeds hardware duration".into());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    type PlayerPress = fn(&mut System16PlayerInput);
    type FramePress = fn(&mut System16FrameInput);

    fn ports(input: System16FrameInput) -> System16InputPorts {
        CoinMechanisms::default().frame_ports(&input)
    }

    #[test]
    fn every_control_clears_its_mame_bit() {
        assert_eq!(
            ports(System16FrameInput::default()),
            System16InputPorts::default()
        );
        let player_bits: [(PlayerPress, u8); 8] = [
            (|p| p.button3 = true, 0x01),
            (|p| p.button1 = true, 0x02),
            (|p| p.button2 = true, 0x04),
            (|p| p.down = true, 0x10),
            (|p| p.up = true, 0x20),
            (|p| p.right = true, 0x40),
            (|p| p.left = true, 0x80),
            (|_| {}, 0x00),
        ];
        for (press, bit) in player_bits {
            let mut input = System16FrameInput::default();
            press(&mut input.player1);
            let one = ports(input);
            assert_eq!(one.player1, !bit);
            assert_eq!((one.player2, one.service), (0xff, 0xff));
            let mut input = System16FrameInput::default();
            press(&mut input.player2);
            let two = ports(input);
            assert_eq!(two.player2, !bit);
            assert_eq!((two.player1, two.service), (0xff, 0xff));
        }
        let service_bits: [(FramePress, u8); 6] = [
            (|i| i.player1.coin = true, 0x01),
            (|i| i.player2.coin = true, 0x02),
            (|i| i.test = true, 0x04),
            (|i| i.service = true, 0x08),
            (|i| i.player1.start = true, 0x10),
            (|i| i.player2.start = true, 0x20),
        ];
        for (press, bit) in service_bits {
            let mut input = System16FrameInput::default();
            press(&mut input);
            let pressed = ports(input);
            assert_eq!(pressed.service, !bit);
            assert_eq!((pressed.player1, pressed.player2), (0xff, 0xff));
        }
    }

    #[test]
    fn sysports_order_is_service_p1_unused_p2() {
        let ports = System16InputPorts {
            service: 0x11,
            player1: 0x22,
            player2: 0x44,
        };
        assert_eq!(
            [
                ports.port(0),
                ports.port(1),
                ports.port(2),
                ports.port(3),
                ports.port(4)
            ],
            [0x11, 0x22, 0xff, 0x44, 0x11]
        );
    }

    #[test]
    fn a_coin_tap_or_hold_closes_the_switch_for_one_pulse() {
        let mut coins = CoinMechanisms::default();
        let mut tap = System16FrameInput::default();
        tap.player1.coin = true;
        let released = System16FrameInput::default();
        // One-frame tap: closed for exactly the pulse, then open.
        let closed: Vec<bool> = (0..8)
            .map(|frame| {
                let input = if frame == 0 { tap } else { released };
                coins.frame_ports(&input).service & 0x01 == 0
            })
            .collect();
        assert_eq!(closed, [true, true, true, true, false, false, false, false]);
        // Holding the key for 20 frames is still one pulse (one coin).
        let held: Vec<bool> = (0..20)
            .map(|_| coins.frame_ports(&tap).service & 0x01 == 0)
            .collect();
        assert_eq!(
            held.iter().filter(|c| **c).count(),
            usize::from(SYSTEM16_COIN_PULSE_FRAMES)
        );
        assert!(held[..4].iter().all(|c| *c));
        // Release then press again: a second coin.
        coins.frame_ports(&released);
        assert_eq!(coins.frame_ports(&tap).service & 0x01, 0);
        // Slot 2 pulses independently on D1.
        let mut coin2 = System16FrameInput::default();
        coin2.player2.coin = true;
        let mut coins = CoinMechanisms::default();
        assert_eq!(coins.frame_ports(&coin2).service, 0xfd);
    }
}
