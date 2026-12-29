//! Operand2 of a data-processing instruction, ported from
//! `ShifterOperand.swift`.

use super::registers::Registers;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum ShiftType {
    Lsl = 0b00,
    Lsr = 0b01,
    Asr = 0b10,
    Ror = 0b11,
}

impl ShiftType {
    pub fn from_bits(value: u32) -> Option<Self> {
        match value {
            0b00 => Some(Self::Lsl),
            0b01 => Some(Self::Lsr),
            0b10 => Some(Self::Asr),
            0b11 => Some(Self::Ror),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Resolved {
    pub value: u32,
    pub carry_out: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShifterOperand {
    /// Fully resolved at decode time, the 8-bit immediate rotated right by
    /// the encoded amount is independent of any register. A zero rotate
    /// leaves the carry flag unchanged (`forced_carry_out == None`); a
    /// nonzero rotate sets it to bit 31 of the result.
    Immediate { value: u32, forced_carry_out: Option<bool> },
    /// A register shifted by an immediate amount.
    ShiftedRegister { rm: usize, shift_type: ShiftType, shift_amount: u8 },
    /// A register shifted by another register's low byte, resolved at execute
    /// time since the amount isn't known until then.
    ShiftedRegisterByRegister { rm: usize, shift_type: ShiftType, rs: usize },
}

impl ShifterOperand {
    pub fn resolve(&self, registers: &Registers, current_carry: bool) -> Resolved {
        match *self {
            ShifterOperand::Immediate { value, forced_carry_out } => Resolved {
                value,
                carry_out: forced_carry_out.unwrap_or(current_carry),
            },
            ShifterOperand::ShiftedRegister { rm, shift_type, shift_amount } => {
                let value = if rm == Registers::PC_INDEX {
                    registers.pc_for_operand_read()
                } else {
                    registers[rm]
                };
                Self::apply_shift(shift_type, value, shift_amount, current_carry)
            }
            ShifterOperand::ShiftedRegisterByRegister { rm, shift_type, rs } => {
                let value = if rm == Registers::PC_INDEX {
                    registers.pc_for_operand_read()
                } else {
                    registers[rm]
                };
                let amount = registers[rs] & 0xFF;
                Self::apply_register_specified_shift(shift_type, value, amount, current_carry)
            }
        }
    }

    pub fn rotate_right(value: u32, by: u32) -> u32 {
        let amount = by % 32;
        if amount == 0 {
            value
        } else {
            (value >> amount) | (value << (32 - amount))
        }
    }

    /// Immediate-shift conventions used by ARM state and Thumb format 1.
    pub fn apply_shift(shift_type: ShiftType, value: u32, amount: u8, current_carry: bool) -> Resolved {
        match shift_type {
            ShiftType::Lsl => {
                if amount == 0 {
                    return Resolved { value, carry_out: current_carry };
                }
                if amount >= 32 {
                    let carry_out = amount == 32 && (value & 1 != 0);
                    return Resolved { value: 0, carry_out };
                }
                let carry_out = (value >> (32 - amount as u32)) & 1 != 0;
                Resolved { value: value << amount as u32, carry_out }
            }
            ShiftType::Lsr => {
                let effective_amount: u32 = if amount == 0 { 32 } else { amount as u32 };
                if effective_amount >= 32 {
                    let carry_out = effective_amount == 32 && (value & 0x8000_0000 != 0);
                    return Resolved { value: 0, carry_out };
                }
                let carry_out = (value >> (effective_amount - 1)) & 1 != 0;
                Resolved { value: value >> effective_amount, carry_out }
            }
            ShiftType::Asr => {
                let effective_amount: u32 = if amount == 0 { 32 } else { amount as u32 };
                let signed = value as i32;
                if effective_amount >= 32 {
                    let all_ones = signed < 0;
                    return Resolved {
                        value: if all_ones { 0xFFFF_FFFF } else { 0 },
                        carry_out: all_ones,
                    };
                }
                let carry_out = (value >> (effective_amount - 1)) & 1 != 0;
                let shifted = signed >> effective_amount;
                Resolved { value: shifted as u32, carry_out }
            }
            ShiftType::Ror => {
                if amount == 0 {
                    // RRX: rotate right through the carry flag by exactly 1
                    let carry_out = value & 1 != 0;
                    let new_value = (value >> 1) | if current_carry { 0x8000_0000 } else { 0 };
                    return Resolved { value: new_value, carry_out };
                }
                let rotated = Self::rotate_right(value, amount as u32);
                Resolved { value: rotated, carry_out: rotated & 0x8000_0000 != 0 }
            }
        }
    }

    /// `Shift_C()` for a register-specified amount (ARM DDI 0406C A2.2.1).
    pub fn apply_register_specified_shift(
        shift_type: ShiftType,
        value: u32,
        amount: u32,
        current_carry: bool,
    ) -> Resolved {
        if amount == 0 {
            return Resolved { value, carry_out: current_carry };
        }
        match shift_type {
            ShiftType::Lsl => {
                if amount >= 32 {
                    return Resolved { value: 0, carry_out: amount == 32 && (value & 1 != 0) };
                }
                Resolved {
                    value: value << amount,
                    carry_out: (value >> (32 - amount)) & 1 != 0,
                }
            }
            ShiftType::Lsr => {
                if amount >= 32 {
                    return Resolved {
                        value: 0,
                        carry_out: amount == 32 && (value & 0x8000_0000 != 0),
                    };
                }
                Resolved {
                    value: value >> amount,
                    carry_out: (value >> (amount - 1)) & 1 != 0,
                }
            }
            ShiftType::Asr => {
                let signed = value as i32;
                if amount >= 32 {
                    let all_ones = signed < 0;
                    return Resolved {
                        value: if all_ones { 0xFFFF_FFFF } else { 0 },
                        carry_out: all_ones,
                    };
                }
                Resolved {
                    value: (signed >> amount) as u32,
                    carry_out: (value >> (amount - 1)) & 1 != 0,
                }
            }
            ShiftType::Ror => {
                let rotated = Self::rotate_right(value, amount);
                Resolved { value: rotated, carry_out: rotated & 0x8000_0000 != 0 }
            }
        }
    }
}
