//! `MediaInstruction` and `MediaDecoder`, ported from
//! `engine/cpu/armv7/MediaInstruction.swift`.

use crate::arm_instruction::{ARMInstruction, MultiplyInstruction};
use crate::bits::BitField32;
use crate::shifter::ARMCondition;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ParallelOperation {
    Add16,
    AddSubtractExchange,
    SubtractAddExchange,
    Subtract16,
    Add8,
    Subtract8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ParallelKind {
    Signed,
    Saturating,
    Halving,
    Unsigned,
    UnsignedSaturating,
    UnsignedHalving,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExtendKind {
    SignedByte,
    SignedHalfword,
    SignedBytePair,
    UnsignedByte,
    UnsignedHalfword,
    UnsignedBytePair,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MediaOperation {
    Parallel(ParallelOperation, ParallelKind),
    /// `d = (accumulate ? n : 0) + extend(m ROR rotation)`
    Extend { kind: ExtendKind, rotation: usize, accumulate: bool },
    /// `PKHBT` (`top` false) or `PKHTB` (`top` true)
    PackHalfword { top: bool, shift: usize },
    /// `SSAT`/`USAT`: `n` shifted, saturated to `bits`
    Saturate { signed: bool, bits: usize, arithmetic_right: bool, shift: usize },
    Saturate16 { signed: bool, bits: usize },
    Select,
    Reverse16,
    ReverseSignedHalfword,
    ReverseBits,
    /// `SMLAD`/`SMUAD`/`SMLSD`/`SMUSD`, and long forms
    DualMultiply { subtract: bool, exchange: bool, long: bool },
    /// `SMMUL`/`SMMLA`/`SMMLS` (+`R` rounding)
    MostSignificantMultiply { subtract: bool, round: bool },
    SumOfAbsoluteDifferences,
    /// `SMLAxy`/`SMULxy`, `SMLAWy`/`SMULWy` (`wide`), `SMLALxy` (`long`)
    HalfwordMultiply { n_top: bool, m_top: bool, wide: bool, long: bool },
    /// `QADD`/`QSUB`/`QDADD`/`QDSUB`
    SaturatingAdd { subtract: bool, doubling: bool },
    SignedBitFieldExtract { lsb: usize, width: usize },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MediaInstruction {
    pub condition: ARMCondition,
    pub operation: MediaOperation,
    pub d: usize,
    pub a: usize,
    pub n: usize,
    pub m: usize,
}

fn make(
    op: MediaOperation,
    c: ARMCondition,
    d: usize,
    a: usize,
    n: usize,
    m: usize,
) -> ARMInstruction {
    ARMInstruction::Media(MediaInstruction { condition: c, operation: op, d, a, n, m })
}

fn make_default_a(op: MediaOperation, c: ARMCondition, d: usize, n: usize, m: usize) -> ARMInstruction {
    make(op, c, d, 15, n, m)
}

pub struct MediaDecoder;

impl MediaDecoder {
    /// the media space proper: bits[27:25] == 011, bit4 == 1
    pub fn decode(w: u32, c: ARMCondition) -> Option<ARMInstruction> {
        let rn = w.bit_field(19, 16) as usize;
        let rd = w.bit_field(15, 12) as usize;
        let rs = w.bit_field(11, 8) as usize;
        let rm = w.bit_field(3, 0) as usize;
        let op1 = w.bit_field(24, 20);
        let op2 = w.bit_field(7, 5);
        match op1 >> 3 {
            0b00 => {
                let kind = Self::parallel_kind(op1 & 0b111)?;
                let op = Self::parallel_operation(op2)?;
                if rs != 15 {
                    return None;
                }
                Some(make_default_a(MediaOperation::Parallel(op, kind), c, rd, rn, rm))
            }
            0b01 => Self::decode_packing_saturation_reversal(w, c, rn, rd, rm),
            0b10 => {
                let d = rn;
                let a = rd;
                let m = rs;
                let n = rm;
                match (op1 & 0b111, op2 >> 1) {
                    (0b000, 0b00) => Some(make(
                        MediaOperation::DualMultiply { subtract: false, exchange: w.bit(5), long: false },
                        c, d, a, n, m,
                    )),
                    (0b000, 0b01) => Some(make(
                        MediaOperation::DualMultiply { subtract: true, exchange: w.bit(5), long: false },
                        c, d, a, n, m,
                    )),
                    (0b100, 0b00) => Some(make(
                        MediaOperation::DualMultiply { subtract: false, exchange: w.bit(5), long: true },
                        c, d, a, n, m,
                    )),
                    (0b100, 0b01) => Some(make(
                        MediaOperation::DualMultiply { subtract: true, exchange: w.bit(5), long: true },
                        c, d, a, n, m,
                    )),
                    (0b101, 0b00) => Some(make(
                        MediaOperation::MostSignificantMultiply { subtract: false, round: w.bit(5) },
                        c, d, a, n, m,
                    )),
                    (0b101, 0b11) => {
                        if a == 15 {
                            return None;
                        }
                        Some(make(
                            MediaOperation::MostSignificantMultiply { subtract: true, round: w.bit(5) },
                            c, d, a, n, m,
                        ))
                    }
                    _ => None,
                }
            }
            _ => {
                if op1 == 0b11000 && op2 == 0b000 {
                    return Some(make(
                        MediaOperation::SumOfAbsoluteDifferences,
                        c, rn, rd, rm, rs,
                    ));
                }
                if op1 & 0b11110 == 0b11010 && op2 & 0b11 == 0b10 {
                    let lsb = w.bit_field(11, 7) as usize;
                    let width = w.bit_field(20, 16) as usize + 1;
                    if lsb + width > 32 {
                        return None;
                    }
                    return Some(make(
                        MediaOperation::SignedBitFieldExtract { lsb, width },
                        c, rd, 15, rm, 0,
                    ));
                }
                None
            }
        }
    }

    fn decode_packing_saturation_reversal(
        w: u32,
        c: ARMCondition,
        rn: usize,
        rd: usize,
        rm: usize,
    ) -> Option<ARMInstruction> {
        let op1 = w.bit_field(22, 20);
        let op2 = w.bit_field(7, 5);
        let imm5 = w.bit_field(11, 7) as usize;
        if op1 == 0b000 && op2 & 0b001 == 0 {
            let top = w.bit(6);
            return Some(make_default_a(
                MediaOperation::PackHalfword { top, shift: if top && imm5 == 0 { 32 } else { imm5 } },
                c, rd, rn, rm,
            ));
        }
        if op2 == 0b011 {
            let kind = Self::extend_kind(op1)?;
            if w.bit_field(9, 8) != 0 {
                return None;
            }
            return Some(make_default_a(
                MediaOperation::Extend {
                    kind,
                    rotation: w.bit_field(11, 10) as usize * 8,
                    accumulate: rn != 15,
                },
                c, rd, rn, rm,
            ));
        }
        if op1 == 0b000 && op2 == 0b101 && w.bit_field(11, 8) == 0b1111 {
            return Some(make_default_a(MediaOperation::Select, c, rd, rn, rm));
        }
        if op1 & 0b010 == 0b010 && op2 & 0b001 == 0 {
            let signed = op1 & 0b100 == 0;
            let sat_imm = w.bit_field(20, 16) as usize;
            let asr = w.bit(6);
            return Some(make_default_a(
                MediaOperation::Saturate {
                    signed,
                    bits: if signed { sat_imm + 1 } else { sat_imm },
                    arithmetic_right: asr,
                    shift: if asr && imm5 == 0 { 32 } else { imm5 },
                },
                c, rd, rm, 0,
            ));
        }
        if (op1 == 0b010 || op1 == 0b110) && op2 == 0b001 {
            let signed = op1 == 0b010;
            let sat_imm = w.bit_field(19, 16) as usize;
            return Some(make_default_a(
                MediaOperation::Saturate16 {
                    signed,
                    bits: if signed { sat_imm + 1 } else { sat_imm },
                },
                c, rd, rm, 0,
            ));
        }
        match (op1, op2) {
            (0b011, 0b101) => Some(make_default_a(MediaOperation::Reverse16, c, rd, rm, 0)),
            (0b111, 0b001) => Some(make_default_a(MediaOperation::ReverseBits, c, rd, rm, 0)),
            (0b111, 0b101) => Some(make_default_a(MediaOperation::ReverseSignedHalfword, c, rd, rm, 0)),
            _ => None,
        }
    }

    pub fn parallel_kind(bits: u32) -> Option<ParallelKind> {
        match bits {
            0b001 => Some(ParallelKind::Signed),
            0b010 => Some(ParallelKind::Saturating),
            0b011 => Some(ParallelKind::Halving),
            0b101 => Some(ParallelKind::Unsigned),
            0b110 => Some(ParallelKind::UnsignedSaturating),
            0b111 => Some(ParallelKind::UnsignedHalving),
            _ => None,
        }
    }

    pub fn parallel_operation(bits: u32) -> Option<ParallelOperation> {
        match bits {
            0b000 => Some(ParallelOperation::Add16),
            0b001 => Some(ParallelOperation::AddSubtractExchange),
            0b010 => Some(ParallelOperation::SubtractAddExchange),
            0b011 => Some(ParallelOperation::Subtract16),
            0b100 => Some(ParallelOperation::Add8),
            0b111 => Some(ParallelOperation::Subtract8),
            _ => None,
        }
    }

    pub fn extend_kind(bits: u32) -> Option<ExtendKind> {
        match bits {
            0b000 => Some(ExtendKind::SignedBytePair),
            0b010 => Some(ExtendKind::SignedByte),
            0b011 => Some(ExtendKind::SignedHalfword),
            0b100 => Some(ExtendKind::UnsignedBytePair),
            0b110 => Some(ExtendKind::UnsignedByte),
            0b111 => Some(ExtendKind::UnsignedHalfword),
            _ => None,
        }
    }

    /// the halfword multiplies and saturating add/subtract in the
    /// data-processing miscellaneous corner
    pub fn decode_miscellaneous(w: u32, c: ARMCondition) -> Option<ARMInstruction> {
        let op = w.bit_field(22, 21);
        let rn = w.bit_field(19, 16) as usize;
        let rd = w.bit_field(15, 12) as usize;
        let rs = w.bit_field(11, 8) as usize;
        let rm = w.bit_field(3, 0) as usize;
        if w.bit(7) && !w.bit(4) {
            let n_top = w.bit(5);
            let m_top = w.bit(6);
            match op {
                0b00 => Some(make(
                    MediaOperation::HalfwordMultiply { n_top, m_top, wide: false, long: false },
                    c, rn, rd, rm, rs,
                )),
                0b01 => {
                    if n_top && rd != 0 {
                        return None;
                    }
                    Some(make(
                        MediaOperation::HalfwordMultiply { n_top: false, m_top, wide: true, long: false },
                        c, rn, if n_top { 15 } else { rd }, rm, rs,
                    ))
                }
                0b10 => Some(make(
                    MediaOperation::HalfwordMultiply { n_top, m_top, wide: false, long: true },
                    c, rn, rd, rm, rs,
                )),
                _ => {
                    if rd != 0 {
                        return None;
                    }
                    Some(make(
                        MediaOperation::HalfwordMultiply { n_top, m_top, wide: false, long: false },
                        c, rn, 15, rm, rs,
                    ))
                }
            }
        } else if w.bit_field(7, 4) == 0b0101 && rs == 0 {
            Some(make_default_a(
                MediaOperation::SaturatingAdd {
                    subtract: op & 0b01 != 0,
                    doubling: op & 0b10 != 0,
                },
                c, rd, rn, rm,
            ))
        } else {
            None
        }
    }

    /// the Thumb-2 encodings of the media/DSP operations as their ARM forms
    pub fn decode_thumb(hw0: u16, hw1: u16) -> Option<ARMInstruction> {
        let rn = (hw0 & 0xF) as usize;
        let rd = (hw1 >> 8 & 0xF) as usize;
        let ra = (hw1 >> 12) as usize;
        let rm = (hw1 & 0xF) as usize;
        let c = ARMCondition::Always;
        let hw0_hi = hw0 >> 4;
        if (0xFA8..=0xFAF).contains(&hw0_hi) && hw1 >> 12 == 0xF {
            let op1 = u32::from(hw0 >> 4 & 0b111);
            let op2 = hw1 >> 4 & 0b1111;
            if op2 >> 3 == 0 {
                let unsigned = op2 & 0b0100 != 0;
                let variant = op2 & 0b11;
                let kind = match (unsigned, variant) {
                    (false, 0) => ParallelKind::Signed,
                    (false, 1) => ParallelKind::Saturating,
                    (false, 2) => ParallelKind::Halving,
                    (true, 0) => ParallelKind::Unsigned,
                    (true, 1) => ParallelKind::UnsignedSaturating,
                    (true, 2) => ParallelKind::UnsignedHalving,
                    _ => return None,
                };
                let op = match op1 {
                    0b001 => ParallelOperation::Add16,
                    0b010 => ParallelOperation::AddSubtractExchange,
                    0b110 => ParallelOperation::SubtractAddExchange,
                    0b101 => ParallelOperation::Subtract16,
                    0b000 => ParallelOperation::Add8,
                    0b100 => ParallelOperation::Subtract8,
                    _ => return None,
                };
                return Some(make_default_a(MediaOperation::Parallel(op, kind), c, rd, rn, rm));
            }
            if op2 >> 2 == 0b10 && hw0 >> 4 & 0b1100 == 0b1000 {
                match (hw0 >> 4 & 0b11, op2 & 0b11) {
                    (0b00, q) => {
                        return Some(make_default_a(
                            MediaOperation::SaturatingAdd {
                                subtract: q & 0b10 != 0,
                                doubling: q & 0b01 != 0,
                            },
                            c, rd, rn, rm,
                        ));
                    }
                    (0b10, 0b00) => {
                        return Some(make_default_a(MediaOperation::Select, c, rd, rn, rm));
                    }
                    _ => return None,
                }
            }
            return None;
        }
        match hw0_hi {
            0xF30 | 0xF32 | 0xF38 | 0xF3A => {
                if hw1 & 0x8020 != 0 {
                    return None;
                }
                let signed = hw0 & 0x0080 == 0;
                let asr = hw0 & 0x0020 != 0;
                let shift = ((hw1 >> 12 & 0b111) as usize) << 2 | ((hw1 >> 6 & 0b11) as usize);
                if asr && shift == 0 {
                    if hw1 & 0b1_0000 != 0 {
                        return None;
                    }
                    let sat_imm = (hw1 & 0xF) as usize;
                    return Some(make_default_a(
                        MediaOperation::Saturate16 {
                            signed,
                            bits: if signed { sat_imm + 1 } else { sat_imm },
                        },
                        c, rd, rn, 0,
                    ));
                }
                let sat_imm = (hw1 & 0x1F) as usize;
                return Some(make_default_a(
                    MediaOperation::Saturate {
                        signed,
                        bits: if signed { sat_imm + 1 } else { sat_imm },
                        arithmetic_right: asr,
                        shift,
                    },
                    c, rd, rn, 0,
                ));
            }
            0xFB1..=0xFB7 => {
                if hw1 & 0x00C0 != 0 {
                    return None;
                }
                let bit5 = hw1 & 0x20 != 0;
                let bit4 = hw1 & 0x10 != 0;
                match hw0 >> 4 & 0b111 {
                    0b001 => {
                        return Some(make(
                            MediaOperation::HalfwordMultiply { n_top: bit5, m_top: bit4, wide: false, long: false },
                            c, rd, ra, rn, rm,
                        ));
                    }
                    0b010 if !bit5 => {
                        return Some(make(
                            MediaOperation::DualMultiply { subtract: false, exchange: bit4, long: false },
                            c, rd, ra, rn, rm,
                        ));
                    }
                    0b011 if !bit5 => {
                        return Some(make(
                            MediaOperation::HalfwordMultiply { n_top: false, m_top: bit4, wide: true, long: false },
                            c, rd, ra, rn, rm,
                        ));
                    }
                    0b100 if !bit5 => {
                        return Some(make(
                            MediaOperation::DualMultiply { subtract: true, exchange: bit4, long: false },
                            c, rd, ra, rn, rm,
                        ));
                    }
                    0b101 if !bit5 => {
                        return Some(make(
                            MediaOperation::MostSignificantMultiply { subtract: false, round: bit4 },
                            c, rd, ra, rn, rm,
                        ));
                    }
                    0b110 if !bit5 => {
                        if ra == 15 {
                            return None;
                        }
                        return Some(make(
                            MediaOperation::MostSignificantMultiply { subtract: true, round: bit4 },
                            c, rd, ra, rn, rm,
                        ));
                    }
                    0b111 if !bit5 && !bit4 => {
                        return Some(make(
                            MediaOperation::SumOfAbsoluteDifferences,
                            c, rd, ra, rn, rm,
                        ));
                    }
                    _ => return None,
                }
            }
            0xFB8..=0xFBF => {
                let rd_lo = ra;
                let rd_hi = rd;
                let op2 = hw1 >> 4 & 0xF;
                let long = |kind: MultiplyInstructionKind| -> ARMInstruction {
                    ARMInstruction::Multiply(MultiplyInstruction {
                        condition: c,
                        kind,
                        set_flags: false,
                        rd: rd_hi,
                        ra: rd_lo,
                        rm: rn,
                        rs: rm,
                    })
                };
                match (hw0 >> 4 & 0b111, op2) {
                    (0b000, 0b0000) => return Some(long(MultiplyInstructionKind::Smull)),
                    (0b010, 0b0000) => return Some(long(MultiplyInstructionKind::Umull)),
                    (0b100, 0b0000) => return Some(long(MultiplyInstructionKind::Smlal)),
                    (0b110, 0b0000) => return Some(long(MultiplyInstructionKind::Umlal)),
                    (0b110, 0b0110) => return Some(long(MultiplyInstructionKind::Umaal)),
                    (0b100, 0b1000..=0b1011) => {
                        return Some(make(
                            MediaOperation::HalfwordMultiply {
                                n_top: op2 & 0b10 != 0,
                                m_top: op2 & 0b01 != 0,
                                wide: false,
                                long: true,
                            },
                            c, rd_hi, rd_lo, rn, rm,
                        ));
                    }
                    (0b100, 0b1100..=0b1101) => {
                        return Some(make(
                            MediaOperation::DualMultiply { subtract: false, exchange: op2 & 1 != 0, long: true },
                            c, rd_hi, rd_lo, rn, rm,
                        ));
                    }
                    (0b101, 0b1100..=0b1101) => {
                        return Some(make(
                            MediaOperation::DualMultiply { subtract: true, exchange: op2 & 1 != 0, long: true },
                            c, rd_hi, rd_lo, rn, rm,
                        ));
                    }
                    _ => return None,
                }
            }
            _ => None,
        }
    }
}

// Re-export the multiply kind name used by MediaDecoder's helper.
pub use crate::arm_instruction::MultiplyInstructionKind as MultiplyInstructionKind;

