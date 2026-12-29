//! `ARMTranslator`, ported from `engine/cpu/dbt/ARMTranslator.swift`.

use std::collections::HashSet;

use crate::a64_assembler::{Shift, VectorOperation};
use crate::arm_decoder::ARMDecoder;
use crate::arm_instruction::*;
use crate::block_emitter::{Access, BlockEmitter, Carry, Relocation};
use crate::cp15::is_cache_maintenance as cp15_is_cache_maintenance;
use crate::media_translator;
use crate::shifter::{ARMCondition, ShifterOperand};
use crate::thumb_translator;
use crate::vector_translator;

pub const MAX_INSTRUCTIONS: usize = 96;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Outcome {
    Continued,
    Ended,
    Unsupported,
}

pub fn translate(
    e: &mut BlockEmitter,
    virtual_addr: u32,
    page: &[u8],
    stop_addresses: &HashSet<u32>,
) -> usize {
    if virtual_addr & 3 != 0 {
        return 0;
    }
    let base = virtual_addr & 0xFFFF_F000;
    let mut address = virtual_addr;
    while e.count < MAX_INSTRUCTIONS && address & 0xFFFF_F000 == base {
        if address != virtual_addr && stop_addresses.contains(&address) {
            break;
        }
        if let Some(&(index, exit)) = e.snippets.get(&address) {
            e.call_snippet(index, exit, address);
        }
        let offset = (address & 0xFFF) as usize;
        let word = u32::from_le_bytes([
            page[offset],
            page[offset + 1],
            page[offset + 2],
            page[offset + 3],
        ]);
        let instruction = ARMDecoder::decode(word);
        let mut outcome = emit(&instruction, address, e);
        if outcome == Outcome::Unsupported {
            e.interpret(address, address.wrapping_add(4));
            outcome = Outcome::Continued;
        }
        e.count += 1;
        if outcome == Outcome::Ended {
            return e.count;
        }
        address = address.wrapping_add(4);
    }
    if e.count == 0 {
        return 0;
    }
    e.fall_through(address, false);
    e.count
}

fn condition_of(instruction: &ARMInstruction) -> Option<ARMCondition> {
    Some(match instruction {
        ARMInstruction::DataProcessing(i) => i.condition,
        ARMInstruction::Branch(i) => i.condition,
        ARMInstruction::BranchExchange(i) => i.condition,
        ARMInstruction::BranchLinkExchangeImmediate(_) => ARMCondition::Always,
        ARMInstruction::LoadStore(i) => i.condition,
        ARMInstruction::BlockDataTransfer(i) => i.condition,
        ARMInstruction::HalfwordDataTransfer(i) => i.condition,
        ARMInstruction::LoadStoreDual(i) => i.condition,
        ARMInstruction::MovWide(i) => i.condition,
        ARMInstruction::Rev(i) => i.condition,
        ARMInstruction::Uqsub8(i) => i.condition,
        ARMInstruction::BitFieldInsert(i) => i.condition,
        ARMInstruction::BitFieldExtract(i) => i.condition,
        ARMInstruction::Multiply(i) => i.condition,
        ARMInstruction::Media(i) => i.condition,
        ARMInstruction::Clz(i) => i.condition,
        ARMInstruction::MemoryBarrier | ARMInstruction::ClearExclusive => ARMCondition::Always,
        ARMInstruction::LoadExclusive(i) => i.condition,
        ARMInstruction::StoreExclusive(i) => i.condition,
        ARMInstruction::LoadExclusiveDouble(i) => i.condition,
        ARMInstruction::StoreExclusiveDouble(i) => i.condition,
        ARMInstruction::CoprocessorRegisterTransfer(i) => i.condition,
        ARMInstruction::MoveFromStatusRegister(i) => i.condition,
        ARMInstruction::MoveToStatusRegister(i) => i.condition,
        ARMInstruction::Hint(i) => i.condition,
        ARMInstruction::ChangeProcessorState(_) => ARMCondition::Always,
        _ => return vector_translator::condition_of(instruction),
    })
}

