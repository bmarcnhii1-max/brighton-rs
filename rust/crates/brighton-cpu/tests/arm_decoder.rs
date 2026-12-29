//! Ported from `tests/swift/cpu/ARMDecoderTests.swift`.
//!
//! Every word here is a real, independently-known ARM encoding (the kind
//! any ARM disassembler would produce), not just whatever this decoder
//! happens to accept, so these tests catch the decoder disagreeing with
//! the actual instruction set, not just with itself.

use brighton_cpu::armv7::*;

#[test]
fn test_decodes_mov_immediate() {
    // MOV r0, #5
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
        other => panic!("Expected dataProcessing, got {other:?}"),
    }
}

#[test]
fn test_decodes_add_register_shifted_by_immediate() {
    // ADD r0, r1, r2
    match ArmDecoder::decode(0xE081_0002) {
        ArmInstruction::DataProcessing(instr) => {
            assert_eq!(instr.op, DataProcessingOp::Add);
            assert_eq!(instr.rn, 1);
            assert_eq!(instr.rd, 0);
            assert_eq!(
                instr.operand2,
                ShifterOperand::ShiftedRegister {
                    rm: 2,
                    shift_type: ShiftType::Lsl,
                    shift_amount: 0
                }
            );
        }
        other => panic!("Expected dataProcessing, got {other:?}"),
    }
}

#[test]
fn test_register_specified_shift_decodes_rs_not_as_an_immediate_shift_amount() {
    // ADD r0, r1, r2, LSL r3, bit4==1 (register-specified shift
    // amount) with bit7==0. Regression test for a bug where this
    // fell through and had Rs (bits 11:8) misread as a 5-bit
    // shift-immediate instead of being decoded as the real Rs form
    match ArmDecoder::decode(0xE081_0312) {
        ArmInstruction::DataProcessing(instr) => {
            assert_eq!(instr.op, DataProcessingOp::Add);
            assert_eq!(instr.rn, 1);
            assert_eq!(instr.rd, 0);
            match instr.operand2 {
                ShifterOperand::ShiftedRegisterByRegister {
                    rm,
                    shift_type,
                    rs,
                } => {
                    assert_eq!(rm, 2);
                    assert_eq!(shift_type, ShiftType::Lsl);
                    assert_eq!(rs, 3);
                }
                other => panic!(
                    "Expected shiftedRegisterByRegister, not a misread immediate shift, got {other:?}"
                ),
            }
        }
        other => panic!("Expected dataProcessing, got {other:?}"),
    }
}

#[test]
fn test_decodes_subs_setting_flags() {
    // SUBS r2, r0, r1
    match ArmDecoder::decode(0xE050_2001) {
        ArmInstruction::DataProcessing(instr) => {
            assert_eq!(instr.op, DataProcessingOp::Sub);
            assert!(instr.set_flags);
            assert_eq!(instr.rn, 0);
            assert_eq!(instr.rd, 2);
        }
        other => panic!("Expected dataProcessing, got {other:?}"),
    }
}

#[test]
fn test_compare_with_flags_clear_is_unsupported_not_misdecoded() {
    // CMP's encoding space with S==0 is actually MRS/MSR, must not
    // be decoded as a flag-less CMP
    let word: u32 = 0xE140_0000; // cond=AL, opcode=CMP(1010), S=0
    if let ArmInstruction::DataProcessing(_) = ArmDecoder::decode(word) {
        panic!("S==0 CMP-space encoding should not decode as dataProcessing");
    }
}

#[test]
fn test_decodes_unconditional_branch_forward_offset() {
    // B with imm24 == 2 -> byte offset +8 from (address + 8)
    match ArmDecoder::decode(0xEA00_0002) {
        ArmInstruction::Branch(instr) => {
            assert_eq!(instr.condition, ArmCondition::Always);
            assert!(!instr.link);
            assert_eq!(instr.signed_offset, 8);
        }
        other => panic!("Expected branch, got {other:?}"),
    }
}

#[test]
fn test_decodes_branch_with_link_and_negative_offset() {
    // BL with imm24 all-ones -> -1 word -> byte offset -4
    match ArmDecoder::decode(0xEBFF_FFFF) {
        ArmInstruction::Branch(instr) => {
            assert!(instr.link);
            assert_eq!(instr.signed_offset, -4);
        }
        other => panic!("Expected branch, got {other:?}"),
    }
}

#[test]
fn test_decodes_block_data_transfer() {
    // same 27:26 block as branch, but bit 25 == 0 -> LDM/STM
    // (LDMIA sp!, {r0}). See `test_decodes_push_from_real_kernel` and
    // `test_decodes_pop_with_pc_from_real_kernel` for real-kernel-verified
    // words exercising the full field set
    match ArmDecoder::decode(0xE8BD_0001) {
        ArmInstruction::BlockDataTransfer(instr) => {
            assert!(instr.is_load);
            assert_eq!(instr.register_list, 0x0001);
        }
        other => panic!("Expected blockDataTransfer, got {other:?}"),
    }
}

#[test]
fn test_decodes_orr_register_shifted_by_register_from_real_kernel() {
    // orr r1, r1, r3, lsr r2, from the real kernel at 0x80089bbc
    match ArmDecoder::decode(0xE181_1233) {
        ArmInstruction::DataProcessing(instr) => {
            assert_eq!(instr.op, DataProcessingOp::Orr);
            assert_eq!(instr.rn, 1);
            assert_eq!(instr.rd, 1);
            match instr.operand2 {
                ShifterOperand::ShiftedRegisterByRegister {
                    rm,
                    shift_type,
                    rs,
                } => {
                    assert_eq!(rm, 3);
                    assert_eq!(shift_type, ShiftType::Lsr);
                    assert_eq!(rs, 2);
                }
                other => panic!("Expected shiftedRegisterByRegister, got {other:?}"),
            }
        }
        other => panic!("Expected dataProcessing, got {other:?}"),
    }
}

