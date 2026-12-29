//! ARM-state instruction views, ported from
//! `engine/cpu/armv7/ARMInstruction.swift` and the instruction structs
//! declared beside the VFP/NEON decoders.

use crate::media::MediaInstruction;
use crate::neon::{NEONInstruction, NEONStructureLoadStoreInstruction};
use crate::shifter::{ARMCondition, ShiftType, ShifterOperand};
use crate::vfp::VFPDataProcessingInstruction;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum DataProcessingOp {
    And = 0b0000,
    Eor = 0b0001,
    Sub = 0b0010,
    Rsb = 0b0011,
    Add = 0b0100,
    Adc = 0b0101,
    Sbc = 0b0110,
    Rsc = 0b0111,
    Tst = 0b1000,
    Teq = 0b1001,
    Cmp = 0b1010,
    Cmn = 0b1011,
    Orr = 0b1100,
    Mov = 0b1101,
    Bic = 0b1110,
    Mvn = 0b1111,
}

impl DataProcessingOp {
    pub fn from_raw(value: u8) -> Option<Self> {
        Some(match value {
            0b0000 => Self::And,
            0b0001 => Self::Eor,
            0b0010 => Self::Sub,
            0b0011 => Self::Rsb,
            0b0100 => Self::Add,
            0b0101 => Self::Adc,
            0b0110 => Self::Sbc,
            0b0111 => Self::Rsc,
            0b1000 => Self::Tst,
            0b1001 => Self::Teq,
            0b1010 => Self::Cmp,
            0b1011 => Self::Cmn,
            0b1100 => Self::Orr,
            0b1101 => Self::Mov,
            0b1110 => Self::Bic,
            0b1111 => Self::Mvn,
            _ => return None,
        })
    }

    pub fn is_comparison(self) -> bool {
        matches!(self, Self::Tst | Self::Teq | Self::Cmp | Self::Cmn)
    }

    pub fn uses_rn(self) -> bool {
        !matches!(self, Self::Mov | Self::Mvn)
    }

