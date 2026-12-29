//! Execution for `MediaInstruction`, ported from `ARMv7CPU+Media.swift`.

use super::cpu::Cpu;
use super::media_instruction::{
    ExtendKind, MediaInstruction, MediaOperation, ParallelKind, ParallelOperation,
};

impl Cpu {
    const GE_SHIFT: u32 = 16;
    const STICKY_OVERFLOW_BIT: u32 = 1 << 27;

    fn set_sticky_overflow(&mut self) {
        self.cpsr.raw_value |= Self::STICKY_OVERFLOW_BIT;
    }

    fn set_ge(&mut self, bits: u32) {
        self.cpsr.raw_value = (self.cpsr.raw_value & !(0xF << Self::GE_SHIFT))
            | ((bits & 0xF) << Self::GE_SHIFT);
    }

    /// Clamps to a signed or unsigned `bits`-bit range; returns the clamped
    /// value and whether clamping occurred.
    fn saturated(value: i64, bits: i32, signed: bool) -> (i64, bool) {
        if signed {
            let maximum = (1i64 << (bits - 1)) - 1;
            let minimum = -(1i64 << (bits - 1));
            if value > maximum {
                (maximum, true)
            } else if value < minimum {
                (minimum, true)
            } else {
                (value, false)
            }
        } else {
            let maximum = if bits == 0 { 0 } else { (1i64 << bits) - 1 };
            if value > maximum {
                (maximum, true)
            } else if value < 0 {
                (0, true)
            } else {
                (value, false)
            }
        }
    }

    fn shl_u32(value: u32, shift: u32) -> u32 {
        if shift >= 32 {
            0
        } else {
            value << shift
        }
    }

    fn shr_i32(value: u32, shift: u32) -> i32 {
        let signed = value as i32;
        if shift >= 32 {
            signed >> 31
        } else {
            signed >> shift
        }
    }

