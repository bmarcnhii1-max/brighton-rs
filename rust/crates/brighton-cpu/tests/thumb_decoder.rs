use brighton_cpu::armv7::*;

macro_rules! decode_as {
    ($hw0:expr, $hw1:expr, $variant:ident) => {
        match ThumbDecoder::decode($hw0, $hw1) {
            ThumbInstruction::$variant(instr) => instr,
            other => panic!(
                "expected {}, got {:?}",
                stringify!($variant),
                other
            ),
        }
    };
}

#[test]
fn test_decodes_push_from_real_kernel() {
    // push {r4, r5, r6, r7, lr}, from the real kernel at 0x802b8268
    let instr = decode_as!(0xb5f0, 0, PushPop);
    assert!(!instr.is_load);
    assert_eq!(instr.register_list, 0x40F0); // r4-r7 + LR (bit 14)
}

#[test]
fn test_decodes_movs_immediate_from_real_kernel() {
    // movs r6, #0, from the real kernel at 0x802b826e
    let instr = decode_as!(0x2600, 0, Immediate);
    assert_eq!(instr.op, ThumbImmediateOp::Mov);
    assert_eq!(instr.rdn, 6);
    assert_eq!(instr.imm8, 0);
}

#[test]
fn test_decodes_hi_register_add_from_real_kernel() {
    // add r4, pc, from the real kernel at 0x802b8278
    let instr = decode_as!(0x447c, 0, HiRegister);
    assert_eq!(instr.op, ThumbHiRegisterOp::Add);
    assert_eq!(instr.rdn, 4);
    assert_eq!(instr.rm, Registers::PC_INDEX);
}

#[test]
fn test_decodes_add_sp_immediate_from_real_kernel() {
    // add r7, sp, #0xc, from the real kernel at 0x802b828c
    let instr = decode_as!(0xaf03, 0, Address);
    assert!(instr.uses_sp);
    assert_eq!(instr.rd, 7);
    assert_eq!(instr.imm8, 3); // ×4 applied at execute time
}

#[test]
fn test_decodes_muls_from_real_kernel() {
    // muls r1, r0, r1, from the real kernel at 0x802b8436
    let instr = decode_as!(0x4341, 0, Alu);
    assert_eq!(instr.op, ThumbDataProcessingOp::Mul);
    assert_eq!(instr.rdn, 1);
    assert_eq!(instr.rm, 0);
}

#[test]
fn test_decodes_sub_sp_immediate_from_real_kernel() {
    // sub sp, #0x44, from the real kernel at 0x802b8494
    let instr = decode_as!(0xb091, 0, AdjustStack);
    assert!(instr.subtract);
    assert_eq!(instr.imm7, 0x11); // ×4 applied at execute time
}

#[test]
fn test_decodes_cbz_from_real_kernel() {
    // cbz r0, #0x802b84cc, from the real kernel at 0x802b84bc
    let instr = decode_as!(0xb130, 0, CompareBranch);
    assert!(!instr.branch_if_non_zero);
    assert_eq!(instr.rn, 0);
    // real instruction address 0x802b84bc + 4 + 12 == 0x802b84cc
    assert_eq!(instr.offset, 12);
}

#[test]
fn test_decodes_it_from_real_kernel() {
    // itt ne, from the real kernel at 0x802b8514
    let instr = decode_as!(0xbf1c, 0, It);
    assert_eq!(instr.first_condition, 1); // NE
    assert_eq!(instr.mask, 0xC);
}

#[test]
fn test_decodes_movw_from_real_kernel() {
    // movw r4, #0x9e64, from the real kernel at 0x802b826a
    let instr = decode_as!(0xf649, 0x6464, MovWide);
    assert!(!instr.is_top);
    assert_eq!(instr.rd, 4);
    assert_eq!(instr.imm16, 0x9E64);
}

#[test]
fn test_decodes_movt_from_real_kernel() {
    // movt r4, #4, from the real kernel at 0x802b8270
    let instr = decode_as!(0xf2c0, 0x0404, MovWide);
    assert!(instr.is_top);
    assert_eq!(instr.rd, 4);
    assert_eq!(instr.imm16, 4);
}