pub fn uses_vector_unit(instruction: &ARMInstruction) -> bool {
    if let ARMInstruction::CoprocessorRegisterTransfer(i) = instruction {
        return (i.coprocessor == 10 || i.coprocessor == 11) && !is_fpexc_read(i);
    }
    vector_translator::is_supported(instruction)
}

pub fn is_supported_exclusive(instruction: &ARMInstruction) -> bool {
    match instruction {
        ARMInstruction::LoadExclusive(i) => i.rn != 15 && i.rt != 15,
        ARMInstruction::StoreExclusive(i) => i.rn != 15 && i.rt != 15 && i.rd != 15,
        ARMInstruction::LoadExclusiveDouble(i) => i.rn != 15 && i.rt != 15 && i.rt2 != 15,
        ARMInstruction::StoreExclusiveDouble(i) => {
            i.rn != 15 && i.rt != 15 && i.rt2 != 15 && i.rd != 15
        }
        ARMInstruction::ClearExclusive => true,
        _ => false,
    }
}

pub fn emit_exclusive(
    instruction: &ARMInstruction,
    pc: u32,
    next: u32,
    it_state: u8,
    e: &mut BlockEmitter,
) {
    match instruction {
        ARMInstruction::LoadExclusive(i) => {
            let slow = e.slow_path(pc, next, it_state);
            e.load_exclusive(i.rt, None, i.rn, i.offset, i.size, slow);
        }
        ARMInstruction::StoreExclusive(i) => {
            let slow = e.slow_path(pc, next, it_state);
            e.store_exclusive(i.rd, i.rt, None, i.rn, i.offset, i.size, slow);
        }
        ARMInstruction::LoadExclusiveDouble(i) => {
            let slow = e.slow_path(pc, next, it_state);
            e.load_exclusive(i.rt, Some(i.rt2), i.rn, 0, 8, slow);
        }
        ARMInstruction::StoreExclusiveDouble(i) => {
            let slow = e.slow_path(pc, next, it_state);
            e.store_exclusive(i.rd, i.rt, Some(i.rt2), i.rn, 0, 8, slow);
        }
        ARMInstruction::ClearExclusive => e.clear_exclusive(),
        _ => panic!("not an exclusive"),
    }
}

pub fn is_thread_id_read(i: &CoprocessorRegisterTransferInstruction) -> bool {
    i.is_load
        && i.coprocessor == 15
        && i.opc1 == 0
        && i.crn == 13
        && i.crm == 0
        && (2..=4).contains(&i.opc2)
        && i.rt != 15
}

pub fn is_fpexc_read(i: &CoprocessorRegisterTransferInstruction) -> bool {
    i.is_load && i.coprocessor == 10 && i.opc1 == 7 && i.crn == 8 && i.rt != 15
}

pub fn is_cp15_write(i: &CoprocessorRegisterTransferInstruction) -> bool {
    !i.is_load
        && i.coprocessor == 15
        && i.opc1 == 0
        && i.crm == 0
        && i.rt != 15
        && ((i.crn == 2 && (i.opc2 == 0 || i.opc2 == 2))
            || (i.crn == 13 && (1..=4).contains(&i.opc2)))
}

pub fn is_cache_maintenance(i: &CoprocessorRegisterTransferInstruction) -> bool {
    !i.is_load && cp15_is_cache_maintenance(i.coprocessor, i.opc1, i.crn, i.crm)
}

