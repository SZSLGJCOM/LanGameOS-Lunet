use super::keys::GameTextKeys;
use super::{
    DeliveryStep, EvdevStroke, GuestTextAction, GuestTextEngine, KEY_2, KEY_ENTER,
    UNICODE_SLOT_COUNT, UNICODE_SLOT_XKB, UnicodeSlotTable, XKB_KEYSYM_UNICODE,
    evdev_stroke_for_keysym, keysym_from_unicode, plan_delivery_with_slots, scalar_count,
    unicode_slot_keymap, xkb_unicode_symbol,
};
use std::collections::{HashSet, VecDeque};
use std::time::{Duration, Instant};

fn plan_delivery(actions: &[GuestTextAction]) -> Vec<DeliveryStep> {
    let plan = plan_delivery_with_slots(actions, &mut UnicodeSlotTable::new());
    assert!(!plan.rejected);
    assert_eq!(plan.unsent_unicode, 0);
    plan.steps
}

#[test]
fn frame_polled_game_can_replace_a_prefilled_name_and_confirm() {
    let mut ime = GuestTextEngine::new();
    let mut actions = ime.delete(1, 0);
    actions.extend(ime.delete(1, 0));
    actions.extend(ime.commit("aab"));
    actions.extend(ime.enter());
    let plan = plan_delivery(&actions);
    let start = Instant::now();
    // Observe only the sampled seat, not the individual events. Sweep the phase of
    // a game that polls once every 33 ms relative to an 8 ms compositor tick.
    for phase in 0..33 {
        let mut steps = VecDeque::from(plan.clone());
        let mut keys = GameTextKeys::default();
        let mut pressed = HashSet::new();
        let mut previous = HashSet::new();
        let mut observed = Vec::new();
        for ms in 0..500 {
            if ms % 8 == 0 {
                keys.advance(start + Duration::from_millis(ms), &mut steps, |code, down| {
                    if down {
                        assert!(pressed.insert(code));
                    } else {
                        assert!(pressed.remove(&code));
                    }
                });
            }
            if ms % 33 == phase {
                observed.extend(pressed.difference(&previous).copied());
                previous.clone_from(&pressed);
            }
        }
        // Linux KEY_BACKSPACE, KEY_A, KEY_B and KEY_ENTER.
        assert_eq!(observed, [14, 14, 30, 30, 48, 28], "poll phase {phase}");
        assert!(pressed.is_empty() && steps.is_empty() && !keys.holding());
    }
}

#[test]
fn form_edits_finish_in_order_before_a_field_change_in_the_same_tick() {
    let mut ime = GuestTextEngine::new();
    let mut actions = ime.commit("aaA22@.-");
    actions.extend(ime.delete(1, 1));
    actions.extend(ime.commit("!"));
    let mut steps = VecDeque::from(plan_delivery(&actions));
    let mut keys = GameTextKeys::default();
    keys.set_form(true, |_, _| unreachable!());
    assert!(keys.form());
    let mut events = Vec::new();
    let mut send = |code, down| events.push((code, down));
    let now = Instant::now();
    keys.advance(now, &mut steps, &mut send);
    // Raw Tab and a pointer press both change fields. Neither may cut off an edit.
    keys.raw_key(15, true, &mut send);
    keys.raw_key(15, false, &mut send);
    keys.cancel(&mut steps, &mut send);
    steps.extend(plan_delivery(&ime.commit("b")));
    keys.advance(now, &mut steps, &mut send);
    assert!(steps.is_empty() && !keys.holding());
    assert_eq!(
        events,
        [
            (30, true), (30, false), (30, true), (30, false),
            (42, true), (30, true), (30, false), (42, false),
            (3, true), (3, false), (3, true), (3, false),
            (42, true), (3, true), (3, false), (42, false),
            (52, true), (52, false), (12, true), (12, false),
            (14, true), (14, false), (111, true), (111, false),
            (42, true), (2, true), (2, false), (42, false),
            (15, true), (15, false), (48, true), (48, false),
        ]
    );
}

