//! The 4-bit condition field every ARM (non-Thumb) instruction word carries
//! in bits [31:28], ported from `ARMCondition.swift`.

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum ArmCondition {
    /// EQ: Z == 1
    Equal = 0b0000,
    /// NE: Z == 0
    NotEqual = 0b0001,
    /// CS/HS: C == 1
    CarrySet = 0b0010,
    /// CC/LO: C == 0
    CarryClear = 0b0011,
    /// MI: N == 1
    Negative = 0b0100,
    /// PL: N == 0
    PositiveOrZero = 0b0101,
    /// VS: V == 1
    Overflow = 0b0110,
    /// VC: V == 0
    NoOverflow = 0b0111,
    /// HI: C == 1 && Z == 0
    UnsignedHigher = 0b1000,
    /// LS: C == 0 || Z == 1
    UnsignedLowerOrSame = 0b1001,
    /// GE: N == V
    GreaterOrEqual = 0b1010,
    /// LT: N != V
    LessThan = 0b1011,
    /// GT: Z == 0 && N == V
    GreaterThan = 0b1100,
    /// LE: Z == 1 || N != V
    LessOrEqual = 0b1101,
    /// AL
    Always = 0b1110,
    /// NV - reserved/unpredictable pre-ARMv5; treated as never-execute here.
    Never = 0b1111,
}

impl ArmCondition {
    #[inline]
    pub fn from_bits(raw_bits: u32) -> Self {
        match raw_bits & 0xF {
            0b0000 => Self::Equal,
            0b0001 => Self::NotEqual,
            0b0010 => Self::CarrySet,
            0b0011 => Self::CarryClear,
            0b0100 => Self::Negative,
            0b0101 => Self::PositiveOrZero,
            0b0110 => Self::Overflow,
            0b0111 => Self::NoOverflow,
            0b1000 => Self::UnsignedHigher,
            0b1001 => Self::UnsignedLowerOrSame,
            0b1010 => Self::GreaterOrEqual,
            0b1011 => Self::LessThan,
            0b1100 => Self::GreaterThan,
            0b1101 => Self::LessOrEqual,
            0b1110 => Self::Always,
            _ => Self::Never,
        }
    }
}
