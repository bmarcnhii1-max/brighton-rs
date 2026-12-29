use brighton_cpu::armv7::*;
use brighton_memory::{FlatPhysicalMemory, MemoryBus};

fn make_cpu(program: &[u32], fpu_enabled: bool) -> Cpu {
    let mut memory = FlatPhysicalMemory::new(256, 0);
    for (index, &word) in program.iter().enumerate() {
        memory.write_word32(word, (index * 4) as u32).unwrap();
    }
    let mut cpu = Cpu::new(Box::new(memory));
    cpu.reset();
    if fpu_enabled {
        cpu.fpexc = Cpu::FPEXC_ENABLE_BIT;
    }
    cpu
}

fn set_double(cpu: &mut Cpu, index: usize, value: f64) {
    cpu.neon[index] = value.to_bits();
}

fn double(cpu: &Cpu, index: usize) -> f64 {
    f64::from_bits(cpu.neon[index])
}

#[test]
fn test_decodes_vadd_f64() {
    let ArmInstruction::VfpDataProcessing(instr) = ArmDecoder::decode(0xEE71_0BA0) else {
        panic!("Expected vfpDataProcessing");
    };
    assert_eq!(
        instr,
        VfpDataProcessingInstruction {
            condition: ArmCondition::Always,
            operation: VfpOperation::Add,
            is_double: true,
            d: 16,
            n: 17,
            m: 16,
        }
    );
}

#[test]
fn test_double_arithmetic() {
    let mut cpu = make_cpu(
        &[
            0xEE71_0BA0, // vadd.f64 d16, d17, d16
            0xEE60_0BA1, // vmul.f64 d16, d16, d17
            0xEE70_0BE1, // vsub.f64 d16, d16, d17
            0xEEC0_0BA1, // vdiv.f64 d16, d16, d17
        ],
        true,
    );
    set_double(&mut cpu, 16, 2.25);
    set_double(&mut cpu, 17, 1.5);
    cpu.step();
    assert_eq!(double(&cpu, 16), 3.75);
    cpu.step();
    assert_eq!(double(&cpu, 16), 5.625);
    cpu.step();
    assert_eq!(double(&cpu, 16), 4.125);
    cpu.step();
    assert_eq!(double(&cpu, 16), 2.75);
    assert!(cpu.last_error.is_none());
}

#[test]
fn test_multiply_accumulate_forms() {
    let mut cpu = make_cpu(
        &[
            0xEE41_0BA2, // vmla.f64 d16, d17, d18: d16 = d16 + d17*d18
            0xEE51_0BE2, // vnmla.f64 d16, d17, d18: d16 = -d16 - d17*d18
        ],
        true,
    );
    set_double(&mut cpu, 16, 1.0);
    set_double(&mut cpu, 17, 2.0);
    set_double(&mut cpu, 18, 3.0);
    cpu.step();
    assert_eq!(double(&cpu, 16), 7.0);
    cpu.step();
    assert_eq!(double(&cpu, 16), -13.0);
}

/// `vcmpe` sets FPSCR's NZCV; `vmrs APSR_nzcv, fpscr` copies it to the
/// CPSR for the following conditional code
#[test]
fn test_compare_and_transfer_flags() {
    let mut cpu = make_cpu(
        &[
            0xEEF4_0BE1, // vcmpe.f64 d16, d17
            0xEEF1_FA10, // vmrs APSR_nzcv, fpscr
        ],
        true,
    );
    set_double(&mut cpu, 16, 1.0);
    set_double(&mut cpu, 17, 2.0);
    cpu.step();
    cpu.step();
    assert!(cpu.cpsr.negative(), "less than");
    assert!(!cpu.cpsr.zero());
    assert!(!cpu.cpsr.carry());

    cpu.registers.set_pc(0);
    set_double(&mut cpu, 16, f64::NAN);
    cpu.step();
    cpu.step();
    assert_eq!(cpu.cpsr.raw_value >> 28, 0b0011, "unordered");

    cpu.registers.set_pc(0);
    set_double(&mut cpu, 16, 2.0);
    cpu.step();
    cpu.step();
    assert_eq!(cpu.cpsr.raw_value >> 28, 0b0110, "equal");
}

#[test]
fn test_compare_with_zero() {
    let mut cpu = make_cpu(&[0xEEF5_0BC0, 0xEEF1_FA10], true); // vcmpe.f64 d16, #0; vmrs
    set_double(&mut cpu, 16, 0.5);
    cpu.step();
    cpu.step();
    assert_eq!(cpu.cpsr.raw_value >> 28, 0b0010, "greater than");
}