#[test]
fn test_decodes_ubfx_from_real_kernel() {
    // ubfx r0, r0, #1, #1, from the real kernel at 0x802b797c
    let instr = decode_as!(0xf3c0, 0x0040, BitFieldExtract);
    assert!(!instr.signed);
    assert_eq!(instr.rd, 0);
    assert_eq!(instr.rn, 0);
    assert_eq!(instr.lsb, 1);
    assert_eq!(instr.width, 1);
}

#[test]
fn test_decodes_sbfx_from_real_kernel() {
    // sbfx r5, r5, #0, #1, from the real kernel, the instruction
    // that halted execution before this op value was decoded at all
    let instr = decode_as!(0xf345, 0x0500, BitFieldExtract);
    assert!(instr.signed);
    assert_eq!(instr.rd, 5);
    assert_eq!(instr.rn, 5);
    assert_eq!(instr.lsb, 0);
    assert_eq!(instr.width, 1);
}

#[test]
fn test_decodes_ldr_pc_relative_from_real_kernel() {
    // ldr r0, [pc, #0x24], from the real kernel, the instruction
    // that halted execution before format 6 was decoded at all
    let instr = decode_as!(0x4809, 0, LoadPCRelative);
    assert_eq!(instr.rt, 0);
    assert_eq!(instr.offset, 0x24);
}

#[test]
fn test_decodes_addw_from_real_kernel() {
    // addw r0, r4, #0x4d4, from the real kernel at 0x80021b34
    let instr = decode_as!(0xf204, 0x40d4, AddWide);
    assert_eq!(instr.rd, 0);
    assert_eq!(instr.rn, 4);
    assert_eq!(instr.imm12, 0x4D4);
}

#[test]
fn test_decodes_bfc_from_real_kernel() {
    // bfc r0, #0, #0xc, from the real kernel at 0x8007eefa
    let instr = decode_as!(0xf36f, 0x000b, BitFieldInsert);
    assert_eq!(instr.rd, 0);
    assert_eq!(instr.source_register, None);
    assert_eq!(instr.lsb, 0);
    assert_eq!(instr.width, 12);
}

#[test]
fn test_decodes_adr_from_real_kernel() {
    // addw r2, pc, #0x16, from the real kernel at 0x800200f8.
    // ADDW with Rn==1111 is architecturally ADR
    let instr = decode_as!(0xf20f, 0x0216, Adr);
    assert_eq!(instr.rd, 2);
    assert_eq!(instr.imm12, 0x16);
}

#[test]
fn test_decodes_uxtb_wide_from_real_kernel() {
    // uxtb.w r1, r10, from the real kernel at 0x8007b056
    let instr = decode_as!(0xfa5f, 0xf18a, ExtendWide);
    assert_eq!(instr.kind, ThumbExtendKind::UnsignedByte);
    assert_eq!(instr.rd, 1);
    assert_eq!(instr.rm, 10);
    assert_eq!(instr.rotate, 0);
}

#[test]
fn test_decodes_uxtb16_from_real_kernel() {
    // uxtb16 r3, r3, from the real kernel at 0x806f7408. Traced back
    // from a real early-boot kernel halt
    let instr = decode_as!(0xfa3f, 0xf383, ExtendWide);
    assert_eq!(instr.kind, ThumbExtendKind::UnsignedByte16);
    assert_eq!(instr.rd, 3);
    assert_eq!(instr.rm, 3);
    assert_eq!(instr.rotate, 0);
}

#[test]
fn test_decodes_uxth_wide_from_real_kernel() {
    // uxth.w r8, fp, from the real kernel at 0x802227f8
    let instr = decode_as!(0xfa1f, 0xf88b, ExtendWide);
    assert_eq!(instr.kind, ThumbExtendKind::UnsignedHalfword);
    assert_eq!(instr.rd, 8);
    assert_eq!(instr.rm, 11);
    assert_eq!(instr.rotate, 0);
}

#[test]
fn test_decodes_dsb_from_real_kernel() {
    // dsb sy, from the real kernel at 0x8007b106
    match ThumbDecoder::decode(0xf3bf, 0x8f4f) {
        ThumbInstruction::MemoryBarrier => {}
        other => panic!("expected MemoryBarrier, got {:?}", other),
    }
}