#[test]
fn test_decodes_uqsub8_from_real_kernel() {
    // uqsub8 r2, r3, r1, from the real kernel at 0x80089bc4,
    // confirmed via Capstone (independent of this decoder)
    match ArmDecoder::decode(0xE663_2FF1) {
        ArmInstruction::UqSub8(instr) => {
            assert_eq!(instr.rd, 2);
            assert_eq!(instr.rn, 3);
            assert_eq!(instr.rm, 1);
        }
        other => panic!("Expected uqsub8, got {other:?}"),
    }
}

#[test]
fn test_decodes_rev_from_real_kernel() {
    // rev r2, r2, from the real kernel at 0x80089be4, confirmed
    // via Capstone
    match ArmDecoder::decode(0xE6BF_2F32) {
        ArmInstruction::Rev(instr) => {
            assert_eq!(instr.rd, 2);
            assert_eq!(instr.rm, 2);
        }
        other => panic!("Expected rev, got {other:?}"),
    }
}

#[test]
fn test_decodes_bfi_from_real_kernel() {
    // bfi r0, r2, #0x10, #4, from the real kernel at 0x8007dca4,
    // confirmed via Capstone
    match ArmDecoder::decode(0xE7D3_0812) {
        ArmInstruction::BitFieldInsert(instr) => {
            assert_eq!(instr.rd, 0);
            assert_eq!(instr.source_register, Some(2));
            assert_eq!(instr.lsb, 16);
            assert_eq!(instr.width, 4);
        }
        other => panic!("Expected bitFieldInsert, got {other:?}"),
    }
}

#[test]
fn test_decodes_bfc_as_bit_field_insert_with_no_source_register() {
    // Synthetic word with Rn == 1111 (BFC): same shape as the real
    // BFI word above but with bits[3:0] set to 0b1111
    match ArmDecoder::decode(0xE7D3_081F) {
        ArmInstruction::BitFieldInsert(instr) => {
            assert_eq!(instr.rd, 0);
            assert_eq!(instr.source_register, None);
            assert_eq!(instr.lsb, 16);
            assert_eq!(instr.width, 4);
        }
        other => panic!("Expected bitFieldInsert, got {other:?}"),
    }
}

#[test]
fn test_decodes_ubfx_arm_state_from_real_kernel() {
    // ubfx r3, r0, #3, #0xa, from the real kernel at 0x8007dd80,
    // confirmed via Capstone. A different encoding from Thumb's
    // UBFX (see BitFieldExtractInstruction's doc comment)
    match ArmDecoder::decode(0xE7E9_31D0) {
        ArmInstruction::BitFieldExtract(instr) => {
            assert_eq!(instr.rd, 3);
            assert_eq!(instr.rn, 0);
            assert_eq!(instr.lsb, 3);
            assert_eq!(instr.width, 10);
        }
        other => panic!("Expected bitFieldExtract, got {other:?}"),
    }
}

#[test]
fn test_decodes_mul_from_real_kernel() {
    // mul r0, r3, r4, from the real kernel at 0x8007dd9c,
    // confirmed via Capstone
    match ArmDecoder::decode(0xE000_0493) {
        ArmInstruction::Multiply(instr) => {
            assert_eq!(instr.rd, 0);
            assert_eq!(instr.rm, 3);
            assert_eq!(instr.rs, 4);
        }
        other => panic!("Expected multiply, got {other:?}"),
    }
}

#[test]
fn test_decodes_clz_from_real_kernel() {
    // clz r2, r2, from the real kernel at 0x80089be8, confirmed
    // via Capstone
    match ArmDecoder::decode(0xE16F_2F12) {
        ArmInstruction::Clz(instr) => {
            assert_eq!(instr.rd, 2);
            assert_eq!(instr.rm, 2);
        }
        other => panic!("Expected clz, got {other:?}"),
    }
}

#[test]
fn test_decodes_ldrex_from_real_kernel() {
    // ldrex r0, [ip], from the real kernel at 0x80080fa4
    match ArmDecoder::decode(0xE19C_0F9F) {
        ArmInstruction::LoadExclusive(instr) => {
            assert_eq!(instr.rt, 0);
            assert_eq!(instr.rn, 12);
        }
        other => panic!("Expected loadExclusive, got {other:?}"),
    }
}

#[test]
fn test_decodes_ldrexd_from_real_kernel() {
    // ldrexd r4, r5, [r2], from the real kernel at 0x80080f74
    match ArmDecoder::decode(0xE1B2_4F9F) {
        ArmInstruction::LoadExclusiveDouble(instr) => {
            assert_eq!(instr.rt, 4);
            assert_eq!(instr.rn, 2);
        }
        other => panic!("Expected loadExclusiveDouble, got {other:?}"),
    }
}

#[test]
fn test_decodes_strexd_from_real_kernel() {
    // strexd r3, r8, sb, [r2], from the real kernel at 0x80080f84
    match ArmDecoder::decode(0xE1A2_3F98) {
        ArmInstruction::StoreExclusiveDouble(instr) => {
            assert_eq!(instr.rd, 3);
            assert_eq!(instr.rt, 8);
            assert_eq!(instr.rn, 2);
        }
        other => panic!("Expected storeExclusiveDouble, got {other:?}"),
    }
}