#[test]
fn form_respects_keymap_flushes_and_raw_shift_then_restores_game_pacing() {
    let mut ime = GuestTextEngine::new();
    let mut steps = VecDeque::from(plan_delivery(&ime.commit("AA")));
    let unicode = plan_delivery(&ime.commit("你"));
    steps.extend(unicode.clone());
    let mut keys = GameTextKeys::default();
    keys.set_form(true, |_, _| unreachable!());
    let now = Instant::now();
    let mut events = Vec::new();
    let mut send = |code, down| events.push((code, down));
    keys.raw_key(42, true, &mut send);
    assert!(!keys.advance(now, &mut steps, &mut send));
    assert_eq!(steps, unicode);
    keys.raw_key(42, false, &mut send);
    // A detach while the new mapping is pending cancels just the untyped keys.
    keys.cancel(&mut steps, &mut send);
    assert_eq!(steps, &unicode[..2]);
    assert_eq!(events, [(42, true), (30, true), (30, false), (30, true), (30, false), (42, false)]);

    keys.set_form(false, |_, _| unreachable!());
    assert!(!keys.form());
    let mut steps = VecDeque::from(plan_delivery(&ime.commit("bb")));
    assert!(!keys.advance(now, &mut steps, |_, _| {}));
    assert!(keys.holding());
    assert_eq!(steps.len(), 1);
}

#[test]
fn entering_a_form_releases_the_sampled_key_and_stops_at_a_flush_barrier() {
    let mut ime = GuestTextEngine::new();
    let mut steps = VecDeque::from(plan_delivery(&ime.commit("Ab")));
    steps.push_back(DeliveryStep::FlushBarrier);
    steps.extend(plan_delivery(&ime.enter()));
    let mut keys = GameTextKeys::default();
    let now = Instant::now();
    let mut events = Vec::new();
    let mut send = |code, down| events.push((code, down));
    keys.advance(now, &mut steps, &mut send);
    assert!(keys.holding());
    keys.set_form(true, &mut send);
    assert!(!keys.holding());
    assert!(!keys.advance(now, &mut steps, &mut send));
    assert_eq!(steps.pop_front(), Some(DeliveryStep::FlushBarrier));
    assert_eq!(steps.len(), 1);
    keys.advance(now, &mut steps, &mut send);
    assert_eq!(
        events,
        [
            (42, true), (30, true), (30, false), (42, false),
            (48, true), (48, false), (28, true), (28, false),
        ]
    );
}

#[test]
fn game_cancel_releases_held_keys_and_preserves_the_next_unicode_mapping() {
    let mut ime = GuestTextEngine::new();
    let mut steps = VecDeque::from(plan_delivery(&ime.commit("Ab")));
    let unicode = plan_delivery(&ime.commit("你"));
    steps.extend(unicode.clone());
    let mut keys = GameTextKeys::default();
    let mut edges = Vec::new();
    let now = Instant::now();
    let mut send = |code, down| edges.push((code, down));
    keys.advance(now, &mut steps, &mut send);
    keys.cancel(&mut steps, &mut send);
    assert!(keys.advance(now, &mut steps, &mut send));
    assert_eq!(edges, [(42, true), (30, true), (30, false), (42, false)]);
    assert_eq!(steps, &unicode[..2]);
    assert!(!keys.holding());
}

#[test]
fn overlapping_raw_shift_and_text_key_have_only_one_down_and_up() {
    let mut keys = GameTextKeys::default();
    let mut steps = VecDeque::from(plan_delivery(&GuestTextEngine::new().commit("A")));
    let mut edges = Vec::new();
    let mut send = |code, down| edges.push((code, down));
    let now = Instant::now();
    keys.raw_key(42, true, &mut send);
    keys.advance(now, &mut steps, &mut send);
    keys.raw_key(42, false, &mut send);
    keys.raw_key(30, true, &mut send);
    keys.advance(now + Duration::from_millis(100), &mut steps, &mut send);
    keys.raw_key(30, false, &mut send);
    assert_eq!(edges, [(42, true), (30, true), (42, false), (30, false)]);
}

