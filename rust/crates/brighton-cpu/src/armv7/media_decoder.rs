//! The media/DSP instruction decoders (ARM and Thumb-2 forms), ported from
//! `MediaInstruction.swift`.

use super::arm_instruction::{ArmInstruction, MultiplyInstruction, MultiplyKind};
use super::bits::{bit, bit_field};
use super::condition::ArmCondition;
use super::media_instruction::{
    extend_kind, parallel_kind, parallel_operation, MediaInstruction, MediaOperation,
    ParallelKind, ParallelOperation,
};

pub struct MediaDecoder;

fn make(
    operation: MediaOperation,
    c: ArmCondition,
    d: usize,
    a: usize,
    n: usize,
    m: usize,
) -> ArmInstruction {
    ArmInstruction::Media(MediaInstruction {
        condition: c,
        operation,
        d,
        a,
        n,
        m,
    })
}

impl MediaDecoder {
    /// The media space proper: bits[27:25] == 011, bit4 == 1.
    pub fn decode(w: u32, c: ArmCondition) -> Option<ArmInstruction> {
        let rn = bit_field(w, 19, 16) as usize;
        let rd = bit_field(w, 15, 12) as usize;
        let rs = bit_field(w, 11, 8) as usize;
        let rm = bit_field(w, 3, 0) as usize;
        let op1 = bit_field(w, 24, 20);
        let op2 = bit_field(w, 7, 5);
        match op1 >> 3 {
            0b00 => {
                let kind = parallel_kind(op1 & 0b111)?;
                let op = parallel_operation(op2)?;
                if rs != 15 {
                    return None;
                }
                Some(make(MediaOperation::Parallel(op, kind), c, rd, 15, rn, rm))
            }
            0b01 => Self::decode_packing_saturation_reversal(w, c, rn, rd, rm),
            0b10 => {
                // Signed multiplies: Rd = [19:16], Ra = [15:12], Rm = [11:8], Rn = [3:0]
                let d = rn;
                let a = rd;
                let m = rs;
                let n = rm;
                match (op1 & 0b111, op2 >> 1) {
                    (0b000, 0b00) => Some(make(
                        MediaOperation::DualMultiply {
                            subtract: false,
                            exchange: bit(w, 5),
                            long: false,
                        },
                        c,
                        d,
                        a,
                        n,
                        m,
                    )),
                    (0b000, 0b01) => Some(make(
                        MediaOperation::DualMultiply {
                            subtract: true,
                            exchange: bit(w, 5),
                            long: false,
                        },
                        c,
                        d,
                        a,
                        n,
                        m,
                    )),
                    (0b100, 0b00) => Some(make(
                        MediaOperation::DualMultiply {
                            subtract: false,
                            exchange: bit(w, 5),
                            long: true,
                        },
                        c,
                        d,
                        a,
                        n,
                        m,
                    )),
                    (0b100, 0b01) => Some(make(
                        MediaOperation::DualMultiply {
                            subtract: true,
                            exchange: bit(w, 5),
                            long: true,
                        },
                        c,
                        d,
                        a,
                        n,
                        m,
                    )),
                    (0b101, 0b00) => Some(make(
                        MediaOperation::MostSignificantMultiply {
                            subtract: false,
                            round: bit(w, 5),
                        },
                        c,
                        d,
                        a,
                        n,
                        m,
                    )),
                    (0b101, 0b11) => {
                        if a == 15 {
                            return None;
                        }
                        Some(make(
                            MediaOperation::MostSignificantMultiply {
                                subtract: true,
                                round: bit(w, 5),
                            },
                            c,
                            d,
                            a,
                            n,
                            m,
                        ))
                    }
                    _ => None,
                }
            }
            _ => {
                if op1 == 0b11000 && op2 == 0b000 {
                    // USAD8/USADA8: Rd = [19:16], Ra = [15:12], Rm = [11:8], Rn = [3:0]
                    return Some(make(
                        MediaOperation::SumOfAbsoluteDifferences,
                        c,
                        rn,
                        rd,
                        rm,
                        rs,
                    ));
                }
                if op1 & 0b11110 == 0b11010 && op2 & 0b11 == 0b10 {
                    let lsb = bit_field(w, 11, 7) as i32;
                    let width = bit_field(w, 20, 16) as i32 + 1;
                    if lsb + width > 32 {
                        return None;
                    }
                    return Some(make(
                        MediaOperation::SignedBitFieldExtract { lsb, width },
                        c,
                        rd,
                        15,
                        rm,
                        0,
                    ));
                }
                None
            }
        }
    }

