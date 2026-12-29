//! VFPv3 data-processing instruction types, ported from
//! `VFPInstruction.swift`.

use super::condition::ArmCondition;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VfpOperation {
    /// `VMLA`/`VMLS`/`VNMLA`/`VNMLS`: `d = +d + n*m`, the product rounded
    /// before the add (not fused).
    MultiplyAccumulate { negate_product: bool, negate_accumulator: bool },
    Multiply,
    /// `VNMUL`: `d = -(n*m)`.
    NegatedMultiply,
    Add,
    Subtract,
    Divide,
    /// `VMOV` (immediate): the value's raw bits at the operation's precision.
    MoveImmediate(u64),
    Move,
    Absolute,
    Negate,
    SquareRoot,
    /// `VCMP`/`VCMPE`. With `with_zero` the second operand is +0.0.
    Compare { with_zero: bool },
    /// `VCVT` between single and double: `is_double` is the *source* precision.
    ConvertPrecision,
    /// `VCVT` from a 32-bit integer in `S[m]` to `d` at the operation's precision.
    ConvertFromInteger { signed: bool },
    /// `VCVT`/`VCVTR` to a 32-bit integer in `S[d]` from `m`.
    ConvertToInteger { signed: bool, round_toward_zero: bool },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VfpDataProcessingInstruction {
    pub condition: ArmCondition,
    pub operation: VfpOperation,
    /// `sz`: double precision (`D` registers) when set.
    pub is_double: bool,
    pub d: usize,
    pub n: usize,
    pub m: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VfpTwoRegisterTransferInstruction {
    pub condition: ArmCondition,
    /// The `op`/L bit: extension register(s) -> `Rt`/`Rt2`.
    pub to_core: bool,
    pub is_double: bool,
    pub rt: usize,
    pub rt2: usize,
    /// A `D` index when `is_double`, otherwise the first of two `S` indices.
    pub extension_register: usize,
}
