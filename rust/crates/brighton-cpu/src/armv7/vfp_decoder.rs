//! VFPv3 data-processing decoder, ported from `VFPInstruction.swift`.

use super::arm_instruction::ArmInstruction;
use super::bits::{bit, bit_field};
use super::condition::ArmCondition;
use super::vfp_instruction::{VfpDataProcessingInstruction, VfpOperation};

pub struct VfpDecoder;

impl VfpDecoder {
    /// Decodes the VFP data-processing space; `word` has bits[27:24] == 1110,
    /// bit4 == 0 and bits[11:9] == 101 (checked by the caller).
    pub fn decode_data_processing(word: u32, condition: ArmCondition) -> ArmInstruction {
        let is_double = bit(word, 8);
        let vd = bit_field(word, 15, 12) as usize;
        let d_bit = if bit(word, 22) { 1usize } else { 0 };
        let vn = bit_field(word, 19, 16) as usize;
        let n_bit = if bit(word, 7) { 1usize } else { 0 };
        let vm = bit_field(word, 3, 0) as usize;
        let m_bit = if bit(word, 5) { 1usize } else { 0 };
        let single_d = (vd << 1) | d_bit;
        let double_d = (d_bit << 4) | vd;
        let single_m = (vm << 1) | m_bit;
        let double_m = (m_bit << 4) | vm;
        let d = if is_double { double_d } else { single_d };
        let n = if is_double {
            (n_bit << 4) | vn
        } else {
            (vn << 1) | n_bit
        };
        let m = if is_double { double_m } else { single_m };
        let op = bit(word, 6);

        let make = |operation: VfpOperation, d: usize, n: usize, m: usize| {
            ArmInstruction::VfpDataProcessing(VfpDataProcessingInstruction {
                condition,
                operation,
                is_double,
                d,
                n,
                m,
            })
        };

        // opc1 without its D bit: bits 23, 21, 20
        match (bit(word, 23), bit(word, 21), bit(word, 20)) {
            (false, false, false) => {
                return make(
                    VfpOperation::MultiplyAccumulate {
                        negate_product: op,
                        negate_accumulator: false,
                    },
                    d,
                    n,
                    m,
                );
            }
            (false, false, true) => {
                // VNMLS (op 0): d = -d + n*m; VNMLA (op 1): d = -d - n*m
                return make(
                    VfpOperation::MultiplyAccumulate {
                        negate_product: op,
                        negate_accumulator: true,
                    },
                    d,
                    n,
                    m,
                );
            }
            (false, true, false) => {
                return make(
                    if op {
                        VfpOperation::NegatedMultiply
                    } else {
                        VfpOperation::Multiply
                    },
                    d,
                    n,
                    m,
                );
            }
            (false, true, true) => {
                return make(
                    if op {
                        VfpOperation::Subtract
                    } else {
                        VfpOperation::Add
                    },
                    d,
                    n,
                    m,
                );
            }
            (true, false, false) => {
                if op {
                    return ArmInstruction::Undefined { raw_word: word };
                }
                return make(VfpOperation::Divide, d, n, m);
            }
            (true, true, true) => {}
            _ => {
                // VFNMA/VFNMS/VFMA/VFMS are VFPv4, not on the Cortex-A8.
                return ArmInstruction::Undefined { raw_word: word };
            }
        }

        // "Other" data-processing: opc2 = bits[19:16], opc3 = bits[7:6]
        if !bit(word, 6) {
            let imm8 = (bit_field(word, 19, 16) << 4) | bit_field(word, 3, 0);
            if bit_field(word, 7, 4) != 0 {
                return ArmInstruction::Undefined { raw_word: word };
            }
            return make(
                VfpOperation::MoveImmediate(Self::expand_immediate(imm8, is_double)),
                d,
                0,
                0,
            );
        }
        let opc2 = bit_field(word, 19, 16);
        let top = bit(word, 7);
        match opc2 {
            0b0000 => {
                return make(
                    if top {
                        VfpOperation::Absolute
                    } else {
                        VfpOperation::Move
                    },
                    d,
                    0,
                    m,
                );
            }
            0b0001 => {
                return make(
                    if top {
                        VfpOperation::SquareRoot
                    } else {
                        VfpOperation::Negate
                    },
                    d,
                    0,
                    m,
                );
            }
            0b0100 => {
                return make(VfpOperation::Compare { with_zero: false }, d, 0, m);
            }
            0b0101 => {
                if bit_field(word, 5, 0) != 0 {
                    return ArmInstruction::Undefined { raw_word: word };
                }
                return make(VfpOperation::Compare { with_zero: true }, d, 0, 0);
            }
            0b0111 => {
                if !top {
                    return ArmInstruction::Undefined { raw_word: word };
                }
                // Double -> single writes an S register, single -> double a D.
                return make(
                    VfpOperation::ConvertPrecision,
                    if is_double { single_d } else { double_d },
                    0,
                    m,
                );
            }
            0b1000 => {
                return make(
                    VfpOperation::ConvertFromInteger { signed: top },
                    d,
                    0,
                    single_m,
                );
            }
            0b1100 | 0b1101 => {
                return make(
                    VfpOperation::ConvertToInteger {
                        signed: opc2 == 0b1101,
                        round_toward_zero: top,
                    },
                    single_d,
                    0,
                    m,
                );
            }
            0b0010 | 0b0011 => {
                // VCVTB/VCVTT need the half-precision extension the A8 lacks.
                return ArmInstruction::Undefined { raw_word: word };
            }
            _ => {
                // fixed-point VCVT (and ARMv8's VRINT*, reserved here)
                return if opc2 & 0b1010 == 0b1010 {
                    ArmInstruction::Unsupported { raw_word: word }
                } else {
                    ArmInstruction::Undefined { raw_word: word }
                };
            }
        }
    }

    /// `VFPExpandImm` (ARM DDI 0406C A7.5.1): `imm8 = a:b:cdefgh` becomes
    /// sign `a`, exponent `NOT(b):b...b:cd`, fraction `efgh:0...0`.
    pub fn expand_immediate(imm8: u32, is_double: bool) -> u64 {
        let sign = ((imm8 >> 7) & 1) as u64;
        let b = ((imm8 >> 6) & 1) as u64;
        let cd = ((imm8 >> 4) & 0b11) as u64;
        let efgh = (imm8 & 0xF) as u64;
        if is_double {
            let exponent = ((b ^ 1) << 10) | ((if b == 1 { 0xFF } else { 0 }) << 2) | cd;
            (sign << 63) | (exponent << 52) | (efgh << 48)
        } else {
            let exponent = ((b ^ 1) << 7) | ((if b == 1 { 0x1F } else { 0 }) << 2) | cd;
            (sign << 31) | (exponent << 23) | (efgh << 19)
        }
    }
}
