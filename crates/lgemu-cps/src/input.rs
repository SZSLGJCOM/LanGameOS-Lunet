use serde::{Deserialize, Serialize};

use crate::romdb::{CpsExtraButtonProfile, CpsInputProfile, CpsJoystickProfile};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArcadeButtons {
    pub up: bool,
    pub down: bool,
    pub left: bool,
    pub right: bool,
    pub coin: bool,
    pub start: bool,
    pub lp: bool, // Light Punch (A)
    pub mp: bool, // Medium Punch (B)
    pub hp: bool, // Heavy Punch (C)
    pub lk: bool, // Light Kick (D)
    pub mk: bool, // Medium Kick (E)
    pub hk: bool, // Heavy Kick (F)
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CpsFrameInput {
    pub player1: ArcadeButtons,
    pub player2: ArcadeButtons,
}

impl CpsFrameInput {
    pub(crate) fn for_profile(self, profile: CpsInputProfile) -> Self {
        Self {
            player1: self.player1.for_profile(profile),
            player2: self.player2.for_profile(profile),
        }
    }
}

impl ArcadeButtons {
    fn for_profile(mut self, profile: CpsInputProfile) -> Self {
        if profile.primary_action_buttons_per_player < 3 {
            self.hp = false;
        }
        if profile.primary_action_buttons_per_player < 2 {
            self.mp = false;
        }
        if profile.primary_action_buttons_per_player < 1 {
            self.lp = false;
        }
        match profile.extra_buttons {
            CpsExtraButtonProfile::None => {
                self.lk = false;
                self.mk = false;
                self.hk = false;
            }
            CpsExtraButtonProfile::FourthButtonInPlayerByte => {
                self.mk = false;
                self.hk = false;
            }
            CpsExtraButtonProfile::ThreeButtonsPerPlayer
            | CpsExtraButtonProfile::ChangerSixButtons => {}
        }
        if matches!(profile.joystick, CpsJoystickProfile::NotWired) {
            self.up = false;
            self.down = false;
            self.left = false;
            self.right = false;
        }
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MAX_INPUT_BYTES: usize = 1024;
    const BUTTON_NAMES: [&str; 12] = [
        "up", "down", "left", "right", "coin", "start", "lp", "mp", "hp", "lk", "mk", "hk",
    ];

    fn one_hot_button(index: usize) -> ArcadeButtons {
        ArcadeButtons {
            up: index == 0,
            down: index == 1,
            left: index == 2,
            right: index == 3,
            coin: index == 4,
            start: index == 5,
            lp: index == 6,
            mp: index == 7,
            hp: index == 8,
            lk: index == 9,
            mk: index == 10,
            hk: index == 11,
        }
    }

    fn button_states(buttons: ArcadeButtons) -> [bool; 12] {
        [
            buttons.up,
            buttons.down,
            buttons.left,
            buttons.right,
            buttons.coin,
            buttons.start,
            buttons.lp,
            buttons.mp,
            buttons.hp,
            buttons.lk,
            buttons.mk,
            buttons.hk,
        ]
    }

    #[test]
    fn defaults_are_neutral_for_every_button_and_player() {
        let neutral = ArcadeButtons::default();
        assert_eq!(button_states(neutral), [false; 12]);
        assert_eq!(
            CpsFrameInput::default(),
            CpsFrameInput {
                player1: neutral,
                player2: neutral,
            }
        );
    }

    #[test]
    fn every_arcade_button_is_independent_and_serde_round_trips() {
        let mut encodings = Vec::with_capacity(BUTTON_NAMES.len());

        for (index, name) in BUTTON_NAMES.iter().enumerate() {
            let buttons = one_hot_button(index);
            let mut expected = [false; 12];
            expected[index] = true;

            assert_eq!(button_states(buttons), expected, "button {name}");
            assert_ne!(buttons, ArcadeButtons::default(), "button {name}");

            let encoded = crate::serde_helpers::encode_bounded::<MAX_INPUT_BYTES, _>(&buttons)
                .expect("serialize one-hot buttons");
            let decoded: ArcadeButtons =
                crate::serde_helpers::decode_bounded::<MAX_INPUT_BYTES, _>(&encoded)
                    .expect("deserialize one-hot buttons");
            assert_eq!(decoded, buttons, "button {name}");
            assert!(
                !encodings.contains(&encoded),
                "button {name} must have a distinct serialized position"
            );
            encodings.push(encoded);
        }
    }

    #[test]
    fn both_players_preserve_every_button_independently() {
        for player in 0..2 {
            for (index, name) in BUTTON_NAMES.iter().enumerate() {
                let pressed = one_hot_button(index);
                let frame = if player == 0 {
                    CpsFrameInput {
                        player1: pressed,
                        player2: ArcadeButtons::default(),
                    }
                } else {
                    CpsFrameInput {
                        player1: ArcadeButtons::default(),
                        player2: pressed,
                    }
                };
                let swapped = CpsFrameInput {
                    player1: frame.player2,
                    player2: frame.player1,
                };

                assert_eq!(
                    button_states(frame.player1)[index],
                    player == 0,
                    "player {} button {name}",
                    player + 1
                );
                assert_eq!(
                    button_states(frame.player2)[index],
                    player == 1,
                    "player {} button {name}",
                    player + 1
                );
                assert_ne!(frame, swapped, "player {} button {name}", player + 1);

                let encoded = crate::serde_helpers::encode_bounded::<MAX_INPUT_BYTES, _>(&frame)
                    .expect("serialize frame input");
                let decoded: CpsFrameInput =
                    crate::serde_helpers::decode_bounded::<MAX_INPUT_BYTES, _>(&encoded)
                        .expect("deserialize frame input");
                assert_eq!(decoded, frame, "player {} button {name}", player + 1);
            }
        }
    }

    #[test]
    fn public_input_models_have_value_copy_semantics() {
        fn require_copy<T: Copy>() {}

        require_copy::<ArcadeButtons>();
        require_copy::<CpsFrameInput>();

        let original = CpsFrameInput {
            player1: one_hot_button(6),
            player2: one_hot_button(11),
        };
        let copied = original;
        let changed = CpsFrameInput {
            player1: one_hot_button(0),
            ..copied
        };

        assert_eq!(
            button_states(original.player1),
            button_states(copied.player1)
        );
        assert_eq!(
            button_states(original.player2),
            button_states(copied.player2)
        );
        assert_ne!(changed, original);
        assert!(original.player1.lp);
        assert!(original.player2.hk);
    }

    #[test]
    fn truncated_frame_input_payloads_are_rejected() {
        let frame = CpsFrameInput {
            player1: one_hot_button(4),
            player2: one_hot_button(5),
        };
        let encoded = crate::serde_helpers::encode_bounded::<MAX_INPUT_BYTES, _>(&frame)
            .expect("serialize frame input");

        for end in 0..encoded.len() {
            assert!(
                crate::serde_helpers::decode_bounded::<MAX_INPUT_BYTES, CpsFrameInput>(
                    &encoded[..end]
                )
                .is_err(),
                "accepted truncated payload of {end} bytes"
            );
        }
    }

    #[test]
    fn exact_set_input_profile_masks_unwired_action_buttons() {
        let all_actions = ArcadeButtons {
            lp: true,
            mp: true,
            hp: true,
            lk: true,
            mk: true,
            hk: true,
            ..ArcadeButtons::default()
        };
        let filtered = CpsFrameInput {
            player1: all_actions,
            player2: all_actions,
        }
        .for_profile(crate::romdb::CPS1_TWO_PLAYER_TWO_BUTTON_INPUT);

        for player in [filtered.player1, filtered.player2] {
            assert!(player.lp);
            assert!(player.mp);
            assert!(!player.hp);
            assert!(!player.lk);
            assert!(!player.mk);
            assert!(!player.hk);
        }
    }

    #[test]
    fn three_button_profile_preserves_only_the_wired_primary_actions() {
        let all_actions = ArcadeButtons {
            lp: true,
            mp: true,
            hp: true,
            lk: true,
            mk: true,
            hk: true,
            ..ArcadeButtons::default()
        };
        let filtered = CpsFrameInput {
            player1: all_actions,
            player2: all_actions,
        }
        .for_profile(crate::romdb::CPS1_TWO_PLAYER_THREE_BUTTON_INPUT);

        for player in [filtered.player1, filtered.player2] {
            assert!(player.lp);
            assert!(player.mp);
            assert!(player.hp);
            assert!(!player.lk);
            assert!(!player.mk);
            assert!(!player.hk);
        }
    }
}