#[test]
fn bulk_edits_finish_without_crossing_a_keymap_barrier() {
    let mut ime = GuestTextEngine::new();
    let mut steps = VecDeque::from(plan_delivery(&ime.delete(4096, 0)));
    let unicode = plan_delivery(&ime.commit("你"));
    steps.extend(unicode.clone());
    let mut keys = GameTextKeys::default();
    let mut edges = Vec::new();
    assert!(!keys.advance(Instant::now(), &mut steps, |code, down| edges.push((code, down))));
    assert_eq!(edges, [(14, true), (14, false)].repeat(4096));
    assert_eq!(steps, unicode);
    assert!(!keys.holding());
}

#[test]
fn unicode_keysym_matches_xkb_utf32_to_keysym() {
    assert_eq!(keysym_from_unicode('A'), Some(0x41));
    assert_eq!(keysym_from_unicode('a'), Some(0x61));
    assert_eq!(keysym_from_unicode('\u{4E2D}'), Some(XKB_KEYSYM_UNICODE | 0x4e2d));
    assert_eq!(keysym_from_unicode('\u{1F600}'), Some(XKB_KEYSYM_UNICODE | 0x1f600));
    assert_eq!(keysym_from_unicode('\n'), Some(0xff0d));
    assert_eq!(xkb_unicode_symbol(XKB_KEYSYM_UNICODE | 0x4e2d).as_deref(), Some("U4E2D"));
    assert_eq!(xkb_unicode_symbol(XKB_KEYSYM_UNICODE | 0x1f600).as_deref(), Some("U1F600"));
}

#[test]
fn surrogate_pair_is_one_scalar_two_utf16_units() {
    let text = "\u{1F600}";
    assert_eq!(text.encode_utf16().count(), 2);
    assert_eq!(scalar_count(text), 1);
    let mut engine = GuestTextEngine::new();
    assert_eq!(
        engine.commit(text),
        vec![GuestTextAction::Keysym {
            keysym: XKB_KEYSYM_UNICODE | 0x1f600
        }]
    );
}

#[test]
fn set_composing_then_commit_submits_once() {
    let mut engine = GuestTextEngine::new();
    assert!(engine.set_preedit_accepted("ni").is_none());
    assert!(engine.set_preedit_accepted("\u{4F60}").is_none());
    assert_eq!(engine.preedit, "你");
    assert_eq!(
        engine.commit("\u{4F60}"),
        vec![GuestTextAction::Keysym {
            keysym: XKB_KEYSYM_UNICODE | 0x4f60
        }]
    );
    assert!(engine.finish_accepted().is_none());
    assert_eq!(engine.commit("你").len(), 1);
}

#[test]
fn set_composing_then_finish_only_submits_once() {
    let mut engine = GuestTextEngine::new();
    assert!(engine.set_preedit_accepted("ni").is_none());
    assert!(engine.set_preedit_accepted("\u{4F60}").is_none());
    let accepted = engine.finish_accepted().expect("finish submits the preedit");
    assert_eq!(accepted, "你");
    assert_eq!(
        GuestTextEngine::actions_from_accepted_text(&accepted),
        vec![GuestTextAction::Keysym {
            keysym: XKB_KEYSYM_UNICODE | 0x4f60
        }]
    );
    assert!(engine.finish_accepted().is_none());
}

#[test]
fn adjacent_identical_commits_are_each_submitted() {
    let mut engine = GuestTextEngine::new();
    let first = engine.commit_accepted("\u{4E2D}");
    let second = engine.commit_accepted("\u{4E2D}");
    assert_eq!(first, Some("\u{4E2D}".to_owned()));
    assert_eq!(second, Some("\u{4E2D}".to_owned()));
}

#[test]
fn flushed_finish_then_independent_same_word_commits_are_new_submits() {
    let mut engine = GuestTextEngine::new();
    assert!(engine.set_preedit_accepted("\u{4E2D}").is_none());
    assert_eq!(engine.finish_accepted(), Some("\u{4E2D}".to_owned()));
    assert_eq!(engine.commit_accepted("\u{4E2D}"), Some("\u{4E2D}".to_owned()));
    assert_eq!(engine.commit_accepted("\u{4E2D}"), Some("\u{4E2D}".to_owned()));
}

#[test]
fn batched_finish_is_replaced_by_commit_in_the_same_batch() {
    let mut engine = GuestTextEngine::new();
    engine.begin_batch();
    assert!(engine.set_preedit_accepted("\u{4E2D}").is_none());
    assert!(engine.finish_accepted().is_none());
    assert_eq!(engine.pending_accept.as_deref(), Some("中"));
    assert_eq!(engine.commit_accepted("\u{4F60}"), Some("\u{4F60}".to_owned()));
    assert!(engine.end_batch_accepted().is_none());
}

