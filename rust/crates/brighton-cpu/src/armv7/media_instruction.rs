//! The ARMv6 "media" and DSP integer instructions, ported from
//! `MediaInstruction.swift`.

use super::condition::ArmCondition;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParallelOperation {
    Add16,
    AddSubtractExchange,
    SubtractAddExchange,
    Subtract16,
    Add8,
    Subtract8,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParallelKind {
    Signed,
    Saturating,
    Halving,
    Unsigned,
    UnsignedSaturating,
    UnsignedHalving,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExtendKind {
    SignedByte,
    SignedHalfword,
    SignedBytePair,
    UnsignedByte,
    UnsignedHalfword,
    UnsignedBytePair,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaOperation {
    Parallel(ParallelOperation, ParallelKind),
    /// `d = (accumulate ? n : 0) + extend(m ROR rotation)`
    Extend { kind: ExtendKind, rotation: i32, accumulate: bool },
    /// `PKHTB` (`top` true) or `PKHBT` (`top` false).
    PackHalfword { top: bool, shift: i32 },
    /// `SSAT`/`USAT`.
    Saturate { signed: bool, bits: i32, arithmetic_right: bool, shift: i32 },
    Saturate16 { signed: bool, bits: i32 },
    Select,
    Reverse16,
    ReverseSignedHalfword,
    ReverseBits,
    /// `SMLAD`/`SMUAD`/`SMLSD`/`SMUSD`, and with `long` `SMLALD`/`SMLSLD`.
    DualMultiply { subtract: bool, exchange: bool, long: bool },
    /// `SMMUL`/`SMMLA`/`SMMLS` (+`R` rounding).
    MostSignificantMultiply { subtract: bool, round: bool },
    SumOfAbsoluteDifferences,
    /// `SMLAxy`/`SMULxy`, `SMLAWy`/`SMULWy`, `SMLALxy`.
    HalfwordMultiply { n_top: bool, m_top: bool, wide: bool, long: bool },
    /// `QADD`/`QSUB`/`QDADD`/`QDSUB`.
    SaturatingAdd { subtract: bool, doubling: bool },
    SignedBitFieldExtract { lsb: i32, width: i32 },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MediaInstruction {
    pub condition: ArmCondition,
    pub operation: MediaOperation,
    pub d: usize,
    pub a: usize,
    pub n: usize,
    pub m: usize,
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