pub fn is_supported(instruction: &ARMInstruction) -> bool {
    match instruction {
        ARMInstruction::DataProcessing(i) => {
            !(i.set_flags && i.rd == 15 && !i.op.is_comparison())
        }
        ARMInstruction::Branch(_)
        | ARMInstruction::BranchExchange(_)
        | ARMInstruction::BranchLinkExchangeImmediate(_)
        | ARMInstruction::MemoryBarrier => true,
        ARMInstruction::LoadStore(i) => {
            !(i.rn == 15 && (!i.pre_indexed || i.writeback))
                && !(i.rn == i.rd && (!i.pre_indexed || i.writeback))
        }
        ARMInstruction::BlockDataTransfer(i) => {
            !i.user_registers && i.rn != 15 && i.register_list != 0
        }
        ARMInstruction::HalfwordDataTransfer(i) => {
            i.rd != 15 && !(i.rn == 15 && (!i.pre_indexed || i.writeback))
        }
        ARMInstruction::LoadStoreDual(i) => {
            i.rt < 14 && !(i.rn == 15 && (!i.pre_indexed || i.writeback))
        }
        ARMInstruction::MovWide(i) => i.rd != 15,
        ARMInstruction::Rev(i) => i.rd != 15,
        ARMInstruction::Uqsub8(i) => i.rd != 15 && i.rn != 15 && i.rm != 15,
        ARMInstruction::BitFieldInsert(i) => {
            i.rd != 15 && i.width >= 1 && i.lsb + i.width <= 32
        }
        ARMInstruction::BitFieldExtract(i) => {
            i.rd != 15 && i.width >= 1 && i.lsb + i.width <= 32
        }
        ARMInstruction::Multiply(i) => i.rd != 15 && i.ra != 15,
        ARMInstruction::Media(_) => media_translator::is_supported(instruction),
        ARMInstruction::Clz(i) => i.rd != 15,
        ARMInstruction::CoprocessorRegisterTransfer(i) => {
            is_thread_id_read(i)
                || is_cp15_write(i)
                || is_fpexc_read(i)
                || is_cache_maintenance(i)
                || vector_translator::is_supported_coproc(i)
        }
        ARMInstruction::MoveFromStatusRegister(i) => !i.is_spsr && i.rd != 15,
        ARMInstruction::MoveToStatusRegister(i) => !i.is_spsr,
        ARMInstruction::ChangeProcessorState(i) => !i.enable && !i.changes_mode,
        ARMInstruction::Hint(i) => i.hint != ProcessorHint::WaitForInterrupt,
        _ => is_supported_exclusive(instruction) || vector_translator::is_supported(instruction),
    }
}