#[test]
fn test_decodes_lsl_register_wide_from_real_kernel() {
    // lsl.w r2, r5, r2, from the real kernel at 0x802b94ec
    let instr = decode_as!(0xfa05, 0xf202, ShiftRegister);
    assert_eq!(instr.shift_type, ShiftType::Lsl);
    assert_eq!(instr.rd, 2);
    assert_eq!(instr.rn, 5);
    assert_eq!(instr.rm, 2);
}

#[test]
fn test_decodes_the_s_bit_of_register_shifts_wide() {
    let flagged = decode_as!(0xfa15, 0xf202, ShiftRegister);
    let plain = decode_as!(0xfa05, 0xf202, ShiftRegister);
    let asrs = decode_as!(0xfa52, 0xf101, ShiftRegister);
    assert!(flagged.sets_flags);
    assert!(!plain.sets_flags);
    assert_eq!(asrs.shift_type, ShiftType::Asr);
    assert!(asrs.sets_flags);
}

#[test]
fn test_decodes_ror_register_wide_from_real_kernel() {
    // ror.w r1, r2, r1, from the real kernel at 0x8022f934. Traced
    // back from a real early-boot kernel halt; disambiguates
    // `ShiftType`'s real field position (`hw0` bits[7:5]) from
    // `lsl.w`'s test above, whose bits are all-zero either way
    let instr = decode_as!(0xfa62, 0xf101, ShiftRegister);
    assert_eq!(instr.shift_type, ShiftType::Ror);
    assert_eq!(instr.rd, 1);
    assert_eq!(instr.rn, 2);
    assert_eq!(instr.rm, 1);
}

#[test]
fn test_decodes_ldmia_from_real_kernel() {
    // ldm r6, {r2, r3, r6}, from the real kernel at 0x80067e56.
    // Rn (r6) is itself in the register list, so no writeback
    let instr = decode_as!(0xce4c, 0, BlockDataTransfer);
    assert!(instr.is_load);
    assert!(instr.is_increment);
    assert!(!instr.writeback);
    assert_eq!(instr.rn, 6);
    assert_eq!(instr.register_list, 0b0100_1100); // r2, r3, r6
}

#[test]
fn test_decodes_ldmia_with_writeback_when_base_not_in_list() {
    // ldm r0!, {r2, r3}, synthetic (same shape as the real
    // ldm r6, {r2,r3,r6} word, but with r0 as base, not in the
    // list): writeback applies since Rn isn't overwritten by the load
    let instr = decode_as!(0xc80c, 0, BlockDataTransfer);
    assert!(instr.writeback);
    assert_eq!(instr.rn, 0);
    assert_eq!(instr.register_list, 0b0000_1100); // r2, r3
}

#[test]
fn test_decodes_clz_wide_from_real_kernel() {
    // clz r1, r5, from the real kernel at 0x80287cf2
    let instr = decode_as!(0xfab5, 0xf185, Clz);
    assert_eq!(instr.rd, 1);
    assert_eq!(instr.rm, 5);
}

#[test]
fn test_decodes_bic_immediate_from_real_kernel() {
    // bic r1, r1, #1, from the real kernel at 0x802b8578
    let instr = decode_as!(0xf021, 0x0101, DataProcessingImmediate);
    assert_eq!(instr.op, ThumbModifiedImmediateOp::Bic);
    assert_eq!(instr.rn, 1);
    assert_eq!(instr.rd, 1);
    assert_eq!(instr.imm32, 1);
    assert!(!instr.set_flags);
}

#[test]
fn test_decodes_mvn_immediate_from_real_kernel() {
    // mvn r5, #0xf0000000, from the real kernel at 0x8007ed2e.
    // ORN with Rn==1111 (the MVN alias)
    let instr = decode_as!(0xf06f, 0x4570, DataProcessingImmediate);
    assert_eq!(instr.op, ThumbModifiedImmediateOp::Orn);
    assert_eq!(instr.rn, 15);
    assert_eq!(instr.rd, 5);
    assert_eq!(instr.imm32, 0xF000_0000);
    assert!(!instr.set_flags);
}

#[test]
fn test_decodes_orr_immediate_from_real_kernel() {
    // orr r3, r3, #1, from the real kernel at 0x802b8584
    let instr = decode_as!(0xf043, 0x0301, DataProcessingImmediate);
    assert_eq!(instr.op, ThumbModifiedImmediateOp::Orr);
    assert_eq!(instr.rn, 3);
    assert_eq!(instr.imm32, 1);
}