    pub fn is_logical(self) -> bool {
        matches!(
            self,
            Self::And | Self::Eor | Self::Orr | Self::Bic | Self::Mov | Self::Mvn | Self::Tst | Self::Teq
        )
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DataProcessingInstruction {
    pub condition: ARMCondition,
    pub op: DataProcessingOp,
    pub set_flags: bool,
    pub rn: usize,
    pub rd: usize,
    pub operand2: ShifterOperand,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BranchInstruction {
    pub condition: ARMCondition,
    pub link: bool,
    pub signed_offset: i32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BranchLinkExchangeImmediateInstruction {
    pub signed_offset: i32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BranchExchangeInstruction {
    pub condition: ARMCondition,
    pub link: bool,
    pub rm: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LoadStoreOffset {
    Immediate(u32),
    Register { rm: usize, shift_type: ShiftType, shift_amount: u8 },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LoadStoreInstruction {
    pub condition: ARMCondition,
    pub is_load: bool,
    pub is_byte: bool,
    pub pre_indexed: bool,
    pub add_offset: bool,
    pub writeback: bool,
    pub rn: usize,
    pub rd: usize,
    pub offset: LoadStoreOffset,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BlockDataTransferInstruction {
    pub condition: ARMCondition,
    pub is_load: bool,
    pub pre_indexed: bool,
    pub add_offset: bool,
    pub writeback: bool,
    pub rn: usize,
    pub register_list: u16,
    pub user_registers: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SupervisorCallInstruction {
    pub condition: ARMCondition,
    pub immediate: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoreReturnStateInstruction {
    pub increment: bool,
    pub before: bool,
    pub writeback: bool,
    pub mode: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReturnFromExceptionInstruction {
    pub increment: bool,
    pub before: bool,
    pub writeback: bool,
    pub rn: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HalfwordTransferKind {
    UnsignedHalfword,
    SignedByte,
    SignedHalfword,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HalfwordTransferOffset {
    Immediate(u32),
    Register(usize),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HalfwordDataTransferInstruction {
    pub condition: ARMCondition,
    pub is_load: bool,
    pub kind: HalfwordTransferKind,
    pub pre_indexed: bool,
    pub add_offset: bool,
    pub writeback: bool,
    pub rn: usize,
    pub rd: usize,
    pub offset: HalfwordTransferOffset,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LoadStoreDualInstruction {
    pub condition: ARMCondition,
    pub is_load: bool,
    pub pre_indexed: bool,
    pub add_offset: bool,
    pub writeback: bool,
    pub rn: usize,
    pub rt: usize,
    pub offset: HalfwordTransferOffset,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MRSInstruction {
    pub condition: ARMCondition,
    pub is_spsr: bool,
    pub rd: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MSRSource {
    Register(usize),
    Immediate(u32),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MSRInstruction {
    pub condition: ARMCondition,
    pub is_spsr: bool,
    pub field_mask: u8,
    pub source: MSRSource,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MovWideInstruction {
    pub condition: ARMCondition,
    pub is_top: bool,
    pub rd: usize,
    pub imm16: u16,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CoprocessorRegisterTransferInstruction {
    pub condition: ARMCondition,
    pub is_load: bool,
    pub coprocessor: usize,
    pub opc1: usize,
    pub rt: usize,
    pub crn: usize,
    pub crm: usize,
    pub opc2: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChangeProcessorStateInstruction {
    pub enable: bool,
    pub affects_abort: bool,
    pub affects_irq: bool,
    pub affects_fiq: bool,
    pub changes_mode: bool,
    pub mode: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UQSub8Instruction {
    pub condition: ARMCondition,
    pub rd: usize,
    pub rn: usize,
    pub rm: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClzInstruction {
    pub condition: ARMCondition,
    pub rd: usize,
    pub rm: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MultiplyInstructionKind {
    Mul,
    Mla,
    Mls,
    Umull,
    Umlal,
    Smull,
    Smlal,
    Umaal,
}

impl MultiplyInstructionKind {
    pub fn is_long(self) -> bool {
        !matches!(self, Self::Mul | Self::Mla | Self::Mls)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MultiplyInstruction {
    pub condition: ARMCondition,
    pub kind: MultiplyInstructionKind,
    pub set_flags: bool,
    pub rd: usize,
    pub ra: usize,
    pub rm: usize,
    pub rs: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LoadExclusiveInstruction {
    pub condition: ARMCondition,
    pub rt: usize,
    pub rn: usize,
    pub size: usize,
    pub offset: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LoadExclusiveDoubleInstruction {
    pub condition: ARMCondition,
    pub rt: usize,
    pub rt2: usize,
    pub rn: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoreExclusiveInstruction {
    pub condition: ARMCondition,
    pub rd: usize,
    pub rt: usize,
    pub rn: usize,
    pub size: usize,
    pub offset: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoreExclusiveDoubleInstruction {
    pub condition: ARMCondition,
    pub rd: usize,
    pub rt: usize,
    pub rt2: usize,
    pub rn: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RevInstruction {
    pub condition: ARMCondition,
    pub rd: usize,
    pub rm: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BitFieldInsertInstruction {
    pub condition: ARMCondition,
    pub rd: usize,
    pub source_register: Option<usize>,
    pub lsb: usize,
    pub width: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BitFieldExtractInstruction {
    pub condition: ARMCondition,
    pub rd: usize,
    pub rn: usize,
    pub lsb: usize,
    pub width: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NEONModifiedImmediateInstruction {
    pub operation: NEONModifiedImmediateOperation,
    pub vd: usize,
    pub is_quad: bool,
    pub imm64: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NEONModifiedImmediateOperation {
    Move,
    MoveNot,
    Orr,
    Bic,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VEORInstruction {
    pub vd: usize,
    pub vn: usize,
    pub vm: usize,
    pub is_quad: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VORRInstruction {
    pub vd: usize,
    pub vn: usize,
    pub vm: usize,
    pub is_quad: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ElementSize {
    Bits8 = 0,
    Bits16 = 1,
    Bits32 = 2,
    Bits64 = 3,
}

impl ElementSize {
    pub fn from_raw(value: u8) -> Option<Self> {
        Some(match value {
            0 => Self::Bits8,
            1 => Self::Bits16,
            2 => Self::Bits32,
            3 => Self::Bits64,
            _ => return None,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VADDInstruction {
    pub size: ElementSize,
    pub vd: usize,
    pub vn: usize,
    pub vm: usize,
    pub is_quad: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VEXTInstruction {
    pub vd: usize,
    pub vn: usize,
    pub vm: usize,
    pub is_quad: bool,
    pub byte_offset: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShiftDirection {
    Left,
    Right,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VectorShiftImmediateInstruction {
    pub direction: ShiftDirection,
    pub unsigned: bool,
    pub element_bits: usize,
    pub shift_amount: usize,
    pub vd: usize,
    pub vm: usize,
    pub is_quad: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum VREVGroupSize {
    Bits64 = 0,
    Bits32 = 1,
    Bits16 = 2,
}

impl VREVGroupSize {
    pub fn from_raw(value: u8) -> Option<Self> {
        Some(match value {
            0 => Self::Bits64,
            1 => Self::Bits32,
            2 => Self::Bits16,
            _ => return None,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VREVInstruction {
    pub group_size: VREVGroupSize,
    pub element_bits: usize,
    pub vd: usize,
    pub vm: usize,
    pub is_quad: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ElementLoadStoreWriteback {
    None,
    ByTransferSize,
    Register(usize),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ElementLoadStoreInstruction {
    pub is_load: bool,
    pub rn: usize,
    pub first_register: usize,
    pub register_count: usize,
    pub writeback: ElementLoadStoreWriteback,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExtensionRegisterLoadStoreAddressing {
    Offset { offset: u32, add: bool },
    IncrementAfter { writeback: bool },
    DecrementBefore,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExtensionRegisterLoadStoreInstruction {
    pub condition: ARMCondition,
    pub is_load: bool,
    pub is_double: bool,
    pub rn: usize,
    pub first_register: usize,
    pub register_count: usize,
    pub word_count: usize,
    pub addressing: ExtensionRegisterLoadStoreAddressing,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VFPTwoRegisterTransferInstruction {
    pub condition: ARMCondition,
    pub to_core: bool,
    pub is_double: bool,
    pub rt: usize,
    pub rt2: usize,
    pub extension_register: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u16)]
pub enum ProcessorHint {
    Nop = 0,
    Yield = 1,
    WaitForEvent = 2,
    WaitForInterrupt = 3,
    SendEvent = 4,
}

impl ProcessorHint {
    pub fn from_raw(value: u16) -> Option<Self> {
        Some(match value {
            0 => Self::Nop,
            1 => Self::Yield,
            2 => Self::WaitForEvent,
            3 => Self::WaitForInterrupt,
            4 => Self::SendEvent,
            _ => return None,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HintInstruction {
    pub condition: ARMCondition,
    pub hint: ProcessorHint,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SwapInstruction {
    pub condition: ARMCondition,
    pub rd: usize,
    pub rn: usize,
    pub rm: usize,
    pub is_byte: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ARMInstruction {
    Swap(SwapInstruction),
    DataProcessing(DataProcessingInstruction),
    Branch(BranchInstruction),
    BranchExchange(BranchExchangeInstruction),
    BranchLinkExchangeImmediate(BranchLinkExchangeImmediateInstruction),
    BlockDataTransfer(BlockDataTransferInstruction),
    HalfwordDataTransfer(HalfwordDataTransferInstruction),
    LoadStoreDual(LoadStoreDualInstruction),
    LoadStore(LoadStoreInstruction),
    MovWide(MovWideInstruction),
    MoveFromStatusRegister(MRSInstruction),
    MoveToStatusRegister(MSRInstruction),
    CoprocessorRegisterTransfer(CoprocessorRegisterTransferInstruction),
    ChangeProcessorState(ChangeProcessorStateInstruction),
    Uqsub8(UQSub8Instruction),
    BitFieldInsert(BitFieldInsertInstruction),
    BitFieldExtract(BitFieldExtractInstruction),
    Multiply(MultiplyInstruction),
    Rev(RevInstruction),
    Clz(ClzInstruction),
    LoadExclusive(LoadExclusiveInstruction),
    StoreExclusive(StoreExclusiveInstruction),
    LoadExclusiveDouble(LoadExclusiveDoubleInstruction),
    StoreExclusiveDouble(StoreExclusiveDoubleInstruction),
    Hint(HintInstruction),
    SupervisorCall(SupervisorCallInstruction),
    StoreReturnState(StoreReturnStateInstruction),
    ReturnFromException(ReturnFromExceptionInstruction),
    MemoryBarrier,
    ClearExclusive,
    BitwiseExclusiveOr(VEORInstruction),
    NeonModifiedImmediate(NEONModifiedImmediateInstruction),
    BitwiseOr(VORRInstruction),
    IntegerAdd(VADDInstruction),
    VectorExtract(VEXTInstruction),
    VectorShiftImmediate(VectorShiftImmediateInstruction),
    ElementLoadStore(ElementLoadStoreInstruction),
    ReverseElements(VREVInstruction),
    ExtensionRegisterLoadStore(ExtensionRegisterLoadStoreInstruction),
    VfpTwoRegisterTransfer(VFPTwoRegisterTransferInstruction),
    VfpDataProcessing(VFPDataProcessingInstruction),
    Neon(NEONInstruction),
    Media(MediaInstruction),
    NeonStructureLoadStore(NEONStructureLoadStoreInstruction),
    Unsupported { raw_word: u32 },
    Undefined { raw_word: u32 },
}
