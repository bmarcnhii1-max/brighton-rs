//! `ThumbTranslator`, ported from `engine/cpu/dbt/ThumbTranslator.swift`.

use std::collections::HashSet;

use crate::a64_assembler::{Shift, VectorOperation};
use crate::arm_instruction::{ARMInstruction, ProcessorHint};
use crate::arm_translator;
use crate::block_emitter::{a64_condition, Access, BlockEmitter, Carry};
use crate::media_translator;
use crate::shifter::{ARMCondition, ShiftType};
use crate::thumb_decoder::ThumbDecoder;
use crate::thumb_instruction::*;
use crate::vector_translator;

pub const MAX_INSTRUCTIONS: usize = 96;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Outcome {
    Continued,
    Ended,
    Unsupported,
}

struct Page<'a> {
    base: u32,
    host: &'a [u8],
}

impl<'a> Page<'a> {
    fn fetch(&self, address: u32) -> Option<(ThumbInstruction, usize)> {
        if address & 0xFFFF_F000 != self.base {
            return None;
        }
        let offset = (address & 0xFFF) as usize;
        if offset > 0xFFE {
            return None;
        }
        let hw0 = u16::from_le_bytes([self.host[offset], self.host[offset + 1]]);
        if !ThumbDecoder::is_thirty_two_bit_first_halfword(hw0) {
            return Some((ThumbDecoder::decode(hw0, 0), 2));
        }
        if offset > 0xFFC {
            return None;
        }
        let hw1 = u16::from_le_bytes([self.host[offset + 2], self.host[offset + 3]]);
        Some((ThumbDecoder::decode(hw0, hw1), 4))
    }
}

struct ITMember {
    instruction: ThumbInstruction,
    size: usize,
    condition: ARMCondition,
    it_state: u8,
}

pub fn translate(
    e: &mut BlockEmitter,
    virtual_addr: u32,
    page: &[u8],
    stop_addresses: &HashSet<u32>,
) -> usize {
    let code = Page { base: virtual_addr & 0xFFFF_F000, host: page };
    let mut address = virtual_addr;
    while e.count < MAX_INSTRUCTIONS {
        if address != virtual_addr && stop_addresses.contains(&address) {
            break;
        }
        if let Some(&(index, exit)) = e.snippets.get(&(address | 1)) {
            e.call_snippet(index, exit, address);
        }
        let (instruction, size) = match code.fetch(address) {
            Some(fetched) => fetched,
            None => break,
        };

        if let ThumbInstruction::It(it) = &instruction {
            let group = match it_group(address, it, &code, stop_addresses) {
                Some(group) => group,
                None => break,
            };
            e.count += 1;
            let mut cursor = address.wrapping_add(2);
            let mut ended = false;
            let group_len = group.len();
            for (index, member) in group.iter().enumerate() {
                let outcome = emit(
                    &member.instruction,
                    cursor,
                    member.size,
                    member.condition,
                    member.it_state,
                    index == group_len - 1,
                    e,
                );
                assert!(outcome != Outcome::Unsupported, "checked by itGroup");
                e.count += 1;
                cursor = cursor.wrapping_add(member.size as u32);
                if outcome == Outcome::Ended {
                    ended = true;
                }
            }
            if ended {
                return e.count;
            }
            address = cursor;
            continue;
        }

        let mut outcome = emit(&instruction, address, size, ARMCondition::Always, 0, false, e);
        if outcome == Outcome::Unsupported {
            e.interpret(address, address.wrapping_add(size as u32));
            outcome = Outcome::Continued;
        }
        e.count += 1;
        if outcome == Outcome::Ended {
            return e.count;
        }
        address = address.wrapping_add(size as u32);
    }
    if e.count == 0 {
        return 0;
    }
    e.fall_through(address, true);
    e.count
}

fn it_group(
    address: u32,
    it: &ThumbItInstruction,
    code: &Page<'_>,
    stop_addresses: &HashSet<u32>,
) -> Option<Vec<ITMember>> {
    let mut state = (it.first_condition << 4) | it.mask;
    let mut cursor = address.wrapping_add(2);
    let mut members: Vec<ITMember> = Vec::new();
    while state != 0 {
        if stop_addresses.contains(&cursor) {
            return None;
        }
        let (instruction, size) = code.fetch(cursor)?;
        let condition = if state & 0xF != 0 {
            ARMCondition::from_raw_bits(u32::from(state >> 4))
        } else {
            ARMCondition::Always
        };
        if !supported_in_it(&instruction) {
            return None;
        }
        members.push(ITMember { instruction, size, condition, it_state: state });
        state = advance(state);
        cursor = cursor.wrapping_add(size as u32);
    }
    if members.len() > 1 {
        for member in &members[..members.len() - 1] {
            if ends_block(&member.instruction) {
                return None;
            }
        }
    }
    if members.is_empty() {
        None
    } else {
        Some(members)
    }
}

fn advance(state: u8) -> u8 {
    if state & 0b111 == 0 {
        return 0;
    }
    (state & 0xE0) | (((state & 0x1F) << 1) & 0x1F)
}

fn supported_in_it(instruction: &ThumbInstruction) -> bool {
    match instruction {
        ThumbInstruction::It(_)
        | ThumbInstruction::ConditionalBranch(_)
        | ThumbInstruction::CompareBranch(_) => false,
        ThumbInstruction::BranchWide(b) => {
            b.condition == ARMCondition::Always && is_supported(instruction)
        }
        ThumbInstruction::CoprocessorRegisterTransfer(i) => {
            is_supported(instruction)
                && !(arm_translator::is_cp15_write(i) && (i.crn == 2 || i.opc2 == 1))
        }
        _ => is_supported(instruction),
    }
}

