use super::*;

fn restored(cpu: &Sh2Cpu) -> Sh2Cpu {
    let bytes = langameos_codec::native::encode_bounded::<1024, _>(cpu, 1024).unwrap();
    let state: Sh2Cpu =
        langameos_codec::native::decode_exact_bounded::<1024, _>(&bytes, 1024).unwrap();
    state.validate_state().unwrap();
    assert!(state.has_same_configuration(cpu));
    assert_eq!(cpu, &state);
    state
}

#[test]
fn state_preserves_reachable_odd_indirect_branch_until_the_real_fetch_faults() {
    for retired in [2, 3] {
        let mut bus = TestBus::with_big_endian_program(&[0xe001, 0x402b, 0x0009]);
        let mut original = Sh2Cpu::new(Sh2Endianness::Big);
        for _ in 0..retired {
            original.step(&mut bus).unwrap();
        }
        let mut restored = restored(&original);
        let mut restored_bus = bus.clone();
        if retired == 2 {
            assert_eq!(original.pending_branch_target(), Some(1));
            assert_eq!(
                original.step(&mut bus).unwrap(),
                restored.step(&mut restored_bus).unwrap()
            );
        }
        assert_eq!(original.pc(), 1);
        for (cpu, bus) in [
            (&mut original, &mut bus),
            (&mut restored, &mut restored_bus),
        ] {
            assert!(matches!(
                cpu.step(bus),
                Err(Sh2Error::AddressMisaligned {
                    pc: 1,
                    address: 1,
                    width: crate::Sh2AccessWidth::Instruction,
                })
            ));
        }
        assert_eq!(original, restored);
    }
}
