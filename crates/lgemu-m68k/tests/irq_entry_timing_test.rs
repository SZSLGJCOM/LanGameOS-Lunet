use lgemu_m68k::{LEGACY_AUTOVECTOR_ENTRY_CYCLES, M68kIrqEntryTiming, autovector_entry_cycles};

// Accept phase p = absolute cycle % 10 -> entry cycles, from MAME vpa_sync
// (`mod < 7` -> next E edge). Odd phases measured on MAME 0.289 shdancer,
// snowbro2 and kbash2; p = 6 measured on truxton2 (49 cycles).
#[test]
fn autovector_entry_follows_the_e_clock_phase() {
    let expected = [55, 54, 53, 52, 51, 50, 49, 58, 57, 56];
    for base in [0u64, 10, 174_730, 55_041_060] {
        for (phase, cycles) in (0u64..).zip(expected) {
            assert_eq!(autovector_entry_cycles(base + phase), cycles, "p{phase}");
        }
    }
}

#[test]
fn autovector_entry_at_phase_6_takes_the_nearer_e_edge() {
    // MAME 0.289 truxton2: accepted at C174108676, handler at C174108725.
    assert_eq!(autovector_entry_cycles(174_108_676), 49);
}

#[test]
fn autovector_entry_reaches_the_same_e_clock_edge_mod_10() {
    for accept in 0u64..40 {
        let done = accept + autovector_entry_cycles(accept);
        assert_eq!(done % 10, 5, "accept {accept}");
    }
}

#[test]
fn timing_switch_off_restores_the_legacy_flat_cost() {
    assert_eq!(LEGACY_AUTOVECTOR_ENTRY_CYCLES, 44);
    let off = M68kIrqEntryTiming::new(false);
    let on = M68kIrqEntryTiming::new(true);
    for accept in 0u64..20 {
        assert_eq!(off.entry_cycles(accept), 44);
        assert_eq!(on.entry_cycles(accept), autovector_entry_cycles(accept));
    }
    assert!(!off.e_clock() && on.e_clock());
}

#[test]
fn ab_off_list_parsing_matches_the_workspace_convention() {
    assert!(M68kIrqEntryTiming::from_ab_off(None).e_clock());
    assert!(M68kIrqEntryTiming::from_ab_off(Some("bands,tev_plan")).e_clock());
    assert!(!M68kIrqEntryTiming::from_ab_off(Some("m68k-eclock")).e_clock());
    assert!(!M68kIrqEntryTiming::from_ab_off(Some("bands, m68k-eclock ")).e_clock());
}
