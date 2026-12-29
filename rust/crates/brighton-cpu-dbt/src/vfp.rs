//! `VFPDataProcessingInstruction` and `VFPDecoder`, ported from
//! `engine/cpu/armv7/VFPInstruction.swift`.

use crate::arm_instruction::ARMInstruction;
use crate::bits::BitField32;
use crate::shifter::ARMCondition;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum VFPOperation {
    /// `VMLA`/`VMLS`/`VNMLA`/`VNMLS`
    MultiplyAccumulate { negate_product: bool, negate_accumulator: bool },
    Multiply,
    /// `VNMUL`
    NegatedMultiply,
    Add,
    Subtract,
    Divide,
    /// `VMOV` (immediate)
    MoveImmediate(u64),
    Move,
    Absolute,
    Negate,
    SquareRoot,
    /// `VCMP`/`VCMPE`
    Compare { with_zero: bool },
    /// `VCVT` between single and double
    ConvertPrecision,
    /// `VCVT` from a 32-bit integer in `S[m]` to `d` at the operation's precision
    ConvertFromInteger { signed: bool },
    /// `VCVT`/`VCVTR` to a 32-bit integer in `S[d]` from `m`
    ConvertToInteger { signed: bool, round_toward_zero: bool },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VFPDataProcessingInstruction {
    pub condition: ARMCondition,
    pub operation: VFPOperation,
    pub is_double: bool,
    pub d: usize,
    pub n: usize,
    pub m: usize,
}

pub struct VFPDecoder;

impl VFPDecoder {
    /// Decodes the VFP data-processing space; `word` has bits[27:24] ==
    /// 1110, bit4 == 0 and bits[11:9] == 101 (checked by the caller)
    pub fn decode_data_processing(word: u32, condition: ARMCondition) -> ARMInstruction {
        let is_double = word.bit(8);
        let vd = word.bit_field(15, 12) as usize;
        let d_bit = usize::from(word.bit(22));
        let vn = word.bit_field(19, 16) as usize;
        let n_bit = usize::from(word.bit(7));
        let vm = word.bit_field(3, 0) as usize;
        let m_bit = usize::from(word.bit(5));
        let single_d = (vd << 1) | d_bit;
        let double_d = (d_bit << 4) | vd;
        let single_m = (vm << 1) | m_bit;
        let double_m = (m_bit << 4) | vm;
        let d = if is_double { double_d } else { single_d };
        let n = if is_double { (n_bit << 4) | vn } else { (vn << 1) | n_bit };
        let m = if is_double { double_m } else { single_m };
        let op = word.bit(6);

        let make = |operation: VFPOperation, d: usize, n: usize, m: usize| -> ARMInstruction {
            ARMInstruction::VfpDataProcessing(VFPDataProcessingInstruction {
                condition,
                operation,
                is_double,
                d,
                n,
                m,
            })
        };

        match (word.bit(23), word.bit(21), word.bit(20)) {
            (false, false, false) => make(
                VFPOperation::MultiplyAccumulate { negate_product: op, negate_accumulator: false },
                d, n, m,
            ),
            (false, false, true) => make(
                VFPOperation::MultiplyAccumulate { negate_product: op, negate_accumulator: true },
                d, n, m,
            ),
            (false, true, false) => make(
                if op { VFPOperation::NegatedMultiply } else { VFPOperation::Multiply },
                d, n, m,
            ),
            (false, true, true) => make(
                if op { VFPOperation::Subtract } else { VFPOperation::Add },
                d, n, m,
            ),
            (true, false, false) => {
                if op {
                    return ARMInstruction::Undefined { raw_word: word };
                }
                make(VFPOperation::Divide, d, n, m)
            }
            (true, true, true) => {
                // "Other" data-processing
                if !word.bit(6) {
                    let imm8 = (word.bit_field(19, 16) << 4) | word.bit_field(3, 0);
                    if word.bit_field(7, 4) != 0 {
                        return ARMInstruction::Undefined { raw_word: word };
                    }
                    return make(
                        VFPOperation::MoveImmediate(Self::expand_immediate(imm8, is_double)),
                        d, 0, 0,
                    );
                }
                let opc2 = word.bit_field(19, 16);
                let top = word.bit(7);
                match opc2 {
                    0b0000 => make(
                        if top { VFPOperation::Absolute } else { VFPOperation::Move },
                        d, 0, m,
                    ),
                    0b0001 => make(
                        if top { VFPOperation::SquareRoot } else { VFPOperation::Negate },
                        d, 0, m,
                    ),
                    0b0100 => make(VFPOperation::Compare { with_zero: false }, d, 0, m),
                    0b0101 => {
                        if word.bit_field(5, 0) != 0 {
                            return ARMInstruction::Undefined { raw_word: word };
                        }
                        make(VFPOperation::Compare { with_zero: true }, d, 0, 0)
                    }
                    0b0111 => {
                        if !top {
                            return ARMInstruction::Undefined { raw_word: word };
                        }
                        make(
                            VFPOperation::ConvertPrecision,
                            if is_double { single_d } else { double_d },
                            0, m,
                        )
                    }
                    0b1000 => make(VFPOperation::ConvertFromInteger { signed: top }, d, 0, single_m),
                    0b1100 | 0b1101 => make(
                        VFPOperation::ConvertToInteger {
                            signed: opc2 == 0b1101,
                            round_toward_zero: top,
                        },
                        single_d, 0, m,
                    ),
                    0b0010 | 0b0011 => ARMInstruction::Undefined { raw_word: word },
                    _ => {
                        if opc2 & 0b1010 == 0b1010 {
                            ARMInstruction::Unsupported { raw_word: word }
                        } else {
                            ARMInstruction::Undefined { raw_word: word }
                        }
                    }
                }
            }
            _ => ARMInstruction::Undefined { raw_word: word },
        }
    }

    /// `VFPExpandImm`
    pub fn expand_immediate(imm8: u32, is_double: bool) -> u64 {
        let sign = u64::from((imm8 >> 7) & 1);
        let b = u64::from((imm8 >> 6) & 1);
        let cd = u64::from((imm8 >> 4) & 0b11);
        let efgh = u64::from(imm8 & 0xF);
        if is_double {
            let exponent = ((b ^ 1) << 10) | (if b == 1 { 0xFF } else { 0 } << 2) | cd;
            (sign << 63) | (exponent << 52) | (efgh << 48)
        } else {
            let exponent = ((b ^ 1) << 7) | (if b == 1 { 0x1F } else { 0 } << 2) | cd;
            (sign << 31) | (exponent << 23) | (efgh << 19)
        }
    }
}
