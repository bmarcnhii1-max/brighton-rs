//! Bit-field helpers matching the Swift `UInt32+Bits.swift` extensions.

pub trait BitField32 {
    fn bit_field(&self, high: u32, low: u32) -> u32;
    fn bit(&self, index: u32) -> bool;
}

impl BitField32 for u32 {
    #[inline]
    fn bit_field(&self, high: u32, low: u32) -> u32 {
        let width = high - low + 1;
        let mask = if width >= 32 { 0xFFFF_FFFF } else { (1u32 << width) - 1 };
        (*self >> low) & mask
    }

    #[inline]
    fn bit(&self, index: u32) -> bool {
        (*self >> index) & 1 != 0
    }
}

pub trait BitField16 {
    fn bit_field16(&self, high: u32, low: u32) -> u16;
    fn bit16(&self, index: u32) -> bool;
}

impl BitField16 for u16 {
    #[inline]
    fn bit_field16(&self, high: u32, low: u32) -> u16 {
        let width = high - low + 1;
        let mask: u16 = if width >= 16 { 0xFFFF } else { ((1u32 << width) - 1) as u16 };
        (*self >> low) & mask
    }

    #[inline]
    fn bit16(&self, index: u32) -> bool {
        (*self >> index) & 1 != 0
    }
}
