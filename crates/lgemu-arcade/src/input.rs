use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArcadePad {
    pub up: bool,
    pub down: bool,
    pub left: bool,
    pub right: bool,
    pub coin: bool,
    pub start: bool,
    pub button1: bool,
    pub button2: bool,
    pub button3: bool,
    pub button4: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArcadeFrameInput {
    pub player1: ArcadePad,
    pub player2: ArcadePad,
}
