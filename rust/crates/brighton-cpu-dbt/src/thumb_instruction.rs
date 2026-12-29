//! Thumb/Thumb-2 instruction views, ported from
//! `engine/cpu/armv7/ThumbInstruction.swift`.

use crate::arm_instruction::{ARMInstruction, CoprocessorRegisterTransferInstruction, ProcessorHint};
use crate::shifter::{ARMCondition, ShiftType};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum ThumbDataProcessingOp {
    And = 0b0000,
    Eor = 0b0001,
    Lsl = 0b0010,
    Lsr = 0b0011,
    Asr = 0b0100,
    Adc = 0b0101,
    Sbc = 0b0110,
    Ror = 0b0111,
    Tst = 0b1000,
    Rsb = 0b1001,
    Cmp = 0b1010,
    Cmn = 0b1011,
    Orr = 0b1100,
    Mul = 0b1101,
    Bic = 0b1110,
    Mvn = 0b1111,
}

impl ThumbDataProcessingOp {
    pub fn from_raw(value: u8) -> Option<Self> {
        Some(match value {
            0b0000 => Self::And,
            0b0001 => Self::Eor,
            0b0010 => Self::Lsl,
            0b0011 => Self::Lsr,
            0b0100 => Self::Asr,
            0b0101 => Self::Adc,
            0b0110 => Self::Sbc,
            0b0111 => Self::Ror,
            0b1000 => Self::Tst,
            0b1001 => Self::Rsb,
            0b1010 => Self::Cmp,
            0b1011 => Self::Cmn,
            0b1100 => Self::Orr,
            0b1101 => Self::Mul,
            0b1110 => Self::Bic,
            0b1111 => Self::Mvn,
            _ => return None,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ThumbImmediateInstruction {
    pub op: ThumbImmediateOp,
    pub rdn: usize,
    pub imm8: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum ThumbImmediateOp {
    Mov = 0b00,
    Cmp = 0b01,
    Add = 0b10,
    Sub = 0b11,
}

impl ThumbImmediateOp {
    pub fn from_raw(value: u8) -> Option<Self> {
        Some(match value {
            0b00 => Self::Mov,
            0b01 => Self::Cmp,
            0b10 => Self::Add,
            0b11 => Self::Sub,
            _ => return None,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ThumbAddSubOperand2 {
    Register(usize),
    Immediate(u32),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ThumbAddSubInstruction {
    pub is_sub: bool,
    pub rd: usize,
    pub rn: usize,
    pub operand2: ThumbAddSubOperand2,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ThumbAluInstruction {
    pub op: ThumbDataProcessingOp,
    pub rdn: usize,
    pub rm: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum ThumbHiRegisterOp {
    Add = 0b00,
    Cmp = 0b01,
    Mov = 0b10,
}

impl ThumbHiRegisterOp {
    pub fn from_raw(value: u8) -> Option<Self> {
        Some(match value {
            0b00 => Self::Add,
            0b01 => Self::Cmp,
            0b10 => Self::Mov,
            _ => return None,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ThumbHiRegisterInstruction {
    pub op: ThumbHiRegisterOp,
    pub rdn: usize,
    pub rm: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ThumbBranchExchangeInstruction {
    pub rm: usize,
    pub link: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ThumbLoadStoreSize {
    Word,
    Byte,
    Halfword,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum ThumbLoadStoreRegisterOffsetOp {
    Str = 0b000,
    Strh = 0b001,
    Strb = 0b010,
    Ldrsb = 0b011,
    Ldr = 0b100,
    Ldrh = 0b101,
    Ldrb = 0b110,
    Ldrsh = 0b111,
}

impl ThumbLoadStoreRegisterOffsetOp {
    pub fn from_raw(value: u8) -> Option<Self> {
        Some(match value {
            0b000 => Self::Str,
            0b001 => Self::Strh,
            0b010 => Self::Strb,
            0b011 => Self::Ldrsb,
            0b100 => Self::Ldr,
            0b101 => Self::Ldrh,
            0b110 => Self::Ldrb,
            0b111 => Self::Ldrsh,
            _ => return None,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ThumbLoadStoreRegisterOffsetInstruction {
    pub op: ThumbLoadStoreRegisterOffsetOp,
    pub rd: usize,
    pub rn: usize,
    pub rm: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ThumbLoadStoreImmediateInstruction {
    pub is_load: bool,
    pub size: ThumbLoadStoreSize,
    pub rn: usize,
    pub rt: usize,
    pub offset: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ThumbLoadPCRelativeInstruction {
    pub rt: usize,
    pub offset: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ThumbAddressInstruction {
    pub uses_sp: bool,
    pub rd: usize,
    pub imm8: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ThumbAdjustStackInstruction {
    pub subtract: bool,
    pub imm7: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ThumbPushPopInstruction {
    pub is_load: bool,
    pub register_list: u16,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ThumbConditionalBranchInstruction {
    pub condition: ARMCondition,
    pub signed_offset: i32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ThumbBranchInstruction {
    pub signed_offset: i32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ThumbCompareBranchInstruction {
    pub branch_if_non_zero: bool,
    pub rn: usize,
    pub offset: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ThumbShiftImmediateInstruction {
    pub shift_type: ShiftType,
    pub rd: usize,
    pub rm: usize,
    pub imm5: u8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum ThumbExtendKind {
    SignedHalfword = 0b00,
    SignedByte = 0b01,
    UnsignedHalfword = 0b10,
    UnsignedByte = 0b11,
    UnsignedByte16 = 0b100,
    SignedByte16 = 0b101,
}

impl ThumbExtendKind {
    pub fn from_raw(value: u8) -> Option<Self> {
        Some(match value {
            0b00 => Self::SignedHalfword,
            0b01 => Self::SignedByte,
            0b10 => Self::UnsignedHalfword,
            0b11 => Self::UnsignedByte,
            0b100 => Self::UnsignedByte16,
            0b101 => Self::SignedByte16,
            _ => return None,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ThumbExtendInstruction {
    pub kind: ThumbExtendKind,
    pub rm: usize,
    pub rd: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ThumbShiftRegisterInstruction {
    pub shift_type: ShiftType,
    pub rd: usize,
    pub rn: usize,
    pub rm: usize,
    pub sets_flags: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ThumbClzInstruction {
    pub rd: usize,
    pub rm: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ThumbRbitInstruction {
    pub rd: usize,
    pub rm: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ThumbExtendWideInstruction {
    pub kind: ThumbExtendKind,
    pub rd: usize,
    pub rm: usize,
    pub rotate: usize,
    pub rn: Option<usize>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ThumbItInstruction {
    pub first_condition: u8,
    pub mask: u8,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ThumbMovWideInstruction {
    pub is_top: bool,
    pub rd: usize,
    pub imm16: u16,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ThumbBitFieldExtractInstruction {
    pub signed: bool,
    pub rd: usize,
    pub rn: usize,
    pub lsb: usize,
    pub width: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ThumbAddWideInstruction {
    pub rd: usize,
    pub rn: usize,
    pub imm12: u16,
    pub subtract: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ThumbAdrInstruction {
    pub rd: usize,
    pub imm12: u16,
    pub subtract: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ThumbBitFieldInsertInstruction {
    pub rd: usize,
    pub source_register: Option<usize>,
    pub lsb: usize,
    pub width: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum ThumbModifiedImmediateOp {
    And = 0b0000,
    Bic = 0b0001,
    Orr = 0b0010,
    Orn = 0b0011,
    Eor = 0b0100,
    Add = 0b1000,
    Adc = 0b1010,
    Sbc = 0b1011,
    Sub = 0b1101,
    Rsb = 0b1110,
}

impl ThumbModifiedImmediateOp {
    pub fn from_raw(value: u8) -> Option<Self> {
        Some(match value {
            0b0000 => Self::And,
            0b0001 => Self::Bic,
            0b0010 => Self::Orr,
            0b0011 => Self::Orn,
            0b0100 => Self::Eor,
            0b1000 => Self::Add,
            0b1010 => Self::Adc,
            0b1011 => Self::Sbc,
            0b1101 => Self::Sub,
            0b1110 => Self::Rsb,
            _ => return None,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ThumbDataProcessingImmediateInstruction {
    pub op: ThumbModifiedImmediateOp,
    pub set_flags: bool,
    pub rn: usize,
    pub rd: usize,
    pub imm32: u32,
    pub immediate_carry_out: Option<bool>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ThumbDataProcessingShiftedRegisterInstruction {
    pub op: ThumbModifiedImmediateOp,
    pub set_flags: bool,
    pub rn: usize,
    pub rd: usize,
    pub rm: usize,
    pub shift_type: ShiftType,
    pub shift_amount: u8,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ThumbBranchLinkInstruction {
    pub switches_to_arm: bool,
    pub signed_offset: i32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ThumbBranchWideInstruction {
    pub condition: ARMCondition,
    pub signed_offset: i32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ThumbLoadStoreWideInstruction {
    pub is_load: bool,
    pub is_byte: bool,
    pub is_halfword: bool,
    pub is_signed: bool,
    pub rn: usize,
    pub rt: usize,
    pub pre_indexed: bool,
    pub add_offset: bool,
    pub writeback: bool,
    pub offset: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ThumbLoadStoreRegisterInstruction {
    pub is_load: bool,
    pub is_byte: bool,
    pub is_halfword: bool,
    pub is_signed: bool,
    pub rn: usize,
    pub rt: usize,
    pub rm: usize,
    pub shift_amount: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ThumbBlockDataTransferInstruction {
    pub is_load: bool,
    pub is_increment: bool,
    pub writeback: bool,
    pub rn: usize,
    pub register_list: u16,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ThumbUmullInstruction {
    pub rd_lo: usize,
    pub rd_hi: usize,
    pub rn: usize,
    pub rm: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ThumbSmullInstruction {
    pub rd_lo: usize,
    pub rd_hi: usize,
    pub rn: usize,
    pub rm: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ThumbMulInstruction {
    pub rd: usize,
    pub rn: usize,
    pub rm: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ThumbMlaInstruction {
    pub rd: usize,
    pub rn: usize,
    pub rm: usize,
    pub ra: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ThumbAdvancedSIMDInstruction {
    pub arm_form_word: u32,
    pub instruction: ARMInstruction,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ThumbSmmulInstruction {
    pub rd: usize,
    pub rn: usize,
    pub rm: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ThumbPackHalfwordInstruction {
    pub use_top_bottom: bool,
    pub rn: usize,
    pub rd: usize,
    pub rm: usize,
    pub shift_amount: u8,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ThumbMlsInstruction {
    pub rd: usize,
    pub rn: usize,
    pub rm: usize,
    pub ra: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum ThumbReverseBytesKind {
    Word = 0b00,
    HalfwordWise = 0b01,
    SignedHalfword = 0b11,
}

impl ThumbReverseBytesKind {
    pub fn from_raw(value: u8) -> Option<Self> {
        Some(match value {
            0b00 => Self::Word,
            0b01 => Self::HalfwordWise,
            0b11 => Self::SignedHalfword,
            _ => return None,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ThumbReverseBytesInstruction {
    pub kind: ThumbReverseBytesKind,
    pub rd: usize,
    pub rm: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ThumbLoadStoreDualInstruction {
    pub is_load: bool,
    pub rn: usize,
    pub rt: usize,
    pub rt2: usize,
    pub pre_indexed: bool,
    pub add_offset: bool,
    pub writeback: bool,
    pub offset: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ThumbTableBranchInstruction {
    pub rn: usize,
    pub rm: usize,
    pub is_halfword: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ThumbInstruction {
    CoprocessorRegisterTransfer(CoprocessorRegisterTransferInstruction),
    ShiftImmediate(ThumbShiftImmediateInstruction),
    Immediate(ThumbImmediateInstruction),
    AddSub(ThumbAddSubInstruction),
    Alu(ThumbAluInstruction),
    HiRegister(ThumbHiRegisterInstruction),
    BranchExchange(ThumbBranchExchangeInstruction),
    LoadStoreImmediate(ThumbLoadStoreImmediateInstruction),
    LoadPCRelative(ThumbLoadPCRelativeInstruction),
    LoadStoreRegisterOffset(ThumbLoadStoreRegisterOffsetInstruction),
    Address(ThumbAddressInstruction),
    AdjustStack(ThumbAdjustStackInstruction),
    PushPop(ThumbPushPopInstruction),
    ConditionalBranch(ThumbConditionalBranchInstruction),
    Branch(ThumbBranchInstruction),
    CompareBranch(ThumbCompareBranchInstruction),
    Extend(ThumbExtendInstruction),
    ExtendWide(ThumbExtendWideInstruction),
    ShiftRegister(ThumbShiftRegisterInstruction),
    Clz(ThumbClzInstruction),
    ReadAPSR { rd: usize },
    WriteAPSR { rn: usize, mask: u32 },
    MemoryBarrier,
    ClearExclusive,
    Hint(ProcessorHint),
    It(ThumbItInstruction),
    MovWide(ThumbMovWideInstruction),
    BitFieldExtract(ThumbBitFieldExtractInstruction),
    AddWide(ThumbAddWideInstruction),
    Adr(ThumbAdrInstruction),
    BitFieldInsert(ThumbBitFieldInsertInstruction),
    DataProcessingImmediate(ThumbDataProcessingImmediateInstruction),
    DataProcessingShiftedRegister(ThumbDataProcessingShiftedRegisterInstruction),
    BranchLink(ThumbBranchLinkInstruction),
    BranchWide(ThumbBranchWideInstruction),
    LoadStoreWide(ThumbLoadStoreWideInstruction),
    LoadStoreRegister(ThumbLoadStoreRegisterInstruction),
    BlockDataTransfer(ThumbBlockDataTransferInstruction),
    TableBranch(ThumbTableBranchInstruction),
    LoadStoreDual(ThumbLoadStoreDualInstruction),
    Umull(ThumbUmullInstruction),
    Smull(ThumbSmullInstruction),
    Mla(ThumbMlaInstruction),
    Mul(ThumbMulInstruction),
    AdvancedSIMD(ThumbAdvancedSIMDInstruction),
    ArmEquivalent(ARMInstruction),
    Smmul(ThumbSmmulInstruction),
    PackHalfword(ThumbPackHalfwordInstruction),
    Rbit(ThumbRbitInstruction),
    Mls(ThumbMlsInstruction),
    ReverseBytes(ThumbReverseBytesInstruction),
    Unsupported { raw_halfword: u16, second_halfword: Option<u16> },
    Undefined { raw_halfword: u16, second_halfword: Option<u16> },
}
