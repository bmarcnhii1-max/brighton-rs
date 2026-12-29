//! The Current Program Status Register, ported from `CPSR.swift`.

use super::condition::ArmCondition;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cpsr {
    pub raw_value: u32,
}

impl Cpsr {
    const NEGATIVE_BIT: u32 = 1 << 31;
    const ZERO_BIT: u32 = 1 << 30;
    const CARRY_BIT: u32 = 1 << 29;
    const OVERFLOW_BIT: u32 = 1 << 28;
    const IRQ_DISABLED_BIT: u32 = 1 << 7;
    const FIQ_DISABLED_BIT: u32 = 1 << 6;
    const THUMB_BIT: u32 = 1 << 5;

    /// Supervisor/SVC mode (0b10011), real ARM hardware always resets directly
    /// into SVC mode (ARM DDI 0406C B1.6.15).
    pub const RESET_VALUE: u32 = 0b1_0011;

    pub fn new(raw_value: u32) -> Self {
        Self { raw_value }
    }

    pub fn reset(&mut self) {
        self.raw_value = Self::RESET_VALUE;
    }

    #[inline]
    fn set_bit(&mut self, mask: u32, value: bool) {
        if value {
            self.raw_value |= mask;
        } else {
            self.raw_value &= !mask;
        }
    }

    pub fn negative(&self) -> bool {
        self.raw_value & Self::NEGATIVE_BIT != 0
    }
    pub fn set_negative(&mut self, value: bool) {
        self.set_bit(Self::NEGATIVE_BIT, value);
    }

    pub fn zero(&self) -> bool {
        self.raw_value & Self::ZERO_BIT != 0
    }
    pub fn set_zero(&mut self, value: bool) {
        self.set_bit(Self::ZERO_BIT, value);
    }

    pub fn carry(&self) -> bool {
        self.raw_value & Self::CARRY_BIT != 0
    }
    pub fn set_carry(&mut self, value: bool) {
        self.set_bit(Self::CARRY_BIT, value);
    }

    pub fn overflow(&self) -> bool {
        self.raw_value & Self::OVERFLOW_BIT != 0
    }
    pub fn set_overflow(&mut self, value: bool) {
        self.set_bit(Self::OVERFLOW_BIT, value);
    }

    pub fn irq_disabled(&self) -> bool {
        self.raw_value & Self::IRQ_DISABLED_BIT != 0
    }
    pub fn set_irq_disabled(&mut self, value: bool) {
        self.set_bit(Self::IRQ_DISABLED_BIT, value);
    }

    pub fn fiq_disabled(&self) -> bool {
        self.raw_value & Self::FIQ_DISABLED_BIT != 0
    }
    pub fn set_fiq_disabled(&mut self, value: bool) {
        self.set_bit(Self::FIQ_DISABLED_BIT, value);
    }

    pub fn thumb_state(&self) -> bool {
        self.raw_value & Self::THUMB_BIT != 0
    }
    pub fn set_thumb_state(&mut self, value: bool) {
        self.set_bit(Self::THUMB_BIT, value);
    }

    /// Whether an instruction carrying this condition should execute, per the
    /// current flags.
    #[inline]
    pub fn is_satisfied(&self, condition: ArmCondition) -> bool {
        match condition {
            ArmCondition::Equal => self.zero(),
            ArmCondition::NotEqual => !self.zero(),
            ArmCondition::CarrySet => self.carry(),
            ArmCondition::CarryClear => !self.carry(),
            ArmCondition::Negative => self.negative(),
            ArmCondition::PositiveOrZero => !self.negative(),
            ArmCondition::Overflow => self.overflow(),
            ArmCondition::NoOverflow => !self.overflow(),
            ArmCondition::UnsignedHigher => self.carry() && !self.zero(),
            ArmCondition::UnsignedLowerOrSame => !self.carry() || self.zero(),
            ArmCondition::GreaterOrEqual => self.negative() == self.overflow(),
            ArmCondition::LessThan => self.negative() != self.overflow(),
            ArmCondition::GreaterThan => !self.zero() && (self.negative() == self.overflow()),
            ArmCondition::LessOrEqual => self.zero() || (self.negative() != self.overflow()),
            ArmCondition::Always => true,
            ArmCondition::Never => false,
        }
    }
}

impl Default for Cpsr {
    fn default() -> Self {
        Self::new(Self::RESET_VALUE)
    }
}
