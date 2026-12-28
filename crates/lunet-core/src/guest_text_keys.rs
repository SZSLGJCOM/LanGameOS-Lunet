//! Local games can sample the keyboard once per frame instead of handling key events.
//! Advance only on compositor ticks. Never sleep on the presentation or JNI threads.

use super::{DeliveryStep, EvdevStroke, KEY_LEFTSHIFT};
use std::collections::{HashSet, VecDeque};
use std::time::{Duration, Instant};

// Cover a 30 Hz poll in both the pressed and the released state of a repeated key.
const KEY_INTERVAL: Duration = Duration::from_millis(40);
// Long pastes and bulk edits (up to 4096 deletes) must not type for minutes.
// Keep the existing event-driven path for such bursts, up to the next barrier.
const MAX_PACED_STEPS: usize = 32;

#[derive(Default)]
pub(crate) struct GameTextKeys {
    held: Option<(EvdevStroke, Instant)>,
    released: Option<(u32, Instant)>,
    raw: HashSet<u32>,
    /// Steam's form fields consume keyboard events rather than frame samples.
    form: bool,
}

impl GameTextKeys {
    pub fn holding(&self) -> bool {
        self.held.is_some()
    }

    pub fn form(&self) -> bool {
        self.form
    }

    /// Finish a sampled stroke on entry. Queued edits stay in order across a mode change.
    pub fn set_form(&mut self, enabled: bool, mut send: impl FnMut(u32, bool)) {
        if enabled && !self.form {
            self.release_held(&mut send);
        }
        self.form = enabled;
    }

    /// A physical/mapped key and a text stroke can own the same key (including Shift).
    pub fn raw_key(&mut self, code: u32, down: bool, mut send: impl FnMut(u32, bool)) {
        if down {
            self.raw.insert(code);
        } else {
            self.raw.remove(&code);
        }
        if !self.held.is_some_and(|(key, _)| {
            key.evdev == code || (key.shift && code == KEY_LEFTSHIFT)
        }) {
            send(code, down);
        }
    }

    fn edge(&self, key: EvdevStroke, down: bool, send: &mut impl FnMut(u32, bool)) {
        let shift = key.shift && !self.raw.contains(&KEY_LEFTSHIFT);
        if down && shift {
            send(KEY_LEFTSHIFT, true);
        }
        if !self.raw.contains(&key.evdev) {
            send(key.evdev, down);
        }
        if !down && shift {
            send(KEY_LEFTSHIFT, false);
        }
    }

    /// Returns true when the compositor can process a non-key step (keymap or barrier).
    pub fn advance(
        &mut self,
        now: Instant,
        steps: &mut VecDeque<DeliveryStep>,
        mut send: impl FnMut(u32, bool),
    ) -> bool {
        if let Some((key, until)) = self.held {
            if now < until {
                return false;
            }
            self.edge(key, false, &mut send);
            self.held = None;
            self.released = Some((key.evdev, now + KEY_INTERVAL));
            // Flush the release before changing the keymap.
            if !matches!(steps.front(), Some(DeliveryStep::PulseEvdev { .. })) {
                return false;
            }
        }
        let Some(&DeliveryStep::PulseEvdev { evdev, shift }) = steps.front() else {
            return true;
        };
        if !self.form && self.released.is_some_and(|(code, until)| code == evdev && now < until) {
            return false;
        }
        if self.form || steps.len() > MAX_PACED_STEPS {
            while let Some(&DeliveryStep::PulseEvdev { evdev, shift }) = steps.front() {
                steps.pop_front();
                let key = EvdevStroke { evdev, shift };
                self.edge(key, true, &mut send);
                self.edge(key, false, &mut send);
            }
            return false;
        }
        steps.pop_front();
        let key = EvdevStroke { evdev, shift };
        self.edge(key, true, &mut send);
        self.held = Some((key, now + KEY_INTERVAL));
        false
    }

    fn release_held(&mut self, send: &mut impl FnMut(u32, bool)) {
        if let Some((key, _)) = self.held.take() {
            self.edge(key, false, send);
        }
        self.released = None;
    }

    /// A new target must not receive the tail of the old name. Keep pending keymaps:
    /// the session's Unicode slot table may already refer to their assigned symbols.
    pub fn cancel(&mut self, steps: &mut VecDeque<DeliveryStep>, mut send: impl FnMut(u32, bool)) {
        self.release_held(&mut send);
        steps.retain(|step| !matches!(step, DeliveryStep::PulseEvdev { .. }));
    }
}