#[test]
fn test_decodes_strex_from_real_kernel() {
    // strex r3, r0, [ip], from the real kernel at 0x80080fac
    match ArmDecoder::decode(0xE18C_3F90) {
        ArmInstruction::StoreExclusive(instr) => {
            assert_eq!(instr.rd, 3);
            assert_eq!(instr.rt, 0);
            assert_eq!(instr.rn, 12);
        }
        other => panic!("Expected storeExclusive, got {other:?}"),
    }
}

#[test]
fn test_ldrd_and_strd_of_an_odd_register_are_undefined() {
    // ldrd r1, r2, [r0], strd r15, ?, [r0], ldrd r15, ?, [r0, #8]
    for word in [0xE1C0_10D0u32, 0xE1C0_F0F0, 0xE1C0_F0D8] {
        match ArmDecoder::decode(word) {
            ArmInstruction::Undefined { .. } => {}
            other => panic!("{word:x}: expected undefined, got {other:?}"),
        }
    }
    match ArmDecoder::decode(0xE1C0_20D0) {
        ArmInstruction::LoadStoreDual(_) => {}
        other => panic!("ldrd r2, r3, [r0]: expected loadStoreDual, got {other:?}"),
    }
}

#[test]
fn test_decodes_ldrd_from_real_kernel() {
    // ldrd r0, r1, [r0], from the real kernel at 0x8027c224
    match ArmDecoder::decode(0xE1C0_00D0) {
        ArmInstruction::LoadStoreDual(instr) => {
            assert!(instr.is_load);
            assert_eq!(instr.rn, 0);
            assert_eq!(instr.rt, 0);
            assert!(instr.pre_indexed);
            assert_eq!(instr.offset, HalfwordTransferOffset::Immediate(0));
        }
        other => panic!("Expected loadStoreDual, got {other:?}"),
    }
}

#[test]
fn test_decodes_load_word_immediate_offset() {
    // LDR r0, [r1, #4]
    match ArmDecoder::decode(0xE591_0004) {
        ArmInstruction::LoadStore(instr) => {
            assert!(instr.is_load);
            assert!(!instr.is_byte);
            assert!(instr.pre_indexed);
            assert!(instr.add_offset);
            assert!(!instr.writeback);
            assert_eq!(instr.rn, 1);
            assert_eq!(instr.rd, 0);
            assert_eq!(instr.offset, LoadStoreOffset::Immediate(4));
        }
        other => panic!("Expected loadStore, got {other:?}"),
    }
}

#[test]
fn test_decodes_store_word_post_indexed_subtract() {
    // STR r2, [r3], #-8
    match ArmDecoder::decode(0xE403_2008) {
        ArmInstruction::LoadStore(instr) => {
            assert!(!instr.is_load);
            assert!(!instr.pre_indexed);
            assert!(!instr.add_offset);
            assert_eq!(instr.rn, 3);
            assert_eq!(instr.rd, 2);
            assert_eq!(instr.offset, LoadStoreOffset::Immediate(8));
        }
        other => panic!("Expected loadStore, got {other:?}"),
    }
}

#[test]
fn test_decodes_register_offset_load() {
    // LDR r0, [r1, r2], verified against the real iPod4,1 6.1.6
    // kernel's "ldr lr, [pc, lr]" at 0x80086090 (raw 0xE79FE00E),
    // using r0/r1/r2 here just to keep the fixture simple
    match ArmDecoder::decode(0xE791_0002) {
        ArmInstruction::LoadStore(instr) => {
            assert!(instr.is_load);
            assert!(instr.pre_indexed);
            assert!(instr.add_offset);
            assert_eq!(instr.rn, 1);
            assert_eq!(instr.rd, 0);
            assert_eq!(
                instr.offset,
                LoadStoreOffset::Register {
                    rm: 2,
                    shift_type: ShiftType::Lsl,
                    shift_amount: 0
                }
            );
        }
        other => panic!("Expected loadStore, got {other:?}"),
    }
}

#[test]
fn test_decodes_real_kernel_register_offset_load() {
    // the actual instruction from the real kernel this was verified against
    match ArmDecoder::decode(0xE79F_E00E) {
        ArmInstruction::LoadStore(instr) => {
            assert!(instr.is_load);
            assert_eq!(instr.rn, Registers::PC_INDEX);
            assert_eq!(instr.rd, Registers::LR_INDEX);
            assert_eq!(
                instr.offset,
                LoadStoreOffset::Register {
                    rm: Registers::LR_INDEX,
                    shift_type: ShiftType::Lsl,
                    shift_amount: 0
                }
            );
        }
        other => panic!("Expected loadStore, got {other:?}"),
    }
}

#[test]
fn test_mla_decodes_as_multiply_accumulate() {
    // mla r0, r0, r0, r0, same multiply-space shape as MUL with the
    // A (accumulate) bit set
    match ArmDecoder::decode(0xE020_0090) {
        ArmInstruction::Multiply(instr) => {
            assert_eq!(instr.kind, MultiplyKind::Mla);
            assert!(!instr.set_flags);
        }
        other => panic!("Expected multiply, got {other:?}"),
    }
}

#[test]
fn test_swp_in_synchronization_space_decodes_as_swap() {
    let word: u32 = 0xE100_1091;
    match ArmDecoder::decode(word) {
        ArmInstruction::Swap(instruction) => {
            assert_eq!(instruction.rn, 0);
            assert_eq!(instruction.rd, 1);
            assert_eq!(instruction.rm, 1);
            assert!(!instruction.is_byte);
        }
        other => panic!("expected SWP, got {other:?}"),
    }
}

