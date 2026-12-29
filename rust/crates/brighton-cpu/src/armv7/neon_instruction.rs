//! Advanced SIMD (NEON) instruction types and decoder, ported from
//! `NEONInstruction.swift`.

use super::arm_instruction::ArmInstruction;
use super::bits::{bit, bit_field};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NeonSameLengthOperation {
    HalvingAdd,
    RoundingHalvingAdd,
    SaturatingAdd,
    HalvingSubtract,
    SaturatingSubtract,
    CompareGreater,
    CompareGreaterOrEqual,
    ShiftLeft,
    SaturatingShiftLeft,
    RoundingShiftLeft,
    SaturatingRoundingShiftLeft,
    Maximum,
    Minimum,
    AbsoluteDifference,
    AbsoluteDifferenceAccumulate,
    Add,
    Subtract,
    Test,
    CompareEqual,
    MultiplyAccumulate,
    MultiplySubtract,
    Multiply,
    PolynomialMultiply,
    PairwiseMaximum,
    PairwiseMinimum,
    PairwiseAdd,
    SaturatingDoublingMultiplyHigh,
    SaturatingRoundingDoublingMultiplyHigh,
    And,
    BitClear,
    Or,
    OrNot,
    ExclusiveOr,
    BitwiseSelect,
    BitwiseInsertIfTrue,
    BitwiseInsertIfFalse,
    FloatAdd,
    FloatSubtract,
    FloatPairwiseAdd,
    FloatAbsoluteDifference,
    FloatMultiplyAccumulate,
    FloatMultiplySubtract,
    FloatMultiply,
    FloatCompareEqual,
    FloatCompareGreaterOrEqual,
    FloatCompareGreater,
    FloatAbsoluteCompareGreaterOrEqual,
    FloatAbsoluteCompareGreater,
    FloatMaximum,
    FloatMinimum,
    FloatPairwiseMaximum,
    FloatPairwiseMinimum,
    FloatReciprocalStep,
    FloatReciprocalSquareRootStep,
}