#[test]
fn test_decodes_mov_w_immediate_from_real_kernel() {
    // mov.w r1, #-1, from the real kernel at 0x802b827c
    let instr = decode_as!(0xf04f, 0x31ff, DataProcessingImmediate);
    assert_eq!(instr.op, ThumbModifiedImmediateOp::Orr);
    assert_eq!(instr.rn, Registers::PC_INDEX); // Rn == 1111 selects the MOV alias.
    assert_eq!(instr.rd, 1);
    assert_eq!(instr.imm32, 0xFFFF_FFFF);
}

#[test]
fn test_decodes_cmp_w_immediate_from_real_kernel() {
    // cmp.w r0, #0x1f40, from the real kernel at 0x802b85da
    let instr = decode_as!(0xf5b0, 0x5ffa, DataProcessingImmediate);
    assert_eq!(instr.op, ThumbModifiedImmediateOp::Sub);
    assert_eq!(instr.rn, 0);
    assert_eq!(instr.rd, Registers::PC_INDEX); // Rd == 1111, S == 1 selects the CMP alias.
    assert!(instr.set_flags);
    assert_eq!(instr.imm32, 0x1F40);
}

#[test]
fn test_decodes_add_w_immediate_from_real_kernel() {
    // add.w r0, r4, #0x120, from the real kernel at 0x802b8328
    let instr = decode_as!(0xf504, 0x7090, DataProcessingImmediate);
    assert_eq!(instr.op, ThumbModifiedImmediateOp::Add);
    assert_eq!(instr.rn, 4);
    assert_eq!(instr.rd, 0);
    assert_eq!(instr.imm32, 0x120);
}

#[test]
fn test_decodes_bl_from_real_kernel() {
    // bl #0x80030938, from the real kernel at 0x802b832c
    let instr = decode_as!(0xf578, 0xfb04, BranchLink);
    assert!(!instr.switches_to_arm);
    assert_eq!(
        0x802B_832Cu32
            .wrapping_add(4)
            .wrapping_add(instr.signed_offset as u32),
        0x8003_0938
    );
}

#[test]
fn test_decodes_blx_immediate_from_real_kernel() {
    // blx #0x80089744, from the real kernel at 0x802b8406 (target
    // must additionally be Align(pc,4)'d at execute time, see
    // ARMv7CPU+Thumb.swift's executeThumbBranchLink)
    let instr = decode_as!(0xf5d1, 0xe99e, BranchLink);
    assert!(instr.switches_to_arm);
}

#[test]
fn test_decodes_b_w_unconditional_from_real_kernel() {
    // b.w #0x802bd23c, from the real kernel at 0x802b8410
    let instr = decode_as!(0xf004, 0xbf14, BranchWide);
    assert_eq!(
        0x802B_8410u32
            .wrapping_add(4)
            .wrapping_add(instr.signed_offset as u32),
        0x802B_D23C
    );
}

#[test]
fn test_decodes_ldm_w_from_real_kernel() {
    // pop.w {r4, r5, r6, r7, lr} == ldmia.w sp!, {r4,r5,r6,r7,lr},
    // from the real kernel at 0x802b840c
    let instr = decode_as!(0xe8bd, 0x40f0, BlockDataTransfer);
    assert!(instr.is_load);
    assert!(instr.is_increment);
    assert!(instr.writeback);
    assert_eq!(instr.rn, Registers::SP_INDEX);
    assert_eq!(instr.register_list, 0x40F0);
}

#[test]
fn test_decodes_str_w_immediate_from_real_kernel() {
    // str.w r2, [r4, #0x224], from the real kernel at 0x802b8288
    let instr = decode_as!(0xf8c4, 0x2224, LoadStoreWide);
    assert!(!instr.is_load);
    assert_eq!(instr.rn, 4);
    assert_eq!(instr.rt, 2);
    assert!(instr.pre_indexed);
    assert!(instr.add_offset);
    assert!(!instr.writeback);
    assert_eq!(instr.offset, 0x224);
}