#[test]
fn test_unrecognized_unconditional_space_encoding_is_unsupported_not_undefined() {
    // cond bits 1111 ("NV") no longer means "never execute" from
    // ARMv6 on, it's the unconditional-instruction-extension space
    // (CPS, barriers, ...). An encoding within that space this
    // decoder doesn't recognize is honestly "not decoded yet"
    // (.unsupported), not "genuinely invalid" (.undefined)
    let word: u32 = 0xF101_0200; // setend be
    match ArmDecoder::decode(word) {
        ArmInstruction::Unsupported { .. } => {}
        other => panic!(
            "Expected .unsupported for an unrecognized unconditional-space encoding, got {other:?}"
        ),
    }
}

#[test]
fn test_decodes_movw_from_real_kernel() {
    // movw lr, #0xc42c, the actual instruction that first halted
    // execution of the real iPod4,1 6.1.6 kernel, at 0x80086088
    match ArmDecoder::decode(0xE30C_E42C) {
        ArmInstruction::MovWide(instr) => {
            assert!(!instr.is_top);
            assert_eq!(instr.rd, Registers::LR_INDEX);
            assert_eq!(instr.imm16, 0xC42C);
        }
        other => panic!("Expected movWide, got {other:?}"),
    }
}

#[test]
fn test_decodes_movt_from_real_kernel() {
    // movt lr, #0x24, the very next instruction in the same kernel
    match ArmDecoder::decode(0xE340_E024) {
        ArmInstruction::MovWide(instr) => {
            assert!(instr.is_top);
            assert_eq!(instr.rd, Registers::LR_INDEX);
            assert_eq!(instr.imm16, 0x0024);
        }
        other => panic!("Expected movWide, got {other:?}"),
    }
}

#[test]
fn test_decodes_cpsid_from_real_kernel() {
    // cpsid if, disables IRQ and FIQ, from the real kernel at 0x80086094
    match ArmDecoder::decode(0xF10C_00C0) {
        ArmInstruction::ChangeProcessorState(instr) => {
            assert!(!instr.enable);
            assert!(!instr.affects_abort);
            assert!(instr.affects_irq);
            assert!(instr.affects_fiq);
            assert!(!instr.changes_mode);
        }
        other => panic!("Expected changeProcessorState, got {other:?}"),
    }
}

#[test]
fn test_decodes_cps_with_mode_change_from_real_kernel() {
    // cpsid i, #0x13, from the real kernel's Data Abort handler at
    // 0x80084808 and again at 0x80084874, switching into SVC mode to
    // reach a real (larger) stack for the handler's actual work,
    // the mode-only/combined form this CPU didn't decode at all
    // before (bit17 mmod + bits[4:0] mode, independent of imod)
    match ArmDecoder::decode(0xF10E_0093) {
        ArmInstruction::ChangeProcessorState(instr) => {
            assert!(instr.changes_mode);
            assert_eq!(instr.mode, 0x13);
            assert!(instr.affects_irq);
            assert!(!instr.affects_fiq);
        }
        other => panic!("Expected changeProcessorState, got {other:?}"),
    }
}

#[test]
fn test_decodes_cps_with_mode_change_to_abort_from_real_kernel() {
    // cpsid i, #0x17, from the real kernel at 0x80084864, switching
    // back into Abort mode from within the handler's SVC-mode work
    match ArmDecoder::decode(0xF10E_0097) {
        ArmInstruction::ChangeProcessorState(instr) => {
            assert!(instr.changes_mode);
            assert_eq!(instr.mode, 0x17);
        }
        other => panic!("Expected changeProcessorState, got {other:?}"),
    }
}

#[test]
fn test_decodes_vrshl_from_real_kernel() {
    // vrshl.u8 d16, d0, d5, from the real kernel, the instruction
    // that halted execution before any NEON encoding was decoded at
    // all. Field-to-operand mapping empirically confirmed via
    // Capstone (see ARMDecoder's decode-site comment), not read off a
    // manual table from memory.
    // VRSHL Dd, Dm, Dn: Dm shifted by Dn, so n is the shift, m the value
    match ArmDecoder::decode(0xF345_0500) {
        ArmInstruction::Neon(instr) => {
            assert_eq!(
                instr,
                NeonInstruction {
                    operation: NeonOperation::Same(NeonSameLengthOperation::RoundingShiftLeft),
                    esize: 8,
                    unsigned: true,
                    is_quad: false,
                    d: 16,
                    n: 5,
                    m: 0
                }
            );
        }
        other => panic!("Expected neon, got {other:?}"),
    }
}

#[test]
fn test_decodes_vpush_from_real_kernel() {
    // vpush {d16-d31}, from the real kernel, hit right after the
    // first-ever ARM-state (non-Thumb) unsupported-instruction halt
    // this session (a VFP/NEON context-save prologue). P=1,U=0,D=1,
    // W=1,L=0,Rn=13(SP),Vd=0,imm8=0x20
    match ArmDecoder::decode(0xED6D_0B20) {
        ArmInstruction::ExtensionRegisterLoadStore(instr) => {
            assert!(!instr.is_load);
            assert!(instr.is_double);
            assert_eq!(instr.addressing, ExtensionAddressing::DecrementBefore);
            assert_eq!(instr.rn, 13);
            assert_eq!(instr.first_register, 16);
            assert_eq!(instr.register_count, 16);
            assert_eq!(instr.word_count, 32);
        }
        other => panic!("Expected extensionRegisterLoadStore, got {other:?}"),
    }
}

