use brighton_cpu::armv7::condition::ArmCondition;
use brighton_cpu::armv7::cpsr::Cpsr;

#[test]
fn flag_bits_round_trip() {
    let mut cpsr = Cpsr::new(0);
    cpsr.set_negative(true);
    cpsr.set_zero(true);
    cpsr.set_carry(true);
    cpsr.set_overflow(true);
    assert_eq!(cpsr.raw_value, 0xF000_0000);

    cpsr.set_negative(false);
    assert_eq!(cpsr.raw_value, 0x7000_0000);
    assert!(cpsr.zero());
    assert!(cpsr.carry());
    assert!(cpsr.overflow());
}

#[test]
fn equal_condition() {
    let mut cpsr = Cpsr::new(0);
    cpsr.set_zero(true);
    assert!(cpsr.is_satisfied(ArmCondition::Equal));
    cpsr.set_zero(false);
    assert!(!cpsr.is_satisfied(ArmCondition::Equal));
    assert!(cpsr.is_satisfied(ArmCondition::NotEqual));
}

#[test]
fn signed_comparison_conditions() {
    let mut cpsr = Cpsr::new(0);
    // N == V (both false): GE true, LT false
    assert!(cpsr.is_satisfied(ArmCondition::GreaterOrEqual));
    assert!(!cpsr.is_satisfied(ArmCondition::LessThan));

    cpsr.set_negative(true); // N != V now.
    assert!(!cpsr.is_satisfied(ArmCondition::GreaterOrEqual));
    assert!(cpsr.is_satisfied(ArmCondition::LessThan));

    cpsr.set_zero(true);
    // GT requires Z==0, so this is not GT even though N==V would need checking;
    // LE requires Z==1 OR N!=V, true either way here
    assert!(!cpsr.is_satisfied(ArmCondition::GreaterThan));
    assert!(cpsr.is_satisfied(ArmCondition::LessOrEqual));
}

#[test]
fn unsigned_higher_and_lower_or_same() {
    let mut cpsr = Cpsr::new(0);
    cpsr.set_carry(true);
    cpsr.set_zero(false);
    assert!(cpsr.is_satisfied(ArmCondition::UnsignedHigher));
    assert!(!cpsr.is_satisfied(ArmCondition::UnsignedLowerOrSame));

    cpsr.set_zero(true);
    assert!(!cpsr.is_satisfied(ArmCondition::UnsignedHigher));
    assert!(cpsr.is_satisfied(ArmCondition::UnsignedLowerOrSame));
}

#[test]
fn always_and_never() {
    let cpsr = Cpsr::new(0);
    assert!(cpsr.is_satisfied(ArmCondition::Always));
    assert!(!cpsr.is_satisfied(ArmCondition::Never));
}

#[test]
fn reset_produces_system_mode() {
    let mut cpsr = Cpsr::new(0xFFFF_FFFF);
    cpsr.reset();
    assert_eq!(cpsr.raw_value, Cpsr::RESET_VALUE);
}
