//! Android owns the editable text and normalizes both surrounding-delete
//! APIs to Unicode scalar counts before JNI. The guest receives key events.
//!
//! A finish inside a batch waits for the outermost end or the next edit.
//! A commit replaces an unflushed finish in the same batch. Once delivered,
//! identical text from a later commit is an independent submission.

/// X11 Unicode keysym plane (`0x01000000 | codepoint`) used by xkbcommon.
pub const XKB_KEYSYM_UNICODE: u32 = 0x0100_0000;
/// X11 Enter (Return) as an explicit action, not a Unicode scalar.
pub const XKB_KEYSYM_RETURN: u32 = 0xff0d;
pub const XKB_KEYSYM_TAB: u32 = 0xff09;
/// XK_BackSpace
pub const XKB_KEYSYM_BACKSPACE: u32 = 0xff08;
/// XK_Delete
pub const XKB_KEYSYM_DELETE: u32 = 0xffff;

/// Linux evdev codes used when a keysym can be typed on the default US keymap.
pub const KEY_ENTER: u32 = 28;
pub const KEY_TAB: u32 = 15;
pub const KEY_BACKSPACE: u32 = 14;
pub const KEY_DELETE: u32 = 111;
const KEY_LEFT: u32 = 105;
const KEY_RIGHT: u32 = 106;
pub const KEY_LEFTSHIFT: u32 = 42;
pub const KEY_SPACE: u32 = 57;
pub const KEY_COMMA: u32 = 51;
pub const KEY_DOT: u32 = 52;
pub const KEY_2: u32 = 3;

/// Number of high XKB keycodes reserved as Unicode slots.
pub const UNICODE_SLOT_COUNT: usize = 16;
/// XKB keycodes (not evdev) reserved as Unicode slots.
/// The first eight stay on the proven `<I248>`..`<I255>` range; extras count down from `<I247>`.
/// Capacity is the number of *unique* live symbols, not the length of a string.
pub const UNICODE_SLOT_XKB: [u32; UNICODE_SLOT_COUNT] = [
    248, 249, 250, 251, 252, 253, 254, 255, 247, 246, 245, 244, 243, 242, 241, 240,
];
/// After this many unicode pulses, yield a compositor flush without replacing the keymap.
pub const UNICODE_PULSE_FLUSH: usize = 8;

/// One host-authored guest text action. Counts, never payloads, belong in logs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GuestTextAction {
    /// Press/release this X11 keysym (ASCII may map to evdev; others need a slot keymap).
    Keysym { keysym: u32 },
    /// Unicode scalar counts before and after the selection.
    Delete { before: u32, after: u32 },
    MoveCursor(i32),
    Enter,
}

/// Stroke on the default US keymap that `inject_key` can already deliver.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EvdevStroke {
    pub evdev: u32,
    pub shift: bool,
}

#[path = "guest_text_keys.rs"]
pub(crate) mod keys;

/// A keymap install that must be flushed and acknowledged before its pulses.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UnicodeKeymapBatch {
    pub keymap_text: String,
    pub generation: u64,
}

/// Ordered delivery steps. `InstallKeymap` must be followed by `WaitKeymap`
/// before any `PulseEvdev` that depends on those slot mappings. Restoring a
/// previous keymap is never included in the same batch as those pulses.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DeliveryStep {
    InstallKeymap { text: String, generation: u64 },
    WaitKeymap { generation: u64 },
    /// Drain queued wl_keyboard keys without installing a different map.
    FlushBarrier,
    PulseEvdev { evdev: u32, shift: bool },
}

/// Stable unique-symbol to slot assignment. Existing mappings are never overwritten.
/// The table may grow until [`UNICODE_SLOT_COUNT`]; further new symbols are refused.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct UnicodeSlotTable {
    keysyms: Vec<u32>,
}

impl UnicodeSlotTable {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn assigned(&self) -> usize {
        self.keysyms.len()
    }

    pub fn evdev_for(&self, keysym: u32) -> Option<u32> {
        self.keysyms
            .iter()
            .position(|item| *item == keysym)
            .map(|index| UNICODE_SLOT_XKB[index] - 8)
    }
}

