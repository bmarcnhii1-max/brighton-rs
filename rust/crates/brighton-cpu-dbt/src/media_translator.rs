//! `MediaTranslator`, ported from `engine/cpu/dbt/MediaTranslator.swift`.

use crate::a64_assembler::{Condition, Shift};
use crate::arm_instruction::ARMInstruction;
use crate::media::MediaInstruction;
use crate::block_emitter::BlockEmitter;
use crate::constants::{Context, Host};
use crate::media::MediaOperation;

pub fn is_supported(instruction: &ARMInstruction) -> bool {
    let i = match instruction {
        ARMInstruction::Media(i) => i,
        _ => return false,
    };
    if i.d == 15 || i.n == 15 {
        return false;
    }
    match &i.operation {
        MediaOperation::HalfwordMultiply { long, .. } => {
            i.m != 15 && (!long || (i.a != 15 && i.a != i.d))
        }
        MediaOperation::Saturate { .. } | MediaOperation::Saturate16 { .. } => true,
        _ => false,
    }
}

pub fn emit(i: &MediaInstruction, e: &mut BlockEmitter) {
    e.load(0, i.n);
    match &i.operation {
        MediaOperation::HalfwordMultiply { n_top, m_top, wide, long } => {
            e.load(1, i.m);
            e.a.sbfx_w(1, 1, if *m_top { 16 } else { 0 }, 16);
            if !*wide {
                e.a.sbfx_w(0, 0, if *n_top { 16 } else { 0 }, 16);
            }
            e.a.smaddl_x(2, 0, 1, 31);
            if *wide {
                e.a.asr_x(2, 2, 16);
            }
            if *long {
                e.load(3, i.a);
                e.load(4, i.d);
                e.a.orr_x_lsl(3, 3, 4, 32);
                e.a.add_x(2, 2, 3);
                e.store(i.a, 2);
                e.a.lsr_x(3, 2, 32);
                e.store(i.d, 3);
                return;
            }
            if i.a != 15 {
                e.load(3, i.a);
                e.a.sxtw_x(3, 3);
                e.a.add_x(2, 2, 3);
                e.a.sxtw_x(3, 2);
                e.a.eor_x(3, 3, 2);
                let fits = e.a.new_label();
                e.a.cbz_w(3, fits);
                set_q(e);
                e.a.bind(fits);
            }
            e.store(i.d, 2);
        }
        MediaOperation::Saturate { signed, bits, arithmetic_right, shift } => {
            if *arithmetic_right {
                e.a.asr_w(0, 0, (*shift).min(31));
            } else if *shift != 0 {
                e.a.lsl_w(0, 0, *shift);
            }
            e.save_flags();
            clamp(0, 1, *signed, *bits, e);
            update_q_if_changed(0, 1, e);
            e.restore_flags();
            e.store(i.d, 1);
        }
        MediaOperation::Saturate16 { signed, bits } => {
            e.save_flags();
            e.a.sbfx_w(5, 0, 16, 16);
            e.a.sxth_w(0, 0);
            clamp(0, 1, *signed, *bits, e);
            update_q_if_changed(0, 1, e);
            clamp(5, 6, *signed, *bits, e);
            update_q_if_changed(5, 6, e);
            e.a.bfi_w(1, 6, 16, 16);
            e.restore_flags();
            e.store(i.d, 1);
        }
        _ => panic!("unsupported media instruction"),
    }
}

fn clamp(source: usize, result: usize, signed: bool, bits: usize, e: &mut BlockEmitter) {
    let maximum: u32 = if signed {
        (1u32 << (bits - 1)) - 1
    } else if bits >= 32 {
        u32::MAX
    } else {
        (1u32 << bits) - 1
    };
    let minimum: u32 = if signed { 0u32.wrapping_sub(1u32 << (bits - 1)) } else { 0 };
    e.constant(2, maximum);
    e.constant(3, minimum);
    e.a.cmp_w_reg(source, 2);
    e.a.csel_w(result, source, 2, Condition::Le);
    e.a.cmp_w_reg(result, 3);
    e.a.csel_w(result, result, 3, Condition::Ge);
}

fn update_q_if_changed(source: usize, result: usize, e: &mut BlockEmitter) {
    e.a.cmp_w_reg(source, result);
    e.a.cset_w(4, Condition::Ne);
    e.a.ldr_w_imm(7, Host::CONTEXT, Context::CPSR_CONTROL);
    e.a.orr_w_shift(7, 7, 4, Shift::Lsl, 27);
    e.a.str_w_imm(7, Host::CONTEXT, Context::CPSR_CONTROL);
}

pub fn set_q(e: &mut BlockEmitter) {
    e.a.ldr_w_imm(4, Host::CONTEXT, Context::CPSR_CONTROL);
    e.a.orr_w_imm(4, 4, 1 << 27, 15);
    e.a.str_w_imm(4, Host::CONTEXT, Context::CPSR_CONTROL);
}