    pub(crate) fn execute_media(&mut self, instr: MediaInstruction) {
        let n = self.operand_value(instr.n);
        let m = self.operand_value(instr.m);
        let mut result: u32 = 0;

        match instr.operation {
            MediaOperation::Parallel(op, kind) => {
                result = self.parallel(op, kind, n, m);
            }
            MediaOperation::Extend {
                kind,
                rotation,
                accumulate,
            } => {
                let rotation = rotation as u32;
                let rotated = if rotation == 0 {
                    m
                } else {
                    (m >> rotation) | (m << (32 - rotation))
                };
                let base = if accumulate { n } else { 0 };
                match kind {
                    ExtendKind::SignedByte => {
                        result = base.wrapping_add((rotated as u8 as i8 as i32) as u32);
                    }
                    ExtendKind::SignedHalfword => {
                        result = base.wrapping_add((rotated as u16 as i16 as i32) as u32);
                    }
                    ExtendKind::UnsignedByte => {
                        result = base.wrapping_add(rotated & 0xFF);
                    }
                    ExtendKind::UnsignedHalfword => {
                        result = base.wrapping_add(rotated & 0xFFFF);
                    }
                    ExtendKind::SignedBytePair | ExtendKind::UnsignedBytePair => {
                        let signed = kind == ExtendKind::SignedBytePair;
                        let half = |byte: u32| -> u32 {
                            if signed {
                                (byte as u8 as i8 as i16 as u16) as u32
                            } else {
                                byte & 0xFF
                            }
                        };
                        let low = ((base & 0xFFFF).wrapping_add(half(rotated))) & 0xFFFF;
                        let high = (((base >> 16) & 0xFFFF).wrapping_add(half(rotated >> 16)))
                            & 0xFFFF;
                        result = (high << 16) | low;
                    }
                }
            }
            MediaOperation::PackHalfword { top, shift } => {
                let shift = shift as u32;
                if top {
                    let shifted = if shift >= 31 {
                        (m as i32 >> 31) as u32
                    } else {
                        (m as i32 >> shift) as u32
                    };
                    result = (n & 0xFFFF_0000) | (shifted & 0xFFFF);
                } else {
                    let shifted = Self::shl_u32(m, shift);
                    result = (n & 0xFFFF) | (shifted & 0xFFFF_0000);
                }
            }
            MediaOperation::Saturate {
                signed,
                bits,
                arithmetic_right,
                shift,
            } => {
                let shift = shift as u32;
                let operand: i64 = if arithmetic_right {
                    Self::shr_i32(n, shift) as i64
                } else {
                    Self::shl_u32(n, shift) as i32 as i64
                };
                let (value, clamped) = Self::saturated(operand, bits, signed);
                if clamped {
                    self.set_sticky_overflow();
                }
                result = value as u32;
            }
            MediaOperation::Saturate16 { signed, bits } => {
                let (low_value, low_clamped) =
                    Self::saturated((n as u16 as i16) as i64, bits, signed);
                let (high_value, high_clamped) =
                    Self::saturated(((n >> 16) as u16 as i16) as i64, bits, signed);
                result = (((high_value as u32) & 0xFFFF) << 16) | ((low_value as u32) & 0xFFFF);
                if low_clamped || high_clamped {
                    self.set_sticky_overflow();
                }
            }
            MediaOperation::Select => {
                let ge = (self.cpsr.raw_value >> Self::GE_SHIFT) & 0xF;
                for byte in 0..4u32 {
                    let source = if ge & (1 << byte) != 0 { n } else { m };
                    result |= source & (0xFF << (byte * 8));
                }
            }
            MediaOperation::Reverse16 => {
                result = ((n & 0x00FF_00FF) << 8) | ((n & 0xFF00_FF00) >> 8);
            }
            MediaOperation::ReverseSignedHalfword => {
                let half = (((n & 0xFF) << 8) | ((n >> 8) & 0xFF)) as u16;
                result = (half as i16 as i32) as u32;
            }
            MediaOperation::ReverseBits => {
                let mut value = n;
                let mut reversed: u32 = 0;
                for _ in 0..32 {
                    reversed = (reversed << 1) | (value & 1);
                    value >>= 1;
                }
                result = reversed;
            }
            MediaOperation::DualMultiply {
                subtract,
                exchange,
                long,
            } => {
                let operand_m = if exchange {
                    (m >> 16) | (m << 16)
                } else {
                    m
                };
                let low = ((n as u16 as i16) as i64) * ((operand_m as u16 as i16) as i64);
                let high =
                    (((n >> 16) as u16 as i16) as i64) * (((operand_m >> 16) as u16 as i16) as i64);
                let combined = if subtract { low - high } else { low + high };
                if long {
                    let accumulator = (((self.registers[instr.d] as u64) << 32)
                        | self.registers[instr.a] as u64) as i64;
                    let sum = accumulator.wrapping_add(combined) as u64;
                    self.registers[instr.a] = sum as u32;
                    self.registers[instr.d] = (sum >> 32) as u32;
                    return;
                }
                let total = if instr.a == 15 {
                    combined
                } else {
                    combined.wrapping_add((self.registers[instr.a] as i32) as i64)
                };
                if total != (total as i32) as i64 {
                    self.set_sticky_overflow();
                }
                result = total as u32;
            }
            MediaOperation::MostSignificantMultiply { subtract, round } => {
                let product = ((n as i32) as i64) * ((m as i32) as i64);
                let mut value: i64;
                if instr.a == 15 {
                    value = product;
                } else {
                    let accumulator = ((self.registers[instr.a] as i32) as i64) << 32;
                    value = if subtract {
                        accumulator.wrapping_sub(product)
                    } else {
                        accumulator.wrapping_add(product)
                    };
                }
                if round {
                    value = value.wrapping_add(0x8000_0000);
                }
                result = (value >> 32) as u32;
            }
            MediaOperation::SumOfAbsoluteDifferences => {
                let mut sum: u32 = if instr.a == 15 {
                    0
                } else {
                    self.registers[instr.a]
                };
                for byte in 0..4u32 {
                    let x = ((n >> (byte * 8)) & 0xFF) as i32;
                    let y = ((m >> (byte * 8)) & 0xFF) as i32;
                    sum = sum.wrapping_add((x - y).abs() as u32);
                }
                result = sum;
            }
            MediaOperation::HalfwordMultiply {
                n_top,
                m_top,
                wide,
                long,
            } => {
                let y: i64 = if m_top {
                    ((m >> 16) as u16 as i16) as i64
                } else {
                    (m as u16 as i16) as i64
                };
                if wide {
                    let product = (((n as i32) as i64).wrapping_mul(y)) >> 16;
                    let total = if instr.a == 15 {
                        product
                    } else {
                        product.wrapping_add((self.registers[instr.a] as i32) as i64)
                    };
                    if total != (total as i32) as i64 {
                        self.set_sticky_overflow();
                    }
                    result = total as u32;
                } else {
                    let x: i64 = if n_top {
                        ((n >> 16) as u16 as i16) as i64
                    } else {
                        (n as u16 as i16) as i64
                    };
                    let product = x.wrapping_mul(y);
                    if long {
                        let accumulator = (((self.registers[instr.d] as u64) << 32)
                            | self.registers[instr.a] as u64) as i64;
                        let sum = accumulator.wrapping_add(product) as u64;
                        self.registers[instr.a] = sum as u32;
                        self.registers[instr.d] = (sum >> 32) as u32;
                        return;
                    }
                    let total = if instr.a == 15 {
                        product
                    } else {
                        product.wrapping_add((self.registers[instr.a] as i32) as i64)
                    };
                    if total != (total as i32) as i64 {
                        self.set_sticky_overflow();
                    }
                    result = total as u32;
                }
            }
            MediaOperation::SaturatingAdd { subtract, doubling } => {
                let mut operand_n = (n as i32) as i64;
                if doubling {
                    let (doubled, clamped) =
                        Self::saturated(operand_n.wrapping_mul(2), 32, true);
                    if clamped {
                        self.set_sticky_overflow();
                    }
                    operand_n = doubled;
                }
                let raw = if subtract {
                    ((m as i32) as i64).wrapping_sub(operand_n)
                } else {
                    ((m as i32) as i64).wrapping_add(operand_n)
                };
                let (value, clamped) = Self::saturated(raw, 32, true);
                if clamped {
                    self.set_sticky_overflow();
                }
                result = value as u32;
            }
            MediaOperation::SignedBitFieldExtract { lsb, width } => {
                let shifted = n >> (lsb as u32);
                result = if width >= 32 {
                    shifted
                } else {
                    let sh = (32 - width) as u32;
                    ((shifted.wrapping_shl(sh) as i32) >> sh) as u32
                };
            }
        }
        self.registers[instr.d] = result;
    }

