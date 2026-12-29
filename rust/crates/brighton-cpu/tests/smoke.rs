use brighton_cpu::armv7::*;
use brighton_memory::{FlatPhysicalMemory, MemoryAccessError, MemoryBus, TranslationFaultReason};

#[test]
fn decode_mov_immediate() {
    match ArmDecoder::decode(0xE3A0_0005) {
        ArmInstruction::DataProcessing(instr) => {
            assert_eq!(instr.condition, ArmCondition::Always);
            assert_eq!(instr.op, DataProcessingOp::Mov);
            assert!(!instr.set_flags);
            assert_eq!(instr.rd, 0);
            assert_eq!(
                instr.operand2,
                ShifterOperand::Immediate {
                    value: 5,
                    forced_carry_out: None
                }
            );
        }
        other => panic!("unexpected {other:?}"),
    }
}

#[test]
fn run_arm_arithmetic_program() {
    let mut memory = FlatPhysicalMemory::new(256, 0);
    memory.write_word32(0xE3A0_0005, 0).unwrap(); // mov r0, #5
    memory.write_word32(0xE3A0_1003, 4).unwrap(); // mov r1, #3
    memory.write_word32(0xE080_2001, 8).unwrap(); // add r2, r0, r1
    let mut cpu = Cpu::new(Box::new(memory));
    cpu.reset();
    cpu.fpexc = Cpu::FPEXC_ENABLE_BIT;
    cpu.step();
    cpu.step();
    cpu.step();
    assert!(cpu.last_error.is_none(), "{:?}", cpu.last_error);
    assert_eq!(cpu.registers[0], 5);
    assert_eq!(cpu.registers[1], 3);
    assert_eq!(cpu.registers[2], 8);
    assert_eq!(cpu.registers.pc(), 12);
}

#[test]
fn decode_thumb_push() {
    match ThumbDecoder::decode(0xb5f0, 0) {
        ThumbInstruction::PushPop(instr) => {
            assert!(!instr.is_load);
            assert_eq!(instr.register_list, 0x40F0);
        }
        other => panic!("unexpected {other:?}"),
    }
}

#[test]
fn decode_vfp_add() {
    match ArmDecoder::decode(0xEE71_0BA0) {
        ArmInstruction::VfpDataProcessing(instr) => {
            assert_eq!(instr.condition, ArmCondition::Always);
            assert_eq!(instr.operation, VfpOperation::Add);
            assert!(instr.is_double);
            assert_eq!((instr.d, instr.n, instr.m), (16, 17, 16));
        }
        other => panic!("unexpected {other:?}"),
    }
}

#[test]
fn mmu_identity_section() {
    let mut memory = FlatPhysicalMemory::new(0x30000, 0);
    let mut cp15 = Cp15State::new();
    cp15.write(15, 0, 2, 0, 0, 0x4000);
    cp15.write(15, 0, 2, 0, 2, 0);
    cp15.write(15, 0, 3, 0, 0, 0b01);
    memory.write_word32(0x0010_0C02, 0x4004).unwrap();
    let pa = ArmV7Mmu::translate_privileged(0x0010_0004, Access::Read, &cp15, &mut memory).unwrap();
    assert_eq!(pa, 0x0010_0004);
    assert!(matches!(
        ArmV7Mmu::translate_privileged(0x0070_0000, Access::Read, &cp15, &mut memory),
        Err(MemoryAccessError::TranslationFault {
            reason: TranslationFaultReason::SectionTranslation,
            ..
        })
    ));
}
