//! `VectorTranslator`, ported from `engine/cpu/dbt/VectorTranslator.swift`.

use crate::a64_assembler::*;
use crate::arm_instruction::*;
use crate::block_emitter::{Access, BlockEmitter};
use crate::constants::{registers, Host};
use crate::neon::*;
use crate::shifter::ARMCondition;
use crate::vfp::{VFPDataProcessingInstruction, VFPOperation};

pub fn is_supported(instruction: &ARMInstruction) -> bool {
    match instruction {
        ARMInstruction::VfpDataProcessing(_) => true,
        ARMInstruction::ExtensionRegisterLoadStore(i) => {
            if !(i.register_count >= 1 && i.first_register + i.register_count <= 32) {
                return false;
            }
            if matches!(i.addressing, ExtensionRegisterLoadStoreAddressing::Offset { .. }) {
                return true;
            }
            i.rn != 15
        }
        ARMInstruction::VfpTwoRegisterTransfer(i) => {
            i.rt != 15 && i.rt2 != 15 && (i.is_double || i.extension_register < 31)
        }
        ARMInstruction::BitwiseExclusiveOr(_)
        | ARMInstruction::BitwiseOr(_)
        | ARMInstruction::IntegerAdd(_) => true,
        ARMInstruction::VectorExtract(i) => i.is_quad || i.byte_offset < 8,
        ARMInstruction::NeonModifiedImmediate(i) => {
            i.vd + if i.is_quad { 2 } else { 1 } <= 32
        }
        ARMInstruction::VectorShiftImmediate(i) => {
            if ![8, 16, 32].contains(&i.element_bits) {
                return false;
            }
            if i.direction == ShiftDirection::Right {
                (1..=i.element_bits).contains(&i.shift_amount)
            } else {
                i.shift_amount < i.element_bits
            }
        }
        ARMInstruction::ReverseElements(i) => {
            let group: usize = match i.group_size {
                VREVGroupSize::Bits64 => 64,
                VREVGroupSize::Bits32 => 32,
                VREVGroupSize::Bits16 => 16,
            };
            [8, 16, 32].contains(&i.element_bits) && i.element_bits < group
        }
        ARMInstruction::ElementLoadStore(i) => {
            if !(i.rn != 15 && i.register_count >= 1 && i.first_register + i.register_count <= 32) {
                return false;
            }
            if let ElementLoadStoreWriteback::Register(rm) = i.writeback {
                return rm != 15;
            }
            true
        }
        ARMInstruction::Neon(i) => is_supported_neon(i),
        ARMInstruction::NeonStructureLoadStore(i) => is_supported_structure(i),
        _ => false,
    }
}

pub fn condition_of(instruction: &ARMInstruction) -> Option<ARMCondition> {
    match instruction {
        ARMInstruction::VfpDataProcessing(i) => Some(i.condition),
        ARMInstruction::ExtensionRegisterLoadStore(i) => Some(i.condition),
        ARMInstruction::VfpTwoRegisterTransfer(i) => Some(i.condition),
        _ => {
            if is_supported(instruction) {
                Some(ARMCondition::Always)
            } else {
                None
            }
        }
    }
}