    fn lane_value(value: u32, index: i32, lane_bits: i32, lane_mask: u32, signed: bool) -> i64 {
        let raw = (value >> ((index * lane_bits) as u32)) & lane_mask;
        if signed {
            if lane_bits == 8 {
                (raw as u8 as i8) as i64
            } else {
                (raw as u16 as i16) as i64
            }
        } else {
            raw as i64
        }
    }

    /// Parallel add/subtract on halfword or byte lanes.
    fn parallel(
        &mut self,
        op: ParallelOperation,
        kind: ParallelKind,
        n: u32,
        m: u32,
    ) -> u32 {
        let signed = matches!(
            kind,
            ParallelKind::Signed | ParallelKind::Saturating | ParallelKind::Halving
        );
        let lane_bits: i32 = if matches!(op, ParallelOperation::Add8 | ParallelOperation::Subtract8)
        {
            8
        } else {
            16
        };
        let lanes: i32 = 32 / lane_bits;
        let lane_mask: u32 = if lane_bits == 8 { 0xFF } else { 0xFFFF };
        let lane = |value: u32, i: i32| {
            Self::lane_value(value, i, lane_bits, lane_mask, signed)
        };
        let mut results = [0i64; 4];
        match op {
            ParallelOperation::Add16 | ParallelOperation::Add8 => {
                for i in 0..lanes {
                    results[i as usize] = lane(n, i) + lane(m, i);
                }
            }
            ParallelOperation::Subtract16 | ParallelOperation::Subtract8 => {
                for i in 0..lanes {
                    results[i as usize] = lane(n, i) - lane(m, i);
                }
            }
            ParallelOperation::AddSubtractExchange => {
                results[0] = lane(n, 0) - lane(m, 1);
                results[1] = lane(n, 1) + lane(m, 0);
            }
            ParallelOperation::SubtractAddExchange => {
                results[0] = lane(n, 0) + lane(m, 1);
                results[1] = lane(n, 1) - lane(m, 0);
            }
        }
        let mut out: u32 = 0;
        let mut ge: u32 = 0;
        for i in 0..lanes {
            let mut value = results[i as usize];
            match kind {
                ParallelKind::Saturating | ParallelKind::UnsignedSaturating => {
                    value = Self::saturated(value, lane_bits, kind == ParallelKind::Saturating).0;
                }
                ParallelKind::Halving | ParallelKind::UnsignedHalving => {
                    value >>= 1;
                }
                ParallelKind::Signed => {
                    if value >= 0 {
                        ge |= if lane_bits == 8 {
                            1u32 << i
                        } else {
                            0b11u32 << (2 * i)
                        };
                    }
                }
                ParallelKind::Unsigned => {
                    let is_add = match op {
                        ParallelOperation::Add16 | ParallelOperation::Add8 => true,
                        ParallelOperation::Subtract16 | ParallelOperation::Subtract8 => false,
                        ParallelOperation::AddSubtractExchange => i == 1,
                        ParallelOperation::SubtractAddExchange => i == 0,
                    };
                    let flag = if is_add {
                        value >= lane_mask as i64 + 1
                    } else {
                        value >= 0
                    };
                    if flag {
                        ge |= if lane_bits == 8 {
                            1u32 << i
                        } else {
                            0b11u32 << (2 * i)
                        };
                    }
                }
            }
            out |= ((value as u32) & lane_mask) << ((i * lane_bits) as u32);
        }
        if kind == ParallelKind::Signed || kind == ParallelKind::Unsigned {
            self.set_ge(ge);
        }
        out
    }
}