impl NeonSameLengthOperation {
    fn is_float(self) -> bool {
        matches!(
            self,
            Self::FloatAdd
                | Self::FloatSubtract
                | Self::FloatPairwiseAdd
                | Self::FloatAbsoluteDifference
                | Self::FloatMultiplyAccumulate
                | Self::FloatMultiplySubtract
                | Self::FloatMultiply
                | Self::FloatCompareEqual
                | Self::FloatCompareGreaterOrEqual
                | Self::FloatCompareGreater
                | Self::FloatAbsoluteCompareGreaterOrEqual
                | Self::FloatAbsoluteCompareGreater
                | Self::FloatMaximum
                | Self::FloatMinimum
                | Self::FloatPairwiseMaximum
                | Self::FloatPairwiseMinimum
                | Self::FloatReciprocalStep
                | Self::FloatReciprocalSquareRootStep
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NeonLongOperation {
    Add,
    Subtract,
    AbsoluteDifferenceAccumulate,
    AbsoluteDifference,
    MultiplyAccumulate,
    MultiplySubtract,
    Multiply,
    PolynomialMultiply,
    SaturatingDoublingMultiply,
    SaturatingDoublingMultiplyAccumulate,
    SaturatingDoublingMultiplySubtract,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NeonWideOperation {
    Add,
    Subtract,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NeonNarrowHighOperation {
    Add,
    RoundingAdd,
    Subtract,
    RoundingSubtract,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NeonByScalarOperation {
    MultiplyAccumulate,
    MultiplySubtract,
    Multiply,
    FloatMultiplyAccumulate,
    FloatMultiplySubtract,
    FloatMultiply,
    MultiplyAccumulateLong,
    MultiplySubtractLong,
    MultiplyLong,
    SaturatingDoublingMultiplyAccumulateLong,
    SaturatingDoublingMultiplySubtractLong,
    SaturatingDoublingMultiplyLong,
    SaturatingDoublingMultiplyHigh,
    SaturatingRoundingDoublingMultiplyHigh,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NeonShiftOperation {
    ShiftRight,
    ShiftRightAccumulate,
    RoundingShiftRight,
    RoundingShiftRightAccumulate,
    ShiftRightInsert,
    ShiftLeft,
    ShiftLeftInsert,
    SaturatingShiftLeft,
    SaturatingShiftLeftUnsigned,
    ShiftRightNarrow,
    RoundingShiftRightNarrow,
    SaturatingShiftRightNarrow,
    SaturatingRoundingShiftRightNarrow,
    SaturatingShiftRightUnsignedNarrow,
    SaturatingRoundingShiftRightUnsignedNarrow,
    ShiftLeftLong,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NeonMiscOperation {
    Reverse64,
    Reverse32,
    Reverse16,
    PairwiseAddLong,
    PairwiseAddAccumulateLong,
    CountLeadingSignBits,
    CountLeadingZeros,
    CountOnes,
    Not,
    SaturatingAbsolute,
    SaturatingNegate,
    CompareGreaterThanZero { float: bool },
    CompareGreaterOrEqualZero { float: bool },
    CompareEqualZero { float: bool },
    CompareLessOrEqualZero { float: bool },
    CompareLessThanZero { float: bool },
    Absolute { float: bool },
    Negate { float: bool },
    Swap,
    Transpose,
    Unzip,
    Zip,
    MoveNarrow,
    SaturatingMoveNarrow,
    SaturatingMoveUnsignedNarrow,
    ShiftLeftLongByElementSize,
    ReciprocalEstimate { float: bool },
    ReciprocalSquareRootEstimate { float: bool },
    ConvertToFloat,
    ConvertFromFloat,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NeonOperation {
    Same(NeonSameLengthOperation),
    Long(NeonLongOperation),
    Wide(NeonWideOperation),
    NarrowHigh(NeonNarrowHighOperation),
    ByScalar { operation: NeonByScalarOperation, index: i32 },
    Shift { operation: NeonShiftOperation, amount: i32 },
    Misc(NeonMiscOperation),
    /// `VTBL`/`VTBX` with a `length`-register table starting at `n`.
    TableLookup { extends: bool, length: i32 },
    DuplicateScalar { index: i32 },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NeonInstruction {
    pub operation: NeonOperation,
    pub esize: i32,
    pub unsigned: bool,
    pub is_quad: bool,
    pub d: usize,
    pub n: usize,
    pub m: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NeonStructureForm {
    /// `registers` groups, each of `elements` registers spaced by `spacing`.
    Multiple { registers: i32, spacing: i32 },
    SingleLane { index: i32, spacing: i32 },
    /// `registers` is 2 only for `VLD1` with `T` set.
    AllLanes { spacing: i32, registers: i32 },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NeonStructureLoadStoreInstruction {
    pub is_load: bool,
    /// `n`: the structure's element count.
    pub elements: i32,
    pub esize: i32,
    pub form: NeonStructureForm,
    pub d: usize,
    pub rn: usize,
    /// 15: no writeback; 13: add the transfer size; otherwise add `Rm`.
    pub rm: usize,
}

pub struct NeonDecoder;

impl NeonDecoder {
    pub fn decode_data_processing(w: u32) -> ArmInstruction {
        let u = bit(w, 24);
        let d = (if bit(w, 22) { 16 } else { 0 }) | bit_field(w, 15, 12) as usize;
        let n = (if bit(w, 7) { 16 } else { 0 }) | bit_field(w, 19, 16) as usize;
        let m = (if bit(w, 5) { 16 } else { 0 }) | bit_field(w, 3, 0) as usize;
        let q = bit(w, 6);
        let size = bit_field(w, 21, 20) as i32;

        if !bit(w, 23) {
            return Self::decode_three_same(w, u, q, size, d, n, m);
        }
        if bit(w, 4) {
            return Self::decode_shift(w, u, d, m);
        }
        if size != 0b11 {
            return if q {
                Self::decode_by_scalar(w, u, size, d, n)
            } else {
                Self::decode_different_lengths(w, u, size, d, n, m)
            };
        }
        if !u {
            // VEXT has its own decoder; anything reaching here is reserved.
            return ArmInstruction::Undefined { raw_word: w };
        }
        if !bit(w, 11) {
            return Self::decode_misc(w, q, d, m);
        }
        if bit_field(w, 11, 10) == 0b10 {
            let length = bit_field(w, 9, 8) as i32 + 1;
            if n + length as usize > 32 {
                return ArmInstruction::Undefined { raw_word: w };
            }
            return Self::make(
                NeonOperation::TableLookup { extends: bit(w, 6), length },
                8,
                true,
                false,
                d,
                n,
                m,
            );
        }
        if bit_field(w, 11, 7) == 0b11000 {
            let imm4 = bit_field(w, 19, 16) as i32;
            let (esize, index) = if imm4 & 1 != 0 {
                (8, imm4 >> 1)
            } else if imm4 & 0b10 != 0 {
                (16, imm4 >> 2)
            } else if imm4 & 0b100 != 0 {
                (32, imm4 >> 3)
            } else {
                return ArmInstruction::Undefined { raw_word: w };
            };
            if q && d & 1 != 0 {
                return ArmInstruction::Undefined { raw_word: w };
            }
            return Self::make(
                NeonOperation::DuplicateScalar { index },
                esize,
                true,
                q,
                d,
                0,
                m,
            );
        }
        ArmInstruction::Undefined { raw_word: w }
    }

    fn make(
        operation: NeonOperation,
        esize: i32,
        unsigned: bool,
        q: bool,
        d: usize,
        n: usize,
        m: usize,
    ) -> ArmInstruction {
        ArmInstruction::Neon(NeonInstruction {
            operation,
            esize,
            unsigned,
            is_quad: q,
            d,
            n,
            m,
        })
    }

    fn decode_three_same(
        w: u32,
        u: bool,
        q: bool,
        size: i32,
        d: usize,
        n: usize,
        m: usize,
    ) -> ArmInstruction {
        if q && ((d | n | m) & 1) != 0 {
            return ArmInstruction::Undefined { raw_word: w };
        }
        let b = bit(w, 4);
        let is_float_size = size & 0b10 == 0;
        use NeonSameLengthOperation as Op;
        let operation: Op;
        let mut esize = 8 << size;
        let mut allows64 = false;
        match (bit_field(w, 11, 8), b) {
            (0b0000, false) => operation = Op::HalvingAdd,
            (0b0000, true) => {
                operation = Op::SaturatingAdd;
                allows64 = true;
            }
            (0b0001, false) => operation = Op::RoundingHalvingAdd,
            (0b0001, true) => {
                let bitwise: [Op; 4] = if u {
                    [Op::ExclusiveOr, Op::BitwiseSelect, Op::BitwiseInsertIfTrue, Op::BitwiseInsertIfFalse]
                } else {
                    [Op::And, Op::BitClear, Op::Or, Op::OrNot]
                };
                operation = bitwise[size as usize];
                esize = 64;
                allows64 = true;
            }
            (0b0010, false) => operation = Op::HalvingSubtract,
            (0b0010, true) => {
                operation = Op::SaturatingSubtract;
                allows64 = true;
            }
            (0b0011, false) => operation = Op::CompareGreater,
            (0b0011, true) => operation = Op::CompareGreaterOrEqual,
            (0b0100, false) => {
                operation = Op::ShiftLeft;
                allows64 = true;
            }
            (0b0100, true) => {
                operation = Op::SaturatingShiftLeft;
                allows64 = true;
            }
            (0b0101, false) => {
                operation = Op::RoundingShiftLeft;
                allows64 = true;
            }
            (0b0101, true) => {
                operation = Op::SaturatingRoundingShiftLeft;
                allows64 = true;
            }
            (0b0110, false) => operation = Op::Maximum,
            (0b0110, true) => operation = Op::Minimum,
            (0b0111, false) => operation = Op::AbsoluteDifference,
            (0b0111, true) => operation = Op::AbsoluteDifferenceAccumulate,
            (0b1000, false) => {
                operation = if u { Op::Subtract } else { Op::Add };
                allows64 = true;
            }
            (0b1000, true) => operation = if u { Op::CompareEqual } else { Op::Test },
            (0b1001, false) => {
                operation = if u { Op::MultiplySubtract } else { Op::MultiplyAccumulate };
            }
            (0b1001, true) => {
                operation = if u { Op::PolynomialMultiply } else { Op::Multiply };
                if u && size != 0 {
                    return ArmInstruction::Undefined { raw_word: w };
                }
            }
            (0b1010, _) => {
                operation = if b { Op::PairwiseMinimum } else { Op::PairwiseMaximum };
                if q {
                    return ArmInstruction::Undefined { raw_word: w };
                }
            }
            (0b1011, false) => {
                operation = if u {
                    Op::SaturatingRoundingDoublingMultiplyHigh
                } else {
                    Op::SaturatingDoublingMultiplyHigh
                };
                if size == 0 || size == 3 {
                    return ArmInstruction::Undefined { raw_word: w };
                }
            }
            (0b1011, true) => {
                if u || q {
                    return ArmInstruction::Undefined { raw_word: w };
                }
                operation = Op::PairwiseAdd;
            }
            (0b1100, _) => {
                // VFMA/VFMS: VFPv4, not on the Cortex-A8.
                return ArmInstruction::Undefined { raw_word: w };
            }
            (0b1101, false) => {
                operation = if is_float_size {
                    if u { Op::FloatPairwiseAdd } else { Op::FloatAdd }
                } else if u {
                    Op::FloatAbsoluteDifference
                } else {
                    Op::FloatSubtract
                };
                if operation == Op::FloatPairwiseAdd && q {
                    return ArmInstruction::Undefined { raw_word: w };
                }
                esize = 32;
            }
            (0b1101, true) => {
                if !u {
                    operation = if is_float_size {
                        Op::FloatMultiplyAccumulate
                    } else {
                        Op::FloatMultiplySubtract
                    };
                } else if is_float_size {
                    operation = Op::FloatMultiply;
                } else {
                    return ArmInstruction::Undefined { raw_word: w };
                }
                esize = 32;
            }
            (0b1110, false) => {
                if !u {
                    if !is_float_size {
                        return ArmInstruction::Undefined { raw_word: w };
                    }
                    operation = Op::FloatCompareEqual;
                } else {
                    operation = if is_float_size {
                        Op::FloatCompareGreaterOrEqual
                    } else {
                        Op::FloatCompareGreater
                    };
                }
                esize = 32;
            }
            (0b1110, true) => {
                if !u {
                    return ArmInstruction::Undefined { raw_word: w };
                }
                operation = if is_float_size {
                    Op::FloatAbsoluteCompareGreaterOrEqual
                } else {
                    Op::FloatAbsoluteCompareGreater
                };
                esize = 32;
            }
            (0b1111, false) => {
                operation = if u {
                    if is_float_size { Op::FloatPairwiseMaximum } else { Op::FloatPairwiseMinimum }
                } else if is_float_size {
                    Op::FloatMaximum
                } else {
                    Op::FloatMinimum
                };
                if u && q {
                    return ArmInstruction::Undefined { raw_word: w };
                }
                esize = 32;
            }
            (0b1111, true) => {
                if u {
                    return ArmInstruction::Undefined { raw_word: w };
                }
                operation = if is_float_size {
                    Op::FloatReciprocalStep
                } else {
                    Op::FloatReciprocalSquareRootStep
                };
                esize = 32;
            }
            _ => return ArmInstruction::Undefined { raw_word: w },
        }
        if esize == 64 && size == 3 && !allows64 {
            return ArmInstruction::Undefined { raw_word: w };
        }
        if size == 3 && !allows64 {
            return ArmInstruction::Undefined { raw_word: w };
        }
        if operation.is_float() && size & 1 != 0 {
            // sz = 1 (double-precision vectors) is reserved.
            return ArmInstruction::Undefined { raw_word: w };
        }
        Self::make(NeonOperation::Same(operation), esize, u, q, d, n, m)
    }

    fn decode_different_lengths(
        w: u32,
        u: bool,
        size: i32,
        d: usize,
        n: usize,
        m: usize,
    ) -> ArmInstruction {
        let esize = 8 << size;
        let op: NeonOperation = match bit_field(w, 11, 8) {
            0b0000 => NeonOperation::Long(NeonLongOperation::Add),
            0b0001 => NeonOperation::Wide(NeonWideOperation::Add),
            0b0010 => NeonOperation::Long(NeonLongOperation::Subtract),
            0b0011 => NeonOperation::Wide(NeonWideOperation::Subtract),
            0b0100 => NeonOperation::NarrowHigh(if u {
                NeonNarrowHighOperation::RoundingAdd
            } else {
                NeonNarrowHighOperation::Add
            }),
            0b0101 => NeonOperation::Long(NeonLongOperation::AbsoluteDifferenceAccumulate),
            0b0110 => NeonOperation::NarrowHigh(if u {
                NeonNarrowHighOperation::RoundingSubtract
            } else {
                NeonNarrowHighOperation::Subtract
            }),
            0b0111 => NeonOperation::Long(NeonLongOperation::AbsoluteDifference),
            0b1000 => NeonOperation::Long(NeonLongOperation::MultiplyAccumulate),
            0b1001 => NeonOperation::Long(NeonLongOperation::SaturatingDoublingMultiplyAccumulate),
            0b1010 => NeonOperation::Long(NeonLongOperation::MultiplySubtract),
            0b1011 => NeonOperation::Long(NeonLongOperation::SaturatingDoublingMultiplySubtract),
            0b1100 => NeonOperation::Long(NeonLongOperation::Multiply),
            0b1101 => NeonOperation::Long(NeonLongOperation::SaturatingDoublingMultiply),
            0b1110 => {
                if u || size != 0 {
                    return ArmInstruction::Undefined { raw_word: w };
                }
                NeonOperation::Long(NeonLongOperation::PolynomialMultiply)
            }
            _ => return ArmInstruction::Undefined { raw_word: w },
        };
        if let NeonOperation::Long(long) = op {
            if matches!(
                long,
                NeonLongOperation::SaturatingDoublingMultiply
                    | NeonLongOperation::SaturatingDoublingMultiplyAccumulate
                    | NeonLongOperation::SaturatingDoublingMultiplySubtract
            ) && (u || size == 0)
            {
                return ArmInstruction::Undefined { raw_word: w };
            }
        }
        match op {
            NeonOperation::NarrowHigh(_) => {
                if (n | m) & 1 != 0 {
                    return ArmInstruction::Undefined { raw_word: w };
                }
            }
            NeonOperation::Wide(_) => {
                if (d | n) & 1 != 0 {
                    return ArmInstruction::Undefined { raw_word: w };
                }
            }
            _ => {
                if d & 1 != 0 {
                    return ArmInstruction::Undefined { raw_word: w };
                }
            }
        }
        Self::make(op, esize, u, false, d, n, m)
    }

    fn decode_by_scalar(w: u32, u: bool, size: i32, d: usize, n: usize) -> ArmInstruction {
        if size != 1 && size != 2 {
            return ArmInstruction::Undefined { raw_word: w };
        }
        let vm = bit_field(w, 3, 0) as i32;
        let m_bit = if bit(w, 5) { 1 } else { 0 };
        let m = if size == 1 { (vm & 0b111) as usize } else { vm as usize };
        let index = if size == 1 { (m_bit << 1) | (vm >> 3) } else { m_bit };
        use NeonByScalarOperation as Op;
        let op: Op;
        let mut long = false;
        match bit_field(w, 11, 8) {
            0b0000 => op = Op::MultiplyAccumulate,
            0b0001 => op = Op::FloatMultiplyAccumulate,
            0b0010 => {
                op = Op::MultiplyAccumulateLong;
                long = true;
            }
            0b0011 => {
                op = Op::SaturatingDoublingMultiplyAccumulateLong;
                long = true;
            }
            0b0100 => op = Op::MultiplySubtract,
            0b0101 => op = Op::FloatMultiplySubtract,
            0b0110 => {
                op = Op::MultiplySubtractLong;
                long = true;
            }
            0b0111 => {
                op = Op::SaturatingDoublingMultiplySubtractLong;
                long = true;
            }
            0b1000 => op = Op::Multiply,
            0b1001 => op = Op::FloatMultiply,
            0b1010 => {
                op = Op::MultiplyLong;
                long = true;
            }
            0b1011 => {
                op = Op::SaturatingDoublingMultiplyLong;
                long = true;
            }
            0b1100 => op = Op::SaturatingDoublingMultiplyHigh,
            0b1101 => op = Op::SaturatingRoundingDoublingMultiplyHigh,
            _ => return ArmInstruction::Undefined { raw_word: w },
        }
        if matches!(
            op,
            Op::FloatMultiplyAccumulate | Op::FloatMultiplySubtract | Op::FloatMultiply
        ) && size != 2
        {
            return ArmInstruction::Undefined { raw_word: w };
        }
        let q = if long { false } else { u };
        let unsigned = if long { u } else { false };
        if matches!(
            op,
            Op::SaturatingDoublingMultiplyAccumulateLong
                | Op::SaturatingDoublingMultiplySubtractLong
                | Op::SaturatingDoublingMultiplyLong
        ) && u
        {
            return ArmInstruction::Undefined { raw_word: w };
        }
        if if long { d & 1 != 0 } else { q && ((d | n) & 1) != 0 } {
            return ArmInstruction::Undefined { raw_word: w };
        }
        Self::make(
            NeonOperation::ByScalar { operation: op, index },
            8 << size,
            unsigned,
            q,
            d,
            n,
            m,
        )
    }

    fn decode_shift(w: u32, u: bool, d: usize, m: usize) -> ArmInstruction {
        let l = bit(w, 7);
        let imm6 = bit_field(w, 21, 16) as i32;
        let q = bit(w, 6);
        let esize: i32 = if l {
            64
        } else if imm6 & 0b10_0000 != 0 {
            32
        } else if imm6 & 0b01_0000 != 0 {
            16
        } else if imm6 & 0b00_1000 != 0 {
            8
        } else {
            // one register and a modified immediate, decoded elsewhere.
            return ArmInstruction::Undefined { raw_word: w };
        };
        let right = (if l { 64 } else { 2 * esize }) - imm6;
        let left = imm6 - (if l { 0 } else { esize });
        use NeonShiftOperation as Op;
        let op: Op;
        let amount: i32;
        let mut narrow = false;
        let mut widen = false;
        match bit_field(w, 11, 8) {
            0b0000 => {
                op = Op::ShiftRight;
                amount = right;
            }
            0b0001 => {
                op = Op::ShiftRightAccumulate;
                amount = right;
            }
            0b0010 => {
                op = Op::RoundingShiftRight;
                amount = right;
            }
            0b0011 => {
                op = Op::RoundingShiftRightAccumulate;
                amount = right;
            }
            0b0100 => {
                if !u {
                    return ArmInstruction::Undefined { raw_word: w };
                }
                op = Op::ShiftRightInsert;
                amount = right;
            }
            0b0101 => {
                op = if u { Op::ShiftLeftInsert } else { Op::ShiftLeft };
                amount = left;
            }
            0b0110 => {
                if !u {
                    return ArmInstruction::Undefined { raw_word: w };
                }
                op = Op::SaturatingShiftLeftUnsigned;
                amount = left;
            }
            0b0111 => {
                op = Op::SaturatingShiftLeft;
                amount = left;
            }
            0b1000 => {
                if l {
                    return ArmInstruction::Undefined { raw_word: w };
                }
                op = if u {
                    if q {
                        Op::SaturatingRoundingShiftRightUnsignedNarrow
                    } else {
                        Op::SaturatingShiftRightUnsignedNarrow
                    }
                } else if q {
                    Op::RoundingShiftRightNarrow
                } else {
                    Op::ShiftRightNarrow
                };
                amount = right;
                narrow = true;
            }
            0b1001 => {
                if l {
                    return ArmInstruction::Undefined { raw_word: w };
                }
                op = if q {
                    Op::SaturatingRoundingShiftRightNarrow
                } else {
                    Op::SaturatingShiftRightNarrow
                };
                amount = right;
                narrow = true;
            }
            0b1010 => {
                if l || q {
                    return ArmInstruction::Undefined { raw_word: w };
                }
                op = Op::ShiftLeftLong;
                amount = left;
                widen = true;
            }
            0b1110 | 0b1111 => {
                return ArmInstruction::Unsupported { raw_word: w };
            }
            _ => return ArmInstruction::Undefined { raw_word: w },
        }
        if narrow {
            if m & 1 != 0 {
                return ArmInstruction::Undefined { raw_word: w };
            }
            return Self::make(
                NeonOperation::Shift { operation: op, amount },
                esize,
                u,
                false,
                d,
                0,
                m,
            );
        }
        if widen {
            if d & 1 != 0 {
                return ArmInstruction::Undefined { raw_word: w };
            }
            return Self::make(
                NeonOperation::Shift { operation: op, amount },
                esize,
                u,
                false,
                d,
                0,
                m,
            );
        }
        if q && ((d | m) & 1) != 0 {
            return ArmInstruction::Undefined { raw_word: w };
        }
        Self::make(
            NeonOperation::Shift { operation: op, amount },
            esize,
            u,
            q,
            d,
            0,
            m,
        )
    }

    fn decode_misc(w: u32, q: bool, d: usize, m: usize) -> ArmInstruction {
        let size = bit_field(w, 19, 18) as i32;
        let esize = 8 << size;
        let b = bit_field(w, 10, 6) as i32;
        use NeonMiscOperation as Op;

        fn same(
            w: u32,
            q: bool,
            d: usize,
            m: usize,
            op: Op,
            esize: i32,
            unsigned: bool,
        ) -> ArmInstruction {
            if q && ((d | m) & 1) != 0 {
                return ArmInstruction::Undefined { raw_word: w };
            }
            NeonDecoder::make(
                NeonOperation::Misc(op),
                esize,
                unsigned,
                q,
                d,
                0,
                m,
            )
        }

        match bit_field(w, 17, 16) {
            0b00 => match b >> 1 {
                0b0000 => {
                    if size == 3 {
                        ArmInstruction::Undefined { raw_word: w }
                    } else {
                        same(w, q, d, m, Op::Reverse64, esize, false)
                    }
                }
                0b0001 => {
                    if size >= 2 {
                        ArmInstruction::Undefined { raw_word: w }
                    } else {
                        same(w, q, d, m, Op::Reverse32, esize, false)
                    }
                }
                0b0010 => {
                    if size != 0 {
                        ArmInstruction::Undefined { raw_word: w }
                    } else {
                        same(w, q, d, m, Op::Reverse16, esize, false)
                    }
                }
                0b0100 | 0b0101 => {
                    if size == 3 {
                        ArmInstruction::Undefined { raw_word: w }
                    } else {
                        same(w, q, d, m, Op::PairwiseAddLong, esize, bit(w, 7))
                    }
                }
                0b1000 => {
                    if size == 3 {
                        ArmInstruction::Undefined { raw_word: w }
                    } else {
                        same(w, q, d, m, Op::CountLeadingSignBits, esize, false)
                    }
                }
                0b1001 => {
                    if size == 3 {
                        ArmInstruction::Undefined { raw_word: w }
                    } else {
                        same(w, q, d, m, Op::CountLeadingZeros, esize, false)
                    }
                }
                0b1010 => {
                    if size != 0 {
                        ArmInstruction::Undefined { raw_word: w }
                    } else {
                        same(w, q, d, m, Op::CountOnes, esize, false)
                    }
                }
                0b1011 => {
                    if size != 0 {
                        ArmInstruction::Undefined { raw_word: w }
                    } else {
                        same(w, q, d, m, Op::Not, 64, false)
                    }
                }
                0b1100 | 0b1101 => {
                    if size == 3 {
                        ArmInstruction::Undefined { raw_word: w }
                    } else {
                        same(w, q, d, m, Op::PairwiseAddAccumulateLong, esize, bit(w, 7))
                    }
                }
                0b1110 => {
                    if size == 3 {
                        ArmInstruction::Undefined { raw_word: w }
                    } else {
                        same(w, q, d, m, Op::SaturatingAbsolute, esize, false)
                    }
                }
                0b1111 => {
                    if size == 3 {
                        ArmInstruction::Undefined { raw_word: w }
                    } else {
                        same(w, q, d, m, Op::SaturatingNegate, esize, false)
                    }
                }
                _ => ArmInstruction::Undefined { raw_word: w },
            },
            0b01 => {
                let float = bit(w, 10);
                if size == 3 || (float && size != 2) {
                    return ArmInstruction::Undefined { raw_word: w };
                }
                let e = if float { 32 } else { esize };
                let op = match bit_field(w, 9, 7) {
                    0b000 => Op::CompareGreaterThanZero { float },
                    0b001 => Op::CompareGreaterOrEqualZero { float },
                    0b010 => Op::CompareEqualZero { float },
                    0b011 => Op::CompareLessOrEqualZero { float },
                    0b100 => Op::CompareLessThanZero { float },
                    0b110 => Op::Absolute { float },
                    0b111 => Op::Negate { float },
                    _ => return ArmInstruction::Undefined { raw_word: w },
                };
                same(w, q, d, m, op, e, false)
            }
            0b10 => match b >> 1 {
                0b0000 => {
                    if size != 0 {
                        ArmInstruction::Undefined { raw_word: w }
                    } else {
                        same(w, q, d, m, Op::Swap, 64, false)
                    }
                }
                0b0001 => {
                    if size == 3 {
                        ArmInstruction::Undefined { raw_word: w }
                    } else {
                        same(w, q, d, m, Op::Transpose, esize, false)
                    }
                }
                0b0010 => {
                    if size == 3 || (!q && size == 2) {
                        ArmInstruction::Undefined { raw_word: w }
                    } else {
                        same(w, q, d, m, Op::Unzip, esize, false)
                    }
                }
                0b0011 => {
                    if size == 3 || (!q && size == 2) {
                        ArmInstruction::Undefined { raw_word: w }
                    } else {
                        same(w, q, d, m, Op::Zip, esize, false)
                    }
                }
                0b0100 | 0b0101 => {
                    if size == 3 || m & 1 != 0 {
                        return ArmInstruction::Undefined { raw_word: w };
                    }
                    let op = match b {
                        0b01000 => Op::MoveNarrow,
                        0b01001 => Op::SaturatingMoveUnsignedNarrow,
                        _ => Op::SaturatingMoveNarrow,
                    };
                    NeonDecoder::make(
                        NeonOperation::Misc(op),
                        esize,
                        b == 0b01011,
                        false,
                        d,
                        0,
                        m,
                    )
                }
                0b0110 => {
                    if b & 1 != 0 || size == 3 || d & 1 != 0 {
                        return ArmInstruction::Undefined { raw_word: w };
                    }
                    NeonDecoder::make(
                        NeonOperation::Misc(Op::ShiftLeftLongByElementSize),
                        esize,
                        false,
                        false,
                        d,
                        0,
                        m,
                    )
                }
                _ => ArmInstruction::Undefined { raw_word: w },
            },
            _ => {
                if size != 2 {
                    return ArmInstruction::Undefined { raw_word: w };
                }
                match b >> 1 {
                    0b1000 | 0b1010 => same(
                        w, q, d, m, Op::ReciprocalEstimate { float: bit(w, 8) }, 32, false,
                    ),
                    0b1001 | 0b1011 => same(
                        w, q, d, m, Op::ReciprocalSquareRootEstimate { float: bit(w, 8) }, 32, false,
                    ),
                    0b1100 | 0b1101 => same(
                        w, q, d, m, Op::ConvertToFloat, 32, bit(w, 7),
                    ),
                    0b1110 | 0b1111 => same(
                        w, q, d, m, Op::ConvertFromFloat, 32, bit(w, 7),
                    ),
                    _ => ArmInstruction::Undefined { raw_word: w },
                }
            }
        }
    }

    /// An element/structure load/store word (`1111 0100 A.L0 ...` in ARM form).
    pub fn decode_structure_load_store(w: u32) -> ArmInstruction {
        let is_load = bit(w, 21);
        let d = (if bit(w, 22) { 16 } else { 0 }) | bit_field(w, 15, 12) as usize;
        let rn = bit_field(w, 19, 16) as usize;
        let rm = bit_field(w, 3, 0) as usize;
        if rn == 15 {
            return ArmInstruction::Undefined { raw_word: w };
        }

        fn make(
            w: u32,
            is_load: bool,
            elements: i32,
            esize: i32,
            form: NeonStructureForm,
            d: usize,
            rn: usize,
            rm: usize,
            last_register: i32,
        ) -> ArmInstruction {
            if last_register >= 32 {
                return ArmInstruction::Undefined { raw_word: w };
            }
            ArmInstruction::NeonStructureLoadStore(NeonStructureLoadStoreInstruction {
                is_load,
                elements,
                esize,
                form,
                d,
                rn,
                rm,
            })
        }

        if !bit(w, 23) {
            let size = bit_field(w, 7, 6) as i32;
            let esize = 8 << size;
            let (elements, registers, spacing): (i32, i32, i32) =
                match bit_field(w, 11, 8) {
                    0b0111 => (1, 1, 1),
                    0b1010 => (1, 2, 1),
                    0b0110 => (1, 3, 1),
                    0b0010 => (1, 4, 1),
                    0b1000 => (2, 1, 1),
                    0b1001 => (2, 1, 2),
                    0b0011 => (2, 2, 2),
                    0b0100 => (3, 1, 1),
                    0b0101 => (3, 1, 2),
                    0b0000 => (4, 1, 1),
                    0b0001 => (4, 1, 2),
                    _ => return ArmInstruction::Undefined { raw_word: w },
                };
            if size == 3 && elements != 1 {
                return ArmInstruction::Undefined { raw_word: w };
            }
            let last = if elements == 1 {
                d as i32 + registers - 1
            } else {
                d as i32 + (registers - 1) + (elements - 1) * spacing
            };
            return make(
                w,
                is_load,
                elements,
                esize,
                NeonStructureForm::Multiple { registers, spacing },
                d,
                rn,
                rm,
                last,
            );
        }

        let elements = bit_field(w, 9, 8) as i32 + 1;
        if bit_field(w, 11, 10) == 0b11 {
            if !is_load {
                return ArmInstruction::Undefined { raw_word: w };
            }
            let size = bit_field(w, 7, 6) as i32;
            let t = bit(w, 5);
            let esize: i32 = if size == 3 {
                if elements == 4 { 32 } else { 0 }
            } else {
                8 << size
            };
            if esize == 0 {
                return ArmInstruction::Undefined { raw_word: w };
            }
            if elements == 1 {
                let registers = if t { 2 } else { 1 };
                return make(
                    w,
                    is_load,
                    1,
                    esize,
                    NeonStructureForm::AllLanes { spacing: 1, registers },
                    d,
                    rn,
                    rm,
                    d as i32 + registers - 1,
                );
            }
            let spacing = if t { 2 } else { 1 };
            return make(
                w,
                is_load,
                elements,
                esize,
                NeonStructureForm::AllLanes { spacing, registers: 1 },
                d,
                rn,
                rm,
                d as i32 + (elements - 1) * spacing,
            );
        }
        let size = bit_field(w, 11, 10) as i32;
        let index_align = bit_field(w, 7, 4) as i32;
        let esize = 8 << size;
        let (index, spacing) = match size {
            0 => (index_align >> 1, 1),
            1 => (
                index_align >> 2,
                if elements > 1 && index_align & 0b10 != 0 { 2 } else { 1 },
            ),
            _ => (
                index_align >> 3,
                if elements > 1 && index_align & 0b100 != 0 { 2 } else { 1 },
            ),
        };
        make(
            w,
            is_load,
            elements,
            esize,
            NeonStructureForm::SingleLane { index, spacing },
            d,
            rn,
            rm,
            d as i32 + (elements - 1) * spacing,
        )
    }
}