/// Planned compositor steps plus how many unicode scalars could not be slotted.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DeliveryPlan {
    pub steps: Vec<DeliveryStep>,
    /// Unicode keysym actions withheld because the whole commit was rejected.
    pub unsent_unicode: usize,
    /// When true, no steps were queued and the slot table was left unchanged.
    pub rejected: bool,
}

/// Local preedit plus batch-scoped acceptance of finish-only composition.
#[derive(Clone, Debug, Default)]
pub struct GuestTextEngine {
    preedit: String,
    /// A finish that a commit can still replace within this batch.
    pending_accept: Option<String>,
    batch_depth: u32,
}

impl GuestTextEngine {
    pub fn new() -> Self {
        Self::default()
    }

    /// Cancel on empty text. Starting a new composition flushes any pending finish.
    pub fn set_preedit_accepted(&mut self, text: &str) -> Option<String> {
        if text.is_empty() {
            self.preedit.clear();
            return None;
        }
        let flushed = self.pending_accept.take();
        self.preedit = text.to_owned();
        flushed
    }

    /// `InputConnection.beginBatchEdit`. Depth is tracked; it does not coalesce Enter.
    pub fn begin_batch(&mut self) {
        self.batch_depth = self.batch_depth.saturating_add(1);
    }

    /// Only the outermost end can release a pending composition.
    pub fn end_batch_accepted(&mut self) -> Option<String> {
        self.batch_depth = self.batch_depth.saturating_sub(1);
        if self.batch_depth == 0 {
            self.pending_accept.take()
        } else {
            None
        }
    }

    /// Accept visible preedit now or defer it until the batch ends.
    pub fn finish_accepted(&mut self) -> Option<String> {
        let text = std::mem::take(&mut self.preedit);
        if text.is_empty() {
            return None;
        }
        if self.batch_depth > 0 {
            self.pending_accept = Some(text);
            return None;
        }
        Some(text)
    }

    /// `InputConnection.commitText`: submit `text` once and clear preedit.
    /// An unflushed finish in the same open batch is replaced, not also sent.
    /// After a finish has already flushed, an identical commit is a new submit.
    pub fn commit(&mut self, text: &str) -> Vec<GuestTextAction> {
        self.commit_accepted(text)
            .as_deref()
            .map(Self::actions_from_accepted_text)
            .unwrap_or_default()
    }

    pub fn commit_accepted(&mut self, text: &str) -> Option<String> {
        self.preedit.clear();
        self.pending_accept = None;
        if text.is_empty() {
            return None;
        }
        Some(text.to_owned())
    }

    pub fn actions_from_accepted_text(text: &str) -> Vec<GuestTextAction> {
        let mut actions = Vec::new();
        for ch in text.chars() {
            if ch == '\n' || ch == '\r' {
                actions.push(GuestTextAction::Enter);
                continue;
            }
            if let Some(keysym) = keysym_from_unicode(ch) {
                actions.push(GuestTextAction::Keysym { keysym });
            }
        }
        actions
    }

    /// Editor action / `KEYCODE_ENTER`. Always one Enter; never coalesced.
    pub fn enter(&mut self) -> Vec<GuestTextAction> {
        self.after_pending_finish(GuestTextAction::Enter)
    }

    /// Delete around the composition. The IME owns edits inside the preedit.
    pub fn delete(&mut self, before: u32, after: u32) -> Vec<GuestTextAction> {
        if before == 0 && after == 0 {
            return Vec::new();
        }
        self.after_pending_finish(GuestTextAction::Delete { before, after })
    }

    pub fn move_cursor(&mut self, steps: i32) -> Vec<GuestTextAction> {
        self.after_pending_finish(GuestTextAction::MoveCursor(steps))
    }

    fn after_pending_finish(&mut self, action: GuestTextAction) -> Vec<GuestTextAction> {
        let mut actions = self
            .pending_accept
            .take()
            .as_deref()
            .map(Self::actions_from_accepted_text)
            .unwrap_or_default();
        actions.push(action);
        actions
    }
}

/// `xkb_utf32_to_keysym` for a Unicode scalar (Latin-1 identity, else Unicode plane).
pub fn keysym_from_unicode(ch: char) -> Option<u32> {
    let ucs = ch as u32;
    if ch == '\n' || ch == '\r' {
        return Some(XKB_KEYSYM_RETURN);
    }
    if ch == '\t' {
        return Some(XKB_KEYSYM_TAB);
    }
    if (0x20..=0x7e).contains(&ucs) || (0xa0..=0xff).contains(&ucs) {
        return Some(ucs);
    }
    if ch.is_control() {
        return None;
    }
    Some(XKB_KEYSYM_UNICODE | ucs)
}

