//! `ARMCondition`, `ShiftType` and `ShifterOperand`, ported from
//! `engine/cpu/armv7/{ARMCondition,ShifterOperand}.swift`.

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum ARMCondition {
    Equal = 0b0000,
    NotEqual = 0b0001,
    CarrySet = 0b0010,
    CarryClear = 0b0011,
    Negative = 0b0100,
    PositiveOrZero = 0b0101,
    Overflow = 0b0110,
    NoOverflow = 0b0111,
    UnsignedHigher = 0b1000,
    UnsignedLowerOrSame = 0b1001,
    GreaterOrEqual = 0b1010,
    LessThan = 0b1011,
    GreaterThan = 0b1100,
    LessOrEqual = 0b1101,
    Always = 0b1110,
    Never = 0b1111,
}

impl ARMCondition {
    pub fn from_raw_bits(bits: u32) -> Self {
        match (bits & 0xF) as u8 {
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

    #[inline]
    pub fn raw(self) -> u8 {
        self as u8
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum ShiftType {
    Lsl = 0b00,
    Lsr = 0b01,
    Asr = 0b10,
    Ror = 0b11,
}

impl ShiftType {
    pub fn from_raw(value: u8) -> Option<Self> {
        match value {
            0b00 => Some(Self::Lsl),
            0b01 => Some(Self::Lsr),
            0b10 => Some(Self::Asr),
            0b11 => Some(Self::Ror),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ShifterOperand {
    /// Fully resolved at decode time, the 8-bit immediate rotated right
    /// by the encoded amount.
    Immediate { value: u32, forced_carry_out: Option<bool> },
    /// a register shifted by an immediate amount
    ShiftedRegister { rm: usize, shift_type: ShiftType, shift_amount: u8 },
    /// a register shifted by another register's (low byte's) value
    ShiftedRegisterByRegister { rm: usize, shift_type: ShiftType, rs: usize },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ResolvedShift {
    pub value: u32,
    pub carry_out: bool,
}

impl ShifterOperand {
    pub fn rotate_right(value: u32, by: u32) -> u32 {
        let amount = by % 32;
        if amount == 0 {
            return value;
        }
        (value >> amount) | (value << (32 - amount))
    }

    pub fn apply_shift(shift_type: ShiftType, value: u32, amount: u8, current_carry: bool) -> ResolvedShift {
        match shift_type {
            ShiftType::Lsl => {
                if amount == 0 {
                    return ResolvedShift { value, carry_out: current_carry };
                }
                if amount >= 32 {
                    let carry_out = amount == 32 && (value & 1 != 0);
                    return ResolvedShift { value: 0, carry_out };
                }
                let carry_out = (value >> (32 - u32::from(amount))) & 1 != 0;
                ResolvedShift { value: value << u32::from(amount), carry_out }
            }
            ShiftType::Lsr => {
                let effective = if amount == 0 { 32u32 } else { u32::from(amount) };
                if effective >= 32 {
                    let carry_out = effective == 32 && (value & 0x8000_0000 != 0);
                    return ResolvedShift { value: 0, carry_out };
                }
                let carry_out = (value >> (effective - 1)) & 1 != 0;
                ResolvedShift { value: value >> effective, carry_out }
            }
            ShiftType::Asr => {
                let effective = if amount == 0 { 32u32 } else { u32::from(amount) };
                let signed = value as i32;
                if effective >= 32 {
                    let all_ones = signed < 0;
                    return ResolvedShift {
                        value: if all_ones { 0xFFFF_FFFF } else { 0 },
                        carry_out: all_ones,
                    };
                }
                let carry_out = (value >> (effective - 1)) & 1 != 0;
                ResolvedShift { value: (signed >> effective) as u32, carry_out }
            }
            ShiftType::Ror => {
                if amount == 0 {
                    // RRX: rotate right through the carry flag by 1
                    let carry_out = value & 1 != 0;
                    let new_value = (value >> 1) | if current_carry { 0x8000_0000 } else { 0 };
                    return ResolvedShift { value: new_value, carry_out };
                }
                let rotated = Self::rotate_right(value, u32::from(amount));
                ResolvedShift { value: rotated, carry_out: rotated & 0x8000_0000 != 0 }
            }
        }
    }

    pub fn apply_register_specified_shift(shift_type: ShiftType, value: u32, amount: u32, current_carry: bool) -> ResolvedShift {
        if amount == 0 {
            return ResolvedShift { value, carry_out: current_carry };
        }
        match shift_type {
            ShiftType::Lsl => {
                if amount >= 32 {
                    let carry_out = amount == 32 && (value & 1 != 0);
                    return ResolvedShift { value: 0, carry_out };
                }
                let carry_out = (value >> (32 - amount)) & 1 != 0;
                ResolvedShift { value: value << amount, carry_out }
            }
            ShiftType::Lsr => {
                if amount >= 32 {
                    let carry_out = amount == 32 && (value & 0x8000_0000 != 0);
                    return ResolvedShift { value: 0, carry_out };
                }
                let carry_out = (value >> (amount - 1)) & 1 != 0;
                ResolvedShift { value: value >> amount, carry_out }
            }
            ShiftType::Asr => {
                let signed = value as i32;
                if amount >= 32 {
                    let all_ones = signed < 0;
                    return ResolvedShift {
                        value: if all_ones { 0xFFFF_FFFF } else { 0 },
                        carry_out: all_ones,
                    };
                }
                let carry_out = (value >> (amount - 1)) & 1 != 0;
                ResolvedShift { value: (signed >> amount) as u32, carry_out }
            }
            ShiftType::Ror => {
                let rotated = Self::rotate_right(value, amount);
                ResolvedShift { value: rotated, carry_out: rotated & 0x8000_0000 != 0 }
            }
        }
    }
}