    fn decode_packing_saturation_reversal(
        w: u32,
        c: ArmCondition,
        rn: usize,
        rd: usize,
        rm: usize,
    ) -> Option<ArmInstruction> {
        let op1 = bit_field(w, 22, 20);
        let op2 = bit_field(w, 7, 5);
        let imm5 = bit_field(w, 11, 7) as i32;
        if op1 == 0b000 && op2 & 0b001 == 0 {
            // PKHBT/PKHTB (tb = bit6); PKHTB's ASR #0 means 32
            let top = bit(w, 6);
            let shift = if top && imm5 == 0 { 32 } else { imm5 };
            return Some(make(
                MediaOperation::PackHalfword { top, shift },
                c,
                rd,
                15,
                rn,
                rm,
            ));
        }
        if op2 == 0b011 {
            // Extends: op1 000 SXTB16, 010 SXTB, 011 SXTH, 100 UXTB16, 110 UXTB, 111 UXTH
            let kind = extend_kind(op1)?;
            if bit_field(w, 9, 8) != 0 {
                return None;
            }
            return Some(make(
                MediaOperation::Extend {
                    kind,
                    rotation: (bit_field(w, 11, 10) * 8) as i32,
                    accumulate: rn != 15,
                },
                c,
                rd,
                15,
                rn,
                rm,
            ));
        }
        if op1 == 0b000 && op2 == 0b101 && bit_field(w, 11, 8) == 0b1111 {
            return Some(make(MediaOperation::Select, c, rd, 15, rn, rm));
        }
        if op1 & 0b010 == 0b010 && op2 & 0b001 == 0 {
            // SSAT (op1 01x) / USAT (op1 11x): sat_imm [20:16], source [3:0]
            let signed = op1 & 0b100 == 0;
            let sat_imm = bit_field(w, 20, 16) as i32;
            let asr = bit(w, 6);
            let bits = if signed { sat_imm + 1 } else { sat_imm };
            let shift = if asr && imm5 == 0 { 32 } else { imm5 };
            return Some(make(
                MediaOperation::Saturate {
                    signed,
                    bits,
                    arithmetic_right: asr,
                    shift,
                },
                c,
                rd,
                15,
                rm,
                0,
            ));
        }
        if (op1 == 0b010 || op1 == 0b110) && op2 == 0b001 {
            let signed = op1 == 0b010;
            let sat_imm = bit_field(w, 19, 16) as i32;
            return Some(make(
                MediaOperation::Saturate16 {
                    signed,
                    bits: if signed { sat_imm + 1 } else { sat_imm },
                },
                c,
                rd,
                15,
                rm,
                0,
            ));
        }
        match (op1, op2) {
            (0b011, 0b101) => Some(make(MediaOperation::Reverse16, c, rd, 15, rm, 0)),
            (0b111, 0b001) => Some(make(MediaOperation::ReverseBits, c, rd, 15, rm, 0)),
            (0b111, 0b101) => Some(make(
                MediaOperation::ReverseSignedHalfword,
                c,
                rd,
                15,
                rm,
                0,
            )),
            _ => None,
        }
    }

    /// The halfword multiplies and saturating add/subtract, in the
    /// data-processing "miscellaneous" corner.
    pub fn decode_miscellaneous(w: u32, c: ArmCondition) -> Option<ArmInstruction> {
        let op = bit_field(w, 22, 21);
        let rn = bit_field(w, 19, 16) as usize;
        let rd = bit_field(w, 15, 12) as usize;
        let rs = bit_field(w, 11, 8) as usize;
        let rm = bit_field(w, 3, 0) as usize;
        if bit(w, 7) && !bit(w, 4) {
            // Rd = [19:16], Ra = [15:12], Rm = [11:8], Rn = [3:0]; N = bit5, M = bit6
            let n_top = bit(w, 5);
            let m_top = bit(w, 6);
            match op {
                0b00 => {
                    return Some(make(
                        MediaOperation::HalfwordMultiply {
                            n_top,
                            m_top,
                            wide: false,
                            long: false,
                        },
                        c,
                        rn,
                        rd,
                        rm,
                        rs,
                    ));
                }
                0b01 => {
                    // SMLAWy (bit5 clear, with Ra) / SMULWy (bit5 set; Ra field SBZ)
                    if n_top && rd != 0 {
                        return None;
                    }
                    return Some(make(
                        MediaOperation::HalfwordMultiply {
                            n_top: false,
                            m_top,
                            wide: true,
                            long: false,
                        },
                        c,
                        rn,
                        if n_top { 15 } else { rd },
                        rm,
                        rs,
                    ));
                }
                0b10 => {
                    return Some(make(
                        MediaOperation::HalfwordMultiply {
                            n_top,
                            m_top,
                            wide: false,
                            long: true,
                        },
                        c,
                        rn,
                        rd,
                        rm,
                        rs,
                    ));
                }
                _ => {
                    // SMULxy: Ra field SBZ
                    if rd != 0 {
                        return None;
                    }
                    return Some(make(
                        MediaOperation::HalfwordMultiply {
                            n_top,
                            m_top,
                            wide: false,
                            long: false,
                        },
                        c,
                        rn,
                        15,
                        rm,
                        rs,
                    ));
                }
            }
        }
        if bit_field(w, 7, 4) == 0b0101 && rs == 0 {
            // QADD Rd, Rm, Rn: d = sat(m +/- n'), n' = n or sat(2n)
            return Some(make(
                MediaOperation::SaturatingAdd {
                    subtract: op & 0b01 != 0,
                    doubling: op & 0b10 != 0,
                },
                c,
                rd,
                15,
                rn,
                rm,
            ));
        }
        None
    }