fn emit(instruction: &ARMInstruction, pc: u32, e: &mut BlockEmitter) -> Outcome {
    if !is_supported(instruction) {
        return Outcome::Unsupported;
    }
    let condition = match condition_of(instruction) {
        Some(condition) => condition,
        None => return Outcome::Unsupported,
    };
    let next = pc.wrapping_add(4);
    let operand_pc = pc.wrapping_add(8);
    e.pc_read = next;
    if uses_vector_unit(instruction) {
        e.require_vector_unit(pc, 0);
    }
    let skip = e.skip_unless(condition);
    let mut outcome = Outcome::Continued;

    match instruction {
        ARMInstruction::DataProcessing(i) => {
            outcome = emit_data_processing(i, operand_pc, e);
        }
        ARMInstruction::Branch(i) => {
            let target = (operand_pc as i32).wrapping_add(i.signed_offset) as u32;
            if i.link {
                e.constant(0, next);
                e.store(14, 0);
            }
            if condition == ARMCondition::Always {
                e.jump(target, false);
                outcome = Outcome::Ended;
            } else if !i.link {
                let taken = e.jump_label(target, false);
                e.a.b(taken);
            } else {
                e.jump(target, false);
                outcome = Outcome::Ended;
            }
        }
        ARMInstruction::BranchExchange(i) => {
            e.read(2, i.rm, operand_pc);
            if i.link {
                e.constant(3, next);
                e.store(14, 3);
            }
            e.a.and_w_imm(0, 2, 0xFFFF_FFFE, 15);
            e.a.and_w_imm(1, 2, 1, 15);
            e.jump_dynamic();
            outcome = Outcome::Ended;
        }
        ARMInstruction::BranchLinkExchangeImmediate(i) => {
            e.constant(0, next);
            e.store(14, 0);
            let target = (operand_pc as i32).wrapping_add(i.signed_offset) as u32;
            e.jump(target, true);
            outcome = Outcome::Ended;
        }
        ARMInstruction::MemoryBarrier | ARMInstruction::Hint(_) => {}
        ARMInstruction::LoadExclusive(_)
        | ARMInstruction::StoreExclusive(_)
        | ARMInstruction::LoadExclusiveDouble(_)
        | ARMInstruction::StoreExclusiveDouble(_)
        | ARMInstruction::ClearExclusive => {
            emit_exclusive(instruction, pc, next, 0, e);
        }
        ARMInstruction::CoprocessorRegisterTransfer(i) => {
            e.coprocessor_transfer(i, pc, next, 0);
            if is_cp15_write(i) && (i.crn == 2 || i.opc2 == 1) {
                outcome = Outcome::Ended;
            }
        }
        ARMInstruction::MoveFromStatusRegister(i) => {
            e.read_cpsr(i.rd);
        }
        ARMInstruction::MoveToStatusRegister(i) => {
            e.write_cpsr(i, pc, next);
        }
        ARMInstruction::ChangeProcessorState(i) => {
            e.mask_interrupts(i.affects_abort, i.affects_irq, i.affects_fiq);
        }
        ARMInstruction::LoadStore(i) => {
            let slow = e.slow_path(pc, next, 0);
            e.read(2, i.rn, operand_pc);
            match &i.offset {
                LoadStoreOffset::Immediate(value) => {
                    let offset = if i.add_offset { *value } else { 0u32.wrapping_sub(*value) };
                    e.a.add_w_any_imm(3, 2, offset, 15);
                }
                LoadStoreOffset::Register { rm, shift_type, shift_amount } => {
                    e.read(4, *rm, operand_pc);
                    let _ = thumb_translator::shift_immediate(*shift_type, 4, *shift_amount, 5, 6, e);
                    if i.add_offset {
                        e.a.add_w(3, 2, 5);
                    } else {
                        e.a.sub_w(3, 2, 5);
                    }
                }
            }
            e.a.mov_w_reg(1, if i.pre_indexed { 3 } else { 2 });
            let writes_back = !i.pre_indexed || i.writeback;
            let width = if i.is_byte { 1 } else { 4 };
            if i.is_load {
                e.load_memory(0, 1, width, false, slow);
                if i.rd == 15 {
                    e.a.mov_w_reg(6, 0);
                    if writes_back {
                        e.store(i.rn, 3);
                    }
                    e.a.and_w_imm(0, 6, 0xFFFF_FFFE, 15);
                    e.a.and_w_imm(1, 6, 1, 15);
                    e.jump_dynamic();
                    outcome = Outcome::Ended;
                } else {
                    e.store(i.rd, 0);
                    if writes_back {
                        e.store(i.rn, 3);
                    }
                }
            } else {
                e.read(0, i.rd, operand_pc);
                e.store_memory(0, 1, width, slow);
                if writes_back {
                    e.store(i.rn, 3);
                }
            }
        }
        ARMInstruction::HalfwordDataTransfer(i) => {
            let slow = e.slow_path(pc, next, 0);
            e.read(2, i.rn, operand_pc);
            match &i.offset {
                HalfwordTransferOffset::Immediate(value) => {
                    let offset = if i.add_offset { *value } else { 0u32.wrapping_sub(*value) };
                    e.a.add_w_any_imm(3, 2, offset, 15);
                }
                HalfwordTransferOffset::Register(rm) => {
                    e.read(4, *rm, operand_pc);
                    if i.add_offset {
                        e.a.add_w(3, 2, 4);
                    } else {
                        e.a.sub_w(3, 2, 4);
                    }
                }
            }
            e.a.mov_w_reg(1, if i.pre_indexed { 3 } else { 2 });
            if i.is_load {
                match i.kind {
                    HalfwordTransferKind::UnsignedHalfword => {
                        e.load_memory(0, 1, 2, false, slow);
                    }
                    HalfwordTransferKind::SignedByte => {
                        e.load_memory(0, 1, 1, true, slow);
                    }
                    HalfwordTransferKind::SignedHalfword => {
                        e.load_memory(0, 1, 2, true, slow);
                    }
                }
                e.store(i.rd, 0);
            } else {
                e.read(0, i.rd, operand_pc);
                e.store_memory(0, 1, 2, slow);
            }
            if !i.pre_indexed || i.writeback {
                e.store(i.rn, 3);
            }
        }
        ARMInstruction::LoadStoreDual(i) => {
            let slow = e.slow_path(pc, next, 0);
            e.read(2, i.rn, operand_pc);
            match &i.offset {
                HalfwordTransferOffset::Immediate(value) => {
                    let offset = if i.add_offset { *value } else { 0u32.wrapping_sub(*value) };
                    e.a.add_w_any_imm(3, 2, offset, 15);
                }
                HalfwordTransferOffset::Register(rm) => {
                    e.read(4, *rm, operand_pc);
                    if i.add_offset {
                        e.a.add_w(3, 2, 4);
                    } else {
                        e.a.sub_w(3, 2, 4);
                    }
                }
            }
            e.a.mov_w_reg(1, if i.pre_indexed { 3 } else { 2 });
            e.locate_run(1, 8, if i.is_load { Access::Read } else { Access::Write }, slow);
            if i.is_load {
                e.a.ldr_w_imm(4, 10, 0);
                e.a.ldr_w_imm(5, 10, 4);
                e.store(i.rt, 4);
                e.store(i.rt + 1, 5);
            } else {
                e.load(4, i.rt);
                e.load(5, i.rt + 1);
                e.a.str_w_imm(4, 10, 0);
                e.a.str_w_imm(5, 10, 4);
            }
            if !i.pre_indexed || i.writeback {
                e.store(i.rn, 3);
            }
        }
        ARMInstruction::BlockDataTransfer(i) => {
            outcome = emit_block_transfer(i, pc, next, operand_pc, e);
        }
        ARMInstruction::MovWide(i) => {
            if i.is_top {
                e.load(0, i.rd);
                e.a.movk_w(0, i.imm16, 16);
            } else {
                e.constant(0, u32::from(i.imm16));
            }
            e.store(i.rd, 0);
        }
        ARMInstruction::Rev(i) => {
            e.load(0, i.rm);
            e.a.rev_w(0, 0);
            e.store(i.rd, 0);
        }
        ARMInstruction::Clz(i) => {
            e.load(0, i.rm);
            e.a.clz_w(0, 0);
            e.store(i.rd, 0);
        }
        ARMInstruction::Uqsub8(i) => {
            e.load(0, i.rn);
            e.load(1, i.rm);
            e.a.dup_general(false, 1, 0, 4);
            e.a.dup_general(false, 2, 1, 4);
            e.a.vector3(VectorOperation::Uqsub, false, 0, 0, 1, 2);
            e.a.fmov_w_s(0, 0);
            e.store(i.rd, 0);
        }
        ARMInstruction::BitFieldInsert(i) => {
            e.load(0, i.rd);
            if let Some(source) = i.source_register {
                e.load(1, source);
            } else {
                e.constant(1, 0);
            }
            e.a.bfi_w(0, 1, i.lsb, i.width);
            e.store(i.rd, 0);
        }
        ARMInstruction::BitFieldExtract(i) => {
            e.load(0, i.rn);
            e.a.ubfx_w(0, 0, i.lsb, i.width);
            e.store(i.rd, 0);
        }
        ARMInstruction::Media(i) => {
            media_translator::emit(i, e);
        }
        ARMInstruction::Multiply(i) => {
            e.load(0, i.rm);
            e.load(1, i.rs);
            match i.kind {
                MultiplyInstructionKind::Mul
                | MultiplyInstructionKind::Mla
                | MultiplyInstructionKind::Mls => {
                    match i.kind {
                        MultiplyInstructionKind::Mla => {
                            e.load(2, i.ra);
                            e.a.madd_w(3, 0, 1, 2);
                        }
                        MultiplyInstructionKind::Mls => {
                            e.load(2, i.ra);
                            e.a.msub_w(3, 0, 1, 2);
                        }
                        _ => e.a.mul_w(3, 0, 1),
                    }
                    e.store(i.rd, 3);
                    if i.set_flags {
                        e.set_nz(3, Carry::Keep);
                    }
                }
                MultiplyInstructionKind::Umull
                | MultiplyInstructionKind::Umlal
                | MultiplyInstructionKind::Smull
                | MultiplyInstructionKind::Smlal
                | MultiplyInstructionKind::Umaal => {
                    let signed = i.kind == MultiplyInstructionKind::Smull
                        || i.kind == MultiplyInstructionKind::Smlal;
                    match i.kind {
                        MultiplyInstructionKind::Umlal | MultiplyInstructionKind::Smlal => {
                            e.load(4, i.ra);
                            e.load(5, i.rd);
                            e.a.orr_x_lsl(4, 4, 5, 32);
                        }
                        MultiplyInstructionKind::Umaal => {
                            e.load(4, i.ra);
                            e.load(5, i.rd);
                            e.a.add_x(4, 4, 5);
                        }
                        _ => e.a.mov_x_reg(4, 31),
                    }
                    if signed {
                        e.a.smaddl_x(2, 0, 1, 4);
                    } else {
                        e.a.umaddl_x(2, 0, 1, 4);
                    }
                    e.store(i.ra, 2);
                    e.a.lsr_x(3, 2, 32);
                    e.store(i.rd, 3);
                    if i.set_flags {
                        e.a.orr_w(4, 2, 3);
                        e.a.mrs_nzcv(13);
                        e.a.and_w_imm(13, 13, 0x3000_0000, 15);
                        e.a.tst_w(4, 4);
                        e.a.mrs_nzcv(14);
                        e.a.and_w_imm(14, 14, 0x4000_0000, 15);
                        e.a.lsr_w(5, 3, 31);
                        e.a.orr_w_shift(14, 14, 5, Shift::Lsl, 31);
                        e.a.orr_w(14, 14, 13);
                        e.a.msr_nzcv(14);
                    }
                }
            }
        }
        _ => {
            vector_translator::emit(instruction, pc, next, 0, false, e);
        }
    }

    let resumes = e.bind_resumes();
    e.bind(skip);
    if outcome == Outcome::Ended && (skip.is_some() || resumes) {
        e.jump(next, false);
    }
    outcome
}

