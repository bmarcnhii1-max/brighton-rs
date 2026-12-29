use brighton_cpu::armv7::alu;

#[test]
fn simple_addition_no_flags() {
    let r = alu::add(5, 3);
    assert_eq!(r.value, 8);
    assert!(!r.carry_out);
    assert!(!r.overflow);
}

#[test]
fn addition_unsigned_carry_out_no_signed_overflow() {
    // 0xFFFFFFFF + 1 wraps to 0 with an unsigned carry; as signed
    // values that's -1 + 1 == 0, which does not overflow
    let r = alu::add(0xFFFF_FFFF, 1);
    assert_eq!(r.value, 0);
    assert!(r.carry_out);
    assert!(!r.overflow);
}

#[test]
fn addition_signed_overflow_no_unsigned_carry() {
    // INT32_MAX + 1: fits fine unsigned (no carry out of bit 31),
    // but overflows as a signed value
    let r = alu::add(0x7FFF_FFFF, 1);
    assert_eq!(r.value, 0x8000_0000);
    assert!(!r.carry_out);
    assert!(r.overflow);
}

#[test]
fn subtraction_no_borrow_sets_carry() {
    // ARM's C flag after SUB means "no borrow occurred"
    let r = alu::subtract(5, 3);
    assert_eq!(r.value, 2);
    assert!(r.carry_out);
    assert!(!r.overflow);
}

#[test]
fn subtraction_with_borrow_clears_carry() {
    let r = alu::subtract(3, 5);
    assert_eq!(r.value, (-2i32) as u32);
    assert!(!r.carry_out);
    assert!(!r.overflow);
}

#[test]
fn subtraction_signed_overflow() {
    // INT32_MIN - 1 underflows the signed range
    let r = alu::subtract(0x8000_0000, 1);
    assert_eq!(r.value, 0x7FFF_FFFF);
    assert!(r.carry_out); // 0x80000000 >= 1 unsigned, so no borrow.
    assert!(r.overflow);
}

#[test]
fn add_with_carry_in_propagates() {
    let r = alu::add_with_carry(1, 1, true);
    assert_eq!(r.value, 3);
}

#[test]
fn subtract_with_carry_in_as_borrow_in() {
    // ARM's SBC uses carryIn as "NOT borrow", matching subtract()'s
    // own carryIn: true convention for a plain subtract
    let r = alu::subtract_with_carry(5, 3, true);
    assert_eq!(r.value, alu::subtract(5, 3).value);
}

/// `CMP r0, #0` with r0 = 0x80000000 (this kernel's own base address):
/// INT_MIN - 0 is INT_MIN exactly, no overflow. Computing `a + ~b` and
/// then `+ carryIn` as two separate steps overflows downward then back
/// up, and OR-ing those two overflows wrongly reported V=1, found by
/// lockstep-comparing the JIT (whose host `SUBS` got it right) against
/// this interpreter on the real kernel
#[test]
fn subtraction_whose_true_result_is_int_min_does_not_overflow() {
    let r = alu::subtract(0x8000_0000, 0);
    assert_eq!(r.value, 0x8000_0000);
    assert!(r.carry_out, "no borrow");
    assert!(!r.overflow);

    let r2 = alu::subtract(0x8000_0005, 5);
    assert_eq!(r2.value, 0x8000_0000);
    assert!(!r2.overflow);
}

#[test]
fn subtraction_past_int_min_overflows() {
    let r = alu::subtract(0x8000_0000, 1);
    assert_eq!(r.value, 0x7FFF_FFFF);
    assert!(r.carry_out);
    assert!(r.overflow);
}

#[test]
fn add_with_carry_into_int_max_boundary() {
    let overflowing = alu::add_with_carry(0x7FFF_FFFF, 0, true);
    assert_eq!(overflowing.value, 0x8000_0000);
    assert!(overflowing.overflow);
    assert!(!overflowing.carry_out);

    let unsigned_wrap_only_via_carry = alu::add_with_carry(0xFFFF_FFFF, 0, true);
    assert_eq!(unsigned_wrap_only_via_carry.value, 0);
    assert!(unsigned_wrap_only_via_carry.carry_out);
    assert!(!unsigned_wrap_only_via_carry.overflow);
}
