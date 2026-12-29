//! The arithmetic ARM's data-processing instructions share, ported from
//! `ALU.swift`.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AddResult {
    pub value: u32,
    /// Unsigned carry out of bit 31.
    pub carry_out: bool,
    /// Signed two's-complement overflow.
    pub overflow: bool,
}

/// ARM's `AddWithCarry()` pseudocode (DDI 0406C A2.2.1), computed at full
/// width in one step.
pub fn add_with_carry(a: u32, b: u32, carry_in: bool) -> AddResult {
    let carry: u64 = if carry_in { 1 } else { 0 };
    let unsigned_sum = a as u64 + b as u64 + carry;
    let signed_sum = (a as i32) as i64 + (b as i32) as i64 + carry as i64;
    let value = unsigned_sum as u32;
    AddResult {
        value,
        carry_out: unsigned_sum > u32::MAX as u64,
        overflow: signed_sum != (value as i32) as i64,
    }
}

pub fn add(a: u32, b: u32) -> AddResult {
    add_with_carry(a, b, false)
}

pub fn subtract(a: u32, b: u32) -> AddResult {
    add_with_carry(a, !b, true)
}

pub fn subtract_with_carry(a: u32, b: u32, carry_in: bool) -> AddResult {
    add_with_carry(a, !b, carry_in)
}