#[test]
fn test_decodes_veor_from_real_kernel() {
    // veor q14, q14, q14, from the real kernel, a NEON register-
    // zeroing idiom hit in the same VFP-context-save routine as the
    // preceding vpush {d16-d31}
    match ArmDecoder::decode(0xF34C_C1FC) {
        ArmInstruction::BitwiseExclusiveOr(instr) => {
            assert!(instr.is_quad);
            assert_eq!(instr.vd, 14);
            assert_eq!(instr.vn, 14);
            assert_eq!(instr.vm, 14);
        }
        other => panic!("Expected bitwiseExclusiveOr, got {other:?}"),
    }
}

#[test]
fn test_decodes_vld1_multiple_from_real_kernel() {
    // vld1.32 {d30, d31}, [r3:0x80]!, from the real kernel, part of
    // the same VFP-context routine as the preceding vpush/veor
    match ArmDecoder::decode(0xF463_EAAD) {
        ArmInstruction::ElementLoadStore(instr) => {
            assert!(instr.is_load);
            assert_eq!(instr.rn, 3);
            assert_eq!(instr.first_register, 30);
            assert_eq!(instr.register_count, 2);
            assert_eq!(instr.writeback, ElementLoadStoreWriteback::ByTransferSize);
        }
        other => panic!("Expected elementLoadStore, got {other:?}"),
    }
}

#[test]
fn test_decodes_vrev32_from_real_kernel() {
    // vrev32.8 q4, q12, from the real kernel, part of the same
    // VFP-context routine as the preceding vpush/veor/vld1
    match ArmDecoder::decode(0xF3B0_80E8) {
        ArmInstruction::ReverseElements(instr) => {
            assert_eq!(instr.group_size, VrevGroupSize::Bits32);
            assert_eq!(instr.element_bits, 8);
            assert!(instr.is_quad);
            assert_eq!(instr.vd, 4);
            assert_eq!(instr.vm, 12);
        }
        other => panic!("Expected reverseElements, got {other:?}"),
    }
}

#[test]
fn test_decodes_vadd_i32_quad_from_real_kernel() {
    // vadd.i32 q12, q4, q15, from the real kernel, part of the same
    // NEON SHA-1-style round function as vpush/veor/vld1/vrev32
    match ArmDecoder::decode(0xF268_886E) {
        ArmInstruction::IntegerAdd(instr) => {
            assert_eq!(instr.size, NeonElementSize::Bits32);
            assert!(instr.is_quad);
            assert_eq!(instr.vd, 12);
            assert_eq!(instr.vn, 4);
            assert_eq!(instr.vm, 15);
        }
        other => panic!("Expected integerAdd, got {other:?}"),
    }
}

#[test]
fn test_decodes_vorr_quad_from_real_kernel() {
    // vorr q8, q12, q12, from the real kernel, the VMOV-via-VORR
    // idiom, in the same NEON round function
    match ArmDecoder::decode(0xF268_01F8) {
        ArmInstruction::BitwiseOr(instr) => {
            assert!(instr.is_quad);
            assert_eq!(instr.vd, 8);
            assert_eq!(instr.vn, 12);
            assert_eq!(instr.vm, 12);
        }
        other => panic!("Expected bitwiseOr, got {other:?}"),
    }
}

#[test]
fn test_decodes_vext64_from_real_kernel() {
    // vext.64 q8, q4, q11, #1, from the real kernel, in the same
    // NEON round function; also the word that motivated adding the
    // bit23==0 guard to the "three registers of the same length"
    // decode branches (its imm4==0b1000 would otherwise misdecode as
    // VADD, since imm4 and VADD's opc field share the same bits)
    match ArmDecoder::decode(0xF2F8_0866) {
        ArmInstruction::VectorExtract(instr) => {
            assert!(instr.is_quad);
            assert_eq!(instr.vd, 8);
            assert_eq!(instr.vn, 4);
            assert_eq!(instr.vm, 11);
            assert_eq!(instr.byte_offset, 8); // ".64 #1" -> 1 element * 8 bytes
        }
        other => panic!("Expected vectorExtract, got {other:?}"),
    }
}

#[test]
fn test_decodes_vext32_from_real_kernel() {
    // vext.32 q12, q9, q14, #1, from the real kernel, confirming the
    // byte-offset scales with element size (4 bytes here vs. 8 above)
    // even though both display as "#1" in assembly
    match ArmDecoder::decode(0xF2F2_84EC) {
        ArmInstruction::VectorExtract(instr) => {
            assert!(instr.is_quad);
            assert_eq!(instr.vd, 12);
            assert_eq!(instr.vn, 9);
            assert_eq!(instr.vm, 14);
            assert_eq!(instr.byte_offset, 4); // ".32 #1" -> 1 element * 4 bytes
        }
        other => panic!("Expected vectorExtract, got {other:?}"),
    }
}

#[test]
fn test_decodes_vshl_i32_immediate_from_real_kernel() {
    // vshl.i32 q12, q8, #1, from the real kernel, in the same NEON
    // round function
    match ArmDecoder::decode(0xF2E1_8570) {
        ArmInstruction::VectorShiftImmediate(instr) => {
            assert_eq!(instr.direction, VectorShiftDirection::Left);
            assert!(!instr.unsigned);
            assert_eq!(instr.element_bits, 32);
            assert_eq!(instr.shift_amount, 1);
            assert!(instr.is_quad);
            assert_eq!(instr.vd, 12);
            assert_eq!(instr.vm, 8);
        }
        other => panic!("Expected vectorShiftImmediate, got {other:?}"),
    }
}

