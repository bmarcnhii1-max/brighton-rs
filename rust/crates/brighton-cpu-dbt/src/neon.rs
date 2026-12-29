//! `NEONInstruction`, `NEONStructureLoadStoreInstruction` and
//! `NEONDecoder`, ported from `engine/cpu/armv7/NEONInstruction.swift`.

use crate::arm_instruction::ARMInstruction;
use crate::bits::BitField32;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SameLengthOperation {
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LongOperation {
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WideOperation {
    Add,
    Subtract,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NarrowHighOperation {
    Add,
    RoundingAdd,
    Subtract,
    RoundingSubtract,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ByScalarOperation {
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShiftOperation {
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MiscOperation {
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NEONOperation {
    Same(SameLengthOperation),
    Long(LongOperation),
    Wide(WideOperation),
    NarrowHigh(NarrowHighOperation),
    ByScalar { op: ByScalarOperation, index: usize },
    Shift { op: ShiftOperation, amount: usize },
    Misc(MiscOperation),
    TableLookup { extends: bool, length: usize },
    DuplicateScalar { index: usize },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NEONInstruction {
    pub operation: NEONOperation,
    pub esize: usize,
    pub unsigned: bool,
    pub is_quad: bool,
    pub d: usize,
    pub n: usize,
    pub m: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NEONStructureForm {
    Multiple { registers: usize, spacing: usize },
    SingleLane { index: usize, spacing: usize },
    AllLanes { spacing: usize, registers: usize },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NEONStructureLoadStoreInstruction {
    pub is_load: bool,
    pub elements: usize,
    pub esize: usize,
    pub form: NEONStructureForm,
    pub d: usize,
    pub rn: usize,
    /// 15: no writeback; 13: add the transfer size; otherwise add `rm`
    pub rm: usize,
}

pub struct NEONDecoder;

fn same_list(op: SameLengthOperation) -> bool {
    matches!(
        op,
        SameLengthOperation::FloatAdd
            | SameLengthOperation::FloatSubtract
            | SameLengthOperation::FloatPairwiseAdd
            | SameLengthOperation::FloatAbsoluteDifference
            | SameLengthOperation::FloatMultiplyAccumulate
            | SameLengthOperation::FloatMultiplySubtract
            | SameLengthOperation::FloatMultiply
            | SameLengthOperation::FloatCompareEqual
            | SameLengthOperation::FloatCompareGreaterOrEqual
            | SameLengthOperation::FloatCompareGreater
            | SameLengthOperation::FloatAbsoluteCompareGreaterOrEqual
            | SameLengthOperation::FloatAbsoluteCompareGreater
            | SameLengthOperation::FloatMaximum
            | SameLengthOperation::FloatMinimum
            | SameLengthOperation::FloatPairwiseMaximum
            | SameLengthOperation::FloatPairwiseMinimum
            | SameLengthOperation::FloatReciprocalStep
            | SameLengthOperation::FloatReciprocalSquareRootStep
    )
}

fn same_unsigned_float(op: SameLengthOperation) -> bool {
    matches!(
        op,
        SameLengthOperation::FloatPairwiseAdd
            | SameLengthOperation::FloatPairwiseMaximum
            | SameLengthOperation::FloatPairwiseMinimum
    )
}

fn make(
    operation: NEONOperation,
    esize: usize,
    unsigned: bool,
    q: bool,
    d: usize,
    n: usize,
    m: usize,
) -> ARMInstruction {
    ARMInstruction::Neon(NEONInstruction { operation, esize, unsigned, is_quad: q, d, n, m })
}

impl NEONDecoder {
    pub fn decode_data_processing(w: u32) -> ARMInstruction {
        let u = w.bit(24);
        let d = (if w.bit(22) { 16 } else { 0 }) | w.bit_field(15, 12) as usize;
        let n = (if w.bit(7) { 16 } else { 0 }) | w.bit_field(19, 16) as usize;
        let m = (if w.bit(5) { 16 } else { 0 }) | w.bit_field(3, 0) as usize;
        let q = w.bit(6);
        let size = w.bit_field(21, 20) as usize;

        if !w.bit(23) {
            return Self::decode_three_same(w, u, q, size, d, n, m);
        }
        if w.bit(4) {
            return Self::decode_shift(w, u, d, m);
        }
        if size != 0b11 {
            if q {
                return Self::decode_by_scalar(w, u, size, d, n);
            }
            return Self::decode_different_lengths(w, u, size, d, n, m);
        }
        if !u {
            return ARMInstruction::Undefined { raw_word: w };
        }
        if !w.bit(11) {
            return Self::decode_misc(w, q, d, m);
        }
        if w.bit_field(11, 10) == 0b10 {
            let length = w.bit_field(9, 8) as usize + 1;
            if n + length > 32 {
                return ARMInstruction::Undefined { raw_word: w };
            }
            return make(
                NEONOperation::TableLookup { extends: w.bit(6), length },
                8, true, false, d, n, m,
            );
        }
        if w.bit_field(11, 7) == 0b11000 {
            let imm4 = w.bit_field(19, 16) as usize;
            let esize: usize;
            let index: usize;
            if imm4 & 1 != 0 {
                esize = 8;
                index = imm4 >> 1;
            } else if imm4 & 0b10 != 0 {
                esize = 16;
                index = imm4 >> 2;
            } else if imm4 & 0b100 != 0 {
                esize = 32;
                index = imm4 >> 3;
            } else {
                return ARMInstruction::Undefined { raw_word: w };
            }
            if q && d & 1 != 0 {
                return ARMInstruction::Undefined { raw_word: w };
            }
            return make(
                NEONOperation::DuplicateScalar { index },
                esize, true, q, d, 0, m,
            );
        }
        ARMInstruction::Undefined { raw_word: w }
    }

    fn decode_three_same(w: u32, u: bool, q: bool, size: usize, d: usize, n: usize, m: usize) -> ARMInstruction {
        if q && (d | n | m) & 1 != 0 {
            return ARMInstruction::Undefined { raw_word: w };
        }
        let b = w.bit(4);
        let is_float_size = size & 0b10 == 0;
        let operation: SameLengthOperation;
        let mut esize = 8 << size;
        let mut allows64 = false;
        match (w.bit_field(11, 8), b) {
            (0b0000, false) => operation = SameLengthOperation::HalvingAdd,
            (0b0000, true) => {
                operation = SameLengthOperation::SaturatingAdd;
                allows64 = true;
            }
            (0b0001, false) => operation = SameLengthOperation::RoundingHalvingAdd,
            (0b0001, true) => {
                let bitwise = if u {
                    [
                        SameLengthOperation::ExclusiveOr,
                        SameLengthOperation::BitwiseSelect,
                        SameLengthOperation::BitwiseInsertIfTrue,
                        SameLengthOperation::BitwiseInsertIfFalse,
                    ]
                } else {
                    [
                        SameLengthOperation::And,
                        SameLengthOperation::BitClear,
                        SameLengthOperation::Or,
                        SameLengthOperation::OrNot,
                    ]
                };
                operation = bitwise[size & 3];
                esize = 64;
                allows64 = true;
            }
            (0b0010, false) => operation = SameLengthOperation::HalvingSubtract,
            (0b0010, true) => {
                operation = SameLengthOperation::SaturatingSubtract;
                allows64 = true;
            }
            (0b0011, false) => operation = SameLengthOperation::CompareGreater,
            (0b0011, true) => operation = SameLengthOperation::CompareGreaterOrEqual,
            (0b0100, false) => {
                operation = SameLengthOperation::ShiftLeft;
                allows64 = true;
            }
            (0b0100, true) => {
                operation = SameLengthOperation::SaturatingShiftLeft;
                allows64 = true;
            }
            (0b0101, false) => {
                operation = SameLengthOperation::RoundingShiftLeft;
                allows64 = true;
            }
            (0b0101, true) => {
                operation = SameLengthOperation::SaturatingRoundingShiftLeft;
                allows64 = true;
            }
            (0b0110, false) => operation = SameLengthOperation::Maximum,
            (0b0110, true) => operation = SameLengthOperation::Minimum,
            (0b0111, false) => operation = SameLengthOperation::AbsoluteDifference,
            (0b0111, true) => operation = SameLengthOperation::AbsoluteDifferenceAccumulate,
            (0b1000, false) => {
                operation = if u { SameLengthOperation::Subtract } else { SameLengthOperation::Add };
                allows64 = true;
            }
            (0b1000, true) => {
                operation = if u { SameLengthOperation::CompareEqual } else { SameLengthOperation::Test };
            }
            (0b1001, false) => {
                operation = if u {
                    SameLengthOperation::MultiplySubtract
                } else {
                    SameLengthOperation::MultiplyAccumulate
                };
            }
            (0b1001, true) => {
                operation = if u {
                    SameLengthOperation::PolynomialMultiply
                } else {
                    SameLengthOperation::Multiply
                };
                if u && size != 0 {
                    return ARMInstruction::Undefined { raw_word: w };
                }
            }
            (0b1010, _) => {
                operation = if b {
                    SameLengthOperation::PairwiseMinimum
                } else {
                    SameLengthOperation::PairwiseMaximum
                };
                if q {
                    return ARMInstruction::Undefined { raw_word: w };
                }
            }
            (0b1011, false) => {
                operation = if u {
                    SameLengthOperation::SaturatingRoundingDoublingMultiplyHigh
                } else {
                    SameLengthOperation::SaturatingDoublingMultiplyHigh
                };
                if size == 0 || size == 3 {
                    return ARMInstruction::Undefined { raw_word: w };
                }
            }
            (0b1011, true) => {
                if u || q {
                    return ARMInstruction::Undefined { raw_word: w };
                }
                operation = SameLengthOperation::PairwiseAdd;
            }
            (0b1100, _) => return ARMInstruction::Undefined { raw_word: w },
            (0b1101, false) => {
                operation = if is_float_size {
                    if u { SameLengthOperation::FloatPairwiseAdd } else { SameLengthOperation::FloatAdd }
                } else if u {
                    SameLengthOperation::FloatAbsoluteDifference
                } else {
                    SameLengthOperation::FloatSubtract
                };
                if operation == SameLengthOperation::FloatPairwiseAdd && q {
                    return ARMInstruction::Undefined { raw_word: w };
                }
                esize = 32;
            }
            (0b1101, true) => {
                if !u {
                    operation = if is_float_size {
                        SameLengthOperation::FloatMultiplyAccumulate
                    } else {
                        SameLengthOperation::FloatMultiplySubtract
                    };
                } else if is_float_size {
                    operation = SameLengthOperation::FloatMultiply;
                } else {
                    return ARMInstruction::Undefined { raw_word: w };
                }
                esize = 32;
            }
            (0b1110, false) => {
                if !u {
                    if !is_float_size {
                        return ARMInstruction::Undefined { raw_word: w };
                    }
                    operation = SameLengthOperation::FloatCompareEqual;
                } else {
                    operation = if is_float_size {
                        SameLengthOperation::FloatCompareGreaterOrEqual
                    } else {
                        SameLengthOperation::FloatCompareGreater
                    };
                }
                esize = 32;
            }
            (0b1110, true) => {
                if !u {
                    return ARMInstruction::Undefined { raw_word: w };
                }
                operation = if is_float_size {
                    SameLengthOperation::FloatAbsoluteCompareGreaterOrEqual
                } else {
                    SameLengthOperation::FloatAbsoluteCompareGreater
                };
                esize = 32;
            }
            (0b1111, false) => {
                operation = if u {
                    if is_float_size {
                        SameLengthOperation::FloatPairwiseMaximum
                    } else {
                        SameLengthOperation::FloatPairwiseMinimum
                    }
                } else if is_float_size {
                    SameLengthOperation::FloatMaximum
                } else {
                    SameLengthOperation::FloatMinimum
                };
                if u && q {
                    return ARMInstruction::Undefined { raw_word: w };
                }
                esize = 32;
            }
            (0b1111, true) => {
                if u {
                    return ARMInstruction::Undefined { raw_word: w };
                }
                operation = if is_float_size {
                    SameLengthOperation::FloatReciprocalStep
                } else {
                    SameLengthOperation::FloatReciprocalSquareRootStep
                };
                esize = 32;
            }
            _ => return ARMInstruction::Undefined { raw_word: w },
        }
        if esize == 64 && size == 3 && !allows64 {
            return ARMInstruction::Undefined { raw_word: w };
        }
        if size == 3 && !allows64 {
            return ARMInstruction::Undefined { raw_word: w };
        }
        if same_list(operation) && size & 1 != 0 {
            return ARMInstruction::Undefined { raw_word: w };
        }
        let _ = same_unsigned_float;
        make(NEONOperation::Same(operation), esize, u, q, d, n, m)
    }

    fn decode_different_lengths(w: u32, u: bool, size: usize, d: usize, n: usize, m: usize) -> ARMInstruction {
        let esize = 8 << size;
        let op: NEONOperation;
        match w.bit_field(11, 8) {
            0b0000 => op = NEONOperation::Long(LongOperation::Add),
            0b0001 => op = NEONOperation::Wide(WideOperation::Add),
            0b0010 => op = NEONOperation::Long(LongOperation::Subtract),
            0b0011 => op = NEONOperation::Wide(WideOperation::Subtract),
            0b0100 => {
                op = NEONOperation::NarrowHigh(if u {
                    NarrowHighOperation::RoundingAdd
                } else {
                    NarrowHighOperation::Add
                })
            }
            0b0101 => op = NEONOperation::Long(LongOperation::AbsoluteDifferenceAccumulate),
            0b0110 => {
                op = NEONOperation::NarrowHigh(if u {
                    NarrowHighOperation::RoundingSubtract
                } else {
                    NarrowHighOperation::Subtract
                })
            }
            0b0111 => op = NEONOperation::Long(LongOperation::AbsoluteDifference),
            0b1000 => op = NEONOperation::Long(LongOperation::MultiplyAccumulate),
            0b1001 => op = NEONOperation::Long(LongOperation::SaturatingDoublingMultiplyAccumulate),
            0b1010 => op = NEONOperation::Long(LongOperation::MultiplySubtract),
            0b1011 => op = NEONOperation::Long(LongOperation::SaturatingDoublingMultiplySubtract),
            0b1100 => op = NEONOperation::Long(LongOperation::Multiply),
            0b1101 => op = NEONOperation::Long(LongOperation::SaturatingDoublingMultiply),
            0b1110 => {
                if u || size != 0 {
                    return ARMInstruction::Undefined { raw_word: w };
                }
                op = NEONOperation::Long(LongOperation::PolynomialMultiply);
            }
            _ => return ARMInstruction::Undefined { raw_word: w },
        }
        if let NEONOperation::Long(long) = op {
            if matches!(
                long,
                LongOperation::SaturatingDoublingMultiply
                    | LongOperation::SaturatingDoublingMultiplyAccumulate
                    | LongOperation::SaturatingDoublingMultiplySubtract
            ) && (u || size == 0)
            {
                return ARMInstruction::Undefined { raw_word: w };
            }
        }
        match op {
            NEONOperation::NarrowHigh(_) => {
                if (n | m) & 1 != 0 {
                    return ARMInstruction::Undefined { raw_word: w };
                }
            }
            NEONOperation::Wide(_) => {
                if (d | n) & 1 != 0 {
                    return ARMInstruction::Undefined { raw_word: w };
                }
            }
            _ => {
                if d & 1 != 0 {
                    return ARMInstruction::Undefined { raw_word: w };
                }
            }
        }
        make(op, esize, u, false, d, n, m)
    }

    fn decode_by_scalar(w: u32, u: bool, size: usize, d: usize, n: usize) -> ARMInstruction {
        if size != 1 && size != 2 {
            return ARMInstruction::Undefined { raw_word: w };
        }
        let vm = w.bit_field(3, 0) as usize;
        let m_bit = usize::from(w.bit(5));
        let m = if size == 1 { vm & 0b111 } else { vm };
        let index = if size == 1 { (m_bit << 1) | (vm >> 3) } else { m_bit };
        let op: ByScalarOperation;
        let mut long = false;
        match w.bit_field(11, 8) {
            0b0000 => op = ByScalarOperation::MultiplyAccumulate,
            0b0001 => op = ByScalarOperation::FloatMultiplyAccumulate,
            0b0010 => {
                op = ByScalarOperation::MultiplyAccumulateLong;
                long = true;
            }
            0b0011 => {
                op = ByScalarOperation::SaturatingDoublingMultiplyAccumulateLong;
                long = true;
            }
            0b0100 => op = ByScalarOperation::MultiplySubtract,
            0b0101 => op = ByScalarOperation::FloatMultiplySubtract,
            0b0110 => {
                op = ByScalarOperation::MultiplySubtractLong;
                long = true;
            }
            0b0111 => {
                op = ByScalarOperation::SaturatingDoublingMultiplySubtractLong;
                long = true;
            }
            0b1000 => op = ByScalarOperation::Multiply,
            0b1001 => op = ByScalarOperation::FloatMultiply,
            0b1010 => {
                op = ByScalarOperation::MultiplyLong;
                long = true;
            }
            0b1011 => {
                op = ByScalarOperation::SaturatingDoublingMultiplyLong;
                long = true;
            }
            0b1100 => op = ByScalarOperation::SaturatingDoublingMultiplyHigh,
            0b1101 => op = ByScalarOperation::SaturatingRoundingDoublingMultiplyHigh,
            _ => return ARMInstruction::Undefined { raw_word: w },
        }
        if matches!(
            op,
            ByScalarOperation::FloatMultiplyAccumulate
                | ByScalarOperation::FloatMultiplySubtract
                | ByScalarOperation::FloatMultiply
        ) && size != 2
        {
            return ARMInstruction::Undefined { raw_word: w };
        }
        let q = if long { false } else { u };
        let unsigned = if long { u } else { false };
        if matches!(
            op,
            ByScalarOperation::SaturatingDoublingMultiplyAccumulateLong
                | ByScalarOperation::SaturatingDoublingMultiplySubtractLong
                | ByScalarOperation::SaturatingDoublingMultiplyLong
        ) && u
        {
            return ARMInstruction::Undefined { raw_word: w };
        }
        if if long { d & 1 != 0 } else { q && (d | n) & 1 != 0 } {
            return ARMInstruction::Undefined { raw_word: w };
        }
        make(
            NEONOperation::ByScalar { op, index },
            8 << size, unsigned, q, d, n, m,
        )
    }

    fn decode_shift(w: u32, u: bool, d: usize, m: usize) -> ARMInstruction {
        let l = w.bit(7);
        let imm6 = w.bit_field(21, 16) as usize;
        let q = w.bit(6);
        let esize: usize;
        if l {
            esize = 64;
        } else if imm6 & 0b10_0000 != 0 {
            esize = 32;
        } else if imm6 & 0b01_0000 != 0 {
            esize = 16;
        } else if imm6 & 0b00_1000 != 0 {
            esize = 8;
        } else {
            return ARMInstruction::Undefined { raw_word: w };
        }
        let right = (if l { 64 } else { 2 * esize }) - imm6;
        let left = imm6 - if l { 0 } else { esize };
        let op: ShiftOperation;
        let amount: usize;
        let mut narrow = false;
        let mut widen = false;
        match w.bit_field(11, 8) {
            0b0000 => {
                op = ShiftOperation::ShiftRight;
                amount = right;
            }
            0b0001 => {
                op = ShiftOperation::ShiftRightAccumulate;
                amount = right;
            }
            0b0010 => {
                op = ShiftOperation::RoundingShiftRight;
                amount = right;
            }
            0b0011 => {
                op = ShiftOperation::RoundingShiftRightAccumulate;
                amount = right;
            }
            0b0100 => {
                if !u {
                    return ARMInstruction::Undefined { raw_word: w };
                }
                op = ShiftOperation::ShiftRightInsert;
                amount = right;
            }
            0b0101 => {
                op = if u { ShiftOperation::ShiftLeftInsert } else { ShiftOperation::ShiftLeft };
                amount = left;
            }
            0b0110 => {
                if !u {
                    return ARMInstruction::Undefined { raw_word: w };
                }
                op = ShiftOperation::SaturatingShiftLeftUnsigned;
                amount = left;
            }
            0b0111 => {
                op = ShiftOperation::SaturatingShiftLeft;
                amount = left;
            }
            0b1000 => {
                if l {
                    return ARMInstruction::Undefined { raw_word: w };
                }
                op = if u {
                    if q {
                        ShiftOperation::SaturatingRoundingShiftRightUnsignedNarrow
                    } else {
                        ShiftOperation::SaturatingShiftRightUnsignedNarrow
                    }
                } else if q {
                    ShiftOperation::RoundingShiftRightNarrow
                } else {
                    ShiftOperation::ShiftRightNarrow
                };
                amount = right;
                narrow = true;
            }
            0b1001 => {
                if l {
                    return ARMInstruction::Undefined { raw_word: w };
                }
                op = if q {
                    ShiftOperation::SaturatingRoundingShiftRightNarrow
                } else {
                    ShiftOperation::SaturatingShiftRightNarrow
                };
                amount = right;
                narrow = true;
            }
            0b1010 => {
                if l || q {
                    return ARMInstruction::Undefined { raw_word: w };
                }
                op = ShiftOperation::ShiftLeftLong;
                amount = left;
                widen = true;
            }
            0b1110 | 0b1111 => return ARMInstruction::Unsupported { raw_word: w },
            _ => return ARMInstruction::Undefined { raw_word: w },
        }
        if narrow {
            if m & 1 != 0 {
                return ARMInstruction::Undefined { raw_word: w };
            }
            return make(NEONOperation::Shift { op, amount }, esize, u, false, d, 0, m);
        }
        if widen {
            if d & 1 != 0 {
                return ARMInstruction::Undefined { raw_word: w };
            }
            return make(NEONOperation::Shift { op, amount }, esize, u, false, d, 0, m);
        }
        if q && (d | m) & 1 != 0 {
            return ARMInstruction::Undefined { raw_word: w };
        }
        make(NEONOperation::Shift { op, amount }, esize, u, q, d, 0, m)
    }

    fn decode_misc(w: u32, q: bool, d: usize, m: usize) -> ARMInstruction {
        let size = w.bit_field(19, 18) as usize;
        let esize = 8 << size;
        let b = w.bit_field(10, 6) as usize;

        let same = |op: MiscOperation, esize: usize, unsigned: bool| -> ARMInstruction {
            if q && (d | m) & 1 != 0 {
                return ARMInstruction::Undefined { raw_word: w };
            }
            make(NEONOperation::Misc(op), esize, unsigned, q, d, 0, m)
        };

        match w.bit_field(17, 16) {
            0b00 => match b >> 1 {
                0b0000 => {
                    if size == 3 {
                        ARMInstruction::Undefined { raw_word: w }
                    } else {
                        same(MiscOperation::Reverse64, esize, false)
                    }
                }
                0b0001 => {
                    if size >= 2 {
                        ARMInstruction::Undefined { raw_word: w }
                    } else {
                        same(MiscOperation::Reverse32, esize, false)
                    }
                }
                0b0010 => {
                    if size != 0 {
                        ARMInstruction::Undefined { raw_word: w }
                    } else {
                        same(MiscOperation::Reverse16, esize, false)
                    }
                }
                0b0100 | 0b0101 => {
                    if size == 3 {
                        ARMInstruction::Undefined { raw_word: w }
                    } else {
                        same(MiscOperation::PairwiseAddLong, esize, w.bit(7))
                    }
                }
                0b1000 => {
                    if size == 3 {
                        ARMInstruction::Undefined { raw_word: w }
                    } else {
                        same(MiscOperation::CountLeadingSignBits, esize, false)
                    }
                }
                0b1001 => {
                    if size == 3 {
                        ARMInstruction::Undefined { raw_word: w }
                    } else {
                        same(MiscOperation::CountLeadingZeros, esize, false)
                    }
                }
                0b1010 => {
                    if size != 0 {
                        ARMInstruction::Undefined { raw_word: w }
                    } else {
                        same(MiscOperation::CountOnes, esize, false)
                    }
                }
                0b1011 => {
                    if size != 0 {
                        ARMInstruction::Undefined { raw_word: w }
                    } else {
                        same(MiscOperation::Not, 64, false)
                    }
                }
                0b1100 | 0b1101 => {
                    if size == 3 {
                        ARMInstruction::Undefined { raw_word: w }
                    } else {
                        same(MiscOperation::PairwiseAddAccumulateLong, esize, w.bit(7))
                    }
                }
                0b1110 => {
                    if size == 3 {
                        ARMInstruction::Undefined { raw_word: w }
                    } else {
                        same(MiscOperation::SaturatingAbsolute, esize, false)
                    }
                }
                0b1111 => {
                    if size == 3 {
                        ARMInstruction::Undefined { raw_word: w }
                    } else {
                        same(MiscOperation::SaturatingNegate, esize, false)
                    }
                }
                _ => ARMInstruction::Undefined { raw_word: w },
            },
            0b01 => {
                let float = w.bit(10);
                if size == 3 || (float && size != 2) {
                    return ARMInstruction::Undefined { raw_word: w };
                }
                let e = if float { 32 } else { esize };
                match w.bit_field(9, 7) {
                    0b000 => same(MiscOperation::CompareGreaterThanZero { float }, e, false),
                    0b001 => same(MiscOperation::CompareGreaterOrEqualZero { float }, e, false),
                    0b010 => same(MiscOperation::CompareEqualZero { float }, e, false),
                    0b011 => same(MiscOperation::CompareLessOrEqualZero { float }, e, false),
                    0b100 => same(MiscOperation::CompareLessThanZero { float }, e, false),
                    0b110 => same(MiscOperation::Absolute { float }, e, false),
                    0b111 => same(MiscOperation::Negate { float }, e, false),
                    _ => ARMInstruction::Undefined { raw_word: w },
                }
            }
            0b10 => match b >> 1 {
                0b0000 => {
                    if size != 0 {
                        ARMInstruction::Undefined { raw_word: w }
                    } else {
                        same(MiscOperation::Swap, 64, false)
                    }
                }
                0b0001 => {
                    if size == 3 {
                        ARMInstruction::Undefined { raw_word: w }
                    } else {
                        same(MiscOperation::Transpose, esize, false)
                    }
                }
                0b0010 => {
                    if size == 3 || (!q && size == 2) {
                        ARMInstruction::Undefined { raw_word: w }
                    } else {
                        same(MiscOperation::Unzip, esize, false)
                    }
                }
                0b0011 => {
                    if size == 3 || (!q && size == 2) {
                        ARMInstruction::Undefined { raw_word: w }
                    } else {
                        same(MiscOperation::Zip, esize, false)
                    }
                }
                0b0100 | 0b0101 => {
                    if size == 3 || m & 1 != 0 {
                        return ARMInstruction::Undefined { raw_word: w };
                    }
                    let op = match b {
                        0b01000 => MiscOperation::MoveNarrow,
                        0b01001 => MiscOperation::SaturatingMoveUnsignedNarrow,
                        _ => MiscOperation::SaturatingMoveNarrow,
                    };
                    make(NEONOperation::Misc(op), esize, b == 0b01011, false, d, 0, m)
                }
                0b0110 => {
                    if b & 1 != 0 || size == 3 || d & 1 != 0 {
                        return ARMInstruction::Undefined { raw_word: w };
                    }
                    make(NEONOperation::Misc(MiscOperation::ShiftLeftLongByElementSize), esize, false, false, d, 0, m)
                }
                _ => ARMInstruction::Undefined { raw_word: w },
            },
            _ => {
                if size != 2 {
                    return ARMInstruction::Undefined { raw_word: w };
                }
                match b >> 1 {
                    0b1000 | 0b1010 => same(MiscOperation::ReciprocalEstimate { float: w.bit(8) }, 32, false),
                    0b1001 | 0b1011 => {
                        same(MiscOperation::ReciprocalSquareRootEstimate { float: w.bit(8) }, 32, false)
                    }
                    0b1100 | 0b1101 => same(MiscOperation::ConvertToFloat, 32, w.bit(7)),
                    0b1110 | 0b1111 => same(MiscOperation::ConvertFromFloat, 32, w.bit(7)),
                    _ => ARMInstruction::Undefined { raw_word: w },
                }
            }
        }
    }

    /// an element/structure load/store word (`1111 0100 A.L0 ...` in ARM form)
    pub fn decode_structure_load_store(w: u32) -> ARMInstruction {
        let is_load = w.bit(21);
        let d = (if w.bit(22) { 16 } else { 0 }) | w.bit_field(15, 12) as usize;
        let rn = w.bit_field(19, 16) as usize;
        let rm = w.bit_field(3, 0) as usize;
        if rn == 15 {
            return ARMInstruction::Undefined { raw_word: w };
        }
        let make_instr = |elements: usize, esize: usize, form: NEONStructureForm, last_register: usize| -> ARMInstruction {
            if last_register >= 32 {
                return ARMInstruction::Undefined { raw_word: w };
            }
            ARMInstruction::NeonStructureLoadStore(NEONStructureLoadStoreInstruction {
                is_load,
                elements,
                esize,
                form,
                d,
                rn,
                rm,
            })
        };
        if !w.bit(23) {
            let size = w.bit_field(7, 6) as usize;
            let esize = 8 << size;
            let (elements, registers, spacing) = match w.bit_field(11, 8) {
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
                _ => return ARMInstruction::Undefined { raw_word: w },
            };
            if size == 3 && elements != 1 {
                return ARMInstruction::Undefined { raw_word: w };
            }
            let last = if elements == 1 {
                d + registers - 1
            } else {
                d + (registers - 1) + (elements - 1) * spacing
            };
            return make_instr(
                elements,
                esize,
                NEONStructureForm::Multiple { registers, spacing },
                last,
            );
        }
        let elements = w.bit_field(9, 8) as usize + 1;
        if w.bit_field(11, 10) == 0b11 {
            if !is_load {
                return ARMInstruction::Undefined { raw_word: w };
            }
            let size = w.bit_field(7, 6) as usize;
            let t = w.bit(5);
            let esize = if size == 3 {
                if elements == 4 { 32 } else { 0 }
            } else {
                8 << size
            };
            if esize == 0 {
                return ARMInstruction::Undefined { raw_word: w };
            }
            if elements == 1 {
                let registers = if t { 2 } else { 1 };
                return make_instr(
                    1,
                    esize,
                    NEONStructureForm::AllLanes { spacing: 1, registers },
                    d + registers - 1,
                );
            }
            let spacing = if t { 2 } else { 1 };
            return make_instr(
                elements,
                esize,
                NEONStructureForm::AllLanes { spacing, registers: 1 },
                d + (elements - 1) * spacing,
            );
        }
        let size = w.bit_field(11, 10) as usize;
        let index_align = w.bit_field(7, 4) as usize;
        let esize = 8 << size;
        let index: usize;
        let spacing: usize;
        match size {
            0 => {
                index = index_align >> 1;
                spacing = 1;
            }
            1 => {
                index = index_align >> 2;
                spacing = if elements > 1 && index_align & 0b10 != 0 { 2 } else { 1 };
            }
            _ => {
                index = index_align >> 3;
                spacing = if elements > 1 && index_align & 0b100 != 0 { 2 } else { 1 };
            }
        }
        make_instr(
            elements,
            esize,
            NEONStructureForm::SingleLane { index, spacing },
            d + (elements - 1) * spacing,
        )
    }
}