fn ends_block(instruction: &ThumbInstruction) -> bool {
    match instruction {
        ThumbInstruction::Branch(_)
        | ThumbInstruction::BranchLink(_)
        | ThumbInstruction::BranchExchange(_)
        | ThumbInstruction::TableBranch(_)
        | ThumbInstruction::BranchWide(_) => true,
        ThumbInstruction::HiRegister(i) => i.rdn == 15 && i.op != ThumbHiRegisterOp::Cmp,
        ThumbInstruction::PushPop(i) => i.is_load && i.register_list & 0x8000 != 0,
        ThumbInstruction::BlockDataTransfer(i) => i.is_load && i.register_list & 0x8000 != 0,
        ThumbInstruction::LoadStoreWide(i) => i.is_load && i.rt == 15,
        ThumbInstruction::LoadStoreRegister(i) => i.is_load && i.rt == 15,
        ThumbInstruction::DataProcessingImmediate(i) => i.rd == 15,
        ThumbInstruction::DataProcessingShiftedRegister(i) => i.rd == 15,
        ThumbInstruction::AddWide(i) => i.rd == 15,
        _ => false,
    }
}

fn writes_pc_oddly(instruction: &ThumbInstruction) -> bool {
    match instruction {
        ThumbInstruction::MovWide(i) => i.rd == 15,
        ThumbInstruction::AddWide(i) => i.rd == 15,
        ThumbInstruction::BitFieldExtract(i) => i.rd == 15,
        ThumbInstruction::BitFieldInsert(i) => i.rd == 15,
        ThumbInstruction::Adr(i) => i.rd == 15,
        ThumbInstruction::Extend(i) => i.rd == 15,
        ThumbInstruction::ExtendWide(i) => i.rd == 15,
        ThumbInstruction::Clz(i) => i.rd == 15,
        ThumbInstruction::Rbit(i) => i.rd == 15,
        ThumbInstruction::ReverseBytes(i) => i.rd == 15,
        ThumbInstruction::Mul(i) => i.rd == 15,
        ThumbInstruction::Mla(i) => i.rd == 15,
        ThumbInstruction::Mls(i) => i.rd == 15,
        ThumbInstruction::Smmul(i) => i.rd == 15,
        ThumbInstruction::Umull(i) => i.rd_lo == 15 || i.rd_hi == 15,
        ThumbInstruction::Smull(i) => i.rd_lo == 15 || i.rd_hi == 15,
        ThumbInstruction::ShiftRegister(i) => i.rd == 15,
        ThumbInstruction::PackHalfword(i) => i.rd == 15,
        ThumbInstruction::LoadStoreDual(i) => {
            i.rt == 15 || i.rt2 == 15 || (i.rn == 15 && (!i.pre_indexed || i.writeback))
        }
        ThumbInstruction::LoadStoreWide(i) => {
            i.rn == 15 && (!i.pre_indexed || i.writeback)
        }
        ThumbInstruction::LoadStoreRegister(i) => {
            i.is_load && i.rt == 15 && (i.is_byte || i.is_halfword)
        }
        ThumbInstruction::BlockDataTransfer(i) => i.rn == 15,
        ThumbInstruction::Immediate(i) => i.rdn == 15,
        ThumbInstruction::AddSub(i) => i.rd == 15,
        _ => false,
    }
}

pub fn is_supported(instruction: &ThumbInstruction) -> bool {
    if writes_pc_oddly(instruction) {
        return false;
    }
    match instruction {
        ThumbInstruction::ShiftImmediate(_)
        | ThumbInstruction::Immediate(_)
        | ThumbInstruction::AddSub(_)
        | ThumbInstruction::Alu(_)
        | ThumbInstruction::HiRegister(_)
        | ThumbInstruction::BranchExchange(_)
        | ThumbInstruction::LoadStoreImmediate(_)
        | ThumbInstruction::LoadPCRelative(_)
        | ThumbInstruction::LoadStoreRegisterOffset(_)
        | ThumbInstruction::Address(_)
        | ThumbInstruction::AdjustStack(_)
        | ThumbInstruction::PushPop(_)
        | ThumbInstruction::ConditionalBranch(_)
        | ThumbInstruction::Branch(_)
        | ThumbInstruction::CompareBranch(_)
        | ThumbInstruction::Extend(_)
        | ThumbInstruction::MovWide(_)
        | ThumbInstruction::AddWide(_)
        | ThumbInstruction::Adr(_)
        | ThumbInstruction::DataProcessingImmediate(_)
        | ThumbInstruction::DataProcessingShiftedRegister(_)
        | ThumbInstruction::BranchLink(_)
        | ThumbInstruction::BranchWide(_)
        | ThumbInstruction::LoadStoreWide(_)
        | ThumbInstruction::LoadStoreRegister(_)
        | ThumbInstruction::BlockDataTransfer(_)
        | ThumbInstruction::TableBranch(_)
        | ThumbInstruction::LoadStoreDual(_)
        | ThumbInstruction::Umull(_)
        | ThumbInstruction::Smull(_)
        | ThumbInstruction::Mla(_)
        | ThumbInstruction::Mls(_)
        | ThumbInstruction::Mul(_)
        | ThumbInstruction::Clz(_)
        | ThumbInstruction::Rbit(_)
        | ThumbInstruction::ReverseBytes(_)
        | ThumbInstruction::ShiftRegister(_)
        | ThumbInstruction::Smmul(_)
        | ThumbInstruction::PackHalfword(_)
        | ThumbInstruction::MemoryBarrier => true,
        ThumbInstruction::BitFieldExtract(i) => i.width >= 1 && i.lsb + i.width <= 32,
        ThumbInstruction::BitFieldInsert(i) => i.width >= 1 && i.lsb + i.width <= 32,
        ThumbInstruction::ExtendWide(_) => true,
        ThumbInstruction::Hint(hint) => *hint != ProcessorHint::WaitForInterrupt,
        ThumbInstruction::ArmEquivalent(arm) => {
            arm_translator::is_supported_exclusive(arm) || media_translator::is_supported(arm)
        }
        ThumbInstruction::ClearExclusive => true,
        ThumbInstruction::CoprocessorRegisterTransfer(i) => {
            arm_translator::is_thread_id_read(i)
                || arm_translator::is_cp15_write(i)
                || arm_translator::is_fpexc_read(i)
                || arm_translator::is_cache_maintenance(i)
                || vector_translator::is_supported_coproc(i)
        }
        ThumbInstruction::AdvancedSIMD(simd) => vector_translator::is_supported(&simd.instruction),
        _ => false,
    }
}