#[test]
fn test_decodes_str_pre_indexed_writeback_from_real_kernel() {
    // str r8, [sp, #-4]!, from the real kernel at 0x802b8490
    let instr = decode_as!(0xf84d, 0x8d04, LoadStoreWide);
    assert!(!instr.is_load);
    assert_eq!(instr.rn, Registers::SP_INDEX);
    assert_eq!(instr.rt, 8);
    assert!(instr.pre_indexed);
    assert!(!instr.add_offset);
    assert!(instr.writeback);
    assert_eq!(instr.offset, 4);
}

#[test]
fn test_decodes_lsr_from_real_kernel() {
    // lsr r0, r0, #8, from the real kernel at 0x8027b9f2
    let instr = decode_as!(0x0A00, 0, ShiftImmediate);
    assert_eq!(instr.shift_type, ShiftType::Lsr);
    assert_eq!(instr.rd, 0);
    assert_eq!(instr.rm, 0);
    assert_eq!(instr.imm5, 8);
}

#[test]
fn test_decodes_ldrh_from_real_kernel() {
    // ldrh r0, [r4, #42], from the real kernel at 0x8027b9f8
    let instr = decode_as!(0x8D60, 0, LoadStoreImmediate);
    assert!(instr.is_load);
    assert_eq!(instr.size, ThumbLoadStoreSize::Halfword);
    assert_eq!(instr.rn, 4);
    assert_eq!(instr.rt, 0);
    assert_eq!(instr.offset, 42);
}

#[test]
fn test_decodes_stm_w_from_real_kernel() {
    // stm.w r1, {r0, r3}, from the real kernel at 0x8027a462
    let instr = decode_as!(0xe881, 0x0009, BlockDataTransfer);
    assert!(!instr.is_load);
    assert!(instr.is_increment);
    assert!(!instr.writeback);
    assert_eq!(instr.rn, 1);
    assert_eq!(instr.register_list, 0x0009); // r0, r3
}

#[test]
fn test_decodes_mrc_from_real_kernel() {
    // mrc p15, #0, r0, c13, c0, #4, from the real kernel at
    // 0x8008e11c, reusing ARM state's exact field layout
    let instr = decode_as!(0xee1d, 0x0f90, CoprocessorRegisterTransfer);
    assert!(instr.is_load);
    assert_eq!(instr.coprocessor, 15);
    assert_eq!(instr.opc1, 0);
    assert_eq!(instr.rt, 0);
    assert_eq!(instr.crn, 13);
    assert_eq!(instr.crm, 0);
    assert_eq!(instr.opc2, 4);
}

#[test]
fn test_decodes_beq_w_conditional_from_real_kernel() {
    // beq.w #0x80020924, from the real kernel at 0x8001ff66
    let instr = decode_as!(0xf000, 0x84dd, BranchWide);
    assert_eq!(instr.condition, ArmCondition::Equal);
    assert_eq!(
        0x8001_FF66u32
            .wrapping_add(4)
            .wrapping_add(instr.signed_offset as u32),
        0x8002_0924
    );
}

#[test]
fn test_decodes_push_w_db_direction_from_real_kernel() {
    // push.w {r8, sl, fp}, from the real kernel at 0x8027ad44,
    // the DB-direction form (16-bit PUSH can't reach r8-r11)
    let instr = decode_as!(0xe92d, 0x0d00, BlockDataTransfer);
    assert!(!instr.is_load);
    assert!(!instr.is_increment);
    assert!(instr.writeback);
    assert_eq!(instr.rn, Registers::SP_INDEX);
    assert_eq!(instr.register_list, 0x0D00); // r8, r10, r11
}

#[test]
fn test_decodes_strb_from_real_kernel() {
    // strb r0, [r6, #0x64], from the real kernel at 0x8027b9f2
    let instr = decode_as!(0xF886, 0x0064, LoadStoreWide);
    assert!(!instr.is_load);
    assert!(instr.is_byte);
    assert_eq!(instr.rn, 6);
    assert_eq!(instr.rt, 0);
    assert!(instr.pre_indexed);
    assert_eq!(instr.offset, 0x64);
}

#[test]
fn test_decodes_ldrh_wide_from_real_kernel() {
    // ldrh.w r1, [r8], from the real kernel at 0x8007ef7e
    let instr = decode_as!(0xf8b8, 0x1000, LoadStoreWide);
    assert!(instr.is_load);
    assert!(!instr.is_byte);
    assert!(instr.is_halfword);
    assert!(!instr.is_signed);
    assert_eq!(instr.rn, 8);
    assert_eq!(instr.rt, 1);
    assert!(instr.pre_indexed);
    assert_eq!(instr.offset, 0);
}