#[test]
fn test_decodes_vshr_u32_immediate_from_real_kernel() {
    // vshr.u32 q8, q8, #0x1f, from the real kernel, sharing the same
    // imm6 size-decoding logic as the VSHL test above (imm6=33 in
    // both cases, but the shift-amount formula differs by direction)
    match ArmDecoder::decode(0xF3E1_0070) {
        ArmInstruction::VectorShiftImmediate(instr) => {
            assert_eq!(instr.direction, VectorShiftDirection::Right);
            assert!(instr.unsigned);
            assert_eq!(instr.element_bits, 32);
            assert_eq!(instr.shift_amount, 31);
            assert!(instr.is_quad);
            assert_eq!(instr.vd, 8);
            assert_eq!(instr.vm, 8);
        }
        other => panic!("Expected vectorShiftImmediate, got {other:?}"),
    }
}

#[test]
fn test_decodes_isb_from_real_kernel() {
    // isb sy, from the real kernel at 0x8008609c
    match ArmDecoder::decode(0xF57F_F06F) {
        ArmInstruction::MemoryBarrier => {}
        other => panic!("Expected memoryBarrier, got {other:?}"),
    }
}

#[test]
fn test_decodes_pld_from_real_kernel() {
    // pld [r1, #32], from the real kernel at 0x80089798, reached
    // via a genuine Thumb-to-ARM `blx` this CPU can now follow
    match ArmDecoder::decode(0xF5D1_F020) {
        ArmInstruction::MemoryBarrier => {}
        other => panic!("Expected memoryBarrier, got {other:?}"),
    }
}

#[test]
fn test_decodes_mcr_from_real_kernel() {
    // mcr p15, #0, r11, c7, c5, #0 (instruction-cache invalidate),
    // from the real kernel at 0x80086098
    match ArmDecoder::decode(0xEE07_BF15) {
        ArmInstruction::CoprocessorRegisterTransfer(instr) => {
            assert!(!instr.is_load); // MCR: ARM register -> coprocessor
            assert_eq!(instr.coprocessor, 15);
            assert_eq!(instr.opc1, 0);
            assert_eq!(instr.rt, 11);
            assert_eq!(instr.crn, 7);
            assert_eq!(instr.crm, 5);
            assert_eq!(instr.opc2, 0);
        }
        other => panic!("Expected coprocessorRegisterTransfer, got {other:?}"),
    }
}

#[test]
fn test_decodes_mrs_from_real_kernel() {
    // mrs r11, apsr, from the real kernel at 0x8008637c, the
    // instruction that halted execution before MRS/MSR were decoded
    match ArmDecoder::decode(0xE10F_B000) {
        ArmInstruction::MoveFromStatusRegister(instr) => {
            assert_eq!(instr.rd, 11);
        }
        other => panic!("Expected moveFromStatusRegister, got {other:?}"),
    }
}

#[test]
fn test_decodes_msr_from_real_kernel() {
    // msr CPSR_x, r11, from the real kernel, the instruction right
    // after the mrs above
    match ArmDecoder::decode(0xE122_F00B) {
        ArmInstruction::MoveToStatusRegister(instr) => {
            assert_eq!(instr.field_mask, 0b0010); // 'x' (extension) field only
            match instr.source {
                MsrSource::Register(rm) => assert_eq!(rm, 11),
                other => panic!("Expected register source, got {other:?}"),
            }
        }
        other => panic!("Expected moveToStatusRegister, got {other:?}"),
    }
}

#[test]
fn test_decodes_bx_from_real_kernel() {
    // bx lr, from the real kernel at 0x80086424, a plain function
    // return that used to misdecode as an attempted (and rejected)
    // MSR before BX got its own explicit check
    match ArmDecoder::decode(0xE12F_FF1E) {
        ArmInstruction::BranchExchange(instr) => {
            assert_eq!(instr.rm, Registers::LR_INDEX);
            assert!(!instr.link);
        }
        other => panic!("Expected branchExchange, got {other:?}"),
    }
}

#[test]
fn test_decodes_blx_register_from_real_kernel() {
    // blx r0, from the real kernel at 0x8027c358
    match ArmDecoder::decode(0xE12F_FF30) {
        ArmInstruction::BranchExchange(instr) => {
            assert_eq!(instr.rm, 0);
            assert!(instr.link);
        }
        other => panic!("Expected branchExchange, got {other:?}"),
    }
}

#[test]
fn test_decodes_push_from_real_kernel() {
    // push {r4, r5, r6, r7, lr}, from the real kernel at 0x802b9768,
    // a standard function prologue (STMDB sp!, {r4-r7,lr})
    match ArmDecoder::decode(0xE92D_40F0) {
        ArmInstruction::BlockDataTransfer(instr) => {
            assert!(!instr.is_load);
            assert!(instr.pre_indexed);
            assert!(!instr.add_offset);
            assert!(instr.writeback);
            assert_eq!(instr.rn, Registers::SP_INDEX);
            assert_eq!(instr.register_list, 0x40F0);
        }
        other => panic!("Expected blockDataTransfer, got {other:?}"),
    }
}

#[test]
fn test_decodes_pop_with_pc_from_real_kernel() {
    // pop {r4, r5, r6, r7, pc}, a real function epilogue (LDMIA
    // sp!, {r4-r7,pc}), confirmed via llvm-objdump against the
    // actual kernel binary (address varies by build; word verified
    // directly)
    match ArmDecoder::decode(0xE8BD_80F0) {
        ArmInstruction::BlockDataTransfer(instr) => {
            assert!(instr.is_load);
            assert!(!instr.pre_indexed);
            assert!(instr.add_offset);
            assert!(instr.writeback);
            assert_eq!(instr.rn, Registers::SP_INDEX);
            assert_eq!(instr.register_list, 0x80F0);
        }
        other => panic!("Expected blockDataTransfer, got {other:?}"),
    }
}