#[test]
fn empty_preedit_cancel_does_not_submit() {
    let mut engine = GuestTextEngine::new();
    assert!(engine.set_preedit_accepted("\u{4E2D}").is_none());
    assert!(engine.set_preedit_accepted("").is_none());
    assert!(engine.preedit.is_empty());
    assert!(engine.finish_accepted().is_none());
    assert!(engine.commit("").is_empty());
}

#[test]
fn nested_finish_flushes_once_at_the_outermost_end() {
    let mut engine = GuestTextEngine::new();
    engine.begin_batch();
    engine.begin_batch();
    assert!(engine.set_preedit_accepted("中").is_none());
    assert!(engine.finish_accepted().is_none());
    assert!(engine.end_batch_accepted().is_none());
    assert_eq!(engine.end_batch_accepted().as_deref(), Some("中"));
    assert!(engine.end_batch_accepted().is_none());
}

#[test]
fn new_preedit_flushes_the_previous_word_before_the_batch_ends() {
    let mut engine = GuestTextEngine::new();
    engine.begin_batch();
    assert!(engine.set_preedit_accepted("中").is_none());
    assert!(engine.finish_accepted().is_none());
    assert_eq!(engine.set_preedit_accepted("文").as_deref(), Some("中"));
    assert!(engine.finish_accepted().is_none());
    assert_eq!(engine.end_batch_accepted().as_deref(), Some("文"));
}

#[test]
fn normalized_delete_keeps_both_sides_of_the_selection() {
    let mut engine = GuestTextEngine::new();
    assert!(engine.delete(0, 0).is_empty());
    let actions = engine.delete(2, 1);
    assert_eq!(actions, [GuestTextAction::Delete { before: 2, after: 1 }]);
    let pulse = |evdev| DeliveryStep::PulseEvdev { evdev, shift: false };
    assert_eq!(plan_delivery(&actions), [pulse(14), pulse(14), pulse(111)]);
}

#[test]
fn cursor_moves_stay_between_the_text_and_forward_delete() {
    let mut engine = GuestTextEngine::new();
    let mut actions = engine.commit("abc");
    actions.extend(engine.move_cursor(-2));
    actions.extend(engine.move_cursor(1));
    actions.extend(engine.delete(0, 1));
    let pulse = |evdev| DeliveryStep::PulseEvdev { evdev, shift: false };
    assert_eq!(
        plan_delivery(&actions),
        [pulse(30), pulse(48), pulse(46), pulse(105), pulse(105), pulse(106), pulse(111)]
    );
}

#[test]
fn edit_keys_do_not_overtake_a_finished_word_in_the_same_batch() {
    let mut engine = GuestTextEngine::new();
    engine.begin_batch();
    assert!(engine.set_preedit_accepted("a").is_none());
    assert!(engine.finish_accepted().is_none());
    let mut actions = engine.delete(1, 0);
    assert!(engine.set_preedit_accepted("b").is_none());
    assert!(engine.finish_accepted().is_none());
    actions.extend(engine.enter());
    assert!(engine.end_batch_accepted().is_none());
    let pulse = |evdev| DeliveryStep::PulseEvdev { evdev, shift: false };
    assert_eq!(plan_delivery(&actions), [pulse(30), pulse(14), pulse(48), pulse(28)]);
}

#[test]
fn newline_commit_does_not_swallow_a_later_unbatched_enter() {
    let mut engine = GuestTextEngine::new();
    assert_eq!(
        engine.commit("ok\n"),
        vec![
            GuestTextAction::Keysym { keysym: 0x6f },
            GuestTextAction::Keysym { keysym: 0x6b },
            GuestTextAction::Enter,
        ]
    );
    assert_eq!(engine.enter(), vec![GuestTextAction::Enter]);
}