fn emit_data_processing(i: &DataProcessingInstruction, operand_pc: u32, e: &mut BlockEmitter) -> Outcome {
    let carry: Carry;
    match &i.operand2 {
        ShifterOperand::Immediate { value, forced_carry_out } => {
            e.constant(1, *value);
            carry = match forced_carry_out {
                Some(value) => Carry::Constant(*value),
                None => Carry::Keep,
            };
        }
        ShifterOperand::ShiftedRegister { rm, shift_type, shift_amount } => {
            e.read(4, *rm, operand_pc);
            carry = thumb_translator::shift_immediate(*shift_type, 4, *shift_amount, 1, 5, e);
        }
        ShifterOperand::ShiftedRegisterByRegister { rm, shift_type, rs } => {
            e.read(4, *rm, operand_pc);
            e.load(6, *rs);
            e.save_flags();
            let needs_carry = i.set_flags && i.op.is_logical();
            thumb_translator::register_shift(
                *shift_type, 4, 6, 1,
                if needs_carry { Some(5) } else { None },
                e,
            );
            e.restore_flags();
            carry = if needs_carry { Carry::Register(5) } else { Carry::Keep };
        }
    }
    if i.op.uses_rn() {
        e.read(0, i.rn, operand_pc);
    }

    let s = i.set_flags;
    match i.op {
        DataProcessingOp::And | DataProcessingOp::Tst => e.a.and_w(2, 0, 1),
        DataProcessingOp::Eor | DataProcessingOp::Teq => e.a.eor_w(2, 0, 1),
        DataProcessingOp::Orr => e.a.orr_w(2, 0, 1),
        DataProcessingOp::Bic => e.a.bic_w(2, 0, 1),
        DataProcessingOp::Mov => e.a.mov_w_reg(2, 1),
        DataProcessingOp::Mvn => e.a.mvn_w(2, 1),
        DataProcessingOp::Add | DataProcessingOp::Cmn => {
            if s {
                e.a.adds_w(2, 0, 1)
            } else {
                e.a.add_w(2, 0, 1)
            }
        }
        DataProcessingOp::Adc => {
            if s {
                e.a.adcs_w(2, 0, 1)
            } else {
                e.a.adc_w(2, 0, 1)
            }
        }
        DataProcessingOp::Sub | DataProcessingOp::Cmp => {
            if s {
                e.a.subs_w(2, 0, 1)
            } else {
                e.a.sub_w(2, 0, 1)
            }
        }
        DataProcessingOp::Sbc => {
            if s {
                e.a.sbcs_w(2, 0, 1)
            } else {
                e.a.sbc_w(2, 0, 1)
            }
        }
        DataProcessingOp::Rsb => {
            if s {
                e.a.subs_w(2, 1, 0)
            } else {
                e.a.sub_w(2, 1, 0)
            }
        }
        DataProcessingOp::Rsc => {
            if s {
                e.a.sbcs_w(2, 1, 0)
            } else {
                e.a.sbc_w(2, 1, 0)
            }
        }
    }
    if s && i.op.is_logical() {
        e.set_nz(2, carry);
    }
    if i.op.is_comparison() {
        return Outcome::Continued;
    }
    if i.rd == 15 {
        e.a.and_w_imm(0, 2, 0xFFFF_FFFE, 15);
        e.a.and_w_imm(1, 2, 1, 15);
        e.jump_dynamic();
        return Outcome::Ended;
    }
    e.store(i.rd, 2);
    Outcome::Continued
}