#[test]
fn test_block_data_transfer_s_bit_selects_user_registers() {
    // stm sp, {r0-lr}^, XNU's save of a user thread's registers on
    // exception entry (0x80084274 in the real kernel)
    match ArmDecoder::decode(0xE8CD_7FFF) {
        ArmInstruction::BlockDataTransfer(instr) => {
            assert!(instr.user_registers);
            assert!(!instr.is_load);
            assert_eq!(instr.register_list, 0x7FFF);
        }
        other => panic!("Expected blockDataTransfer, got {other:?}"),
    }
}

#[test]
fn test_decodes_svc_srs_and_rfe() {
    match ArmDecoder::decode(0xEF00_0080) {
        ArmInstruction::SupervisorCall(svc) => {
            assert_eq!(svc.immediate, 0x80);
        }
        other => panic!("Expected svc, got {other:?}"),
    }
    match ArmDecoder::decode(0xF8CD_0513) {
        ArmInstruction::StoreReturnState(srs) => {
            assert_eq!(
                srs,
                StoreReturnStateInstruction {
                    increment: true,
                    before: false,
                    writeback: false,
                    mode: 0x13
                }
            );
        }
        other => panic!("Expected srs, got {other:?}"),
    }
    match ArmDecoder::decode(0xF8BD_0A00) {
        ArmInstruction::ReturnFromException(rfe) => {
            assert_eq!(
                rfe,
                ReturnFromExceptionInstruction {
                    increment: true,
                    before: false,
                    writeback: true,
                    rn: 13
                }
            );
        }
        other => panic!("Expected rfe, got {other:?}"),
    }
}

#[test]
fn test_decodes_strh_from_real_kernel() {
    // strh r1, [r0, #2], the real word that halted execution of the
    // actual iPod4,1 6.1.6 kernel at 0x8007d3e4 before this family
    // was decoded
    match ArmDecoder::decode(0xE1C0_10B2) {
        ArmInstruction::HalfwordDataTransfer(instr) => {
            assert!(!instr.is_load);
            assert_eq!(instr.kind, HalfwordTransferKind::UnsignedHalfword);
            assert!(instr.pre_indexed);
            assert!(instr.add_offset);
            assert!(!instr.writeback);
            assert_eq!(instr.rn, 0);
            assert_eq!(instr.rd, 1);
            assert_eq!(instr.offset, HalfwordTransferOffset::Immediate(2));
        }
        other => panic!("Expected halfwordDataTransfer, got {other:?}"),
    }
}

#[test]
fn test_decodes_ldrh_immediate() {
    match ArmDecoder::decode(0xE1D2_30B4) {
        ArmInstruction::HalfwordDataTransfer(instr) => {
            assert!(instr.is_load);
            assert_eq!(instr.kind, HalfwordTransferKind::UnsignedHalfword);
            assert_eq!(instr.offset, HalfwordTransferOffset::Immediate(4));
        }
        other => panic!("Expected halfwordDataTransfer, got {other:?}"),
    }
}

#[test]
fn test_decodes_ldrsb_register_offset() {
    match ArmDecoder::decode(0xE192_30D5) {
        ArmInstruction::HalfwordDataTransfer(instr) => {
            assert!(instr.is_load);
            assert_eq!(instr.kind, HalfwordTransferKind::SignedByte);
            assert_eq!(instr.offset, HalfwordTransferOffset::Register(5));
        }
        other => panic!("Expected halfwordDataTransfer, got {other:?}"),
    }
}

#[test]
fn test_decodes_ldrsh_negative_immediate() {
    match ArmDecoder::decode(0xE152_30F2) {
        ArmInstruction::HalfwordDataTransfer(instr) => {
            assert!(instr.is_load);
            assert_eq!(instr.kind, HalfwordTransferKind::SignedHalfword);
            assert!(!instr.add_offset);
            assert_eq!(instr.offset, HalfwordTransferOffset::Immediate(2));
        }
        other => panic!("Expected halfwordDataTransfer, got {other:?}"),
    }
}

#[test]
fn test_register_offset_halfword_with_nonzero_high_nibble_is_unsupported() {
    // the register-offset "extra load/store" form (I==0) requires
    // bits[11:8]==0 (those bits only carry meaning for the
    // immediate form's high nibble), a real STRH shape but with
    // that nibble nonzero is a reserved encoding, not silently
    // treated as an ordinary register-offset store
    let word: u32 = 0xE180_11B2; // same shape as a real register-offset strh, but bits[11:8]=1
    match ArmDecoder::decode(word) {
        ArmInstruction::Unsupported { .. } => {}
        other => panic!(
            "Expected .unsupported for a register-offset extra-load-store with a nonzero high nibble, got {other:?}"
        ),
    }
}

#[test]
fn test_decodes_blx_immediate_from_real_kernel() {
    // blx 0x802b8268, from the real kernel at 0x802b985c. The
    // target disassembles as garbage under ARM decoding, confirming
    // it's genuine Thumb code (see ARMv7CPUTests for the execute-
    // level halt this produces)
    match ArmDecoder::decode(0xFAFF_FA81) {
        ArmInstruction::BranchLinkExchangeImmediate(instr) => {
            // Target = (instruction address + 8) + signedOffset = 0x802b985c + 8 - 0x15fc = 0x802b8268
            assert_eq!(instr.signed_offset, -0x15FC);
        }
        other => panic!("Expected branchLinkExchangeImmediate, got {other:?}"),
    }
}