#[test]
fn test_decodes_uxtb_from_real_kernel() {
    // uxtb r0, r0, from the real kernel at 0x8027b9ec
    let instr = decode_as!(0xb2c0, 0, Extend);
    assert_eq!(instr.kind, ThumbExtendKind::UnsignedByte);
    assert_eq!(instr.rm, 0);
    assert_eq!(instr.rd, 0);
}

#[test]
fn test_decodes_ldr_post_indexed_writeback_from_real_kernel() {
    // ldr r8, [sp], #4, from the real kernel at 0x802b8716
    let instr = decode_as!(0xf85d, 0x8b04, LoadStoreWide);
    assert!(instr.is_load);
    assert!(!instr.pre_indexed);
    assert!(instr.add_offset);
    assert!(instr.writeback);
    assert_eq!(instr.offset, 4);
}

#[test]
fn test_decodes_ldr_w_register_offset_from_real_kernel() {
    // ldr.w r3, [r5, r0, lsl #3], from the real kernel at 0x8008e0c8
    let instr = decode_as!(0xf855, 0x3030, LoadStoreRegister);
    assert!(instr.is_load);
    assert!(!instr.is_byte);
    assert_eq!(instr.rn, 5);
    assert_eq!(instr.rt, 3);
    assert_eq!(instr.rm, 0);
    assert_eq!(instr.shift_amount, 3);
}

#[test]
fn test_decodes_vmov_i32_q_register_immediate_from_real_kernel() {
    // vmov.i32 q8, #0, from the real kernel at 0x802b7c4e, decoded
    // through its ARM form (see ThumbAdvancedSIMDInstruction)
    let simd = decode_as!(0xefc0, 0x0050, AdvancedSimd);
    match simd.instruction {
        ArmInstruction::NeonModifiedImmediate(instr) => {
            assert_eq!(simd.arm_form_word, 0xF2C0_0050);
            assert_eq!(instr.operation, NeonModifiedImmediateOperation::Move);
            assert_eq!(instr.vd, 16);
            assert!(instr.is_quad);
            assert_eq!(instr.imm64, 0);
        }
        other => panic!(
            "expected an Advanced SIMD modified-immediate instruction, got {:?}",
            other
        ),
    }
}

#[test]
fn test_decodes_vmov_i32_q_register_immediate_nonzero_from_real_kernel() {
    // same real word with hw1 bit0 flipped (0x0051): vmov.i32 q8, #1
    let simd = decode_as!(0xefc0, 0x0051, AdvancedSimd);
    match simd.instruction {
        ArmInstruction::NeonModifiedImmediate(instr) => {
            assert_eq!(instr.vd, 16);
            assert_eq!(instr.imm64, 0x0000_0001_0000_0001);
        }
        other => panic!(
            "expected an Advanced SIMD modified-immediate instruction, got {:?}",
            other
        ),
    }
}

#[test]
fn test_decodes_vstmia_double_register_list_from_real_kernel() {
    // vstmia r2, {d16, d17}, from the real kernel at 0x802b7c6e
    let simd = decode_as!(0xecc2, 0x0b04, AdvancedSimd);
    match simd.instruction {
        ArmInstruction::ExtensionRegisterLoadStore(instr) => {
            assert!(!instr.is_load);
            assert_eq!(
                instr.addressing,
                ExtensionAddressing::IncrementAfter { writeback: false }
            );
            assert_eq!(instr.rn, 2);
            assert_eq!(instr.first_register, 16);
            assert_eq!(instr.register_count, 2);
        }
        other => panic!(
            "expected extensionRegisterLoadStore, got {:?}",
            other
        ),
    }
}

#[test]
fn test_decodes_smmul_from_real_kernel() {
    // smmul r0, r0, r1, from the real kernel at 0x800311fc
    let instr = decode_as!(0xfb50, 0xf001, Smmul);
    assert_eq!(instr.rd, 0);
    assert_eq!(instr.rn, 0);
    assert_eq!(instr.rm, 1);
}