#[test]
fn test_integer_conversions() {
    let mut cpu = make_cpu(
        &[
            0xEEF8_0BC0, // vcvt.f64.s32 d16, s0
            0xEEBD_0BE0, // vcvt.s32.f64 s0, d16  (round toward zero)
            0xEEF8_0B40, // vcvt.f64.u32 d16, s0
        ],
        true,
    );
    cpu.neon.set_single(0, (-7i32) as u32);
    cpu.step();
    assert_eq!(double(&cpu, 16), -7.0);

    set_double(&mut cpu, 16, -2.9);
    cpu.step();
    assert_eq!(cpu.neon.single(0) as i32, -2);

    cpu.neon.set_single(0, 0xFFFF_FFFF);
    cpu.step();
    assert_eq!(double(&cpu, 16), 4_294_967_295.0);
}

#[test]
fn test_conversion_to_integer_saturates_and_maps_nan_to_zero() {
    let mut cpu = make_cpu(&[0xEEBD_0BE0, 0xEEBD_0BE0, 0xEEBC_0BE0], true); // s32, s32, u32
    set_double(&mut cpu, 16, 1e20);
    cpu.step();
    assert_eq!(cpu.neon.single(0), 0x7FFF_FFFF);
    set_double(&mut cpu, 16, f64::NAN);
    cpu.step();
    assert_eq!(cpu.neon.single(0), 0);
    set_double(&mut cpu, 16, -5.0);
    cpu.step();
    assert_eq!(
        cpu.neon.single(0),
        0,
        "unsigned conversion clamps negatives to 0"
    );
}

#[test]
fn test_precision_conversions() {
    let mut cpu = make_cpu(
        &[
            0xEEF7_0AC0, // vcvt.f64.f32 d16, s0
            0xEEB7_0BE0, // vcvt.f32.f64 s0, d16
        ],
        true,
    );
    cpu.neon.set_single(0, 1.25f32.to_bits());
    cpu.step();
    assert_eq!(double(&cpu, 16), 1.25);
    set_double(&mut cpu, 16, 0.1);
    cpu.step();
    assert_eq!(
        f32::from_bits(cpu.neon.single(0)),
        0.1f32
    );
}

#[test]
fn test_move_immediate_and_square_root() {
    let mut cpu = make_cpu(
        &[
            0xEEF7_0B00, // vmov.f64 d16, #1.0
            0xEEB0_0A00, // vmov.f32 s0, #2.0
            0xEEB1_0BE0, // vsqrt.f64 d0, d16
        ],
        true,
    );
    cpu.step();
    assert_eq!(cpu.neon[16], 0x3FF0_0000_0000_0000);
    cpu.step();
    assert_eq!(cpu.neon.single(0), 2.0f32.to_bits());
    set_double(&mut cpu, 16, 6.25);
    cpu.step();
    assert_eq!(double(&cpu, 0), 2.5);
}

#[test]
fn test_single_precision_divide() {
    let mut cpu = make_cpu(&[0xEE88_0A00], true); // vdiv.f32 s0, s16, s0
    cpu.neon.set_single(16, 1.0f32.to_bits());
    cpu.neon.set_single(0, 3.0f32.to_bits());
    cpu.step();
    assert_eq!(
        f32::from_bits(cpu.neon.single(0)),
        1.0f32 / 3.0f32
    );
}

/// Core <-> S register and scalar transfers go to the real register
/// file (they used to land in a generic coprocessor store instead)
#[test]
fn test_core_transfers_reach_the_register_file() {
    let mut cpu = make_cpu(
        &[
            0xEE00_0A10, // vmov s0, r0
            0xEE10_1A10, // vmov r1, s0
            0xEE20_2B90, // vmov.32 d16[1], r2
            0xEE30_0B90, // vmov.32 r0, d16[1]
        ],
        true,
    );
    cpu.registers[0] = 0x1234_5678;
    cpu.registers[2] = 0xCAFE_F00D;
    cpu.step();
    assert_eq!(cpu.neon.single(0), 0x1234_5678);
    cpu.step();
    assert_eq!(cpu.registers[1], 0x1234_5678);
    cpu.step();
    assert_eq!(cpu.neon[16] >> 32, 0xCAFE_F00D);
    cpu.step();
    assert_eq!(cpu.registers[0], 0xCAFE_F00D);
}