fn emit_block_transfer(
    i: &BlockDataTransferInstruction,
    pc: u32,
    next: u32,
    operand_pc: u32,
    e: &mut BlockEmitter,
) -> Outcome {
    let count = i.register_list.count_ones() as usize;
    let size = (count * 4) as u32;
    let slow = e.slow_path(pc, next, 0);
    e.load(2, i.rn);
    let start: u32 = if i.add_offset {
        if i.pre_indexed { 4 } else { 0 }
    } else if i.pre_indexed {
        0u32.wrapping_sub(size)
    } else {
        0u32.wrapping_sub(size).wrapping_add(4)
    };
    e.a.add_w_any_imm(1, 2, start, 15);
    e.locate_run(1, size as usize, if i.is_load { Access::Read } else { Access::Write }, slow);
    let mut slot = 0usize;
    let mut loads_pc = false;
    for index in 0..16usize {
        if (i.register_list >> index) & 1 == 1 {
            if i.is_load {
                if index == 15 {
                    e.a.ldr_w_imm(6, 10, slot * 4);
                    loads_pc = true;
                } else {
                    e.a.ldr_w_imm(3, 10, slot * 4);
                    e.store(index, 3);
                }
            } else {
                e.read(3, index, operand_pc);
                e.a.str_w_imm(3, 10, slot * 4);
            }
            slot += 1;
        }
    }
    if i.writeback {
        let writeback = if i.add_offset { size } else { 0u32.wrapping_sub(size) };
        e.a.add_w_any_imm(3, 2, writeback, 15);
        e.store(i.rn, 3);
    }
    if !loads_pc {
        return Outcome::Continued;
    }
    e.a.and_w_imm(0, 6, 0xFFFF_FFFE, 15);
    e.a.and_w_imm(1, 6, 1, 15);
    e.jump_dynamic();
    Outcome::Ended
}

// keep the unused relocation import from warning in case future debug helpers use it
#[allow(dead_code)]
fn _relocation_placeholder(_: Relocation) {}