#[test]
fn two_editor_enters_and_commit_newlines_are_not_swallowed() {
    let mut engine = GuestTextEngine::new();
    engine.begin_batch();
    assert_eq!(engine.enter(), vec![GuestTextAction::Enter]);
    assert_eq!(engine.enter(), vec![GuestTextAction::Enter]);
    assert!(engine.end_batch_accepted().is_none());
    assert_eq!(
        engine.commit("ok\n"),
        vec![
            GuestTextAction::Keysym { keysym: 0x6f },
            GuestTextAction::Keysym { keysym: 0x6b },
            GuestTextAction::Enter,
        ]
    );
    assert_eq!(engine.enter(), vec![GuestTextAction::Enter]);
    assert_eq!(engine.commit("\n"), vec![GuestTextAction::Enter]);
}

#[test]
fn ascii_keysyms_map_to_known_evdev_unicode_does_not() {
    assert_eq!(
        evdev_stroke_for_keysym(0x61),
        Some(EvdevStroke {
            evdev: 30,
            shift: false
        })
    );
    assert_eq!(
        evdev_stroke_for_keysym(0x40),
        Some(EvdevStroke {
            evdev: KEY_2,
            shift: true
        })
    );
    assert_eq!(
        evdev_stroke_for_keysym(0xff0d),
        Some(EvdevStroke {
            evdev: KEY_ENTER,
            shift: false
        })
    );
    assert_eq!(evdev_stroke_for_keysym(XKB_KEYSYM_UNICODE | 0x4e2d), None);
}

#[test]
fn all_printable_ascii_and_tab_bypass_unicode_slots() {
    let mut engine = GuestTextEngine::new();
    let mut table = UnicodeSlotTable::new();
    let mut text: String = (' '..='~').collect();
    text.push('\t');
    let plan = plan_delivery_with_slots(&engine.commit(&text), &mut table);
    assert!(!plan.rejected);
    assert_eq!(table.assigned(), 0);
    assert_eq!(plan.steps.len(), text.len());
    for (ch, evdev, shift) in [
        ('!', 2, true),
        ('-', 12, false),
        ('_', 12, true),
        ('+', 13, true),
        ('{', 26, true),
        ('"', 40, true),
        ('~', 41, true),
        ('\\', 43, false),
        ('?', 53, true),
        ('\t', 15, false),
    ] {
        let index = text.find(ch).expect("tested character in ASCII sample");
        assert_eq!(plan.steps[index], DeliveryStep::PulseEvdev { evdev, shift });
    }

    let next = plan_delivery_with_slots(&engine.commit("é中"), &mut table);
    let DeliveryStep::InstallKeymap { text, .. } = &next.steps[0] else {
        panic!("Latin-1 and Chinese need a keymap before their first pulse");
    };
    assert!(text.contains("U00E9"));
    assert!(text.contains("U4E2D"));
    assert_eq!(table.assigned(), 2);
}

#[test]
fn surrounding_delete_follows_unicode_commit_and_preserves_next_preedit() {
    let mut engine = GuestTextEngine::new();
    let mut actions = engine.commit("中");
    assert!(engine.set_preedit_accepted("文").is_none());
    actions.extend(engine.delete(1, 1));
    let accepted = engine.finish_accepted().expect("preedit survives surrounding delete");
    assert_eq!(accepted, "文");
    actions.extend(GuestTextEngine::actions_from_accepted_text(&accepted));
    let steps = plan_delivery(&actions);
    assert!(matches!(steps[0], DeliveryStep::InstallKeymap { .. }));
    assert!(matches!(steps[1], DeliveryStep::WaitKeymap { .. }));
    let pulse = |evdev| DeliveryStep::PulseEvdev { evdev, shift: false };
    assert_eq!(
        &steps[2..],
        &[pulse(UNICODE_SLOT_XKB[0] - 8), pulse(14), pulse(111), pulse(UNICODE_SLOT_XKB[1] - 8)]
    );
}