    /// The Thumb-2 encodings of the media/DSP operations (ARM DDI 0406C
    /// A6.3.3, A6.3.12-17), as their ARM forms.
    pub fn decode_thumb(hw0: u16, hw1: u16) -> Option<ArmInstruction> {
        let rn = (hw0 & 0xF) as usize;
        let rd = ((hw1 >> 8) & 0xF) as usize;
        let ra = (hw1 >> 12) as usize;
        let rm = (hw1 & 0xF) as usize;
        let c = ArmCondition::Always;
        let top = hw0 >> 4;
        if (0xFA8..=0xFAF).contains(&top) {
            if hw1 >> 12 != 0xF {
                return None;
            }
            let op1 = ((hw0 >> 4) & 0b111) as u32;
            let op2 = ((hw1 >> 4) & 0b1111) as u32;
            if op2 >> 3 == 0 {
                let unsigned = op2 & 0b0100 != 0;
                let variant = op2 & 0b11;
                let kind: ParallelKind = match (unsigned, variant) {
                    (false, 0) => ParallelKind::Signed,
                    (false, 1) => ParallelKind::Saturating,
                    (false, 2) => ParallelKind::Halving,
                    (true, 0) => ParallelKind::Unsigned,
                    (true, 1) => ParallelKind::UnsignedSaturating,
                    (true, 2) => ParallelKind::UnsignedHalving,
                    _ => return None,
                };
                let op: ParallelOperation = match op1 {
                    0b001 => ParallelOperation::Add16,
                    0b010 => ParallelOperation::AddSubtractExchange,
                    0b110 => ParallelOperation::SubtractAddExchange,
                    0b101 => ParallelOperation::Subtract16,
                    0b000 => ParallelOperation::Add8,
                    0b100 => ParallelOperation::Subtract8,
                    _ => return None,
                };
                return Some(make(MediaOperation::Parallel(op, kind), c, rd, 15, rn, rm));
            }
            if op2 >> 2 == 0b10 && (hw0 >> 4) & 0b1100 == 0b1000 {
                match ((hw0 >> 4) & 0b11, op2 & 0b11) {
                    (0b00, q) => {
                        return Some(make(
                            MediaOperation::SaturatingAdd {
                                subtract: q & 0b10 != 0,
                                doubling: q & 0b01 != 0,
                            },
                            c,
                            rd,
                            15,
                            rn,
                            rm,
                        ));
                    }
                    (0b10, 0b00) => {
                        return Some(make(MediaOperation::Select, c, rd, 15, rn, rm));
                    }
                    _ => return None,
                }
            }
            return None;
        }
        match top {
            0xF30 | 0xF32 | 0xF38 | 0xF3A => {
                // SSAT/USAT (and the 16-bit forms): hw1 = 0 imm3 Rd imm2 0 sat_imm
                if hw1 & 0x8020 != 0 {
                    return None;
                }
                let signed = hw0 & 0x0080 == 0;
                let asr = hw0 & 0x0020 != 0;
                let shift: i32 = ((((hw1 >> 12) & 0b111) as i32) << 2)
                    | (((hw1 >> 6) & 0b11) as i32);
                if asr && shift == 0 {
                    if hw1 & 0b1_0000 != 0 {
                        return None;
                    }
                    let sat_imm = (hw1 & 0xF) as i32;
                    return Some(make(
                        MediaOperation::Saturate16 {
                            signed,
                            bits: if signed { sat_imm + 1 } else { sat_imm },
                        },
                        c,
                        rd,
                        15,
                        rn,
                        0,
                    ));
                }
                let sat_imm = (hw1 & 0x1F) as i32;
                return Some(make(
                    MediaOperation::Saturate {
                        signed,
                        bits: if signed { sat_imm + 1 } else { sat_imm },
                        arithmetic_right: asr,
                        shift,
                    },
                    c,
                    rd,
                    15,
                    rn,
                    0,
                ));
            }
            0xFB1..=0xFB7 => {
                // Multiply: hw1 = Ra Rd 00 op2 Rm
                if hw1 & 0x00C0 != 0 {
                    return None;
                }
                let bit5 = hw1 & 0x20 != 0;
                let bit4 = hw1 & 0x10 != 0;
                let sel = (hw0 >> 4) & 0b111;
                match sel {
                    0b001 => {
                        return Some(make(
                            MediaOperation::HalfwordMultiply {
                                n_top: bit5,
                                m_top: bit4,
                                wide: false,
                                long: false,
                            },
                            c,
                            rd,
                            ra,
                            rn,
                            rm,
                        ));
                    }
                    0b010 if !bit5 => {
                        return Some(make(
                            MediaOperation::DualMultiply {
                                subtract: false,
                                exchange: bit4,
                                long: false,
                            },
                            c,
                            rd,
                            ra,
                            rn,
                            rm,
                        ));
                    }
                    0b011 if !bit5 => {
                        return Some(make(
                            MediaOperation::HalfwordMultiply {
                                n_top: false,
                                m_top: bit4,
                                wide: true,
                                long: false,
                            },
                            c,
                            rd,
                            ra,
                            rn,
                            rm,
                        ));
                    }
                    0b100 if !bit5 => {
                        return Some(make(
                            MediaOperation::DualMultiply {
                                subtract: true,
                                exchange: bit4,
                                long: false,
                            },
                            c,
                            rd,
                            ra,
                            rn,
                            rm,
                        ));
                    }
                    0b101 if !bit5 => {
                        return Some(make(
                            MediaOperation::MostSignificantMultiply {
                                subtract: false,
                                round: bit4,
                            },
                            c,
                            rd,
                            ra,
                            rn,
                            rm,
                        ));
                    }
                    0b110 if !bit5 => {
                        if ra == 15 {
                            return None;
                        }
                        return Some(make(
                            MediaOperation::MostSignificantMultiply {
                                subtract: true,
                                round: bit4,
                            },
                            c,
                            rd,
                            ra,
                            rn,
                            rm,
                        ));
                    }
                    0b111 if !bit5 && !bit4 => {
                        return Some(make(
                            MediaOperation::SumOfAbsoluteDifferences,
                            c,
                            rd,
                            ra,
                            rn,
                            rm,
                        ));
                    }
                    _ => return None,
                }
            }
            0xFB8..=0xFBF => {
                // Long multiply: hw1 = RdLo RdHi op2 Rm
                let rd_lo = ra;
                let rd_hi = rd;
                let op2 = ((hw1 >> 4) & 0xF) as u32;
                let long = |kind: MultiplyKind| {
                    ArmInstruction::Multiply(MultiplyInstruction {
                        condition: c,
                        kind,
                        set_flags: false,
                        rd: rd_hi,
                        ra: rd_lo,
                        rm: rn,
                        rs: rm,
                    })
                };
                match ((hw0 >> 4) & 0b111, op2) {
                    (0b000, 0b0000) => return Some(long(MultiplyKind::Smull)),
                    (0b010, 0b0000) => return Some(long(MultiplyKind::Umull)),
                    (0b100, 0b0000) => return Some(long(MultiplyKind::Smlal)),
                    (0b110, 0b0000) => return Some(long(MultiplyKind::Umlal)),
                    (0b110, 0b0110) => return Some(long(MultiplyKind::Umaal)),
                    (0b100, 0b1000..=0b1011) => {
                        return Some(make(
                            MediaOperation::HalfwordMultiply {
                                n_top: op2 & 0b10 != 0,
                                m_top: op2 & 0b01 != 0,
                                wide: false,
                                long: true,
                            },
                            c,
                            rd_hi,
                            rd_lo,
                            rn,
                            rm,
                        ));
                    }
                    (0b100, 0b1100..=0b1101) => {
                        return Some(make(
                            MediaOperation::DualMultiply {
                                subtract: false,
                                exchange: op2 & 1 != 0,
                                long: true,
                            },
                            c,
                            rd_hi,
                            rd_lo,
                            rn,
                            rm,
                        ));
                    }
                    (0b101, 0b1100..=0b1101) => {
                        return Some(make(
                            MediaOperation::DualMultiply {
                                subtract: true,
                                exchange: op2 & 1 != 0,
                                long: true,
                            },
                            c,
                            rd_hi,
                            rd_lo,
                            rn,
                            rm,
                        ));
                    }
                    _ => return None,
                }
            }
            _ => None,
        }
    }
}
