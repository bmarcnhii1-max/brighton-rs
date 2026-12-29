use brighton_cpu::armv7::registers::Registers;
use brighton_cpu::armv7::shifter::{ShiftType, ShifterOperand};

#[test]
fn lsl_by_zero_passes_through_carry_unchanged() {
    let mut registers = Registers::new();
    registers[0] = 0x1234;
    let op = ShifterOperand::ShiftedRegister {
        rm: 0,
        shift_type: ShiftType::Lsl,
        shift_amount: 0,
    };
    let resolved = op.resolve(&registers, true);
    assert_eq!(resolved.value, 0x1234);
    assert!(resolved.carry_out);
}

#[test]
fn lsl_by_one_shifts_out_bit31_as_carry() {
    let mut registers = Registers::new();
    registers[0] = 0x8000_0000;
    let op = ShifterOperand::ShiftedRegister {
        rm: 0,
        shift_type: ShiftType::Lsl,
        shift_amount: 1,
    };
    let resolved = op.resolve(&registers, false);
    assert_eq!(resolved.value, 0);
    assert!(resolved.carry_out);
}

#[test]
fn lsr_by_thirty_two_encoded_as_zero_shifts_out_everything() {
    let mut registers = Registers::new();
    registers[0] = 0x8000_0001;
    // shift_imm == 0 with LSR means "LSR #32", not "no shift"
    let op = ShifterOperand::ShiftedRegister {
        rm: 0,
        shift_type: ShiftType::Lsr,
        shift_amount: 0,
    };
    let resolved = op.resolve(&registers, false);
    assert_eq!(resolved.value, 0);
    assert!(resolved.carry_out); // bit 31 of the original value.
}

#[test]
fn asr_sign_extends_negative_values() {
    let mut registers = Registers::new();
    registers[0] = 0x8000_0000; // INT32_MIN
    let op = ShifterOperand::ShiftedRegister {
        rm: 0,
        shift_type: ShiftType::Asr,
        shift_amount: 4,
    };
    let resolved = op.resolve(&registers, false);
    assert_eq!(resolved.value, 0xF800_0000);
}

#[test]
fn rotate_right_by_eight() {
    assert_eq!(ShifterOperand::rotate_right(0x1234_5678, 8), 0x7812_3456);
}

#[test]
fn rrx_rotates_through_carry() {
    let mut registers = Registers::new();
    registers[0] = 0x0000_0001;
    let op = ShifterOperand::ShiftedRegister {
        rm: 0,
        shift_type: ShiftType::Ror,
        shift_amount: 0,
    };
    let resolved = op.resolve(&registers, true);
    assert_eq!(resolved.value, 0x8000_0000);
    assert!(resolved.carry_out); // bit 0 of the original value.
}

#[test]
fn immediate_operand_passes_through_unchanged_carry_when_rotate_is_zero() {
    let registers = Registers::new();
    let op = ShifterOperand::Immediate {
        value: 0xFF,
        forced_carry_out: None,
    };
    let resolved = op.resolve(&registers, true);
    assert_eq!(resolved.value, 0xFF);
    assert!(resolved.carry_out);
}

#[test]
fn immediate_operand_with_rotation_forces_carry_from_bit31() {
    // #0xFF000000, imm8 0xFF rotated right by 8
    let rotated = ShifterOperand::rotate_right(0xFF, 8);
    let op = ShifterOperand::Immediate {
        value: rotated,
        forced_carry_out: Some(rotated & 0x8000_0000 != 0),
    };
    let registers = Registers::new();
    let resolved = op.resolve(&registers, false);
    assert_eq!(resolved.value, 0xFF00_0000);
    assert!(resolved.carry_out);
}

#[test]
fn pc_read_as_shifted_register_operand_is_instruction_address_plus_eight() {
    // `registers.pc` holds the address of the *next* instruction to
    // fetch (see `Registers.pcForOperandRead`'s doc comment), by the
    // time an instruction at address 100 is executing, `step()` has
    // already advanced `pc` to 104. An operand read of r15 should
    // then see 100 + 8 = 108
    let mut registers = Registers::new();
    registers.set_pc(104);
    let op = ShifterOperand::ShiftedRegister {
        rm: Registers::PC_INDEX,
        shift_type: ShiftType::Lsl,
        shift_amount: 0,
    };
    let resolved = op.resolve(&registers, false);
    assert_eq!(resolved.value, 108);
}
