//! Bit-field helpers ported from `UInt32+Bits.swift` and the `UInt16`
//! extension in `ThumbDecoder.swift`.

/// Extracts bits `[high:low]` (inclusive, `high >= low`), right-aligned.
#[inline]
pub fn bit_field(value: u32, high: u32, low: u32) -> u32 {
    let width = high - low + 1;
    let mask: u32 = if width >= 32 { u32::MAX } else { (1u32 << width) - 1 };
    (value >> low) & mask
}

#[inline]
pub fn bit(value: u32, index: u32) -> bool {
    (value >> index) & 1 != 0
}

/// 16-bit counterpart of [`bit_field`].
#[inline]
pub fn bit_field16(value: u16, high: u32, low: u32) -> u16 {
    let width = high - low + 1;
    let mask: u16 = if width >= 16 { u16::MAX } else { (1u16 << width) - 1 };
    (value >> low) & mask
}

/// 16-bit counterpart of [`bit`].
#[inline]
pub fn bit16(value: u16, index: u32) -> bool {
    (value >> index) & 1 != 0
}