/// FPEXC.EN clear (XNU's lazy switching): a VFP instruction is
/// UNDEFINED and enters the Undefined Instruction exception, while
/// VMRS/VMSR FPEXC stay usable so the handler can turn the unit on
#[test]
fn test_disabled_unit_traps_but_fpexc_stays_accessible() {
    let mut cpu = make_cpu(
        &[
            0xEEF8_0A10, // vmrs r0, fpexc
            0xEE71_0BA0, // vadd.f64 d16, d17, d16 — traps
        ],
        false,
    );
    cpu.cpsr.raw_value = (cpu.cpsr.raw_value & !0x1F) | Cpu::SVC_MODE_BITS;
    set_double(&mut cpu, 16, 1.0);
    set_double(&mut cpu, 17, 1.0);
    cpu.step();
    assert!(cpu.last_error.is_none());
    assert_eq!(cpu.registers[0], 0);
    cpu.step();
    assert!(cpu.last_error.is_none());
    assert_eq!(cpu.cpsr.raw_value & 0x1F, Cpu::UNDEFINED_MODE_BITS);
    assert_eq!(cpu.registers.pc(), 0x04);
    assert_eq!(
        cpu.registers.lr(),
        8,
        "LR_und = the instruction's address + 4 in ARM state"
    );
    assert_eq!(double(&cpu, 16), 1.0, "the add didn't happen");
    assert_eq!(
        cpu.saved_program_status(Cpu::UNDEFINED_MODE_BITS)
            .map(|value| value & 0x1F),
        Some(Cpu::SVC_MODE_BITS)
    );
}

#[test]
fn test_enabling_the_unit_through_fpexc() {
    let mut cpu = make_cpu(
        &[0xEEE8_0A10, 0xEE71_0BA0], // vmsr fpexc, r0; vadd.f64
        false,
    );
    cpu.cpsr.raw_value = (cpu.cpsr.raw_value & !0x1F) | Cpu::SVC_MODE_BITS;
    cpu.registers[0] = Cpu::FPEXC_ENABLE_BIT;
    set_double(&mut cpu, 16, 1.0);
    set_double(&mut cpu, 17, 2.0);
    cpu.step();
    cpu.step();
    assert_eq!(double(&cpu, 16), 3.0);
}

/// in Thumb state LR_und is the address + 2 even for a 32-bit
/// instruction, the handler reads the halfword at LR-2
#[test]
fn test_thumb_trap_link_register_points_at_second_halfword() {
    let mut memory = FlatPhysicalMemory::new(256, 0);
    memory.write_word16(0xEE71, 0x20).unwrap();
    memory.write_word16(0x0BA0, 0x22).unwrap(); // vadd.f64 d16, d17, d16
    let mut cpu = Cpu::new(Box::new(memory));
    cpu.reset();
    cpu.cpsr.set_thumb_state(true);
    cpu.registers.set_pc(0x20);
    cpu.step();
    assert_eq!(cpu.cpsr.raw_value & 0x1F, Cpu::UNDEFINED_MODE_BITS);
    assert_eq!(cpu.registers.lr(), 0x22);
    assert!(!cpu.cpsr.thumb_state());
}

#[test]
fn test_flush_to_zero_and_default_nan() {
    let mut cpu = make_cpu(
        &[0xEE60_0BA1, 0xEEC0_0BA1], // vmul.f64 d16, d16, d17; vdiv.f64 d16, d16, d17
        true,
    );
    cpu.fpscr = (1 << 24) | (1 << 25); // FZ | DN, the kernel's own setting
    set_double(&mut cpu, 16, f64::MIN_POSITIVE);
    set_double(&mut cpu, 17, 0.5);
    cpu.step();
    assert_eq!(cpu.neon[16], 0, "a denormal result is flushed to +0");
    set_double(&mut cpu, 16, 0.0);
    set_double(&mut cpu, 17, 0.0);
    cpu.step();
    assert_eq!(
        cpu.neon[16], 0x7FF8_0000_0000_0000,
        "0/0 gives the default NaN"
    );
}

#[test]
fn test_thumb_routes_vfp_data_processing_through_the_arm_decoder() {
    let ThumbInstruction::AdvancedSimd(wrapped) = ThumbDecoder::decode(0xEE71, 0x0BA0) else {
        panic!("Expected AdvancedSimd");
    };
    let ArmInstruction::VfpDataProcessing(instr) = wrapped.instruction else {
        panic!("Expected vfpDataProcessing");
    };
    assert_eq!(instr.operation, VfpOperation::Add);
}