#[test]
fn test_decodes_pkhbt_from_real_kernel() {
    // pkhbt r0, r1, r0, from the real kernel at 0x8006a392
    let instr = decode_as!(0xeac1, 0x0000, PackHalfword);
    assert!(!instr.use_top_bottom);
    assert_eq!(instr.rn, 1);
    assert_eq!(instr.rd, 0);
    assert_eq!(instr.rm, 0);
    assert_eq!(instr.shift_amount, 0);
}

#[test]
fn test_decodes_rbit_from_real_kernel() {
    // rbit r0, r1, from the real kernel at 0x8007faa0
    let instr = decode_as!(0xfa91, 0xf0a1, Rbit);
    assert_eq!(instr.rd, 0);
    assert_eq!(instr.rm, 1);
}

#[test]
fn test_decodes_mls_from_real_kernel() {
    // mls r0, r1, r0, r3, from the real kernel at 0x80033b44
    let instr = decode_as!(0xfb01, 0x3010, Mls);
    assert_eq!(instr.rd, 0);
    assert_eq!(instr.rn, 1);
    assert_eq!(instr.rm, 0);
    assert_eq!(instr.ra, 3);
}

#[test]
fn test_decodes_rev_from_real_kernel() {
    // rev r0, r0, from the real kernel at 0x8000a8f8
    let instr = decode_as!(0xba00, 0, ReverseBytes);
    assert_eq!(instr.kind, ThumbReverseBytesKind::Word);
    assert_eq!(instr.rd, 0);
    assert_eq!(instr.rm, 0);
}

#[test]
fn test_decodes_strh_w_register_offset_from_real_kernel() {
    // strh.w r2, [r1, r3, lsl #2], from the real kernel at 0x80033a44
    let instr = decode_as!(0xf821, 0x2023, LoadStoreRegister);
    assert!(!instr.is_load);
    assert!(!instr.is_byte);
    assert!(instr.is_halfword);
    assert_eq!(instr.rn, 1);
    assert_eq!(instr.rt, 2);
    assert_eq!(instr.rm, 3);
    assert_eq!(instr.shift_amount, 2);
}

#[test]
fn test_decodes_sub_w_shifted_register_from_real_kernel() {
    // sub.w r1, r3, sb (r9), from the real kernel at 0x80018042
    let instr = decode_as!(0xeba3, 0x0109, DataProcessingShiftedRegister);
    assert_eq!(instr.op, ThumbModifiedImmediateOp::Sub);
    assert!(!instr.set_flags);
    assert_eq!(instr.rn, 3);
    assert_eq!(instr.rd, 1);
    assert_eq!(instr.rm, 9);
    assert_eq!(instr.shift_type, ShiftType::Lsl);
    assert_eq!(instr.shift_amount, 0);
}

#[test]
fn test_decodes_ldrsb_from_real_kernel() {
    // ldrsb r0, [r5, #1]!, from the real kernel at 0x8001ff9a
    let instr = decode_as!(0xf915, 0x0f01, LoadStoreWide);
    assert!(instr.is_load);
    assert!(instr.is_byte);
    assert!(instr.is_signed);
    assert_eq!(instr.rn, 5);
    assert_eq!(instr.rt, 0);
    assert!(instr.pre_indexed);
    assert!(instr.add_offset);
    assert!(instr.writeback);
    assert_eq!(instr.offset, 1);
}

#[test]
fn test_decodes_ldrsh_wide_from_real_kernel() {
    // ldrsh.w r2, [r6], from the real kernel at 0x80233400. Traced
    // back from a real early-boot kernel halt
    let instr = decode_as!(0xf9b6, 0x2000, LoadStoreWide);
    assert!(instr.is_load);
    assert!(!instr.is_byte);
    assert!(instr.is_halfword);
    assert!(instr.is_signed);
    assert_eq!(instr.rn, 6);
    assert_eq!(instr.rt, 2);
    assert!(instr.pre_indexed);
    assert!(instr.add_offset);
    assert!(!instr.writeback);
    assert_eq!(instr.offset, 0);
}

#[test]
fn test_decodes_ldrsb_w_register_offset_from_real_kernel() {
    // ldrsb.w r8, [r1, r0], from the real kernel at 0x80233422.
    // Traced back from a real early-boot kernel halt
    let instr = decode_as!(0xf911, 0x8000, LoadStoreRegister);
    assert!(instr.is_load);
    assert!(instr.is_byte);
    assert!(!instr.is_halfword);
    assert!(instr.is_signed);
    assert_eq!(instr.rn, 1);
    assert_eq!(instr.rt, 8);
    assert_eq!(instr.rm, 0);
    assert_eq!(instr.shift_amount, 0);
}