#[test]
fn unicode_slot_keymap_keeps_us_symbols_and_names_slots() {
    let batch = unicode_slot_keymap(&[XKB_KEYSYM_UNICODE | 0x4e2d, XKB_KEYSYM_UNICODE | 0x1f600])
        .expect("batch");
    assert!(batch.keymap_text.contains(r#"include "pc+us+inet(evdev)""#));
    assert!(batch.keymap_text.contains(&format!("key <I{}>", UNICODE_SLOT_XKB[0])));
    assert!(batch.keymap_text.contains("[ U4E2D, U4E2D, U4E2D, U4E2D ]"));
    assert!(batch.keymap_text.contains("[ U1F600, U1F600, U1F600, U1F600 ]"));
    let steps = plan_delivery(&GuestTextEngine::new().commit("中😀"));
    let pulse = |evdev| DeliveryStep::PulseEvdev { evdev, shift: false };
    assert_eq!(steps[2..], [pulse(UNICODE_SLOT_XKB[0] - 8), pulse(UNICODE_SLOT_XKB[1] - 8)]);
    assert_ne!(batch.generation, 0);
}

#[test]
fn plan_installs_then_waits_before_unicode_pulses_and_never_restores() {
    let actions = vec![
        GuestTextAction::Keysym {
            keysym: XKB_KEYSYM_UNICODE | 0x4e2d,
        },
        GuestTextAction::Keysym {
            keysym: XKB_KEYSYM_UNICODE | 0x4e2d,
        },
    ];
    let steps = plan_delivery(&actions);
    assert!(matches!(steps[0], DeliveryStep::InstallKeymap { .. }));
    assert!(matches!(steps[1], DeliveryStep::WaitKeymap { .. }));
    match (&steps[0], &steps[1]) {
        (
            DeliveryStep::InstallKeymap { generation: install, .. },
            DeliveryStep::WaitKeymap { generation: wait },
        ) => assert_eq!(install, wait),
        _ => panic!("expected install/wait pair"),
    }
    let pulse = DeliveryStep::PulseEvdev {
        evdev: UNICODE_SLOT_XKB[0] - 8,
        shift: false,
    };
    assert_eq!(steps[2..], [pulse.clone(), pulse]);
}

#[test]
fn plan_keeps_ascii_on_evdev_and_does_not_use_slots() {
    let steps = plan_delivery(&[GuestTextAction::Keysym { keysym: 0x61 }]);
    assert_eq!(
        steps,
        vec![DeliveryStep::PulseEvdev {
            evdev: 30,
            shift: false
        }]
    );
}

#[test]
fn one_supplementary_scalar_needs_one_backspace() {
    let mut engine = GuestTextEngine::new();
    let mut actions = engine.commit("😀");
    actions.extend(engine.delete(1, 0));
    let steps = plan_delivery(&actions);
    let pulse = |evdev| DeliveryStep::PulseEvdev { evdev, shift: false };
    assert_eq!(steps[2..], [pulse(UNICODE_SLOT_XKB[0] - 8), pulse(14)]);
}

#[test]
fn repeated_unicode_flushes_between_groups_without_reinstalling_the_keymap() {
    let word = "中".repeat(8);
    let text = format!("{word}a{word}b");
    let steps = plan_delivery(&GuestTextEngine::new().commit(&text));
    assert!(matches!(steps[0], DeliveryStep::InstallKeymap { .. }));
    assert!(matches!(steps[1], DeliveryStep::WaitKeymap { .. }));
    let pulse = |evdev| DeliveryStep::PulseEvdev { evdev, shift: false };
    let group = vec![pulse(UNICODE_SLOT_XKB[0] - 8); 8];
    let mut expected = group.clone();
    expected.push(DeliveryStep::FlushBarrier);
    expected.push(pulse(30));
    expected.extend(group);
    expected.push(pulse(48));
    assert_eq!(&steps[2..], expected.as_slice());
}

#[test]
fn plan_nine_unique_unicode_keeps_one_superset_keymap() {
    let actions: Vec<GuestTextAction> = (0..9)
        .map(|i| GuestTextAction::Keysym {
            keysym: XKB_KEYSYM_UNICODE | (0x4e00 + i),
        })
        .collect();
    let steps = plan_delivery(&actions);
    let installs = steps
        .iter()
        .filter(|step| matches!(step, DeliveryStep::InstallKeymap { .. }))
        .count();
    let pulses: Vec<u32> = steps
        .iter()
        .filter_map(|step| match step {
            DeliveryStep::PulseEvdev { evdev, .. } => Some(*evdev),
            _ => None,
        })
        .collect();
    let barriers = steps
        .iter()
        .filter(|step| matches!(step, DeliveryStep::FlushBarrier))
        .count();
    assert_eq!(installs, 1);
    assert_eq!(pulses.len(), 9);
    assert_eq!(barriers, 1);
    assert_eq!(pulses[0], UNICODE_SLOT_XKB[0] - 8);
    assert_eq!(pulses[8], UNICODE_SLOT_XKB[8] - 8);
    match &steps[0] {
        DeliveryStep::InstallKeymap { text, .. } => {
            assert!(text.contains("<I248>"));
            assert!(text.contains("<I247>"));
            assert!(text.contains("U4E00"));
            assert!(text.contains("U4E08"));
        }
        other => panic!("expected install, got {other:?}"),
    }
}

#[test]
fn slot_table_persists_across_commits_and_refuses_overflow() {
    let mut table = UnicodeSlotTable::new();
    let first = plan_delivery_with_slots(
        &[
            GuestTextAction::Keysym {
                keysym: XKB_KEYSYM_UNICODE | 0x4e2d,
            },
            GuestTextAction::Keysym {
                keysym: XKB_KEYSYM_UNICODE | 0x6587,
            },
        ],
        &mut table,
    );
    assert_eq!(first.unsent_unicode, 0);
    assert_eq!(
        first
            .steps
            .iter()
            .filter(|step| matches!(step, DeliveryStep::InstallKeymap { .. }))
            .count(),
        1
    );
    let repeat = GuestTextAction::Keysym {
        keysym: XKB_KEYSYM_UNICODE | 0x4e2d,
    };
    let second = plan_delivery_with_slots(
        &[repeat.clone(), repeat.clone(), repeat.clone()],
        &mut table,
    );
    assert_eq!(second.unsent_unicode, 0);
    assert_eq!(
        second
            .steps
            .iter()
            .filter(|step| matches!(step, DeliveryStep::InstallKeymap { .. }))
            .count(),
        0
    );
    assert_eq!(table.assigned(), 2);

    let overflow_syms: Vec<GuestTextAction> = (0..UNICODE_SLOT_COUNT + 3)
        .map(|i| GuestTextAction::Keysym {
            keysym: XKB_KEYSYM_UNICODE | (0x10000 + u32::try_from(i).expect("fit")),
        })
        .collect();
    let mut empty = UnicodeSlotTable::new();
    let overflow = plan_delivery_with_slots(&overflow_syms, &mut empty);
    assert!(overflow.rejected);
    assert!(overflow.steps.is_empty());
    assert_eq!(overflow.unsent_unicode, overflow_syms.len());
    assert_eq!(empty.assigned(), 0);

    let mut filled = UnicodeSlotTable::new();
    let first = plan_delivery_with_slots(
        &[
            GuestTextAction::Keysym {
                keysym: XKB_KEYSYM_UNICODE | 0x4e2d,
            },
            GuestTextAction::Keysym {
                keysym: XKB_KEYSYM_UNICODE | 0x6587,
            },
        ],
        &mut filled,
    );
    assert!(!first.rejected);
    assert_eq!(filled.assigned(), 2);
    let too_many: Vec<GuestTextAction> = (0..UNICODE_SLOT_COUNT)
        .map(|i| GuestTextAction::Keysym {
            keysym: XKB_KEYSYM_UNICODE | (0x4e00 + u32::try_from(i).expect("fit")),
        })
        .collect();
    let rejected = plan_delivery_with_slots(&too_many, &mut filled);
    assert!(rejected.rejected);
    assert!(rejected.steps.is_empty());
    assert_eq!(filled, table, "a rejected commit must leave earlier assignments intact");

    let mut mixed_table = UnicodeSlotTable::new();
    let mut mixed = vec![GuestTextAction::Keysym { keysym: 0x6f }, GuestTextAction::Keysym { keysym: 0x6b }];
    mixed.extend(overflow_syms.iter().cloned());
    let mixed_plan = plan_delivery_with_slots(&mixed, &mut mixed_table);
    assert!(mixed_plan.rejected);
    assert!(mixed_plan.steps.is_empty());
    assert_eq!(mixed_plan.unsent_unicode, overflow_syms.len());
    assert_eq!(mixed_table.assigned(), 0);
}