#[test]
fn test_decodes_mrs_spsr_from_real_kernel() {
    // mrs sp, spsr, from the real kernel's Data Abort handler
    // prologue at 0x80084740, the instruction that halted execution
    // before SPSR access (R==1) was decoded
    match ArmDecoder::decode(0xE14F_D000) {
        ArmInstruction::MoveFromStatusRegister(instr) => {
            assert!(instr.is_spsr);
            assert_eq!(instr.rd, Registers::SP_INDEX);
        }
        other => panic!("Expected moveFromStatusRegister, got {other:?}"),
    }
}

#[test]
fn test_msr_with_spsr_bit_set_decodes_as_spsr_access() {
    // same shape as the real msr above but with bit22 (R) set,
    // selecting SPSR
    let word: u32 = 0xE122_F00B | (1 << 22);
    match ArmDecoder::decode(word) {
        ArmInstruction::MoveToStatusRegister(instr) => {
            assert!(instr.is_spsr);
        }
        other => panic!("Expected moveToStatusRegister, got {other:?}"),
    }
}

/// every (op, cmode) family of the NEON one-register-and-modified-
/// immediate group, each encoding confirmed with Capstone
#[test]
fn test_neon_modified_immediate_covers_every_cmode_family() {
    let cases: [(u32, NeonModifiedImmediateOperation, usize, bool, u64); 7] = [
        (
            0xF387_0E1F,
            NeonModifiedImmediateOperation::Move,
            0,
            false,
            0xFFFF_FFFF_FFFF_FFFF,
        ), // vmov.i8 d0, #0xff
        (
            0xF280_2070,
            NeonModifiedImmediateOperation::MoveNot,
            2,
            true,
            0,
        ), // vmvn.i32 q1, #0 (value before inversion)
        (
            0xF280_1B11,
            NeonModifiedImmediateOperation::Orr,
            1,
            false,
            0x0100_0100_0100_0100,
        ), // vorr.i16 d1, #0x100
        (
            0xF387_373F,
            NeonModifiedImmediateOperation::Bic,
            3,
            false,
            0xFF00_0000_FF00_0000,
        ), // vbic.i32 d3, #0xff000000
        (
            0xF382_4E3A,
            NeonModifiedImmediateOperation::Move,
            4,
            false,
            0xFF00_FF00_FF00_FF00,
        ), // vmov.i64 d4, #0xff00ff00ff00ff00
        (
            0xF287_5F10,
            NeonModifiedImmediateOperation::Move,
            5,
            false,
            0x3F80_0000_3F80_0000,
        ), // vmov.f32 d5, #1.0
        (
            0xF281_6C12,
            NeonModifiedImmediateOperation::Move,
            6,
            false,
            0x0000_12FF_0000_12FF,
        ), // vmov.i32 d6, #0x12ff
    ];
    for c in cases {
        match ArmDecoder::decode(c.0) {
            ArmInstruction::NeonModifiedImmediate(instr) => {
                assert_eq!(
                    instr.operation,
                    c.1,
                    "0x{:08x}",
                    c.0
                );
                assert_eq!(instr.vd, c.2, "0x{:08x}", c.0);
                assert_eq!(instr.is_quad, c.3, "0x{:08x}", c.0);
                assert_eq!(instr.imm64, c.4, "0x{:08x}", c.0);
            }
            other => panic!(
                "0x{:08x}: expected neonModifiedImmediate, got {other:?}",
                c.0
            ),
        }
    }
}

/// the hints live in `MSR` (immediate)'s encoding with an empty field
/// mask; `0xE320F003` is the real `wfi` in the kernel's
/// `cpu_idle_wfi` (`0x80088C4C`). A non-empty mask is still an `MSR`
#[test]
fn test_decodes_hints_apart_from_msr_immediate() {
    let cases: [(u32, ArmCondition, ProcessorHint); 6] = [
        (0xE320_F000, ArmCondition::Always, ProcessorHint::Nop),
        (0xE320_F001, ArmCondition::Always, ProcessorHint::Yield),
        (
            0xE320_F002,
            ArmCondition::Always,
            ProcessorHint::WaitForEvent,
        ),
        (
            0xE320_F003,
            ArmCondition::Always,
            ProcessorHint::WaitForInterrupt,
        ),
        (0xE320_F004, ArmCondition::Always, ProcessorHint::SendEvent),
        (
            0x1320_F003,
            ArmCondition::NotEqual,
            ProcessorHint::WaitForInterrupt,
        ),
    ];
    for c in cases {
        match ArmDecoder::decode(c.0) {
            ArmInstruction::Hint(instr) => {
                assert_eq!(
                    instr,
                    HintInstruction {
                        condition: c.1,
                        hint: c.2
                    },
                    "0x{:08x}",
                    c.0
                );
            }
            other => panic!("Expected hint for 0x{:08x}, got {other:?}", c.0),
        }
    }
    // msr CPSR_c, #0x13
    match ArmDecoder::decode(0xE321_F013) {
        ArmInstruction::MoveToStatusRegister(msr) => {
            assert_eq!(msr.field_mask, 1);
        }
        other => panic!("Expected moveToStatusRegister, got {other:?}"),
    }
    // DBG #0 (hint 0xF0) isn't one this CPU implements
    match ArmDecoder::decode(0xE320_F0F0) {
        ArmInstruction::Unsupported { .. } => {}
        other => panic!("Expected unsupported, got {other:?}"),
    }
}