#[test]
fn test_decodes_subs_immediate3_from_real_kernel() {
    // subs r4, r7, #4, from the real kernel at 0x80287ed0
    let instr = decode_as!(0x1f3c, 0, AddSub);
    assert!(instr.is_sub);
    assert_eq!(instr.rd, 4);
    assert_eq!(instr.rn, 7);
    assert_eq!(instr.operand2, ThumbAddSubOperand2::Immediate(4));
}

#[test]
fn test_decodes_ldrb_register_offset_from_real_kernel() {
    // ldrb r0, [r1, r0], from the real kernel at 0x800207ce
    let instr = decode_as!(0x5c08, 0, LoadStoreRegisterOffset);
    assert_eq!(instr.op, ThumbLoadStoreRegisterOffsetOp::Ldrb);
    assert_eq!(instr.rd, 0);
    assert_eq!(instr.rn, 1);
    assert_eq!(instr.rm, 0);
}

#[test]
fn test_decodes_tbh_from_real_kernel() {
    // tbh [pc, r1, lsl #1], from the real kernel at 0x80020176
    let instr = decode_as!(0xe8df, 0xf011, TableBranch);
    assert_eq!(instr.rn, Registers::PC_INDEX);
    assert_eq!(instr.rm, 1);
    assert!(instr.is_halfword);
}

#[test]
fn test_decodes_umull_from_real_kernel() {
    // umull r5, r2, r0, r3, from the real kernel at 0x8008b8f8
    let instr = decode_as!(0xfba0, 0x5203, Umull);
    assert_eq!(instr.rd_lo, 5);
    assert_eq!(instr.rd_hi, 2);
    assert_eq!(instr.rn, 0);
    assert_eq!(instr.rm, 3);
}

#[test]
fn test_decodes_smull_from_real_kernel() {
    // smull r1, r0, r0, fp, from the real kernel, the instruction
    // that halted the trace right after the NEON SHA-1-style round
    // function this session's ARM-mode work unblocked
    let instr = decode_as!(0xfb80, 0x100b, Smull);
    assert_eq!(instr.rd_lo, 1);
    assert_eq!(instr.rd_hi, 0);
    assert_eq!(instr.rn, 0);
    assert_eq!(instr.rm, 11);
}

#[test]
fn test_decodes_mla_from_real_kernel() {
    // mla r4, r1, r3, r2, from the real kernel at 0x8008b8fc
    let instr = decode_as!(0xfb01, 0x2403, Mla);
    assert_eq!(instr.rd, 4);
    assert_eq!(instr.rn, 1);
    assert_eq!(instr.rm, 3);
    assert_eq!(instr.ra, 2);
}

#[test]
fn test_decodes_mul_wide_from_real_kernel() {
    // mul r1, r0, r2, from the real kernel at 0x802b783e
    let instr = decode_as!(0xfb00, 0xf102, Mul);
    assert_eq!(instr.rd, 1);
    assert_eq!(instr.rn, 0);
    assert_eq!(instr.rm, 2);
}

#[test]
fn test_decodes_strd_from_real_kernel() {
    // strd r0, r1, [r8], from the real kernel at 0x8008b92c
    let instr = decode_as!(0xe9c8, 0x0100, LoadStoreDual);
    assert!(!instr.is_load);
    assert_eq!(instr.rn, 8);
    assert_eq!(instr.rt, 0);
    assert_eq!(instr.rt2, 1);
    assert!(instr.pre_indexed);
    assert!(instr.add_offset);
    assert!(!instr.writeback);
    assert_eq!(instr.offset, 0);
}

#[test]
fn test_decodes_wide_hints() {
    match ThumbDecoder::decode(0xF3AF, 0x8003) {
        ThumbInstruction::Hint(ProcessorHint::WaitForInterrupt) => {}
        other => panic!("expected wfi.w, got {:?}", other),
    }
    match ThumbDecoder::decode(0xF3AF, 0x8000) {
        ThumbInstruction::Hint(ProcessorHint::Nop) => {}
        other => panic!("expected nop.w, got {:?}", other),
    }
}