pub fn is_supported_coproc(i: &CoprocessorRegisterTransferInstruction) -> bool {
    if i.coprocessor != 10 && i.coprocessor != 11 {
        return false;
    }
    if i.coprocessor == 10 && i.opc1 == 0b111 {
        return i.is_load && i.crn == 0b0001;
    }
    if i.rt == 15 {
        return false;
    }
    if i.coprocessor == 10 {
        return i.opc1 == 0 && i.opc2 & 0b11 == 0 && i.crm == 0;
    }
    scalar_transfer(i).is_some()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ScalarTransfer {
    Element { register: usize, size: usize, lane: usize, signed: bool },
    Duplicate { register: usize, size: usize, quad: bool },
}

fn scalar_transfer(i: &CoprocessorRegisterTransferInstruction) -> Option<ScalarTransfer> {
    let register = ((i.opc2 >> 2 & 1) << 4) | i.crn;
    if !i.is_load && i.opc1 & 0b100 != 0 {
        let b = (i.opc1 >> 1) & 1;
        let e = i.opc2 & 1;
        let quad = i.opc1 & 1 != 0;
        let size = match (b, e) {
            (0, 0) => 32,
            (0, 1) => 16,
            (1, 0) => 8,
            _ => return None,
        };
        if quad && register & 1 != 0 {
            return None;
        }
        return Some(ScalarTransfer::Duplicate { register, size, quad });
    }
    let selector = ((i.opc1 & 0b11) << 2) | (i.opc2 & 0b11);
    let size: usize;
    let lane: usize;
    if selector & 0b1000 != 0 {
        size = 8;
        lane = selector & 0b111;
    } else if selector & 0b0001 != 0 {
        size = 16;
        lane = (selector >> 1) & 0b11;
    } else if selector & 0b0011 == 0 {
        size = 32;
        lane = (selector >> 2) & 1;
    } else {
        return None;
    }
    let unsigned = i.opc1 & 0b100 != 0;
    if i.is_load && unsigned && size == 32 {
        return None;
    }
    Some(ScalarTransfer::Element {
        register,
        size,
        lane,
        signed: i.is_load && !unsigned && size < 32,
    })
}

fn is_supported_neon(i: &NEONInstruction) -> bool {
    let esize = i.esize;
    let narrow = matches!(esize, 8 | 16 | 32);
    match i.operation {
        NEONOperation::Same(op) => match op {
            SameLengthOperation::Add | SameLengthOperation::Subtract => true,
            SameLengthOperation::SaturatingAdd | SameLengthOperation::SaturatingSubtract => narrow,
            SameLengthOperation::Multiply
            | SameLengthOperation::MultiplyAccumulate
            | SameLengthOperation::MultiplySubtract
            | SameLengthOperation::HalvingAdd
            | SameLengthOperation::RoundingHalvingAdd
            | SameLengthOperation::HalvingSubtract
            | SameLengthOperation::CompareGreater
            | SameLengthOperation::CompareGreaterOrEqual
            | SameLengthOperation::CompareEqual
            | SameLengthOperation::Test
            | SameLengthOperation::Maximum
            | SameLengthOperation::Minimum
            | SameLengthOperation::AbsoluteDifference
            | SameLengthOperation::AbsoluteDifferenceAccumulate => narrow,
            SameLengthOperation::PolynomialMultiply => esize == 8,
            SameLengthOperation::ShiftLeft | SameLengthOperation::RoundingShiftLeft => {
                narrow || (esize == 64 && i.is_quad && op == SameLengthOperation::ShiftLeft)
            }
            SameLengthOperation::PairwiseMaximum
            | SameLengthOperation::PairwiseMinimum
            | SameLengthOperation::PairwiseAdd => narrow && !i.is_quad,
            SameLengthOperation::And
            | SameLengthOperation::BitClear
            | SameLengthOperation::Or
            | SameLengthOperation::OrNot
            | SameLengthOperation::ExclusiveOr
            | SameLengthOperation::BitwiseSelect
            | SameLengthOperation::BitwiseInsertIfTrue
            | SameLengthOperation::BitwiseInsertIfFalse => true,
            SameLengthOperation::FloatAdd
            | SameLengthOperation::FloatSubtract
            | SameLengthOperation::FloatMultiply
            | SameLengthOperation::FloatAbsoluteDifference
            | SameLengthOperation::FloatMultiplyAccumulate
            | SameLengthOperation::FloatMultiplySubtract
            | SameLengthOperation::FloatMaximum
            | SameLengthOperation::FloatMinimum
            | SameLengthOperation::FloatCompareEqual
            | SameLengthOperation::FloatCompareGreaterOrEqual
            | SameLengthOperation::FloatCompareGreater
            | SameLengthOperation::FloatAbsoluteCompareGreaterOrEqual
            | SameLengthOperation::FloatAbsoluteCompareGreater => esize == 32,
            SameLengthOperation::FloatPairwiseAdd
            | SameLengthOperation::FloatPairwiseMaximum
            | SameLengthOperation::FloatPairwiseMinimum => esize == 32 && !i.is_quad,
            _ => false,
        },
        NEONOperation::Long(op) => match op {
            LongOperation::Add
            | LongOperation::Subtract
            | LongOperation::AbsoluteDifference
            | LongOperation::AbsoluteDifferenceAccumulate
            | LongOperation::Multiply
            | LongOperation::MultiplyAccumulate
            | LongOperation::MultiplySubtract => narrow,
            LongOperation::PolynomialMultiply => esize == 8,
            _ => false,
        },
        NEONOperation::Wide(_) | NEONOperation::NarrowHigh(_) => narrow,
        NEONOperation::ByScalar { op, index } => match op {
            ByScalarOperation::Multiply
            | ByScalarOperation::MultiplyAccumulate
            | ByScalarOperation::MultiplySubtract
            | ByScalarOperation::MultiplyLong
            | ByScalarOperation::MultiplyAccumulateLong
            | ByScalarOperation::MultiplySubtractLong => {
                (esize == 16 && index < 4) || (esize == 32 && index < 2)
            }
            ByScalarOperation::FloatMultiply
            | ByScalarOperation::FloatMultiplyAccumulate
            | ByScalarOperation::FloatMultiplySubtract => esize == 32 && index < 2,
            _ => false,
        },
        NEONOperation::Shift { op, amount } => match op {
            ShiftOperation::ShiftRight
            | ShiftOperation::ShiftRightAccumulate
            | ShiftOperation::ShiftRightInsert => {
                (narrow || (esize == 64 && i.is_quad)) && (1..=esize).contains(&amount)
            }
            ShiftOperation::RoundingShiftRight | ShiftOperation::RoundingShiftRightAccumulate => {
                narrow && (1..=esize).contains(&amount)
            }
            ShiftOperation::ShiftLeft | ShiftOperation::ShiftLeftInsert => {
                (narrow || (esize == 64 && i.is_quad)) && amount < esize
            }
            ShiftOperation::ShiftRightNarrow | ShiftOperation::RoundingShiftRightNarrow => {
                narrow && (1..=esize).contains(&amount)
            }
            ShiftOperation::SaturatingShiftRightNarrow
            | ShiftOperation::SaturatingRoundingShiftRightNarrow
            | ShiftOperation::SaturatingShiftRightUnsignedNarrow
            | ShiftOperation::SaturatingRoundingShiftRightUnsignedNarrow => {
                narrow && (1..=esize).contains(&amount)
            }
            ShiftOperation::SaturatingShiftLeft => narrow && amount < esize,
            ShiftOperation::ShiftLeftLong => narrow && amount < esize,
            _ => false,
        },
        NEONOperation::Misc(op) => match op {
            MiscOperation::Reverse64 => narrow,
            MiscOperation::Reverse32 => esize == 8 || esize == 16,
            MiscOperation::Reverse16 => esize == 8,
            MiscOperation::PairwiseAddLong
            | MiscOperation::PairwiseAddAccumulateLong
            | MiscOperation::CountLeadingSignBits
            | MiscOperation::CountLeadingZeros
            | MiscOperation::MoveNarrow
            | MiscOperation::ShiftLeftLongByElementSize => narrow,
            MiscOperation::CountOnes => esize == 8,
            MiscOperation::Not => true,
            MiscOperation::CompareGreaterThanZero { float }
            | MiscOperation::CompareGreaterOrEqualZero { float }
            | MiscOperation::CompareEqualZero { float }
            | MiscOperation::CompareLessOrEqualZero { float }
            | MiscOperation::CompareLessThanZero { float }
            | MiscOperation::Absolute { float }
            | MiscOperation::Negate { float } => if float { esize == 32 } else { narrow },
            MiscOperation::ConvertToFloat | MiscOperation::ConvertFromFloat => esize == 32,
            _ => false,
        },
        NEONOperation::TableLookup { extends, length } => !extends || length % 2 == 0,
        NEONOperation::DuplicateScalar { .. } => narrow,
    }
}

fn is_supported_structure(i: &NEONStructureLoadStoreInstruction) -> bool {
    if !(i.rn != 15 && i.elements >= 1 && matches!(i.esize, 8 | 16 | 32 | 64)) {
        return false;
    }
    match i.form {
        NEONStructureForm::Multiple { registers, .. } => {
            i.d + (registers - 1) + (i.elements - 1) * 2 + 1 <= 32
        }
        NEONStructureForm::SingleLane { index, .. } => {
            i.esize < 64
                && index < 64 / i.esize
                && i.d + (i.elements - 1) * 2 + 1 <= 32
        }
        NEONStructureForm::AllLanes { registers, .. } => {
            i.esize < 64 && i.d + (i.elements - 1) * 2 + registers <= 32
        }
    }
}

pub fn emit(
    instruction: &ARMInstruction,
    pc: u32,
    next: u32,
    it_state: u8,
    thumb: bool,
    e: &mut BlockEmitter,
) {
    match instruction {
        ARMInstruction::VfpDataProcessing(i) => emit_data_processing(i, e),
        ARMInstruction::ExtensionRegisterLoadStore(i) => {
            emit_load_store(i, pc, next, it_state, thumb, e)
        }
        ARMInstruction::VfpTwoRegisterTransfer(i) => emit_two_register_transfer(i, e),
        ARMInstruction::BitwiseExclusiveOr(i) => {
            emit_bitwise(VectorOperation::Eor, i.vd, i.vn, i.vm, i.is_quad, e)
        }
        ARMInstruction::BitwiseOr(i) => {
            emit_bitwise(VectorOperation::Orr, i.vd, i.vn, i.vm, i.is_quad, e)
        }
        ARMInstruction::IntegerAdd(i) => {
            let scale = if i.is_quad { 2 } else { 1 };
            emit_add(
                false,
                8usize << (i.size as usize),
                i.vd * scale,
                i.vn * scale,
                i.vm * scale,
                i.is_quad,
                e,
            );
        }
        ARMInstruction::VectorExtract(i) => {
            let scale = if i.is_quad { 2 } else { 1 };
            e.load_vector(1, i.vn * scale, i.is_quad);
            e.load_vector(2, i.vm * scale, i.is_quad);
            e.a.ext(i.is_quad, 0, 1, 2, i.byte_offset);
            e.store_vector(i.vd * scale, 0, i.is_quad);
        }
        ARMInstruction::VectorShiftImmediate(i) => {
            let scale = if i.is_quad { 2 } else { 1 };
            e.load_vector(1, i.vm * scale, i.is_quad);
            let op = if i.direction == ShiftDirection::Left {
                VectorShift::Shl
            } else if i.unsigned {
                VectorShift::Ushr
            } else {
                VectorShift::Sshr
            };
            e.a.vector_shift(op, i.is_quad, i.element_bits, i.shift_amount, 0, 1);
            e.store_vector(i.vd * scale, 0, i.is_quad);
        }
        ARMInstruction::ReverseElements(i) => {
            let scale = if i.is_quad { 2 } else { 1 };
            let op = match i.group_size {
                VREVGroupSize::Bits64 => VectorUnaryOperation::Rev64,
                VREVGroupSize::Bits32 => VectorUnaryOperation::Rev32,
                VREVGroupSize::Bits16 => VectorUnaryOperation::Rev16,
            };
            e.load_vector(1, i.vm * scale, i.is_quad);
            e.a.vector_unary(op, i.is_quad, size_field(i.element_bits), 0, 1);
            e.store_vector(i.vd * scale, 0, i.is_quad);
        }
        ARMInstruction::NeonModifiedImmediate(i) => emit_modified_immediate(i, e),
        ARMInstruction::ElementLoadStore(i) => emit_element_load_store(i, pc, next, it_state, e),
        ARMInstruction::Neon(i) => emit_neon(i, e),
        ARMInstruction::NeonStructureLoadStore(i) => {
            emit_structure_load_store(i, pc, next, it_state, e)
        }
        _ => panic!("not a translated vector instruction"),
    }
}

fn size_field(esize: usize) -> usize {
    match esize {
        8 => 0,
        16 => 1,
        32 => 2,
        _ => 3,
    }
}

fn load_float(v: usize, index: usize, double: bool, e: &mut BlockEmitter) {
    if double {
        e.load_d(v, index);
    } else {
        e.load_s(v, index);
    }
}

fn store_float(index: usize, v: usize, double: bool, e: &mut BlockEmitter) {
    if double {
        e.store_d(index, v);
    } else {
        e.store_s(index, v);
    }
}

fn s_offset(s: usize) -> usize {
    registers::EXTENSION_OFFSET + 4 * s
}

fn d_offset(d: usize) -> usize {
    registers::EXTENSION_OFFSET + 8 * d
}

fn binary_float(e: &mut BlockEmitter, op: FloatOperation, double: bool, i: &VFPDataProcessingInstruction) {
    load_float(1, i.n, double, e);
    load_float(2, i.m, double, e);
    e.a.float_op(op, double, 0, 1, 2);
    store_float(i.d, 0, double, e);
}

fn unary_float(e: &mut BlockEmitter, op: FloatOperation, double: bool, i: &VFPDataProcessingInstruction) {
    load_float(1, i.m, double, e);
    e.a.float_op(op, double, 0, 1, 0);
    store_float(i.d, 0, double, e);
}

fn emit_data_processing(i: &VFPDataProcessingInstruction, e: &mut BlockEmitter) {
    let double = i.is_double;
    match &i.operation {
        VFPOperation::MultiplyAccumulate { negate_product, negate_accumulator } => {
            load_float(1, i.n, double, e);
            load_float(2, i.m, double, e);
            e.a.float_op(FloatOperation::Mul, double, 1, 1, 2);
            if *negate_product {
                e.a.float_op(FloatOperation::Neg, double, 1, 1, 0);
            }
            load_float(0, i.d, double, e);
            if *negate_accumulator {
                e.a.float_op(FloatOperation::Neg, double, 0, 0, 0);
            }
            e.a.float_op(FloatOperation::Add, double, 0, 0, 1);
            store_float(i.d, 0, double, e);
        }
        VFPOperation::Multiply => binary_float(e, FloatOperation::Mul, double, i),
        VFPOperation::NegatedMultiply => binary_float(e, FloatOperation::Nmul, double, i),
        VFPOperation::Add => binary_float(e, FloatOperation::Add, double, i),
        VFPOperation::Subtract => binary_float(e, FloatOperation::Sub, double, i),
        VFPOperation::Divide => binary_float(e, FloatOperation::Div, double, i),
        VFPOperation::MoveImmediate(bits) => {
            if double {
                e.a.mov_x_imm(0, *bits);
                e.a.str_x_imm(0, Host::REGISTERS, d_offset(i.d));
            } else {
                e.a.mov_w_imm(0, *bits as u32);
                e.a.str_w_imm(0, Host::REGISTERS, s_offset(i.d));
            }
        }
        VFPOperation::Move => {
            if double {
                e.a.ldr_x_imm(0, Host::REGISTERS, d_offset(i.m));
                e.a.str_x_imm(0, Host::REGISTERS, d_offset(i.d));
            } else {
                e.a.ldr_w_imm(0, Host::REGISTERS, s_offset(i.m));
                e.a.str_w_imm(0, Host::REGISTERS, s_offset(i.d));
            }
        }
        VFPOperation::Absolute => unary_float(e, FloatOperation::Abs, double, i),
        VFPOperation::Negate => unary_float(e, FloatOperation::Neg, double, i),
        VFPOperation::SquareRoot => unary_float(e, FloatOperation::Sqrt, double, i),
        VFPOperation::Compare { with_zero } => {
            load_float(1, i.d, double, e);
            if !*with_zero {
                load_float(2, i.m, double, e);
            }
            e.save_flags();
            e.a.fcmp(double, 1, if *with_zero { None } else { Some(2) });
            e.a.mrs_nzcv(14);
            e.restore_flags();
            e.a.ldr_w_imm(9, Host::REGISTERS, registers::FPSCR_OFFSET);
            e.a.and_w_imm(9, 9, 0x0FFF_FFFF, 15);
            e.a.orr_w(9, 9, 14);
            e.a.str_w_imm(9, Host::REGISTERS, registers::FPSCR_OFFSET);
        }
        VFPOperation::ConvertPrecision => {
            load_float(1, i.m, double, e);
            e.a.fcvt(!double, 0, 1);
            store_float(i.d, 0, !double, e);
        }
        VFPOperation::ConvertFromInteger { signed } => {
            e.a.ldr_w_imm(0, Host::REGISTERS, s_offset(i.m));
            e.a.convert(
                if *signed { Conversion::Scvtf } else { Conversion::Ucvtf },
                double, 0, 0,
            );
            store_float(i.d, 0, double, e);
        }
        VFPOperation::ConvertToInteger { signed, round_toward_zero } => {
            load_float(1, i.m, double, e);
            let op = if *round_toward_zero {
                if *signed { Conversion::Fcvtzs } else { Conversion::Fcvtzu }
            } else if *signed {
                Conversion::Fcvtns
            } else {
                Conversion::Fcvtnu
            };
            e.a.convert(op, double, 0, 1);
            e.a.str_w_imm(0, Host::REGISTERS, s_offset(i.d));
        }
    }
}

fn emit_load_store(
    i: &ExtensionRegisterLoadStoreInstruction,
    pc: u32,
    next: u32,
    it_state: u8,
    thumb: bool,
    e: &mut BlockEmitter,
) {
    let slow = e.slow_path(pc, next, it_state);
    if i.rn == 15 {
        e.constant(2, (pc.wrapping_add(if thumb { 4 } else { 8 })) & !3);
    } else {
        e.load(2, i.rn);
    }
    let span = (i.word_count as u32) * 4;
    match i.addressing {
        ExtensionRegisterLoadStoreAddressing::Offset { offset, add } => {
            let value = if add { offset } else { 0u32.wrapping_sub(offset) };
            e.a.add_w_any_imm(3, 2, value, 15);
        }
        ExtensionRegisterLoadStoreAddressing::IncrementAfter { .. } => e.a.mov_w_reg(3, 2),
        ExtensionRegisterLoadStoreAddressing::DecrementBefore => {
            e.a.add_w_any_imm(3, 2, 0u32.wrapping_sub(span), 15);
        }
    }
    let size = if i.is_double { 8 } else { 4 };
    let bytes = i.register_count * size;
    let file = registers::EXTENSION_OFFSET + i.first_register * size;
    if bytes == 4 {
        if i.is_load {
            e.load_memory(0, 3, 4, false, slow);
            e.a.str_w_imm(0, Host::REGISTERS, file);
        } else {
            e.a.ldr_w_imm(0, Host::REGISTERS, file);
            e.store_memory(0, 3, 4, slow);
        }
    } else {
        e.locate_run(3, bytes, if i.is_load { Access::Read } else { Access::Write }, slow);
        copy(bytes, file, i.is_load, e);
    }
    match i.addressing {
        ExtensionRegisterLoadStoreAddressing::IncrementAfter { writeback: true } => {
            e.a.add_w_any_imm(4, 2, span, 15);
            e.store(i.rn, 4);
        }
        ExtensionRegisterLoadStoreAddressing::DecrementBefore => {
            e.store(i.rn, 3);
        }
        _ => {}
    }
}

fn copy(bytes: usize, file: usize, load: bool, e: &mut BlockEmitter) {
    let mut offset = 0;
    while offset < bytes {
        if file % 8 == 0 && offset % 8 == 0 && bytes - offset >= 8 {
            if load {
                e.a.ldr_x_imm(0, 10, offset);
                e.a.str_x_imm(0, Host::REGISTERS, file + offset);
            } else {
                e.a.ldr_x_imm(0, Host::REGISTERS, file + offset);
                e.a.str_x_imm(0, 10, offset);
            }
            offset += 8;
        } else {
            if load {
                e.a.ldr_w_imm(0, 10, offset);
                e.a.str_w_imm(0, Host::REGISTERS, file + offset);
            } else {
                e.a.ldr_w_imm(0, Host::REGISTERS, file + offset);
                e.a.str_w_imm(0, 10, offset);
            }
            offset += 4;
        }
    }
}

fn emit_two_register_transfer(i: &VFPTwoRegisterTransferInstruction, e: &mut BlockEmitter) {
    let file = if i.is_double {
        d_offset(i.extension_register)
    } else {
        s_offset(i.extension_register)
    };
    if i.to_core {
        e.a.ldr_w_imm(0, Host::REGISTERS, file);
        e.a.ldr_w_imm(1, Host::REGISTERS, file + 4);
        e.store(i.rt, 0);
        e.store(i.rt2, 1);
    } else {
        e.load(0, i.rt);
        e.load(1, i.rt2);
        e.a.str_w_imm(0, Host::REGISTERS, file);
        e.a.str_w_imm(1, Host::REGISTERS, file + 4);
    }
}

pub fn emit_register_transfer(i: &CoprocessorRegisterTransferInstruction, e: &mut BlockEmitter) {
    if i.coprocessor == 10 && i.opc1 == 0b111 {
        e.a.ldr_w_imm(0, Host::REGISTERS, registers::FPSCR_OFFSET);
        if i.rt == 15 {
            e.a.and_w_imm(0, 0, 0xF000_0000, 15);
            e.a.msr_nzcv(0);
        } else {
            e.store(i.rt, 0);
        }
        return;
    }
    if i.coprocessor == 10 {
        let s = (i.crn << 1) | (i.opc2 >> 2 & 1);
        if i.is_load {
            e.a.ldr_w_imm(0, Host::REGISTERS, s_offset(s));
            e.store(i.rt, 0);
        } else {
            e.load(0, i.rt);
            e.a.str_w_imm(0, Host::REGISTERS, s_offset(s));
        }
        return;
    }
    match scalar_transfer(i).unwrap() {
        ScalarTransfer::Element { register, size, lane, signed } => {
            let offset = d_offset(register) + lane * size / 8;
            if i.is_load {
                match (size, signed) {
                    (8, false) => e.a.ldrb_w_imm(0, Host::REGISTERS, offset),
                    (8, true) => e.a.ldrsb_w_imm(0, Host::REGISTERS, offset),
                    (16, false) => e.a.ldrh_w_imm(0, Host::REGISTERS, offset),
                    (16, true) => e.a.ldrsh_w_imm(0, Host::REGISTERS, offset),
                    _ => e.a.ldr_w_imm(0, Host::REGISTERS, offset),
                }
                e.store(i.rt, 0);
            } else {
                e.load(0, i.rt);
                match size {
                    8 => e.a.strb_w_imm(0, Host::REGISTERS, offset),
                    16 => e.a.strh_w_imm(0, Host::REGISTERS, offset),
                    _ => e.a.str_w_imm(0, Host::REGISTERS, offset),
                }
            }
        }
        ScalarTransfer::Duplicate { register, size, quad } => {
            e.load(0, i.rt);
            e.a.dup_general(quad, 0, 0, size / 8);
            e.store_vector(register, 0, quad);
        }
    }
}

fn emit_bitwise(
    op: VectorOperation,
    d: usize,
    n: usize,
    m: usize,
    quad: bool,
    e: &mut BlockEmitter,
) {
    let scale = if quad { 2 } else { 1 };
    e.load_vector(1, n * scale, quad);
    e.load_vector(2, m * scale, quad);
    e.a.vector3(op, quad, 0, 0, 1, 2);
    e.store_vector(d * scale, 0, quad);
}

fn emit_add(
    subtract: bool,
    esize: usize,
    d: usize,
    n: usize,
    m: usize,
    quad: bool,
    e: &mut BlockEmitter,
) {
    e.load_vector(1, n, quad);
    e.load_vector(2, m, quad);
    if esize == 64 && !quad {
        if subtract {
            e.a.sub_scalar_d(0, 1, 2);
        } else {
            e.a.add_scalar_d(0, 1, 2);
        }
    } else {
        e.a.vector3(
            if subtract { VectorOperation::Sub } else { VectorOperation::Add },
            quad,
            size_field(esize),
            0,
            1,
            2,
        );
    }
    e.store_vector(d, 0, quad);
}

fn emit_modified_immediate(i: &NEONModifiedImmediateInstruction, e: &mut BlockEmitter) {
    e.a.mov_x_imm(1, i.imm64);
    let count = if i.is_quad { 2 } else { 1 };
    for register in i.vd..(i.vd + count) {
        let offset = d_offset(register);
        match i.operation {
            NEONModifiedImmediateOperation::Move => e.a.str_x_imm(1, Host::REGISTERS, offset),
            NEONModifiedImmediateOperation::MoveNot => {
                e.a.mov_x_imm(0, !i.imm64);
                e.a.str_x_imm(0, Host::REGISTERS, offset);
            }
            NEONModifiedImmediateOperation::Orr => {
                e.a.ldr_x_imm(0, Host::REGISTERS, offset);
                e.a.orr_x_lsl(0, 0, 1, 0);
                e.a.str_x_imm(0, Host::REGISTERS, offset);
            }
            NEONModifiedImmediateOperation::Bic => {
                e.a.ldr_x_imm(0, Host::REGISTERS, offset);
                e.a.bic_x(0, 0, 1);
                e.a.str_x_imm(0, Host::REGISTERS, offset);
            }
        }
    }
}

fn emit_element_load_store(
    i: &ElementLoadStoreInstruction,
    pc: u32,
    next: u32,
    it_state: u8,
    e: &mut BlockEmitter,
) {
    let slow = e.slow_path(pc, next, it_state);
    e.load(2, i.rn);
    let bytes = i.register_count * 8;
    e.locate_run(2, bytes, if i.is_load { Access::Read } else { Access::Write }, slow);
    copy(bytes, d_offset(i.first_register), i.is_load, e);
    match i.writeback {
        ElementLoadStoreWriteback::None => {}
        ElementLoadStoreWriteback::ByTransferSize => {
            e.a.add_w_imm(4, 2, bytes as u32);
            e.store(i.rn, 4);
        }
        ElementLoadStoreWriteback::Register(rm) => {
            e.load(4, rm);
            e.a.add_w(4, 2, 4);
            e.store(i.rn, 4);
        }
    }
}

fn emit_structure_load_store(
    i: &NEONStructureLoadStoreInstruction,
    pc: u32,
    next: u32,
    it_state: u8,
    e: &mut BlockEmitter,
) {
    let slow = e.slow_path(pc, next, it_state);
    let ebytes = i.esize / 8;
    e.load(2, i.rn);
    let transferred: usize;
    match i.form {
        NEONStructureForm::Multiple { registers, spacing } => {
            if i.elements == 1 {
                transferred = registers * 8;
                e.locate_run(2, transferred, if i.is_load { Access::Read } else { Access::Write }, slow);
                copy(transferred, d_offset(i.d), i.is_load, e);
            } else {
                transferred = registers * i.elements * 8;
                e.locate_run(2, transferred, if i.is_load { Access::Read } else { Access::Write }, slow);
                for r in 0..registers {
                    if !i.is_load {
                        for k in 0..i.elements {
                            e.load_d(k, i.d + r + k * spacing);
                        }
                    }
                    e.a.structure_multiple(i.elements, i.is_load, i.esize, 0, 10);
                    if i.is_load {
                        for k in 0..i.elements {
                            e.store_d(i.d + r + k * spacing, k);
                        }
                    }
                    if r + 1 < registers {
                        e.a.add_x_imm(10, 10, (i.elements * 8) as u32);
                    }
                }
            }
        }
        NEONStructureForm::SingleLane { index, spacing } => {
            if i.elements == 1 {
                transferred = ebytes;
                let file = d_offset(i.d) + index * ebytes;
                if i.is_load {
                    e.load_memory(0, 2, ebytes, false, slow);
                    match ebytes {
                        1 => e.a.strb_w_imm(0, Host::REGISTERS, file),
                        2 => e.a.strh_w_imm(0, Host::REGISTERS, file),
                        _ => e.a.str_w_imm(0, Host::REGISTERS, file),
                    }
                } else {
                    match ebytes {
                        1 => e.a.ldrb_w_imm(0, Host::REGISTERS, file),
                        2 => e.a.ldrh_w_imm(0, Host::REGISTERS, file),
                        _ => e.a.ldr_w_imm(0, Host::REGISTERS, file),
                    }
                    e.store_memory(0, 2, ebytes, slow);
                }
            } else {
                transferred = ebytes * i.elements;
                e.locate_run(2, transferred, if i.is_load { Access::Read } else { Access::Write }, slow);
                for k in 0..i.elements {
                    e.load_d(k, i.d + k * spacing);
                }
                e.a.structure_lane(i.elements, i.is_load, i.esize, index, 0, 10);
                if i.is_load {
                    for k in 0..i.elements {
                        e.store_d(i.d + k * spacing, k);
                    }
                }
            }
        }
        NEONStructureForm::AllLanes { spacing, registers } => {
            if i.elements == 1 {
                transferred = ebytes;
                e.load_memory(0, 2, ebytes, false, slow);
                e.a.dup_general(false, 0, 0, ebytes);
                for r in 0..registers {
                    e.store_d(i.d + r, 0);
                }
            } else {
                transferred = ebytes * i.elements;
                e.locate_run(2, transferred, Access::Read, slow);
                e.a.structure_replicate(i.elements, i.esize, 0, 10);
                for k in 0..i.elements {
                    for r in 0..registers {
                        e.store_d(i.d + k * spacing + r, k);
                    }
                }
            }
        }
    }
    match i.rm {
        15 => {}
        13 => {
            e.a.add_w_imm(4, 2, transferred as u32);
            e.store(i.rn, 4);
        }
        _ => {
            e.load(4, i.rm);
            e.a.add_w(4, 2, 4);
            e.store(i.rn, 4);
        }
    }
}

fn same_op(
    e: &mut BlockEmitter,
    i: &NEONInstruction,
    op: VectorOperation,
    accumulate: bool,
    with_size: bool,
) {
    let q = i.is_quad;
    let size = size_field(i.esize);
    e.load_vector(1, i.n, q);
    e.load_vector(2, i.m, q);
    if accumulate {
        e.load_vector(0, i.d, q);
    }
    e.a.vector3(op, q, if with_size { size } else { 0 }, 0, 1, 2);
    e.store_vector(i.d, 0, q);
}

fn unary_op(
    e: &mut BlockEmitter,
    i: &NEONInstruction,
    op: VectorUnaryOperation,
    size: usize,
    accumulate: bool,
) {
    let q = i.is_quad;
    e.load_vector(1, i.m, q);
    if accumulate {
        e.load_vector(0, i.d, q);
    }
    e.a.vector_unary(op, q, size, 0, 1);
    e.store_vector(i.d, 0, q);
}

fn emit_neon(i: &NEONInstruction, e: &mut BlockEmitter) {
    let q = i.is_quad;
    let size = size_field(i.esize);
    let esize = i.esize;
    let u = i.unsigned;

    match i.operation {
        NEONOperation::Same(op) => match op {
            SameLengthOperation::Add => emit_add(false, esize, i.d, i.n, i.m, q, e),
            SameLengthOperation::Subtract => emit_add(true, esize, i.d, i.n, i.m, q, e),
            SameLengthOperation::SaturatingAdd => {
                e.begin_saturation();
                same_op(e, i, if u { VectorOperation::Uqadd } else { VectorOperation::Sqadd }, false, true);
                e.end_saturation();
            }
            SameLengthOperation::SaturatingSubtract => {
                e.begin_saturation();
                same_op(e, i, if u { VectorOperation::Uqsub } else { VectorOperation::Sqsub }, false, true);
                e.end_saturation();
            }
            SameLengthOperation::Multiply => same_op(e, i, VectorOperation::Mul, false, true),
            SameLengthOperation::PolynomialMultiply => same_op(e, i, VectorOperation::Pmul, false, true),
            SameLengthOperation::MultiplyAccumulate => same_op(e, i, VectorOperation::Mla, true, true),
            SameLengthOperation::MultiplySubtract => same_op(e, i, VectorOperation::Mls, true, true),
            SameLengthOperation::HalvingAdd => {
                same_op(e, i, if u { VectorOperation::Uhadd } else { VectorOperation::Shadd }, false, true)
            }
            SameLengthOperation::RoundingHalvingAdd => {
                same_op(e, i, if u { VectorOperation::Urhadd } else { VectorOperation::Srhadd }, false, true)
            }
            SameLengthOperation::HalvingSubtract => {
                same_op(e, i, if u { VectorOperation::Uhsub } else { VectorOperation::Shsub }, false, true)
            }
            SameLengthOperation::CompareGreater => {
                same_op(e, i, if u { VectorOperation::Cmhi } else { VectorOperation::Cmgt }, false, true)
            }
            SameLengthOperation::CompareGreaterOrEqual => {
                same_op(e, i, if u { VectorOperation::Cmhs } else { VectorOperation::Cmge }, false, true)
            }
            SameLengthOperation::CompareEqual => same_op(e, i, VectorOperation::Cmeq, false, true),
            SameLengthOperation::Test => same_op(e, i, VectorOperation::Cmtst, false, true),
            SameLengthOperation::Maximum => {
                same_op(e, i, if u { VectorOperation::Umax } else { VectorOperation::Smax }, false, true)
            }
            SameLengthOperation::Minimum => {
                same_op(e, i, if u { VectorOperation::Umin } else { VectorOperation::Smin }, false, true)
            }
            SameLengthOperation::AbsoluteDifference => {
                same_op(e, i, if u { VectorOperation::Uabd } else { VectorOperation::Sabd }, false, true)
            }
            SameLengthOperation::AbsoluteDifferenceAccumulate => {
                same_op(e, i, if u { VectorOperation::Uaba } else { VectorOperation::Saba }, true, true)
            }
            SameLengthOperation::PairwiseMaximum => {
                same_op(e, i, if u { VectorOperation::Umaxp } else { VectorOperation::Smaxp }, false, true)
            }
            SameLengthOperation::PairwiseMinimum => {
                same_op(e, i, if u { VectorOperation::Uminp } else { VectorOperation::Sminp }, false, true)
            }
            SameLengthOperation::PairwiseAdd => same_op(e, i, VectorOperation::Addp, false, true),
            SameLengthOperation::ShiftLeft | SameLengthOperation::RoundingShiftLeft => {
                e.load_vector(1, i.m, q);
                e.load_vector(2, i.n, q);
                let rounding = op == SameLengthOperation::RoundingShiftLeft;
                e.a.vector3(
                    if rounding {
                        if u { VectorOperation::Urshl } else { VectorOperation::Srshl }
                    } else if u {
                        VectorOperation::Ushl
                    } else {
                        VectorOperation::Sshl
                    },
                    q, size, 0, 1, 2,
                );
                e.store_vector(i.d, 0, q);
            }
            SameLengthOperation::And => same_op(e, i, VectorOperation::And, false, false),
            SameLengthOperation::BitClear => same_op(e, i, VectorOperation::Bic, false, false),
            SameLengthOperation::Or => same_op(e, i, VectorOperation::Orr, false, false),
            SameLengthOperation::OrNot => same_op(e, i, VectorOperation::Orn, false, false),
            SameLengthOperation::ExclusiveOr => same_op(e, i, VectorOperation::Eor, false, false),
            SameLengthOperation::BitwiseSelect => same_op(e, i, VectorOperation::Bsl, true, false),
            SameLengthOperation::BitwiseInsertIfTrue => same_op(e, i, VectorOperation::Bit, true, false),
            SameLengthOperation::BitwiseInsertIfFalse => same_op(e, i, VectorOperation::Bif, true, false),
            SameLengthOperation::FloatAdd => same_op(e, i, VectorOperation::Fadd, false, false),
            SameLengthOperation::FloatSubtract => same_op(e, i, VectorOperation::Fsub, false, false),
            SameLengthOperation::FloatMultiply => same_op(e, i, VectorOperation::Fmul, false, false),
            SameLengthOperation::FloatAbsoluteDifference => same_op(e, i, VectorOperation::Fabd, false, false),
            SameLengthOperation::FloatPairwiseAdd => same_op(e, i, VectorOperation::Faddp, false, false),
            SameLengthOperation::FloatMaximum => same_op(e, i, VectorOperation::Fmax, false, false),
            SameLengthOperation::FloatMinimum => same_op(e, i, VectorOperation::Fmin, false, false),
            SameLengthOperation::FloatPairwiseMaximum => same_op(e, i, VectorOperation::Fmaxp, false, false),
            SameLengthOperation::FloatPairwiseMinimum => same_op(e, i, VectorOperation::Fminp, false, false),
            SameLengthOperation::FloatCompareEqual => same_op(e, i, VectorOperation::Fcmeq, false, false),
            SameLengthOperation::FloatCompareGreaterOrEqual => {
                same_op(e, i, VectorOperation::Fcmge, false, false)
            }
            SameLengthOperation::FloatCompareGreater => same_op(e, i, VectorOperation::Fcmgt, false, false),
            SameLengthOperation::FloatAbsoluteCompareGreaterOrEqual => {
                same_op(e, i, VectorOperation::Facge, false, false)
            }
            SameLengthOperation::FloatAbsoluteCompareGreater => {
                same_op(e, i, VectorOperation::Facgt, false, false)
            }
            SameLengthOperation::FloatMultiplyAccumulate
            | SameLengthOperation::FloatMultiplySubtract => {
                e.load_vector(1, i.n, q);
                e.load_vector(2, i.m, q);
                e.load_vector(0, i.d, q);
                e.a.vector3(VectorOperation::Fmul, q, 0, 3, 1, 2);
                e.a.vector3(
                    if op == SameLengthOperation::FloatMultiplyAccumulate {
                        VectorOperation::Fadd
                    } else {
                        VectorOperation::Fsub
                    },
                    q, 0, 0, 0, 3,
                );
                e.store_vector(i.d, 0, q);
            }
            _ => panic!("unsupported"),
        },
        NEONOperation::Long(op) => {
            let a64: VectorOperation;
            let mut accumulate = false;
            match op {
                LongOperation::Add => a64 = if u { VectorOperation::Uaddl } else { VectorOperation::Saddl },
                LongOperation::Subtract => a64 = if u { VectorOperation::Usubl } else { VectorOperation::Ssubl },
                LongOperation::AbsoluteDifference => {
                    a64 = if u { VectorOperation::Uabdl } else { VectorOperation::Sabdl }
                }
                LongOperation::AbsoluteDifferenceAccumulate => {
                    a64 = if u { VectorOperation::Uabal } else { VectorOperation::Sabal };
                    accumulate = true;
                }
                LongOperation::Multiply => a64 = if u { VectorOperation::Umull } else { VectorOperation::Smull },
                LongOperation::MultiplyAccumulate => {
                    a64 = if u { VectorOperation::Umlal } else { VectorOperation::Smlal };
                    accumulate = true;
                }
                LongOperation::MultiplySubtract => {
                    a64 = if u { VectorOperation::Umlsl } else { VectorOperation::Smlsl };
                    accumulate = true;
                }
                LongOperation::PolynomialMultiply => a64 = VectorOperation::Pmull,
                _ => panic!("unsupported"),
            }
            e.load_d(1, i.n);
            e.load_d(2, i.m);
            if accumulate {
                e.load_vector(0, i.d, true);
            }
            e.a.vector3(a64, false, size, 0, 1, 2);
            e.store_vector(i.d, 0, true);
        }
        NEONOperation::Wide(op) => {
            e.load_vector(1, i.n, true);
            e.load_d(2, i.m);
            let a64 = match op {
                WideOperation::Add => if u { VectorOperation::Uaddw } else { VectorOperation::Saddw },
                WideOperation::Subtract => if u { VectorOperation::Usubw } else { VectorOperation::Ssubw },
            };
            e.a.vector3(a64, false, size, 0, 1, 2);
            e.store_vector(i.d, 0, true);
        }
        NEONOperation::NarrowHigh(op) => {
            let a64 = match op {
                NarrowHighOperation::Add => VectorOperation::Addhn,
                NarrowHighOperation::RoundingAdd => VectorOperation::Raddhn,
                NarrowHighOperation::Subtract => VectorOperation::Subhn,
                NarrowHighOperation::RoundingSubtract => VectorOperation::Rsubhn,
            };
            e.load_vector(1, i.n, true);
            e.load_vector(2, i.m, true);
            e.a.vector3(a64, false, size, 0, 1, 2);
            e.store_d(i.d, 0);
        }
        NEONOperation::ByScalar { op, index } => {
            e.load_d(2, i.m);
            match op {
                ByScalarOperation::Multiply
                | ByScalarOperation::MultiplyAccumulate
                | ByScalarOperation::MultiplySubtract => {
                    e.load_vector(1, i.n, q);
                    if op != ByScalarOperation::Multiply {
                        e.load_vector(0, i.d, q);
                    }
                    let a64 = if op == ByScalarOperation::Multiply {
                        VectorByElement::Mul
                    } else if op == ByScalarOperation::MultiplyAccumulate {
                        VectorByElement::Mla
                    } else {
                        VectorByElement::Mls
                    };
                    e.a.vector_element(a64, q, size, 0, 1, 2, index);
                    e.store_vector(i.d, 0, q);
                }
                ByScalarOperation::FloatMultiply => {
                    e.load_vector(1, i.n, q);
                    e.a.vector_element(VectorByElement::Fmul, q, 2, 0, 1, 2, index);
                    e.store_vector(i.d, 0, q);
                }
                ByScalarOperation::FloatMultiplyAccumulate
                | ByScalarOperation::FloatMultiplySubtract => {
                    e.load_vector(1, i.n, q);
                    e.load_vector(0, i.d, q);
                    e.a.vector_element(VectorByElement::Fmul, q, 2, 3, 1, 2, index);
                    e.a.vector3(
                        if op == ByScalarOperation::FloatMultiplyAccumulate {
                            VectorOperation::Fadd
                        } else {
                            VectorOperation::Fsub
                        },
                        q, 0, 0, 0, 3,
                    );
                    e.store_vector(i.d, 0, q);
                }
                ByScalarOperation::MultiplyLong
                | ByScalarOperation::MultiplyAccumulateLong
                | ByScalarOperation::MultiplySubtractLong => {
                    e.load_d(1, i.n);
                    if op != ByScalarOperation::MultiplyLong {
                        e.load_vector(0, i.d, true);
                    }
                    let a64 = match op {
                        ByScalarOperation::MultiplyLong => {
                            if u { VectorByElement::Umull } else { VectorByElement::Smull }
                        }
                        ByScalarOperation::MultiplyAccumulateLong => {
                            if u { VectorByElement::Umlal } else { VectorByElement::Smlal }
                        }
                        _ => if u { VectorByElement::Umlsl } else { VectorByElement::Smlsl },
                    };
                    e.a.vector_element(a64, false, size, 0, 1, 2, index);
                    e.store_vector(i.d, 0, true);
                }
                _ => panic!("unsupported"),
            }
        }
        NEONOperation::Shift { op, amount } => match op {
            ShiftOperation::ShiftRightNarrow | ShiftOperation::RoundingShiftRightNarrow => {
                e.load_vector(1, i.m, true);
                e.a.vector_shift(
                    if op == ShiftOperation::ShiftRightNarrow { VectorShift::Shrn } else { VectorShift::Rshrn },
                    false, esize, amount, 0, 1,
                );
                e.store_d(i.d, 0);
            }
            ShiftOperation::SaturatingShiftRightNarrow
            | ShiftOperation::SaturatingRoundingShiftRightNarrow
            | ShiftOperation::SaturatingShiftRightUnsignedNarrow
            | ShiftOperation::SaturatingRoundingShiftRightUnsignedNarrow => {
                e.load_vector(1, i.m, true);
                let a64 = match op {
                    ShiftOperation::SaturatingShiftRightNarrow => {
                        if u { VectorShift::Uqshrn } else { VectorShift::Sqshrn }
                    }
                    ShiftOperation::SaturatingRoundingShiftRightNarrow => {
                        if u { VectorShift::Uqrshrn } else { VectorShift::Sqrshrn }
                    }
                    ShiftOperation::SaturatingShiftRightUnsignedNarrow => VectorShift::Sqshrun,
                    _ => VectorShift::Sqrshrun,
                };
                e.begin_saturation();
                e.a.vector_shift(a64, false, esize, amount, 0, 1);
                e.end_saturation();
                e.store_d(i.d, 0);
            }
            ShiftOperation::SaturatingShiftLeft => {
                e.load_vector(1, i.m, q);
                e.begin_saturation();
                e.a.vector_shift(if u { VectorShift::Uqshl } else { VectorShift::Sqshl }, q, esize, amount, 0, 1);
                e.end_saturation();
                e.store_vector(i.d, 0, q);
            }
            ShiftOperation::ShiftLeftLong => {
                e.load_d(1, i.m);
                e.a.vector_shift(if u { VectorShift::Ushll } else { VectorShift::Sshll }, false, esize, amount, 0, 1);
                e.store_vector(i.d, 0, true);
            }
            _ => {
                let a64: VectorShift;
                let mut accumulate = false;
                match op {
                    ShiftOperation::ShiftRight => a64 = if u { VectorShift::Ushr } else { VectorShift::Sshr },
                    ShiftOperation::ShiftRightAccumulate => {
                        a64 = if u { VectorShift::Usra } else { VectorShift::Ssra };
                        accumulate = true;
                    }
                    ShiftOperation::RoundingShiftRight => {
                        a64 = if u { VectorShift::Ursr } else { VectorShift::Srshr }
                    }
                    ShiftOperation::RoundingShiftRightAccumulate => {
                        a64 = if u { VectorShift::Ursra } else { VectorShift::Srsra };
                        accumulate = true;
                    }
                    ShiftOperation::ShiftRightInsert => {
                        a64 = VectorShift::Sri;
                        accumulate = true;
                    }
                    ShiftOperation::ShiftLeft => a64 = VectorShift::Shl,
                    ShiftOperation::ShiftLeftInsert => {
                        a64 = VectorShift::Sli;
                        accumulate = true;
                    }
                    _ => panic!("unsupported"),
                }
                e.load_vector(1, i.m, q);
                if accumulate {
                    e.load_vector(0, i.d, q);
                }
                e.a.vector_shift(a64, q, esize, amount, 0, 1);
                e.store_vector(i.d, 0, q);
            }
        },
        NEONOperation::Misc(op) => match op {
            MiscOperation::Reverse64 => unary_op(e, i, VectorUnaryOperation::Rev64, size, false),
            MiscOperation::Reverse32 => unary_op(e, i, VectorUnaryOperation::Rev32, size, false),
            MiscOperation::Reverse16 => unary_op(e, i, VectorUnaryOperation::Rev16, size, false),
            MiscOperation::PairwiseAddLong => {
                unary_op(e, i, if u { VectorUnaryOperation::Uaddlp } else { VectorUnaryOperation::Saddlp }, size, false)
            }
            MiscOperation::PairwiseAddAccumulateLong => {
                unary_op(e, i, if u { VectorUnaryOperation::Uadalp } else { VectorUnaryOperation::Sadalp }, size, true)
            }
            MiscOperation::CountLeadingSignBits => unary_op(e, i, VectorUnaryOperation::Cls, size, false),
            MiscOperation::CountLeadingZeros => unary_op(e, i, VectorUnaryOperation::Clz, size, false),
            MiscOperation::CountOnes => unary_op(e, i, VectorUnaryOperation::Cnt, 0, false),
            MiscOperation::Not => unary_op(e, i, VectorUnaryOperation::Not, 0, false),
            MiscOperation::CompareGreaterThanZero { float } => {
                unary_op(
                    e, i,
                    if float { VectorUnaryOperation::Fcmgt0 } else { VectorUnaryOperation::Cmgt0 },
                    if float { 0 } else { size }, false,
                );
            }
            MiscOperation::CompareGreaterOrEqualZero { float } => {
                unary_op(
                    e, i,
                    if float { VectorUnaryOperation::Fcmge0 } else { VectorUnaryOperation::Cmge0 },
                    if float { 0 } else { size }, false,
                );
            }
            MiscOperation::CompareEqualZero { float } => {
                unary_op(
                    e, i,
                    if float { VectorUnaryOperation::Fcmeq0 } else { VectorUnaryOperation::Cmeq0 },
                    if float { 0 } else { size }, false,
                );
            }
            MiscOperation::CompareLessOrEqualZero { float } => {
                unary_op(
                    e, i,
                    if float { VectorUnaryOperation::Fcmle0 } else { VectorUnaryOperation::Cmle0 },
                    if float { 0 } else { size }, false,
                );
            }
            MiscOperation::CompareLessThanZero { float } => {
                unary_op(
                    e, i,
                    if float { VectorUnaryOperation::Fcmlt0 } else { VectorUnaryOperation::Cmlt0 },
                    if float { 0 } else { size }, false,
                );
            }
            MiscOperation::Absolute { float } => {
                unary_op(
                    e, i,
                    if float { VectorUnaryOperation::Fabs } else { VectorUnaryOperation::Abs },
                    if float { 0 } else { size }, false,
                );
            }
            MiscOperation::Negate { float } => {
                unary_op(
                    e, i,
                    if float { VectorUnaryOperation::Fneg } else { VectorUnaryOperation::Neg },
                    if float { 0 } else { size }, false,
                );
            }
            MiscOperation::ConvertToFloat => {
                unary_op(e, i, if u { VectorUnaryOperation::Ucvtf } else { VectorUnaryOperation::Scvtf }, 0, false)
            }
            MiscOperation::ConvertFromFloat => {
                unary_op(e, i, if u { VectorUnaryOperation::Fcvtzu } else { VectorUnaryOperation::Fcvtzs }, 0, false)
            }
            MiscOperation::MoveNarrow => {
                e.load_vector(1, i.m, true);
                e.a.vector_unary(VectorUnaryOperation::Xtn, false, size, 0, 1);
                e.store_d(i.d, 0);
            }
            MiscOperation::ShiftLeftLongByElementSize => {
                e.load_d(1, i.m);
                e.a.vector_unary(VectorUnaryOperation::Shll, false, size, 0, 1);
                e.store_vector(i.d, 0, true);
            }
            _ => panic!("unsupported"),
        },
        NEONOperation::TableLookup { extends, length } => {
            for k in 0..((length + 1) / 2) {
                let first = i.n + 2 * k;
                if 2 * k + 1 == length {
                    e.load_d(4 + k, first);
                } else if first % 2 == 0 {
                    e.load_vector(4 + k, first, true);
                } else {
                    e.a.add_x_imm(9, Host::REGISTERS, d_offset(first) as u32);
                    e.a.ldr_q_imm(4 + k, 9, 0);
                }
            }
            e.load_d(2, i.m);
            if extends {
                e.load_d(0, i.d);
            }
            e.a.tbl(false, extends, 0, 4, (length + 1) / 2, 2);
            e.store_d(i.d, 0);
        }
        NEONOperation::DuplicateScalar { index } => {
            e.load_d(1, i.m);
            let ebytes = esize / 8;
            e.a.dup_element(q, 0, 1, ((index << 1) | 1) * ebytes);
            e.store_vector(i.d, 0, q);
        }
    }
}


