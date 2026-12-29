//! ARM-state decoded instruction types, ported from `ARMInstruction.swift`.

use super::condition::ArmCondition;
use super::media_instruction::MediaInstruction;
use super::neon_instruction::{NeonInstruction, NeonStructureLoadStoreInstruction};
use super::shifter::{ShiftType, ShifterOperand};
use super::vfp_instruction::{VfpDataProcessingInstruction, VfpTwoRegisterTransferInstruction};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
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
    pub fn from_bits(bits: u32) -> Option<Self> {
        match bits {
            0b0000 => Some(Self::And),
            0b0001 => Some(Self::Eor),
            0b0010 => Some(Self::Sub),
            0b0011 => Some(Self::Rsb),
            0b0100 => Some(Self::Add),
            0b0101 => Some(Self::Adc),
            0b0110 => Some(Self::Sbc),
            0b0111 => Some(Self::Rsc),
            0b1000 => Some(Self::Tst),
            0b1001 => Some(Self::Teq),
            0b1010 => Some(Self::Cmp),
            0b1011 => Some(Self::Cmn),
            0b1100 => Some(Self::Orr),
            0b1101 => Some(Self::Mov),
            0b1110 => Some(Self::Bic),
            0b1111 => Some(Self::Mvn),
            _ => None,
        }
    }

    /// TST/TEQ/CMP/CMN only ever compute flags, never write a result.
    pub fn is_comparison(self) -> bool {
        matches!(self, Self::Tst | Self::Teq | Self::Cmp | Self::Cmn)
    }

    /// MOV/MVN ignore Rn entirely.
    pub fn uses_rn(self) -> bool {
        !matches!(self, Self::Mov | Self::Mvn)
    }

    /// Logical ops take carry-out straight from the barrel shifter and leave
    /// V untouched; arithmetic ops compute both from the ALU add/subtract.
    pub fn is_logical(self) -> bool {
        matches!(
            self,
            Self::And
                | Self::Eor
                | Self::Orr
                | Self::Bic
                | Self::Mov
                | Self::Mvn
                | Self::Tst
                | Self::Teq
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DataProcessingInstruction {
    pub condition: ArmCondition,
    pub op: DataProcessingOp,
    pub set_flags: bool,
    pub rn: usize,
    pub rd: usize,
    pub operand2: ShifterOperand,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BranchInstruction {
    pub condition: ArmCondition,
    pub link: bool,
    /// Signed byte offset, already sign-extended and x4 from the raw 24-bit
    /// field.
    pub signed_offset: i32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BranchLinkExchangeImmediateInstruction {
    pub signed_offset: i32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BranchExchangeInstruction {
    pub condition: ArmCondition,
    pub link: bool,
    pub rm: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoadStoreOffset {
    Immediate(u32),
    Register { rm: usize, shift_type: ShiftType, shift_amount: u8 },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LoadStoreInstruction {
    pub condition: ArmCondition,
    pub is_load: bool,
    pub is_byte: bool,
    pub pre_indexed: bool,
    pub add_offset: bool,
    pub writeback: bool,
    pub rn: usize,
    pub rd: usize,
    pub offset: LoadStoreOffset,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BlockDataTransferInstruction {
    pub condition: ArmCondition,
    pub is_load: bool,
    pub pre_indexed: bool,
    pub add_offset: bool,
    pub writeback: bool,
    pub rn: usize,
    /// Bit *i* set means register *i* is included in the transfer.
    pub register_list: u16,
    pub user_registers: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SupervisorCallInstruction {
    pub condition: ArmCondition,
    pub immediate: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StoreReturnStateInstruction {
    pub increment: bool,
    pub before: bool,
    pub writeback: bool,
    pub mode: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReturnFromExceptionInstruction {
    pub increment: bool,
    pub before: bool,
    pub writeback: bool,
    pub rn: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HalfwordTransferKind {
    UnsignedHalfword,
    SignedByte,
    SignedHalfword,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HalfwordTransferOffset {
    Immediate(u32),
    Register(usize),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HalfwordDataTransferInstruction {
    pub condition: ArmCondition,
    pub is_load: bool,
    pub kind: HalfwordTransferKind,
    pub pre_indexed: bool,
    pub add_offset: bool,
    pub writeback: bool,
    pub rn: usize,
    pub rd: usize,
    pub offset: HalfwordTransferOffset,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LoadStoreDualInstruction {
    pub condition: ArmCondition,
    pub is_load: bool,
    pub pre_indexed: bool,
    pub add_offset: bool,
    pub writeback: bool,
    pub rn: usize,
    pub rt: usize,
    pub offset: HalfwordTransferOffset,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MrsInstruction {
    pub condition: ArmCondition,
    pub is_spsr: bool,
    pub rd: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MsrSource {
    Register(usize),
    Immediate(u32),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MsrInstruction {
    pub condition: ArmCondition,
    pub is_spsr: bool,
    pub field_mask: u8,
    pub source: MsrSource,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MovWideInstruction {
    pub condition: ArmCondition,
    pub is_top: bool,
    pub rd: usize,
    pub imm16: u16,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CoprocessorRegisterTransferInstruction {
    pub condition: ArmCondition,
    /// MRC (coprocessor -> ARM register) vs MCR (ARM register -> coprocessor).
    pub is_load: bool,
    pub coprocessor: i32,
    pub opc1: i32,
    pub rt: usize,
    pub crn: i32,
    pub crm: i32,
    pub opc2: i32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChangeProcessorStateInstruction {
    pub enable: bool,
    pub affects_abort: bool,
    pub affects_irq: bool,
    pub affects_fiq: bool,
    pub changes_mode: bool,
    pub mode: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UqSub8Instruction {
    pub condition: ArmCondition,
    pub rd: usize,
    pub rn: usize,
    pub rm: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ClzInstruction {
    pub condition: ArmCondition,
    pub rd: usize,
    pub rm: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MultiplyKind {
    Mul,
    Mla,
    Mls,
    Umull,
    Umlal,
    Smull,
    Smlal,
    Umaal,
}

impl MultiplyKind {
    pub fn is_long(self) -> bool {
        !matches!(self, Self::Mul | Self::Mla | Self::Mls)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MultiplyInstruction {
    pub condition: ArmCondition,
    pub kind: MultiplyKind,
    pub set_flags: bool,
    pub rd: usize,
    pub ra: usize,
    pub rm: usize,
    pub rs: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LoadExclusiveInstruction {
    pub condition: ArmCondition,
    pub rt: usize,
    pub rn: usize,
    pub size: usize,
    pub offset: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LoadExclusiveDoubleInstruction {
    pub condition: ArmCondition,
    pub rt: usize,
    pub rt2: usize,
    pub rn: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StoreExclusiveInstruction {
    pub condition: ArmCondition,
    pub rd: usize,
    pub rt: usize,
    pub rn: usize,
    pub size: usize,
    pub offset: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StoreExclusiveDoubleInstruction {
    pub condition: ArmCondition,
    pub rd: usize,
    pub rt: usize,
    pub rt2: usize,
    pub rn: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RevInstruction {
    pub condition: ArmCondition,
    pub rd: usize,
    pub rm: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BitFieldInsertInstruction {
    pub condition: ArmCondition,
    pub rd: usize,
    pub source_register: Option<usize>,
    pub lsb: i32,
    pub width: i32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BitFieldExtractInstruction {
    pub condition: ArmCondition,
    pub rd: usize,
    pub rn: usize,
    pub lsb: i32,
    pub width: i32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NeonModifiedImmediateOperation {
    Move,
    MoveNot,
    Orr,
    Bic,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NeonModifiedImmediateInstruction {
    pub operation: NeonModifiedImmediateOperation,
    pub vd: usize,
    pub is_quad: bool,
    pub imm64: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VeorInstruction {
    pub vd: usize,
    pub vn: usize,
    pub vm: usize,
    pub is_quad: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NeonElementSize {
    Bits8 = 0,
    Bits16 = 1,
    Bits32 = 2,
    Bits64 = 3,
}

impl NeonElementSize {
    pub fn from_bits(bits: u32) -> Option<Self> {
        match bits {
            0 => Some(Self::Bits8),
            1 => Some(Self::Bits16),
            2 => Some(Self::Bits32),
            3 => Some(Self::Bits64),
            _ => None,
        }
    }

    pub fn bits(self) -> i32 {
        match self {
            Self::Bits8 => 8,
            Self::Bits16 => 16,
            Self::Bits32 => 32,
            Self::Bits64 => 64,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VaddInstruction {
    pub size: NeonElementSize,
    pub vd: usize,
    pub vn: usize,
    pub vm: usize,
    pub is_quad: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VorrInstruction {
    pub vd: usize,
    pub vn: usize,
    pub vm: usize,
    pub is_quad: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VextInstruction {
    pub vd: usize,
    pub vn: usize,
    pub vm: usize,
    pub is_quad: bool,
    pub byte_offset: i32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VectorShiftDirection {
    Left,
    Right,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VectorShiftImmediateInstruction {
    pub direction: VectorShiftDirection,
    pub unsigned: bool,
    pub element_bits: i32,
    pub shift_amount: i32,
    pub vd: usize,
    pub vm: usize,
    pub is_quad: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VrevGroupSize {
    Bits64 = 0,
    Bits32 = 1,
    Bits16 = 2,
}

impl VrevGroupSize {
    pub fn from_bits(bits: u32) -> Option<Self> {
        match bits {
            0 => Some(Self::Bits64),
            1 => Some(Self::Bits32),
            2 => Some(Self::Bits16),
            _ => None,
        }
    }

    pub fn bits(self) -> i32 {
        match self {
            Self::Bits64 => 64,
            Self::Bits32 => 32,
            Self::Bits16 => 16,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VrevInstruction {
    pub group_size: VrevGroupSize,
    pub element_bits: i32,
    pub vd: usize,
    pub vm: usize,
    pub is_quad: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ElementLoadStoreWriteback {
    None,
    ByTransferSize,
    Register(usize),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ElementLoadStoreInstruction {
    pub is_load: bool,
    pub rn: usize,
    /// `Dd`: the first (lowest-numbered) `D` register transferred.
    pub first_register: usize,
    pub register_count: usize,
    pub writeback: ElementLoadStoreWriteback,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExtensionAddressing {
    Offset { offset: u32, add: bool },
    IncrementAfter { writeback: bool },
    DecrementBefore,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExtensionRegisterLoadStoreInstruction {
    pub condition: ArmCondition,
    pub is_load: bool,
    pub is_double: bool,
    pub rn: usize,
    /// The first register transferred: a `D` index when `is_double`, otherwise
    /// an `S` index.
    pub first_register: usize,
    pub register_count: usize,
    pub word_count: usize,
    pub addressing: ExtensionAddressing,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProcessorHint {
    Nop = 0,
    Yield = 1,
    WaitForEvent = 2,
    WaitForInterrupt = 3,
    SendEvent = 4,
}

impl ProcessorHint {
    pub fn from_bits(bits: u32) -> Option<Self> {
        match bits {
            0 => Some(Self::Nop),
            1 => Some(Self::Yield),
            2 => Some(Self::WaitForEvent),
            3 => Some(Self::WaitForInterrupt),
            4 => Some(Self::SendEvent),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HintInstruction {
    pub condition: ArmCondition,
    pub hint: ProcessorHint,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SwapInstruction {
    pub condition: ArmCondition,
    pub rd: usize,
    pub rn: usize,
    pub rm: usize,
    pub is_byte: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArmInstruction {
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
    MoveFromStatusRegister(MrsInstruction),
    MoveToStatusRegister(MsrInstruction),
    CoprocessorRegisterTransfer(CoprocessorRegisterTransferInstruction),
    ChangeProcessorState(ChangeProcessorStateInstruction),
    UqSub8(UqSub8Instruction),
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
    BitwiseExclusiveOr(VeorInstruction),
    NeonModifiedImmediate(NeonModifiedImmediateInstruction),
    BitwiseOr(VorrInstruction),
    IntegerAdd(VaddInstruction),
    VectorExtract(VextInstruction),
    VectorShiftImmediate(VectorShiftImmediateInstruction),
    ElementLoadStore(ElementLoadStoreInstruction),
    ReverseElements(VrevInstruction),
    ExtensionRegisterLoadStore(ExtensionRegisterLoadStoreInstruction),
    VfpTwoRegisterTransfer(VfpTwoRegisterTransferInstruction),
    VfpDataProcessing(VfpDataProcessingInstruction),
    Neon(NeonInstruction),
    Media(MediaInstruction),
    NeonStructureLoadStore(NeonStructureLoadStoreInstruction),
    /// A recognized-but-not-yet-implemented instruction family.
    Unsupported { raw_word: u32 },
    /// A genuinely undefined/reserved encoding.
    Undefined { raw_word: u32 },
}