pub fn scalar_count(text: &str) -> usize {
    text.chars().count()
}

/// Map the US layout directly so printable ASCII never consumes Unicode slots.
pub fn evdev_stroke_for_keysym(keysym: u32) -> Option<EvdevStroke> {
    let (evdev, shift) = match keysym {
        XKB_KEYSYM_RETURN => (KEY_ENTER, false),
        XKB_KEYSYM_TAB => (KEY_TAB, false),
        XKB_KEYSYM_BACKSPACE => (KEY_BACKSPACE, false),
        XKB_KEYSYM_DELETE => (KEY_DELETE, false),
        _ => {
            let ch = char::from_u32(keysym)?;
            match ch {
                'a'..='z' => (letter_evdev(ch), false),
                'A'..='Z' => (letter_evdev(ch.to_ascii_lowercase()), true),
                ' ' => (KEY_SPACE, false),
                '1' | '!' => (2, ch == '!'),
                '2' | '@' => (KEY_2, ch == '@'),
                '3' | '#' => (4, ch == '#'),
                '4' | '$' => (5, ch == '$'),
                '5' | '%' => (6, ch == '%'),
                '6' | '^' => (7, ch == '^'),
                '7' | '&' => (8, ch == '&'),
                '8' | '*' => (9, ch == '*'),
                '9' | '(' => (10, ch == '('),
                '0' | ')' => (11, ch == ')'),
                '-' | '_' => (12, ch == '_'),
                '=' | '+' => (13, ch == '+'),
                '[' | '{' => (26, ch == '{'),
                ']' | '}' => (27, ch == '}'),
                ';' | ':' => (39, ch == ':'),
                '\'' | '"' => (40, ch == '"'),
                '`' | '~' => (41, ch == '~'),
                '\\' | '|' => (43, ch == '|'),
                ',' | '<' => (KEY_COMMA, ch == '<'),
                '.' | '>' => (KEY_DOT, ch == '>'),
                '/' | '?' => (53, ch == '?'),
                _ => return None,
            }
        }
    };
    Some(EvdevStroke { evdev, shift })
}

/// XKB keysym name for the Unicode plane (`U4E2D`, `U1F600`).
pub fn xkb_unicode_symbol(keysym: u32) -> Option<String> {
    // Latin-1 keysyms encode the scalar directly, without the Unicode plane marker.
    if (0xa0..=0xff).contains(&keysym) {
        return Some(format!("U{keysym:04X}"));
    }
    if keysym & XKB_KEYSYM_UNICODE != XKB_KEYSYM_UNICODE {
        return None;
    }
    let cp = keysym & !XKB_KEYSYM_UNICODE;
    if cp == 0 || cp > 0x10_ffff {
        return None;
    }
    Some(format!("U{cp:04X}"))
}