fn uses_vector_unit(instruction: &ThumbInstruction) -> bool {
    match instruction {
        ThumbInstruction::CoprocessorRegisterTransfer(i) => {
            (i.coprocessor == 10 || i.coprocessor == 11) && !arm_translator::is_fpexc_read(i)
        }
        ThumbInstruction::AdvancedSIMD(_) => true,
        _ => false,
    }
}

enum Dp2<'a> {
    Imm(&'a ThumbDataProcessingImmediateInstruction),
    Shifted(&'a ThumbDataProcessingShiftedRegisterInstruction),
}

fn emit(
    instruction: &ThumbInstruction,
    pc: u32,
    size: usize,
    condition: ARMCondition,
    it_state: u8,
    _is_last: bool,
    e: &mut BlockEmitter,
) -> Outcome {
    if !is_supported(instruction) {
        return Outcome::Unsupported;
    }
    if it_state != 0 {
        if let ThumbInstruction::CoprocessorRegisterTransfer(i) = instruction {
            if arm_translator::is_cp15_write(i) && (i.crn == 2 || i.opc2 == 1) {
                return Outcome::Unsupported;
            }
        }
    }
    let conditional = condition != ARMCondition::Always;
    let next = pc.wrapping_add(size as u32);
    e.pc_read = next;
    if uses_vector_unit(instruction) {
        e.require_vector_unit(pc, it_state);
    }
    let skip = e.skip_unless(condition);
    let mut outcome = Outcome::Continued;

    match instruction {
        ThumbInstruction::ShiftImmediate(i) => {
            e.load(0, i.rm);
            let carry = shift_immediate(i.shift_type, 0, i.imm5, 1, 2, e);
            e.store(i.rd, 1);
            if !conditional {
                e.set_nz(1, carry);
            }
        }
        ThumbInstruction::Immediate(i) => match i.op {
            ThumbImmediateOp::Mov => {
                e.constant(0, i.imm8);
                e.store(i.rdn, 0);
                if !conditional {
                    e.set_nz(0, Carry::Keep);
                }
            }
            ThumbImmediateOp::Cmp => {
                e.load(0, i.rdn);
                e.a.cmp_w_imm(0, i.imm8);
            }
            ThumbImmediateOp::Add | ThumbImmediateOp::Sub => {
                e.load(0, i.rdn);
                match (i.op == ThumbImmediateOp::Add, conditional) {
                    (true, false) => e.a.adds_w_imm(0, 0, i.imm8),
                    (true, true) => e.a.add_w_imm(0, 0, i.imm8),
                    (false, false) => e.a.subs_w_imm(0, 0, i.imm8),
                    (false, true) => e.a.sub_w_imm(0, 0, i.imm8),
                }
                e.store(i.rdn, 0);
            }
        },
        ThumbInstruction::AddSub(i) => {
            e.load(0, i.rn);
            match i.operand2 {
                ThumbAddSubOperand2::Register(rm) => {
                    e.load(1, rm);
                    match (i.is_sub, conditional) {
                        (false, false) => e.a.adds_w(2, 0, 1),
                        (false, true) => e.a.add_w(2, 0, 1),
                        (true, false) => e.a.subs_w(2, 0, 1),
                        (true, true) => e.a.sub_w(2, 0, 1),
                    }
                }
                ThumbAddSubOperand2::Immediate(imm) => match (i.is_sub, conditional) {
                    (false, false) => e.a.adds_w_imm(2, 0, imm),
                    (false, true) => e.a.add_w_imm(2, 0, imm),
                    (true, false) => e.a.subs_w_imm(2, 0, imm),
                    (true, true) => e.a.sub_w_imm(2, 0, imm),
                },
            }
            e.store(i.rd, 2);
        }
        ThumbInstruction::Alu(i) => emit_alu(i, conditional, e),
        ThumbInstruction::HiRegister(i) => {
            e.read(0, i.rdn, pc.wrapping_add(4));
            e.read(1, i.rm, pc.wrapping_add(4));
            match i.op {
                ThumbHiRegisterOp::Cmp => e.a.cmp_w_reg(0, 1),
                ThumbHiRegisterOp::Add | ThumbHiRegisterOp::Mov => {
                    if i.op == ThumbHiRegisterOp::Add {
                        e.a.add_w(2, 0, 1);
                    } else {
                        e.a.mov_w_reg(2, 1);
                    }
                    if i.rdn == 15 {
                        e.a.and_w_imm(0, 2, 0xFFFF_FFFE, 15);
                        e.constant(1, 1);
                        e.jump_dynamic();
                        outcome = Outcome::Ended;
                    } else {
                        e.store(i.rdn, 2);
                    }
                }
            }
        }
        ThumbInstruction::BranchExchange(i) => {
            e.read(2, i.rm, next);
            if i.link {
                e.constant(3, next | 1);
                e.store(14, 3);
            }
            e.a.and_w_imm(0, 2, 0xFFFF_FFFE, 15);
            e.a.and_w_imm(1, 2, 1, 15);
            e.jump_dynamic();
            outcome = Outcome::Ended;
        }
        ThumbInstruction::LoadStoreImmediate(i) => {
            let width = match i.size {
                ThumbLoadStoreSize::Word => 4,
                ThumbLoadStoreSize::Byte => 1,
                ThumbLoadStoreSize::Halfword => 2,
            };
            let deopt = e.slow_path(pc, next, it_state);
            e.load(1, i.rn);
            e.a.add_w_any_imm(1, 1, i.offset, 15);
            if i.is_load {
                e.load_memory(0, 1, width, false, deopt);
                e.store(i.rt, 0);
            } else {
                e.load(0, i.rt);
                e.store_memory(0, 1, width, deopt);
            }
        }
        ThumbInstruction::LoadPCRelative(i) => {
            let deopt = e.slow_path(pc, next, it_state);
            e.constant(1, (pc.wrapping_add(4) & !3).wrapping_add(i.offset));
            e.load_memory(0, 1, 4, false, deopt);
            e.store(i.rt, 0);
        }
        ThumbInstruction::LoadStoreRegisterOffset(i) => {
            let deopt = e.slow_path(pc, next, it_state);
            e.load(1, i.rn);
            e.load(2, i.rm);
            e.a.add_w(1, 1, 2);
            match i.op {
                ThumbLoadStoreRegisterOffsetOp::Str
                | ThumbLoadStoreRegisterOffsetOp::Strh
                | ThumbLoadStoreRegisterOffsetOp::Strb => {
                    e.load(0, i.rd);
                    let width = match i.op {
                        ThumbLoadStoreRegisterOffsetOp::Str => 4,
                        ThumbLoadStoreRegisterOffsetOp::Strh => 2,
                        _ => 1,
                    };
                    e.store_memory(0, 1, width, deopt);
                }
                ThumbLoadStoreRegisterOffsetOp::Ldr => {
                    e.load_memory(0, 1, 4, false, deopt);
                    e.store(i.rd, 0);
                }
                ThumbLoadStoreRegisterOffsetOp::Ldrh => {
                    e.load_memory(0, 1, 2, false, deopt);
                    e.store(i.rd, 0);
                }
                ThumbLoadStoreRegisterOffsetOp::Ldrb => {
                    e.load_memory(0, 1, 1, false, deopt);
                    e.store(i.rd, 0);
                }
                ThumbLoadStoreRegisterOffsetOp::Ldrsb => {
                    e.load_memory(0, 1, 1, true, deopt);
                    e.store(i.rd, 0);
                }
                ThumbLoadStoreRegisterOffsetOp::Ldrsh => {
                    e.load_memory(0, 1, 2, true, deopt);
                    e.store(i.rd, 0);
                }
            }
        }
        ThumbInstruction::Address(i) => {
            if i.uses_sp {
                e.load(0, 13);
                e.a.add_w_any_imm(0, 0, i.imm8.wrapping_mul(4), 15);
            } else {
                e.constant(0, (pc.wrapping_add(4) & !3).wrapping_add(i.imm8.wrapping_mul(4)));
            }
            e.store(i.rd, 0);
        }
        ThumbInstruction::AdjustStack(i) => {
            e.load(0, 13);
            let value = if i.subtract {
                0u32.wrapping_sub(i.imm7.wrapping_mul(4))
            } else {
                i.imm7.wrapping_mul(4)
            };
            e.a.add_w_any_imm(0, 0, value, 15);
            e.store(13, 0);
        }
        ThumbInstruction::PushPop(i) => {
            let transfer = ThumbBlockDataTransferInstruction {
                is_load: i.is_load,
                is_increment: i.is_load,
                writeback: true,
                rn: 13,
                register_list: i.register_list,
            };
            outcome = emit_block_transfer(&transfer, pc, next, it_state, e);
        }
        ThumbInstruction::BlockDataTransfer(i) => {
            outcome = emit_block_transfer(i, pc, next, it_state, e);
        }
        ThumbInstruction::ConditionalBranch(i) => {
            let target = ((pc.wrapping_add(4)) as i32).wrapping_add(i.signed_offset) as u32;
            emit_conditional_exit(i.condition, target, e);
        }
        ThumbInstruction::Branch(i) => {
            let target = ((pc.wrapping_add(4)) as i32).wrapping_add(i.signed_offset) as u32;
            e.jump(target, true);
            outcome = Outcome::Ended;
        }
        ThumbInstruction::CompareBranch(i) => {
            e.load(0, i.rn);
            let taken = e.jump_label(pc.wrapping_add(4).wrapping_add(i.offset), true);
            if i.branch_if_non_zero {
                e.a.cbnz_w(0, taken);
            } else {
                e.a.cbz_w(0, taken);
            }
        }
        ThumbInstruction::Extend(i) => {
            e.load(0, i.rm);
            match i.kind {
                ThumbExtendKind::SignedHalfword => e.a.sxth_w(0, 0),
                ThumbExtendKind::SignedByte => e.a.sxtb_w(0, 0),
                ThumbExtendKind::UnsignedHalfword => e.a.uxth_w(0, 0),
                _ => e.a.uxtb_w(0, 0),
            }
            e.store(i.rd, 0);
        }
        ThumbInstruction::Hint(_) | ThumbInstruction::MemoryBarrier => {}
        ThumbInstruction::ArmEquivalent(arm) => {
            if let ARMInstruction::Media(i) = arm {
                media_translator::emit(i, e);
            } else {
                arm_translator::emit_exclusive(arm, pc, next, it_state, e);
            }
        }
        ThumbInstruction::ClearExclusive => e.clear_exclusive(),
        ThumbInstruction::CoprocessorRegisterTransfer(i) => {
            e.coprocessor_transfer(i, pc, next, it_state);
            if arm_translator::is_cp15_write(i) && (i.crn == 2 || i.opc2 == 1) {
                outcome = Outcome::Ended;
            }
        }
        ThumbInstruction::AdvancedSIMD(simd) => {
            vector_translator::emit(&simd.instruction, pc, next, it_state, true, e);
        }
        ThumbInstruction::MovWide(i) => {
            if i.is_top {
                e.load(0, i.rd);
                e.a.movk_w(0, i.imm16, 16);
            } else {
                e.constant(0, u32::from(i.imm16));
            }
            e.store(i.rd, 0);
        }
        ThumbInstruction::BitFieldExtract(i) => {
            e.read(0, i.rn, next);
            if i.signed {
                e.a.sbfx_w(0, 0, i.lsb, i.width);
            } else {
                e.a.ubfx_w(0, 0, i.lsb, i.width);
            }
            e.store(i.rd, 0);
        }
        ThumbInstruction::AddWide(i) => {
            e.read(0, i.rn, next);
            if i.subtract {
                e.a.sub_w_imm(0, 0, u32::from(i.imm12));
            } else {
                e.a.add_w_imm(0, 0, u32::from(i.imm12));
            }
            if i.rd == 15 {
                e.a.and_w_imm(0, 0, 0xFFFF_FFFE, 15);
                e.constant(1, 1);
                e.jump_dynamic();
                outcome = Outcome::Ended;
            } else {
                e.store(i.rd, 0);
            }
        }
        ThumbInstruction::Adr(i) => {
            let base = pc.wrapping_add(4) & !3;
            let value = if i.subtract {
                base.wrapping_sub(u32::from(i.imm12))
            } else {
                base.wrapping_add(u32::from(i.imm12))
            };
            e.constant(0, value);
            e.store(i.rd, 0);
        }
        ThumbInstruction::BitFieldInsert(i) => {
            e.load(0, i.rd);
            if let Some(source) = i.source_register {
                e.read(1, source, next);
            } else {
                e.constant(1, 0);
            }
            e.a.bfi_w(0, 1, i.lsb, i.width);
            e.store(i.rd, 0);
        }
        ThumbInstruction::DataProcessingImmediate(i) => {
            outcome = emit_data_processing(
                i.op, i.set_flags, i.rn, i.rd, next, e, Dp2::Imm(i),
            );
        }
        ThumbInstruction::DataProcessingShiftedRegister(i) => {
            outcome = emit_data_processing(
                i.op, i.set_flags, i.rn, i.rd, next, e, Dp2::Shifted(i),
            );
        }
        ThumbInstruction::BranchLink(i) => {
            let base = if i.switches_to_arm {
                pc.wrapping_add(4) & !3
            } else {
                pc.wrapping_add(4)
            };
            let target = (base as i32).wrapping_add(i.signed_offset) as u32;
            e.constant(0, next | 1);
            e.store(14, 0);
            e.jump(
                if i.switches_to_arm { target & !3 } else { target },
                !i.switches_to_arm,
            );
            outcome = Outcome::Ended;
        }
        ThumbInstruction::BranchWide(i) => {
            let target = ((pc.wrapping_add(4)) as i32).wrapping_add(i.signed_offset) as u32;
            if i.condition == ARMCondition::Always {
                e.jump(target, true);
                outcome = Outcome::Ended;
            } else {
                emit_conditional_exit(i.condition, target, e);
            }
        }
        ThumbInstruction::LoadStoreWide(i) => {
            let deopt = e.slow_path(pc, next, it_state);
            let width = if i.is_byte {
                1
            } else if i.is_halfword {
                2
            } else {
                4
            };
            if i.rn == 15 {
                e.constant(2, pc.wrapping_add(4) & !3);
            } else {
                e.load(2, i.rn);
            }
            if i.add_offset {
                e.a.add_w_any_imm(3, 2, i.offset, 15);
            } else {
                e.a.add_w_any_imm(3, 2, 0u32.wrapping_sub(i.offset), 15);
            }
            e.a.mov_w_reg(1, if i.pre_indexed { 3 } else { 2 });
            let writes_back = !i.pre_indexed || i.writeback;
            if i.is_load {
                e.load_memory(0, 1, width, i.is_signed, deopt);
                if i.rt == 15 {
                    e.a.mov_w_reg(6, 0);
                    if writes_back {
                        e.store(i.rn, 3);
                    }
                    e.a.and_w_imm(0, 6, 0xFFFF_FFFE, 15);
                    e.a.and_w_imm(1, 6, 1, 15);
                    e.jump_dynamic();
                    outcome = Outcome::Ended;
                } else {
                    e.store(i.rt, 0);
                    if writes_back {
                        e.store(i.rn, 3);
                    }
                }
            } else {
                e.read(0, i.rt, next);
                e.store_memory(0, 1, width, deopt);
                if writes_back {
                    e.store(i.rn, 3);
                }
            }
        }
        ThumbInstruction::LoadStoreRegister(i) => {
            let deopt = e.slow_path(pc, next, it_state);
            let width = if i.is_byte {
                1
            } else if i.is_halfword {
                2
            } else {
                4
            };
            e.read(1, i.rn, next);
            e.read(2, i.rm, next);
            e.a.add_w_shift(1, 1, 2, Shift::Lsl, i.shift_amount);
            if i.is_load {
                e.load_memory(0, 1, width, i.is_signed, deopt);
                if i.rt == 15 && width == 4 {
                    e.a.mov_w_reg(6, 0);
                    e.a.and_w_imm(0, 6, 0xFFFF_FFFE, 15);
                    e.a.and_w_imm(1, 6, 1, 15);
                    e.jump_dynamic();
                    outcome = Outcome::Ended;
                } else {
                    e.store(i.rt, 0);
                }
            } else {
                e.read(0, i.rt, next);
                e.store_memory(0, 1, width, deopt);
            }
        }
        ThumbInstruction::TableBranch(i) => {
            let deopt = e.slow_path(pc, next, it_state);
            e.read(1, i.rn, pc.wrapping_add(4));
            e.read(2, i.rm, next);
            e.a.add_w_shift(1, 1, 2, Shift::Lsl, if i.is_halfword { 1 } else { 0 });
            e.load_memory(0, 1, if i.is_halfword { 2 } else { 1 }, false, deopt);
            e.constant(2, pc.wrapping_add(4));
            e.a.add_w_shift(0, 2, 0, Shift::Lsl, 1);
            e.constant(1, 1);
            e.jump_dynamic();
            outcome = Outcome::Ended;
        }
        ThumbInstruction::LoadStoreDual(i) => {
            let deopt = e.slow_path(pc, next, it_state);
            e.read(2, i.rn, next);
            if i.add_offset {
                e.a.add_w_any_imm(3, 2, i.offset, 15);
            } else {
                e.a.add_w_any_imm(3, 2, 0u32.wrapping_sub(i.offset), 15);
            }
            e.a.mov_w_reg(1, if i.pre_indexed { 3 } else { 2 });
            e.locate_run(1, 8, if i.is_load { Access::Read } else { Access::Write }, deopt);
            if i.is_load {
                e.a.ldr_w_imm(4, 10, 0);
                e.a.ldr_w_imm(5, 10, 4);
                e.store(i.rt, 4);
                e.store(i.rt2, 5);
            } else {
                e.read(4, i.rt, next);
                e.read(5, i.rt2, next);
                e.a.str_w_imm(4, 10, 0);
                e.a.str_w_imm(5, 10, 4);
            }
            if !i.pre_indexed || i.writeback {
                e.store(i.rn, 3);
            }
        }
        ThumbInstruction::Umull(i) => {
            e.load(0, i.rn);
            e.load(1, i.rm);
            e.a.umaddl_x(2, 0, 1, 31);
            e.store(i.rd_lo, 2);
            e.a.lsr_x(2, 2, 32);
            e.store(i.rd_hi, 2);
        }
        ThumbInstruction::Smull(i) => {
            e.load(0, i.rn);
            e.load(1, i.rm);
            e.a.smaddl_x(2, 0, 1, 31);
            e.store(i.rd_lo, 2);
            e.a.lsr_x(2, 2, 32);
            e.store(i.rd_hi, 2);
        }
        ThumbInstruction::Smmul(i) => {
            e.load(0, i.rn);
            e.load(1, i.rm);
            e.a.smaddl_x(2, 0, 1, 31);
            e.a.lsr_x(2, 2, 32);
            e.store(i.rd, 2);
        }
        ThumbInstruction::Mla(i) => {
            e.load(0, i.rn);
            e.load(1, i.rm);
            e.load(2, i.ra);
            e.a.madd_w(3, 0, 1, 2);
            e.store(i.rd, 3);
        }
        ThumbInstruction::Mls(i) => {
            e.load(0, i.rn);
            e.load(1, i.rm);
            e.load(2, i.ra);
            e.a.msub_w(3, 0, 1, 2);
            e.store(i.rd, 3);
        }
        ThumbInstruction::Mul(i) => {
            e.load(0, i.rn);
            e.load(1, i.rm);
            e.a.mul_w(2, 0, 1);
            e.store(i.rd, 2);
        }
        ThumbInstruction::Clz(i) => {
            e.load(0, i.rm);
            e.a.clz_w(0, 0);
            e.store(i.rd, 0);
        }
        ThumbInstruction::Rbit(i) => {
            e.load(0, i.rm);
            e.a.rbit_w(0, 0);
            e.store(i.rd, 0);
        }
        ThumbInstruction::ReverseBytes(i) => {
            e.load(0, i.rm);
            match i.kind {
                ThumbReverseBytesKind::Word => e.a.rev_w(0, 0),
                ThumbReverseBytesKind::HalfwordWise => e.a.rev16_w(0, 0),
                ThumbReverseBytesKind::SignedHalfword => {
                    e.a.rev16_w(0, 0);
                    e.a.sxth_w(0, 0);
                }
            }
            e.store(i.rd, 0);
        }
        ThumbInstruction::ExtendWide(i) => {
            e.load(0, i.rm);
            if i.rotate != 0 {
                e.a.ror_w(0, 0, i.rotate * 8);
            }
            if i.kind == ThumbExtendKind::UnsignedByte16 || i.kind == ThumbExtendKind::SignedByte16 {
                if i.kind == ThumbExtendKind::SignedByte16 {
                    e.a.sbfx_w(2, 0, 0, 8);
                    e.a.sbfx_w(3, 0, 16, 8);
                } else {
                    e.a.ubfx_w(2, 0, 0, 8);
                    e.a.ubfx_w(3, 0, 16, 8);
                }
                if let Some(rn) = i.rn {
                    e.read(1, rn, next);
                    e.a.add_w(2, 2, 1);
                    e.a.lsr_w(1, 1, 16);
                    e.a.add_w(3, 3, 1);
                }
                e.a.bfi_w(2, 3, 16, 16);
                e.store(i.rd, 2);
            } else {
                match i.kind {
                    ThumbExtendKind::SignedHalfword => e.a.sxth_w(0, 0),
                    ThumbExtendKind::SignedByte => e.a.sxtb_w(0, 0),
                    ThumbExtendKind::UnsignedHalfword => e.a.uxth_w(0, 0),
                    _ => e.a.uxtb_w(0, 0),
                }
                if let Some(rn) = i.rn {
                    e.read(1, rn, next);
                    e.a.add_w(0, 1, 0);
                }
                e.store(i.rd, 0);
            }
        }
        ThumbInstruction::ShiftRegister(i) => {
            e.save_flags();
            e.read(0, i.rn, next);
            e.read(1, i.rm, next);
            register_shift(
                i.shift_type, 0, 1, 2,
                if i.sets_flags { Some(3) } else { None },
                e,
            );
            e.restore_flags();
            e.store(i.rd, 2);
            if i.sets_flags {
                e.set_nz(2, Carry::Register(3));
            }
        }
        ThumbInstruction::PackHalfword(i) => {
            e.read(0, i.rn, next);
            e.read(1, i.rm, next);
            if i.use_top_bottom {
                let amount = if i.shift_amount == 0 { 31 } else { usize::from(i.shift_amount).min(31) };
                e.a.asr_w(1, 1, amount);
                e.a.bfi_w(0, 1, 0, 16);
                e.store(i.rd, 0);
            } else {
                if i.shift_amount != 0 {
                    e.a.lsl_w(1, 1, usize::from(i.shift_amount));
                }
                e.a.bfi_w(1, 0, 0, 16);
                e.store(i.rd, 1);
            }
        }
        _ => panic!("unsupported Thumb form reached translation"),
    }

    let resumes = e.bind_resumes();
    e.bind(skip);
    if outcome == Outcome::Ended && (skip.is_some() || resumes) {
        e.jump(next, true);
    }
    outcome
}

fn emit_conditional_exit(condition: ARMCondition, target: u32, e: &mut BlockEmitter) {
    if condition == ARMCondition::Never {
        return;
    }
    let taken = e.jump_label(target, true);
    if condition == ARMCondition::Always {
        e.a.b(taken);
    } else {
        e.a.b_cond(a64_condition(condition), taken);
    }
}

/// `ShifterOperand.applyShift` for a shift fixed at translation time
pub fn shift_immediate(
    shift_type: ShiftType,
    value: usize,
    amount: u8,
    result: usize,
    carry: usize,
    e: &mut BlockEmitter,
) -> Carry {
    let n = usize::from(amount);
    match shift_type {
        ShiftType::Lsl => {
            if n == 0 {
                e.a.mov_w_reg(result, value);
                return Carry::Keep;
            }
            if n >= 32 {
                e.a.and_w_imm(carry, value, 1, 15);
                if n > 32 {
                    e.constant(carry, 0);
                }
                e.constant(result, 0);
                return Carry::Register(carry);
            }
            e.a.ubfx_w(carry, value, 32 - n, 1);
            e.a.lsl_w(result, value, n);
        }
        ShiftType::Lsr => {
            let effective = if n == 0 { 32 } else { n };
            if effective >= 32 {
                e.a.lsr_w(carry, value, 31);
                if effective > 32 {
                    e.constant(carry, 0);
                }
                e.constant(result, 0);
                return Carry::Register(carry);
            }
            e.a.ubfx_w(carry, value, effective - 1, 1);
            e.a.lsr_w(result, value, effective);
        }
        ShiftType::Asr => {
            let effective = if n == 0 { 32 } else { n };
            if effective >= 32 {
                e.a.lsr_w(carry, value, 31);
                e.a.asr_w(result, value, 31);
                return Carry::Register(carry);
            }
            e.a.ubfx_w(carry, value, effective - 1, 1);
            e.a.asr_w(result, value, effective);
        }
        ShiftType::Ror => {
            if n == 0 {
                e.carry_flag(16);
                e.a.and_w_imm(carry, value, 1, 15);
                e.a.lsr_w(result, value, 1);
                e.a.orr_w_shift(result, result, 16, Shift::Lsl, 31);
                return Carry::Register(carry);
            }
            e.a.ror_w(result, value, n % 32);
            e.a.lsr_w(carry, result, 31);
        }
    }
    Carry::Register(carry)
}

/// `ShifterOperand.applyRegisterSpecifiedShift`
pub fn register_shift(
    shift_type: ShiftType,
    value: usize,
    amount: usize,
    result: usize,
    carry: Option<usize>,
    e: &mut BlockEmitter,
) {
    e.a.and_w_imm(amount, amount, 0xFF, 15);
    match shift_type {
        ShiftType::Lsl => {
            e.a.lslv_w(result, value, amount);
            e.a.cmp_w_imm(amount, 32);
            e.a.csel_w(result, result, 31, a64_assembler::Condition::Lo);
            if let Some(carry) = carry {
                e.a.mov_w_reg(16, value);
                e.a.lslv_x(carry, 16, amount);
                e.a.ubfx_x(carry, carry, 32, 1);
                e.a.cmp_w_imm(amount, 33);
                e.a.csel_w(carry, carry, 31, a64_assembler::Condition::Lo);
            }
        }
        ShiftType::Lsr => {
            e.a.lsrv_w(result, value, amount);
            e.a.cmp_w_imm(amount, 32);
            e.a.csel_w(result, result, 31, a64_assembler::Condition::Lo);
            if let Some(carry) = carry {
                e.a.mov_w_reg(16, value);
                e.a.lsl_x(16, 16, 1);
                e.a.lsrv_x(carry, 16, amount);
                e.a.and_w_imm(carry, carry, 1, 15);
                e.a.cmp_w_imm(amount, 33);
                e.a.csel_w(carry, carry, 31, a64_assembler::Condition::Lo);
            }
        }
        ShiftType::Asr => {
            e.constant(17, 31);
            e.a.cmp_w_imm(amount, 31);
            e.a.csel_w(17, amount, 17, a64_assembler::Condition::Lo);
            e.a.asrv_w(result, value, 17);
            if let Some(carry) = carry {
                e.a.sxtw_x(16, value);
                e.a.lsl_x(16, 16, 1);
                e.constant(17, 63);
                e.a.cmp_w_imm(amount, 63);
                e.a.csel_w(17, amount, 17, a64_assembler::Condition::Lo);
                e.a.asrv_x(carry, 16, 17);
                e.a.and_w_imm(carry, carry, 1, 15);
            }
        }
        ShiftType::Ror => {
            e.a.rorv_w(result, value, amount);
            if let Some(carry) = carry {
                e.a.lsr_w(carry, result, 31);
            }
        }
    }
    if let Some(carry) = carry {
        e.a.ubfx_w(16, 13, 29, 1);
        e.a.cmp_w_imm(amount, 0);
        e.a.csel_w(carry, carry, 16, a64_assembler::Condition::Ne);
    }
}

use crate::a64_assembler;

fn emit_alu(i: &ThumbAluInstruction, conditional: bool, e: &mut BlockEmitter) {
    let sets_flags = !conditional;
    e.load(0, i.rdn);
    e.load(1, i.rm);
    match i.op {
        ThumbDataProcessingOp::And
        | ThumbDataProcessingOp::Eor
        | ThumbDataProcessingOp::Orr
        | ThumbDataProcessingOp::Bic
        | ThumbDataProcessingOp::Mvn
        | ThumbDataProcessingOp::Mul => {
            match i.op {
                ThumbDataProcessingOp::And => e.a.and_w(2, 0, 1),
                ThumbDataProcessingOp::Eor => e.a.eor_w(2, 0, 1),
                ThumbDataProcessingOp::Orr => e.a.orr_w(2, 0, 1),
                ThumbDataProcessingOp::Bic => e.a.bic_w(2, 0, 1),
                ThumbDataProcessingOp::Mvn => e.a.mvn_w(2, 1),
                _ => e.a.mul_w(2, 0, 1),
            }
            e.store(i.rdn, 2);
            if sets_flags {
                e.set_nz(2, Carry::Keep);
            }
        }
        ThumbDataProcessingOp::Tst => {
            e.a.and_w(2, 0, 1);
            e.set_nz(2, Carry::Keep);
        }
        ThumbDataProcessingOp::Lsl
        | ThumbDataProcessingOp::Lsr
        | ThumbDataProcessingOp::Asr
        | ThumbDataProcessingOp::Ror => {
            let shift_type = match i.op {
                ThumbDataProcessingOp::Lsl => ShiftType::Lsl,
                ThumbDataProcessingOp::Lsr => ShiftType::Lsr,
                ThumbDataProcessingOp::Asr => ShiftType::Asr,
                _ => ShiftType::Ror,
            };
            e.save_flags();
            register_shift(
                shift_type, 0, 1, 2,
                if sets_flags { Some(3) } else { None },
                e,
            );
            e.restore_flags();
            e.store(i.rdn, 2);
            if sets_flags {
                e.set_nz(2, Carry::Register(3));
            }
        }
        ThumbDataProcessingOp::Adc => {
            if sets_flags {
                e.a.adcs_w(2, 0, 1);
            } else {
                e.a.adc_w(2, 0, 1);
            }
            e.store(i.rdn, 2);
        }
        ThumbDataProcessingOp::Sbc => {
            if sets_flags {
                e.a.sbcs_w(2, 0, 1);
            } else {
                e.a.sbc_w(2, 0, 1);
            }
            e.store(i.rdn, 2);
        }
        ThumbDataProcessingOp::Rsb => {
            if sets_flags {
                e.a.subs_w(2, 31, 1);
            } else {
                e.a.neg_w(2, 1);
            }
            e.store(i.rdn, 2);
        }
        ThumbDataProcessingOp::Cmp => e.a.cmp_w_reg(0, 1),
        ThumbDataProcessingOp::Cmn => e.a.adds_w(31, 0, 1),
    }
}

fn emit_data_processing(
    op: ThumbModifiedImmediateOp,
    set_flags: bool,
    rn: usize,
    rd: usize,
    next: u32,
    e: &mut BlockEmitter,
    operand2: Dp2<'_>,
) -> Outcome {
    use ThumbModifiedImmediateOp::*;
    let is_comparison = set_flags
        && rd == 15
        && matches!(op, And | Eor | Add | Sub);
    let is_move = op == Orr && rn == 15;
    let is_mvn = op == Orn && rn == 15;
    e.read(0, rn, next);
    let carry = match operand2 {
        Dp2::Imm(i) => {
            e.constant(1, i.imm32);
            match i.immediate_carry_out {
                Some(value) => Carry::Constant(value),
                None => Carry::Keep,
            }
        }
        Dp2::Shifted(i) => {
            e.read(4, i.rm, next);
            shift_immediate(i.shift_type, 4, i.shift_amount, 1, 5, e)
        }
    };
    let mut arithmetic = true;
    match op {
        And => {
            e.a.and_w(2, 0, 1);
            arithmetic = false;
        }
        Bic => {
            e.a.bic_w(2, 0, 1);
            arithmetic = false;
        }
        Orr => {
            if is_move {
                e.a.mov_w_reg(2, 1);
            } else {
                e.a.orr_w(2, 0, 1);
            }
            arithmetic = false;
        }
        Orn => {
            if is_mvn {
                e.a.mvn_w(2, 1);
            } else {
                e.a.orn_w(2, 0, 1);
            }
            arithmetic = false;
        }
        Eor => {
            e.a.eor_w(2, 0, 1);
            arithmetic = false;
        }
        Add => {
            if set_flags {
                e.a.adds_w(2, 0, 1);
            } else {
                e.a.add_w(2, 0, 1);
            }
        }
        Adc => {
            if set_flags {
                e.a.adcs_w(2, 0, 1);
            } else {
                e.a.adc_w(2, 0, 1);
            }
        }
        Sbc => {
            if set_flags {
                e.a.sbcs_w(2, 0, 1);
            } else {
                e.a.sbc_w(2, 0, 1);
            }
        }
        Rsb => {
            if set_flags {
                e.a.subs_w(2, 1, 0);
            } else {
                e.a.sub_w(2, 1, 0);
            }
        }
        Sub => {
            if set_flags {
                e.a.subs_w(2, 0, 1);
            } else {
                e.a.sub_w(2, 0, 1);
            }
        }
    }
    if set_flags && !arithmetic {
        e.set_nz(2, carry);
    }
    if is_comparison {
        return Outcome::Continued;
    }
    if rd == 15 {
        e.a.and_w_imm(0, 2, 0xFFFF_FFFE, 15);
        e.constant(1, 1);
        e.jump_dynamic();
        return Outcome::Ended;
    }
    e.store(rd, 2);
    Outcome::Continued
}

fn emit_block_transfer(
    i: &ThumbBlockDataTransferInstruction,
    pc: u32,
    next: u32,
    it_state: u8,
    e: &mut BlockEmitter,
) -> Outcome {
    let count = i.register_list.count_ones() as usize;
    if count == 0 {
        return Outcome::Continued;
    }
    let size = (count * 4) as u32;
    let deopt = e.slow_path(pc, next, it_state);
    e.load(2, i.rn);
    if i.is_increment {
        e.a.mov_w_reg(1, 2);
    } else {
        e.a.add_w_any_imm(1, 2, 0u32.wrapping_sub(size), 15);
    }
    e.locate_run(1, size as usize, if i.is_load { Access::Read } else { Access::Write }, deopt);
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
                e.read(3, index, next);
                e.a.str_w_imm(3, 10, slot * 4);
            }
            slot += 1;
        }
    }
    if i.writeback {
        let value = if i.is_increment { size } else { 0u32.wrapping_sub(size) };
        e.a.add_w_any_imm(3, 2, value, 15);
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

#[allow(dead_code)]
fn _vector_operation_placeholder(_: VectorOperation) {}