/// Keep the US layout for ASCII keys and add the session's Unicode slots.
pub fn unicode_slot_keymap(keysyms: &[u32]) -> Option<UnicodeKeymapBatch> {
    if keysyms.is_empty() || keysyms.len() > UNICODE_SLOT_COUNT {
        return None;
    }
    use std::fmt::Write;

    let mut keymap_text = String::from(
        r#"xkb_keymap {
xkb_keycodes "evdev+aliases(qwerty)" { include "evdev+aliases(qwerty)" };
xkb_types "complete" { include "complete" };
xkb_compat "complete" { include "complete" };
xkb_symbols "lunet_unicode_slots" {
    include "pc+us+inet(evdev)"
"#,
    );
    for (&xkb, &keysym) in UNICODE_SLOT_XKB.iter().zip(keysyms) {
        let symbol = xkb_unicode_symbol(keysym)?;
        writeln!(
            keymap_text,
            "    key <I{xkb}> {{ [ {symbol}, {symbol}, {symbol}, {symbol} ] }};"
        )
        .expect("writing to a String cannot fail");
    }
    keymap_text.push_str("};\n};");
    let generation = keymap_generation(&keymap_text);
    Some(UnicodeKeymapBatch {
        keymap_text,
        generation,
    })
}

/// Install a keymap only when a new symbol needs a slot. Reusing slots keeps
/// earlier keycodes stable for X11 clients. Reject the entire commit before
/// modifying the table if its symbols would exceed the available slots.
pub fn plan_delivery_with_slots(
    actions: &[GuestTextAction],
    table: &mut UnicodeSlotTable,
) -> DeliveryPlan {
    // Clone only when the mapping grows. Keep at most one overflow symbol
    // and continue counting the full commit for the rejection report.
    let mut proposed: Option<Vec<u32>> = None;
    let mut remaining_unicode = 0usize;
    for action in actions {
        if let GuestTextAction::Keysym { keysym } = action
            && evdev_stroke_for_keysym(*keysym).is_none()
        {
            remaining_unicode += 1;
            let current = proposed.as_ref().unwrap_or(&table.keysyms);
            if current.len() <= UNICODE_SLOT_COUNT && !current.contains(keysym) {
                proposed.get_or_insert_with(|| table.keysyms.clone()).push(*keysym);
            }
        }
    }

    let mut steps = Vec::new();
    if let Some(keysyms) = proposed {
        let Some(batch) = unicode_slot_keymap(&keysyms) else {
            return DeliveryPlan {
                steps: Vec::new(),
                unsent_unicode: remaining_unicode,
                rejected: true,
            };
        };
        table.keysyms = keysyms;
        steps.push(DeliveryStep::InstallKeymap {
            text: batch.keymap_text,
            generation: batch.generation,
        });
        steps.push(DeliveryStep::WaitKeymap {
            generation: batch.generation,
        });
    }

    let mut unicode_since_flush = 0;
    for action in actions {
        match action {
            GuestTextAction::Enter => steps.push(DeliveryStep::PulseEvdev {
                evdev: KEY_ENTER,
                shift: false,
            }),
            GuestTextAction::MoveCursor(distance) => {
                let evdev = if *distance < 0 { KEY_LEFT } else { KEY_RIGHT };
                for _ in 0..distance.unsigned_abs() {
                    steps.push(DeliveryStep::PulseEvdev { evdev, shift: false });
                }
            }
            GuestTextAction::Delete { before, after } => {
                for _ in 0..*before {
                    steps.push(DeliveryStep::PulseEvdev {
                        evdev: KEY_BACKSPACE,
                        shift: false,
                    });
                }
                for _ in 0..*after {
                    steps.push(DeliveryStep::PulseEvdev {
                        evdev: KEY_DELETE,
                        shift: false,
                    });
                }
            }
            GuestTextAction::Keysym { keysym } => {
                if let Some(stroke) = evdev_stroke_for_keysym(*keysym) {
                    steps.push(DeliveryStep::PulseEvdev {
                        evdev: stroke.evdev,
                        shift: stroke.shift,
                    });
                } else if let Some(evdev) = table.evdev_for(*keysym) {
                    steps.push(DeliveryStep::PulseEvdev {
                        evdev,
                        shift: false,
                    });
                    remaining_unicode -= 1;
                    unicode_since_flush += 1;
                    if unicode_since_flush == UNICODE_PULSE_FLUSH && remaining_unicode > 0 {
                        steps.push(DeliveryStep::FlushBarrier);
                        unicode_since_flush = 0;
                    }
                }
            }
        }
    }

    DeliveryPlan {
        steps,
        unsent_unicode: 0,
        rejected: false,
    }
}

fn keymap_generation(text: &str) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325_u64;
    for byte in text.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x100_0000_01b3);
    }
    hash
}

fn letter_evdev(lower: char) -> u32 {
    match lower {
        'a' => 30,
        'b' => 48,
        'c' => 46,
        'd' => 32,
        'e' => 18,
        'f' => 33,
        'g' => 34,
        'h' => 35,
        'i' => 23,
        'j' => 36,
        'k' => 37,
        'l' => 38,
        'm' => 50,
        'n' => 49,
        'o' => 24,
        'p' => 25,
        'q' => 16,
        'r' => 19,
        's' => 31,
        't' => 20,
        'u' => 22,
        'v' => 47,
        'w' => 17,
        'x' => 45,
        'y' => 21,
        'z' => 44,
        _ => 0,
    }
}

#[cfg(test)]
#[path = "guest_text_tests.rs"]
mod tests;
