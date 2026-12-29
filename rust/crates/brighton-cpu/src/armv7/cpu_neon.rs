//! Execution for `NeonInstruction` and `NeonStructureLoadStoreInstruction`,
//! ported from `ARMv7CPU+NEON.swift` and the NEON executors in
//! `ARMv7CPU.swift`.

use brighton_memory::MemoryAccessError;

use super::arm_instruction::*;
use super::cpu::Cpu;
use super::mmu::Access;
use super::neon_instruction::{
    NeonByScalarOperation, NeonInstruction, NeonLongOperation, NeonMiscOperation,
    NeonNarrowHighOperation, NeonOperation, NeonSameLengthOperation, NeonShiftOperation,
    NeonStructureForm, NeonStructureLoadStoreInstruction, NeonWideOperation,
};

impl Cpu {
    const FPSCR_SATURATION_BIT: u32 = 1 << 27;

    fn neon_mask(bits: i32) -> u64 {
        if bits >= 64 {
            u64::MAX
        } else {
            (1u64 << bits) - 1
        }
    }

    fn neon_signed(value: u64, bits: i32) -> i64 {
        if bits >= 64 {
            value as i64
        } else {
            ((value << (64 - bits)) as i64) >> (64 - bits)
        }
    }

    fn elements(&self, first: usize, registers: i32, esize: i32) -> Vec<u64> {
        let per_register = (64 / esize) as usize;
        let count = registers as usize * per_register;
        let m = Self::neon_mask(esize);
        let mut out = Vec::with_capacity(count);
        for r in 0..registers as usize {
            let value = self.neon[(first + r) & 31];
            for e in 0..per_register {
                out.push((value >> ((e as i32 * esize) as u32)) & m);
            }
        }
        out
    }

    fn set_elements(&mut self, first: usize, values: &[u64], esize: i32) {
        let per_register = (64 / esize) as usize;
        let m = Self::neon_mask(esize);
        let registers = values.len() / per_register;
        for r in 0..registers {
            let mut value: u64 = 0;
            for e in 0..per_register {
                value |= (values[r * per_register + e] & m) << ((e as i32 * esize) as u32);
            }
            self.neon[(first + r) & 31] = value;
        }
    }

    fn neon_note_saturation(&mut self) {
        self.fpscr |= Self::FPSCR_SATURATION_BIT;
    }

    fn neon_saturate(&mut self, value: i64, esize: i32, unsigned: bool) -> u64 {
        if unsigned {
            let maximum: i64 = if esize >= 64 {
                i64::MAX
            } else {
                ((1u64 << esize) - 1) as i64
            };
            if value < 0 {
                self.neon_note_saturation();
                return 0;
            }
            if esize < 64 && value > maximum {
                self.neon_note_saturation();
                return maximum as u64;
            }
            return value as u64;
        }
        let maximum = if esize >= 64 {
            i64::MAX
        } else {
            (1i64 << (esize - 1)) - 1
        };
        let minimum = if esize >= 64 {
            i64::MIN
        } else {
            -(1i64 << (esize - 1))
        };
        if value > maximum {
            self.neon_note_saturation();
            return (maximum as u64) & Self::neon_mask(esize);
        }
        if value < minimum {
            self.neon_note_saturation();
            return (minimum as u64) & Self::neon_mask(esize);
        }
        (value as u64) & Self::neon_mask(esize)
    }

    fn neon_saturating_add(
        &mut self,
        a: u64,
        b: u64,
        esize: i32,
        unsigned: bool,
        subtract: bool,
    ) -> u64 {
        if esize < 64 {
            let x = if unsigned { a as i64 } else { Self::neon_signed(a, esize) };
            let y = if unsigned { b as i64 } else { Self::neon_signed(b, esize) };
            let value = if subtract {
                x.wrapping_sub(y)
            } else {
                x.wrapping_add(y)
            };
            return self.neon_saturate(value, esize, unsigned);
        }
        if unsigned {
            if subtract {
                if b > a {
                    self.neon_note_saturation();
                    return 0;
                }
                return a - b;
            }
            let (sum, overflow) = a.overflowing_add(b);
            if overflow {
                self.neon_note_saturation();
                return u64::MAX;
            }
            return sum;
        }
        let x = a as i64;
        let y = b as i64;
        let (result, overflow) = if subtract {
            x.overflowing_sub(y)
        } else {
            x.overflowing_add(y)
        };
        if overflow {
            self.neon_note_saturation();
            return if x >= 0 {
                i64::MAX as u64
            } else {
                i64::MIN as u64
            };
        }
        result as u64
    }

    fn shift_by_register(
        &mut self,
        value: u64,
        shift_element: u64,
        esize: i32,
        unsigned: bool,
        rounding: bool,
        saturating: bool,
    ) -> u64 {
        let shift = (shift_element as u8 as i8) as i32;
        let m = Self::neon_mask(esize);
        if shift >= 0 {
            if !saturating {
                if shift >= esize {
                    return 0;
                }
                return (value << shift as u32) & m;
            }
            if value == 0 {
                return 0;
            }
            if unsigned {
                if shift >= esize {
                    self.neon_note_saturation();
                    return m;
                }
                let shifted = (value << shift as u32) & m;
                if (shifted >> shift as u32) != value {
                    self.neon_note_saturation();
                    return m;
                }
                return shifted;
            }
            let x = Self::neon_signed(value, esize);
            let maximum: i64 = if esize >= 64 {
                i64::MAX
            } else {
                (1i64 << (esize - 1)) - 1
            };
            if shift >= esize - 1 {
                if x == 0 {
                    return 0;
                }
                self.neon_note_saturation();
                return if x > 0 {
                    maximum as u64
                } else {
                    (!(maximum as u64)) & m
                };
            }
            let shifted = x << shift;
            if (shifted >> shift) != x
                || Self::neon_signed((shifted as u64) & m, esize) != shifted
            {
                self.neon_note_saturation();
                return if x > 0 {
                    maximum as u64
                } else {
                    (!(maximum as u64)) & m
                };
            }
            return (shifted as u64) & m;
        }
        let right = -shift;
        if unsigned {
            if right > esize {
                return 0;
            }
            if right == esize {
                return if rounding {
                    (value >> (esize - 1) as u32) & 1
                } else {
                    0
                };
            }
            let base = value >> right as u32;
            return if rounding {
                (base + ((value >> (right - 1) as u32) & 1)) & m
            } else {
                base
            };
        }
        let x = Self::neon_signed(value, esize);
        if right >= esize {
            if rounding {
                return 0;
            }
            return if x < 0 { m } else { 0 };
        }
        let base = x >> right;
        let result = if rounding {
            base + ((x >> (right - 1)) & 1)
        } else {
            base
        };
        (result as u64) & m
    }

    #[inline]
    fn neon_float(bits: u64) -> f32 {
        let value = f32::from_bits(bits as u32);
        if value.is_subnormal() {
            if value.is_sign_negative() {
                -0.0
            } else {
                0.0
            }
        } else {
            value
        }
    }

    #[inline]
    fn neon_bits(value: f32) -> u64 {
        if value.is_nan() {
            return 0x7FC0_0000;
        }
        if value.is_subnormal() {
            return if value.is_sign_negative() {
                0x8000_0000
            } else {
                0
            };
        }
        value.to_bits() as u64
    }

    fn float_max_min(a: f32, b: f32, is_max: bool) -> f32 {
        if a.is_nan() || b.is_nan() {
            return f32::NAN;
        }
        if a == 0.0 && b == 0.0 {
            let a_negative = a.is_sign_negative();
            let b_negative = b.is_sign_negative();
            return if is_max {
                if a_negative && b_negative {
                    -0.0
                } else {
                    0.0
                }
            } else if a_negative || b_negative {
                -0.0
            } else {
                0.0
            };
        }
        if is_max {
            if a > b { a } else { b }
        } else if a < b {
            a
        } else {
            b
        }
    }

    fn recip_estimate(a: f64) -> f64 {
        let q = (a * 512.0).floor();
        let r = 1.0 / ((q + 0.5) / 512.0);
        let s = (r * 256.0 + 0.5).floor();
        s / 256.0
    }

    fn recip_sqrt_estimate(a: f64) -> f64 {
        let (q, r): (f64, f64);
        if a < 0.5 {
            q = (a * 512.0).floor();
            r = 1.0 / ((q + 0.5) / 512.0).sqrt();
        } else {
            q = (a * 256.0).floor();
            r = 1.0 / ((q + 0.5) / 256.0).sqrt();
        }
        let s = (r * 256.0 + 0.5).floor();
        s / 256.0
    }

    fn float_reciprocal_estimate(bits: u64) -> u64 {
        let value = Self::neon_float(bits);
        if value.is_nan() {
            return 0x7FC0_0000;
        }
        if value.is_infinite() {
            return if value.is_sign_negative() {
                0x8000_0000
            } else {
                0
            };
        }
        if value == 0.0 {
            return if value.is_sign_negative() {
                0xFF80_0000
            } else {
                0x7F80_0000
            };
        }
        let raw = bits as u32;
        let exponent = ((raw >> 23) & 0xFF) as i32;
        if exponent >= 253 {
            return (raw & 0x8000_0000) as u64;
        }
        let scaled = f32::from_bits((raw & 0x7F_FFFF) | 0x3F00_0000) as f64;
        let estimate_bits = (Self::recip_estimate(scaled) as f32).to_bits();
        ((raw & 0x8000_0000)
            | (((253 - exponent) as u32) << 23)
            | (estimate_bits & 0x7F_FFFF)) as u64
    }

    fn float_reciprocal_sqrt_estimate(bits: u64) -> u64 {
        let value = Self::neon_float(bits);
        if value.is_nan() || (value < 0.0 && value != 0.0) {
            return 0x7FC0_0000;
        }
        if value == 0.0 {
            return if value.is_sign_negative() {
                0xFF80_0000
            } else {
                0x7F80_0000
            };
        }
        if value.is_infinite() {
            return 0;
        }
        let raw = bits as u32;
        let exponent = ((raw >> 23) & 0xFF) as i32;
        let scaled_exponent: u32 = if exponent & 1 == 0 { 126 } else { 125 };
        let scaled = f32::from_bits((raw & 0x7F_FFFF) | (scaled_exponent << 23)) as f64;
        let estimate_bits = (Self::recip_sqrt_estimate(scaled) as f32).to_bits();
        (((((380 - exponent) / 2) as u32) << 23) | (estimate_bits & 0x7F_FFFF)) as u64
    }

    fn polynomial_multiply(a: u64, b: u64, esize: i32) -> u64 {
        let mut result: u64 = 0;
        for bit_index in 0..esize {
            if (b >> (bit_index as u32)) & 1 == 1 {
                result ^= a << (bit_index as u32);
            }
        }
        result
    }

    pub(crate) fn execute_neon(&mut self, instr: NeonInstruction) {
        match instr.operation {
            NeonOperation::Same(op) => self.execute_same_length(op, &instr),
            NeonOperation::Long(op) => self.execute_long(op, &instr),
            NeonOperation::Wide(op) => self.execute_wide(op, &instr),
            NeonOperation::NarrowHigh(op) => self.execute_narrow_high(op, &instr),
            NeonOperation::ByScalar { operation, index } => {
                self.execute_by_scalar(operation, index, &instr)
            }
            NeonOperation::Shift { operation, amount } => {
                self.execute_shift(operation, amount, &instr)
            }
            NeonOperation::Misc(op) => self.execute_misc(op, &instr),
            NeonOperation::TableLookup { extends, length } => {
                self.execute_table_lookup(extends, length, &instr)
            }
            NeonOperation::DuplicateScalar { index } => {
                let scalar = self.elements(instr.m, 1, instr.esize)[index as usize];
                let registers = if instr.is_quad { 2 } else { 1 };
                let count = (registers * 64 / instr.esize) as usize;
                let values = vec![scalar; count];
                self.set_elements(instr.d, &values, instr.esize);
            }
        }
    }

    fn execute_same_length(&mut self, op: NeonSameLengthOperation, instr: &NeonInstruction) {
        let registers = if instr.is_quad { 2 } else { 1 };
        let esize = instr.esize;
        let a = self.elements(instr.n, registers, esize);
        let b = self.elements(instr.m, registers, esize);
        let old = self.elements(instr.d, registers, esize);
        let m = Self::neon_mask(esize);
        let unsigned = instr.unsigned;
        let ones = m;
        let count = a.len();
        let mut out = vec![0u64; count];

        let ext = |value: u64| -> i64 {
            if unsigned {
                value as i64
            } else {
                Self::neon_signed(value, esize)
            }
        };
        let less = |x: u64, y: u64| -> bool {
            if unsigned {
                x < y
            } else {
                Self::neon_signed(x, esize) < Self::neon_signed(y, esize)
            }
        };

        match op {
            NeonSameLengthOperation::HalvingAdd => {
                for i in 0..count {
                    out[i] = ((ext(a[i]).wrapping_add(ext(b[i]))) >> 1) as u64 & m;
                }
            }
            NeonSameLengthOperation::RoundingHalvingAdd => {
                for i in 0..count {
                    out[i] =
                        ((ext(a[i]).wrapping_add(ext(b[i])).wrapping_add(1)) >> 1) as u64 & m;
                }
            }
            NeonSameLengthOperation::HalvingSubtract => {
                for i in 0..count {
                    out[i] = ((ext(a[i]).wrapping_sub(ext(b[i]))) >> 1) as u64 & m;
                }
            }
            NeonSameLengthOperation::SaturatingAdd
            | NeonSameLengthOperation::SaturatingSubtract => {
                let subtract = op == NeonSameLengthOperation::SaturatingSubtract;
                for i in 0..count {
                    out[i] = self.neon_saturating_add(a[i], b[i], esize, unsigned, subtract);
                }
            }
            NeonSameLengthOperation::CompareGreater => {
                for i in 0..count {
                    out[i] = if less(b[i], a[i]) { ones } else { 0 };
                }
            }
            NeonSameLengthOperation::CompareGreaterOrEqual => {
                for i in 0..count {
                    out[i] = if !less(a[i], b[i]) { ones } else { 0 };
                }
            }
            NeonSameLengthOperation::ShiftLeft
            | NeonSameLengthOperation::RoundingShiftLeft
            | NeonSameLengthOperation::SaturatingShiftLeft
            | NeonSameLengthOperation::SaturatingRoundingShiftLeft => {
                let rounding = op == NeonSameLengthOperation::RoundingShiftLeft
                    || op == NeonSameLengthOperation::SaturatingRoundingShiftLeft;
                let saturating = op == NeonSameLengthOperation::SaturatingShiftLeft
                    || op == NeonSameLengthOperation::SaturatingRoundingShiftLeft;
                for i in 0..count {
                    out[i] = if saturating && rounding {
                        self.saturating_rounding_shift(b[i], a[i], esize, unsigned)
                    } else {
                        self.shift_by_register(b[i], a[i], esize, unsigned, rounding, saturating)
                    };
                }
            }
            NeonSameLengthOperation::Maximum => {
                for i in 0..count {
                    out[i] = if less(a[i], b[i]) { b[i] } else { a[i] };
                }
            }
            NeonSameLengthOperation::Minimum => {
                for i in 0..count {
                    out[i] = if less(a[i], b[i]) { a[i] } else { b[i] };
                }
            }
            NeonSameLengthOperation::AbsoluteDifference
            | NeonSameLengthOperation::AbsoluteDifferenceAccumulate => {
                for i in 0..count {
                    let difference =
                        (ext(a[i]).wrapping_sub(ext(b[i])).wrapping_abs() as u64) & m;
                    out[i] = if op == NeonSameLengthOperation::AbsoluteDifferenceAccumulate {
                        old[i].wrapping_add(difference) & m
                    } else {
                        difference
                    };
                }
            }
            NeonSameLengthOperation::Add => {
                for i in 0..count {
                    out[i] = a[i].wrapping_add(b[i]) & m;
                }
            }
            NeonSameLengthOperation::Subtract => {
                for i in 0..count {
                    out[i] = a[i].wrapping_sub(b[i]) & m;
                }
            }
            NeonSameLengthOperation::Test => {
                for i in 0..count {
                    out[i] = if a[i] & b[i] != 0 { ones } else { 0 };
                }
            }
            NeonSameLengthOperation::CompareEqual => {
                for i in 0..count {
                    out[i] = if a[i] == b[i] { ones } else { 0 };
                }
            }
            NeonSameLengthOperation::Multiply => {
                for i in 0..count {
                    out[i] = a[i].wrapping_mul(b[i]) & m;
                }
            }
            NeonSameLengthOperation::MultiplyAccumulate => {
                for i in 0..count {
                    out[i] = old[i].wrapping_add(a[i].wrapping_mul(b[i])) & m;
                }
            }
            NeonSameLengthOperation::MultiplySubtract => {
                for i in 0..count {
                    out[i] = old[i].wrapping_sub(a[i].wrapping_mul(b[i])) & m;
                }
            }
            NeonSameLengthOperation::PolynomialMultiply => {
                for i in 0..count {
                    out[i] = Self::polynomial_multiply(a[i], b[i], esize) & m;
                }
            }
            NeonSameLengthOperation::PairwiseMaximum
            | NeonSameLengthOperation::PairwiseMinimum
            | NeonSameLengthOperation::PairwiseAdd => {
                let half = count / 2;
                for i in 0..half {
                    let f = |x: u64, y: u64| -> u64 {
                        match op {
                            NeonSameLengthOperation::PairwiseMaximum => {
                                if less(x, y) { y } else { x }
                            }
                            NeonSameLengthOperation::PairwiseMinimum => {
                                if less(x, y) { x } else { y }
                            }
                            _ => x.wrapping_add(y) & m,
                        }
                    };
                    out[i] = f(a[2 * i], a[2 * i + 1]);
                    out[half + i] = f(b[2 * i], b[2 * i + 1]);
                }
            }
            NeonSameLengthOperation::SaturatingDoublingMultiplyHigh
            | NeonSameLengthOperation::SaturatingRoundingDoublingMultiplyHigh => {
                let rounding =
                    op == NeonSameLengthOperation::SaturatingRoundingDoublingMultiplyHigh;
                for i in 0..count {
                    out[i] = self.doubling_multiply_high(a[i], b[i], esize, rounding);
                }
            }
            NeonSameLengthOperation::And => {
                for i in 0..count {
                    out[i] = a[i] & b[i];
                }
            }
            NeonSameLengthOperation::BitClear => {
                for i in 0..count {
                    out[i] = a[i] & !b[i];
                }
            }
            NeonSameLengthOperation::Or => {
                for i in 0..count {
                    out[i] = a[i] | b[i];
                }
            }
            NeonSameLengthOperation::OrNot => {
                for i in 0..count {
                    out[i] = a[i] | !b[i];
                }
            }
            NeonSameLengthOperation::ExclusiveOr => {
                for i in 0..count {
                    out[i] = a[i] ^ b[i];
                }
            }
            NeonSameLengthOperation::BitwiseSelect => {
                for i in 0..count {
                    out[i] = (old[i] & a[i]) | (!old[i] & b[i]);
                }
            }
            NeonSameLengthOperation::BitwiseInsertIfTrue => {
                for i in 0..count {
                    out[i] = (a[i] & b[i]) | (old[i] & !b[i]);
                }
            }
            NeonSameLengthOperation::BitwiseInsertIfFalse => {
                for i in 0..count {
                    out[i] = (old[i] & b[i]) | (a[i] & !b[i]);
                }
            }
            NeonSameLengthOperation::FloatPairwiseAdd => {
                let half = count / 2;
                for i in 0..half {
                    out[i] = Self::neon_bits(
                        Self::neon_float(a[2 * i]) + Self::neon_float(a[2 * i + 1]),
                    );
                    out[half + i] = Self::neon_bits(
                        Self::neon_float(b[2 * i]) + Self::neon_float(b[2 * i + 1]),
                    );
                }
            }
            NeonSameLengthOperation::FloatPairwiseMaximum
            | NeonSameLengthOperation::FloatPairwiseMinimum => {
                let is_max = op == NeonSameLengthOperation::FloatPairwiseMaximum;
                let half = count / 2;
                for i in 0..half {
                    out[i] = Self::neon_bits(Self::float_max_min(
                        Self::neon_float(a[2 * i]),
                        Self::neon_float(a[2 * i + 1]),
                        is_max,
                    ));
                    out[half + i] = Self::neon_bits(Self::float_max_min(
                        Self::neon_float(b[2 * i]),
                        Self::neon_float(b[2 * i + 1]),
                        is_max,
                    ));
                }
            }
            NeonSameLengthOperation::FloatCompareEqual
            | NeonSameLengthOperation::FloatCompareGreaterOrEqual
            | NeonSameLengthOperation::FloatCompareGreater
            | NeonSameLengthOperation::FloatAbsoluteCompareGreaterOrEqual
            | NeonSameLengthOperation::FloatAbsoluteCompareGreater => {
                for i in 0..count {
                    let x = Self::neon_float(a[i]);
                    let y = Self::neon_float(b[i]);
                    let result = match op {
                        NeonSameLengthOperation::FloatCompareEqual => x == y,
                        NeonSameLengthOperation::FloatCompareGreaterOrEqual => x >= y,
                        NeonSameLengthOperation::FloatCompareGreater => x > y,
                        NeonSameLengthOperation::FloatAbsoluteCompareGreaterOrEqual => {
                            x.abs() >= y.abs()
                        }
                        _ => x.abs() > y.abs(),
                    };
                    out[i] = if result { ones } else { 0 };
                }
            }
            _ => {
                // Remaining float operations.
                for i in 0..count {
                    let x = Self::neon_float(a[i]);
                    let y = Self::neon_float(b[i]);
                    let acc = Self::neon_float(old[i]);
                    let value: f32 = match op {
                        NeonSameLengthOperation::FloatAdd => x + y,
                        NeonSameLengthOperation::FloatSubtract => x - y,
                        NeonSameLengthOperation::FloatAbsoluteDifference => (x - y).abs(),
                        NeonSameLengthOperation::FloatMultiply => x * y,
                        NeonSameLengthOperation::FloatMultiplyAccumulate => {
                            acc + Self::neon_float(Self::neon_bits(x * y))
                        }
                        NeonSameLengthOperation::FloatMultiplySubtract => {
                            acc - Self::neon_float(Self::neon_bits(x * y))
                        }
                        NeonSameLengthOperation::FloatMaximum => {
                            Self::float_max_min(x, y, true)
                        }
                        NeonSameLengthOperation::FloatMinimum => {
                            Self::float_max_min(x, y, false)
                        }
                        NeonSameLengthOperation::FloatReciprocalStep => {
                            if (x.is_infinite() && y == 0.0) || (x == 0.0 && y.is_infinite()) {
                                2.0
                            } else {
                                2.0 - Self::neon_float(Self::neon_bits(x * y))
                            }
                        }
                        NeonSameLengthOperation::FloatReciprocalSquareRootStep => {
                            if (x.is_infinite() && y == 0.0) || (x == 0.0 && y.is_infinite()) {
                                1.5
                            } else {
                                (3.0 - Self::neon_float(Self::neon_bits(x * y))) / 2.0
                            }
                        }
                        _ => 0.0,
                    };
                    out[i] = Self::neon_bits(value);
                }
            }
        }
        self.set_elements(instr.d, &out, esize);
    }

    /// `VQRSHL`: rounding and saturating.
    fn saturating_rounding_shift(
        &mut self,
        value: u64,
        shift_element: u64,
        esize: i32,
        unsigned: bool,
    ) -> u64 {
        let shift = (shift_element as u8 as i8) as i32;
        if shift >= 0 {
            return self.shift_by_register(value, shift_element, esize, unsigned, false, true);
        }
        self.shift_by_register(value, shift_element, esize, unsigned, true, false)
    }

    /// `VQDMULH`/`VQRDMULH`.
    fn doubling_multiply_high(
        &mut self,
        a: u64,
        b: u64,
        esize: i32,
        rounding: bool,
    ) -> u64 {
        let x = Self::neon_signed(a, esize);
        let y = Self::neon_signed(b, esize);
        let minimum = -(1i64 << (esize - 1));
        if x == minimum && y == minimum {
            self.neon_note_saturation();
            return Self::neon_mask(esize) >> 1;
        }
        let mut product = (2i64).wrapping_mul(x).wrapping_mul(y);
        if rounding {
            product = product.wrapping_add(1i64 << (esize - 1));
        }
        ((product >> esize) as u64) & Self::neon_mask(esize)
    }

    fn execute_long(&mut self, op: NeonLongOperation, instr: &NeonInstruction) {
        let esize = instr.esize;
        let wide = 2 * esize;
        let a = self.elements(instr.n, 1, esize);
        let b = self.elements(instr.m, 1, esize);
        let old = self.elements(instr.d, 2, wide);
        let m = Self::neon_mask(wide);
        let unsigned = instr.unsigned;
        let ext = |value: u64| -> i64 {
            if unsigned {
                value as i64
            } else {
                Self::neon_signed(value, esize)
            }
        };
        let count = a.len();
        let mut out = vec![0u64; count];
        for i in 0..count {
            let x = ext(a[i]);
            let y = ext(b[i]);
            match op {
                NeonLongOperation::Add => out[i] = x.wrapping_add(y) as u64 & m,
                NeonLongOperation::Subtract => out[i] = x.wrapping_sub(y) as u64 & m,
                NeonLongOperation::AbsoluteDifference => {
                    out[i] = x.wrapping_sub(y).wrapping_abs() as u64 & m
                }
                NeonLongOperation::AbsoluteDifferenceAccumulate => {
                    out[i] = old[i].wrapping_add(x.wrapping_sub(y).wrapping_abs() as u64) & m
                }
                NeonLongOperation::Multiply => out[i] = x.wrapping_mul(y) as u64 & m,
                NeonLongOperation::MultiplyAccumulate => {
                    out[i] = old[i].wrapping_add(x.wrapping_mul(y) as u64) & m
                }
                NeonLongOperation::MultiplySubtract => {
                    out[i] = old[i].wrapping_sub(x.wrapping_mul(y) as u64) & m
                }
                NeonLongOperation::PolynomialMultiply => {
                    out[i] = Self::polynomial_multiply(a[i], b[i], esize) & m
                }
                NeonLongOperation::SaturatingDoublingMultiply
                | NeonLongOperation::SaturatingDoublingMultiplyAccumulate
                | NeonLongOperation::SaturatingDoublingMultiplySubtract => {
                    let product = self.saturating_doubled_product(x, y, wide);
                    out[i] = match op {
                        NeonLongOperation::SaturatingDoublingMultiply => product,
                        NeonLongOperation::SaturatingDoublingMultiplyAccumulate => self
                            .neon_saturating_add(old[i], product, wide, false, false),
                        _ => self.neon_saturating_add(old[i], product, wide, false, true),
                    };
                }
            }
        }
        self.set_elements(instr.d, &out, wide);
    }

    /// `2*x*y` saturated to `bits`.
    fn saturating_doubled_product(&mut self, x: i64, y: i64, bits: i32) -> u64 {
        let (product, overflow1) = x.overflowing_mul(y);
        let (doubled, overflow2) = product.overflowing_mul(2);
        if overflow1 || overflow2 {
            self.neon_note_saturation();
            return Self::neon_mask(bits) >> 1;
        }
        self.neon_saturate(doubled, bits, false)
    }

    fn execute_wide(&mut self, op: NeonWideOperation, instr: &NeonInstruction) {
        let esize = instr.esize;
        let wide = 2 * esize;
        let a = self.elements(instr.n, 2, wide);
        let b = self.elements(instr.m, 1, esize);
        let m = Self::neon_mask(wide);
        let count = a.len();
        let mut out = vec![0u64; count];
        for i in 0..count {
            let y = if instr.unsigned {
                b[i]
            } else {
                Self::neon_signed(b[i], esize) as u64
            };
            out[i] = match op {
                NeonWideOperation::Add => a[i].wrapping_add(y) & m,
                NeonWideOperation::Subtract => a[i].wrapping_sub(y) & m,
            };
        }
        self.set_elements(instr.d, &out, wide);
    }

    fn execute_narrow_high(&mut self, op: NeonNarrowHighOperation, instr: &NeonInstruction) {
        let esize = instr.esize;
        let wide = 2 * esize;
        let a = self.elements(instr.n, 2, wide);
        let b = self.elements(instr.m, 2, wide);
        let round: u64 = if matches!(
            op,
            NeonNarrowHighOperation::RoundingAdd | NeonNarrowHighOperation::RoundingSubtract
        ) {
            1u64 << (esize - 1)
        } else {
            0
        };
        let count = a.len();
        let mut out = vec![0u64; count];
        for i in 0..count {
            let result = if matches!(op, NeonNarrowHighOperation::Add | NeonNarrowHighOperation::RoundingAdd)
            {
                a[i].wrapping_add(b[i])
            } else {
                a[i].wrapping_sub(b[i])
            };
            out[i] = ((result.wrapping_add(round)) & Self::neon_mask(wide)) >> (esize as u32);
        }
        self.set_elements(instr.d, &out, esize);
    }

    fn execute_by_scalar(
        &mut self,
        op: NeonByScalarOperation,
        index: i32,
        instr: &NeonInstruction,
    ) {
        let esize = instr.esize;
        let scalar = self.elements(instr.m, 1, esize)[index as usize];
        let m = Self::neon_mask(esize);
        match op {
            NeonByScalarOperation::MultiplyAccumulate
            | NeonByScalarOperation::MultiplySubtract
            | NeonByScalarOperation::Multiply
            | NeonByScalarOperation::FloatMultiplyAccumulate
            | NeonByScalarOperation::FloatMultiplySubtract
            | NeonByScalarOperation::FloatMultiply
            | NeonByScalarOperation::SaturatingDoublingMultiplyHigh
            | NeonByScalarOperation::SaturatingRoundingDoublingMultiplyHigh => {
                let registers = if instr.is_quad { 2 } else { 1 };
                let a = self.elements(instr.n, registers, esize);
                let old = self.elements(instr.d, registers, esize);
                let mut out = vec![0u64; a.len()];
                let s = Self::neon_float(scalar);
                for i in 0..a.len() {
                    out[i] = match op {
                        NeonByScalarOperation::Multiply => a[i].wrapping_mul(scalar) & m,
                        NeonByScalarOperation::MultiplyAccumulate => {
                            old[i].wrapping_add(a[i].wrapping_mul(scalar)) & m
                        }
                        NeonByScalarOperation::MultiplySubtract => {
                            old[i].wrapping_sub(a[i].wrapping_mul(scalar)) & m
                        }
                        NeonByScalarOperation::FloatMultiply => {
                            Self::neon_bits(Self::neon_float(a[i]) * s)
                        }
                        NeonByScalarOperation::FloatMultiplyAccumulate => Self::neon_bits(
                            Self::neon_float(old[i])
                                + Self::neon_float(Self::neon_bits(Self::neon_float(a[i]) * s)),
                        ),
                        NeonByScalarOperation::FloatMultiplySubtract => Self::neon_bits(
                            Self::neon_float(old[i])
                                - Self::neon_float(Self::neon_bits(Self::neon_float(a[i]) * s)),
                        ),
                        _ => self.doubling_multiply_high(
                            a[i],
                            scalar,
                            esize,
                            op == NeonByScalarOperation::SaturatingRoundingDoublingMultiplyHigh,
                        ),
                    };
                }
                self.set_elements(instr.d, &out, esize);
            }
            _ => {
                let wide = 2 * esize;
                let a = self.elements(instr.n, 1, esize);
                let old = self.elements(instr.d, 2, wide);
                let unsigned = instr.unsigned;
                let ext = |value: u64| -> i64 {
                    if unsigned {
                        value as i64
                    } else {
                        Self::neon_signed(value, esize)
                    }
                };
                let y = ext(scalar);
                let wm = Self::neon_mask(wide);
                let mut out = vec![0u64; a.len()];
                for i in 0..a.len() {
                    let product = ext(a[i]).wrapping_mul(y);
                    out[i] = match op {
                        NeonByScalarOperation::MultiplyLong => product as u64 & wm,
                        NeonByScalarOperation::MultiplyAccumulateLong => {
                            old[i].wrapping_add(product as u64) & wm
                        }
                        NeonByScalarOperation::MultiplySubtractLong => {
                            old[i].wrapping_sub(product as u64) & wm
                        }
                        NeonByScalarOperation::SaturatingDoublingMultiplyLong => {
                            self.saturating_doubled_product(ext(a[i]), y, wide)
                        }
                        NeonByScalarOperation::SaturatingDoublingMultiplyAccumulateLong => {
                            let doubled = self.saturating_doubled_product(ext(a[i]), y, wide);
                            self.neon_saturating_add(old[i], doubled, wide, false, false)
                        }
                        _ => {
                            let doubled = self.saturating_doubled_product(ext(a[i]), y, wide);
                            self.neon_saturating_add(old[i], doubled, wide, false, true)
                        }
                    };
                }
                self.set_elements(instr.d, &out, wide);
            }
        }
    }

    fn execute_shift(&mut self, op: NeonShiftOperation, amount: i32, instr: &NeonInstruction) {
        let esize = instr.esize;
        let unsigned = instr.unsigned;
        match op {
            NeonShiftOperation::ShiftRightNarrow
            | NeonShiftOperation::RoundingShiftRightNarrow
            | NeonShiftOperation::SaturatingShiftRightNarrow
            | NeonShiftOperation::SaturatingRoundingShiftRightNarrow
            | NeonShiftOperation::SaturatingShiftRightUnsignedNarrow
            | NeonShiftOperation::SaturatingRoundingShiftRightUnsignedNarrow => {
                let wide = 2 * esize;
                let source = self.elements(instr.m, 2, wide);
                let rounding = matches!(
                    op,
                    NeonShiftOperation::RoundingShiftRightNarrow
                        | NeonShiftOperation::SaturatingRoundingShiftRightNarrow
                        | NeonShiftOperation::SaturatingRoundingShiftRightUnsignedNarrow
                );
                let signed_input = matches!(
                    op,
                    NeonShiftOperation::SaturatingShiftRightUnsignedNarrow
                        | NeonShiftOperation::SaturatingRoundingShiftRightUnsignedNarrow
                ) || !unsigned;
                let mut out = vec![0u64; source.len()];
                for i in 0..source.len() {
                    let value: i64 = if signed_input {
                        let x = Self::neon_signed(source[i], wide);
                        if rounding {
                            ((x >> (amount - 1)).wrapping_add(1)) >> 1
                        } else {
                            x >> amount
                        }
                    } else {
                        let x = source[i];
                        (if rounding {
                            ((x >> (amount - 1) as u32).wrapping_add(1)) >> 1
                        } else {
                            x >> (amount as u32)
                        }) as i64
                    };
                    out[i] = match op {
                        NeonShiftOperation::ShiftRightNarrow
                        | NeonShiftOperation::RoundingShiftRightNarrow => {
                            (value as u64) & Self::neon_mask(esize)
                        }
                        NeonShiftOperation::SaturatingShiftRightUnsignedNarrow
                        | NeonShiftOperation::SaturatingRoundingShiftRightUnsignedNarrow => {
                            self.neon_saturate(value, esize, true)
                        }
                        _ => self.neon_saturate(value, esize, unsigned),
                    };
                }
                self.set_elements(instr.d, &out, esize);
                return;
            }
            NeonShiftOperation::ShiftLeftLong => {
                let wide = 2 * esize;
                let source = self.elements(instr.m, 1, esize);
                let out: Vec<u64> = source
                    .iter()
                    .map(|&value| {
                        let extended: u64 = if unsigned {
                            value
                        } else {
                            Self::neon_signed(value, esize) as u64
                        };
                        (extended << (amount as u32)) & Self::neon_mask(wide)
                    })
                    .collect();
                self.set_elements(instr.d, &out, wide);
                return;
            }
            _ => {}
        }

        let registers = if instr.is_quad { 2 } else { 1 };
        let source = self.elements(instr.m, registers, esize);
        let old = self.elements(instr.d, registers, esize);
        let m = Self::neon_mask(esize);
        let mut out = vec![0u64; source.len()];
        for i in 0..source.len() {
            let x = source[i];
            match op {
                NeonShiftOperation::ShiftRight
                | NeonShiftOperation::ShiftRightAccumulate
                | NeonShiftOperation::RoundingShiftRight
                | NeonShiftOperation::RoundingShiftRightAccumulate => {
                    let rounding = matches!(
                        op,
                        NeonShiftOperation::RoundingShiftRight
                            | NeonShiftOperation::RoundingShiftRightAccumulate
                    );
                    let shifted = self.shift_by_register(
                        x,
                        (-(amount as i64)) as u64,
                        esize,
                        unsigned,
                        rounding,
                        false,
                    );
                    out[i] = if matches!(
                        op,
                        NeonShiftOperation::ShiftRightAccumulate
                            | NeonShiftOperation::RoundingShiftRightAccumulate
                    ) {
                        old[i].wrapping_add(shifted) & m
                    } else {
                        shifted
                    };
                }
                NeonShiftOperation::ShiftRightInsert => {
                    let insert_mask = if amount >= esize {
                        0
                    } else {
                        m >> (amount as u32)
                    };
                    out[i] = (old[i] & !insert_mask & m)
                        | if amount >= esize {
                            0
                        } else {
                            x >> (amount as u32)
                        };
                }
                NeonShiftOperation::ShiftLeft => {
                    out[i] = if amount >= esize {
                        0
                    } else {
                        (x << (amount as u32)) & m
                    };
                }
                NeonShiftOperation::ShiftLeftInsert => {
                    let insert_mask = (m << (amount as u32)) & m;
                    out[i] = (old[i] & !insert_mask & m) | ((x << (amount as u32)) & m);
                }
                NeonShiftOperation::SaturatingShiftLeft => {
                    out[i] = self.shift_by_register(
                        x,
                        amount as u64,
                        esize,
                        unsigned,
                        false,
                        true,
                    );
                }
                NeonShiftOperation::SaturatingShiftLeftUnsigned => {
                    let value = Self::neon_signed(x, esize);
                    if value < 0 {
                        self.neon_note_saturation();
                        out[i] = 0;
                    } else {
                        out[i] = self.shift_by_register(
                            value as u64,
                            amount as u64,
                            esize,
                            true,
                            false,
                            true,
                        );
                    }
                }
                _ => {}
            }
        }
        self.set_elements(instr.d, &out, esize);
    }

    fn execute_misc(&mut self, op: NeonMiscOperation, instr: &NeonInstruction) {
        let esize = instr.esize;
        let registers = if instr.is_quad { 2 } else { 1 };
        let m = Self::neon_mask(esize);
        let unsigned = instr.unsigned;

        match op {
            NeonMiscOperation::Swap => {
                for r in 0..registers as usize {
                    let t = self.neon[instr.d + r];
                    self.neon[instr.d + r] = self.neon[instr.m + r];
                    self.neon[instr.m + r] = t;
                }
                return;
            }
            NeonMiscOperation::Transpose => {
                let mut x = self.elements(instr.d, registers, esize);
                let mut y = self.elements(instr.m, registers, esize);
                let mut e = 0usize;
                while e < x.len() {
                    let t = x[e + 1];
                    x[e + 1] = y[e];
                    y[e] = t;
                    e += 2;
                }
                self.set_elements(instr.d, &x, esize);
                self.set_elements(instr.m, &y, esize);
                return;
            }
            NeonMiscOperation::Unzip | NeonMiscOperation::Zip => {
                let x = self.elements(instr.d, registers, esize);
                let y = self.elements(instr.m, registers, esize);
                let count = x.len();
                let mut new_x = vec![0u64; count];
                let mut new_y = vec![0u64; count];
                let joined = |index: usize| -> u64 {
                    if index < count {
                        x[index]
                    } else {
                        y[index - count]
                    }
                };
                if op == NeonMiscOperation::Unzip {
                    for e in 0..count {
                        new_x[e] = joined(2 * e);
                        new_y[e] = joined(2 * e + 1);
                    }
                } else {
                    for e in 0..count {
                        let pair = e * 2;
                        if pair < count {
                            new_x[pair] = x[e];
                            new_x[pair + 1] = y[e];
                        } else {
                            new_y[pair - count] = x[e];
                            new_y[pair - count + 1] = y[e];
                        }
                    }
                }
                self.set_elements(instr.d, &new_x, esize);
                self.set_elements(instr.m, &new_y, esize);
                return;
            }
            NeonMiscOperation::MoveNarrow
            | NeonMiscOperation::SaturatingMoveNarrow
            | NeonMiscOperation::SaturatingMoveUnsignedNarrow => {
                let wide = 2 * esize;
                let source = self.elements(instr.m, 2, wide);
                let mut out = vec![0u64; source.len()];
                for i in 0..source.len() {
                    let value = source[i];
                    out[i] = match op {
                        NeonMiscOperation::MoveNarrow => value & m,
                        NeonMiscOperation::SaturatingMoveUnsignedNarrow => {
                            self.neon_saturate(Self::neon_signed(value, wide), esize, true)
                        }
                        _ => {
                            if !unsigned {
                                self.neon_saturate(Self::neon_signed(value, wide), esize, false)
                            } else if value > m {
                                self.neon_note_saturation();
                                m
                            } else {
                                value
                            }
                        }
                    };
                }
                self.set_elements(instr.d, &out, esize);
                return;
            }
            NeonMiscOperation::ShiftLeftLongByElementSize => {
                let wide = 2 * esize;
                let source = self.elements(instr.m, 1, esize);
                let out: Vec<u64> = source
                    .iter()
                    .map(|&value| (value << (esize as u32)) & Self::neon_mask(wide))
                    .collect();
                self.set_elements(instr.d, &out, wide);
                return;
            }
            NeonMiscOperation::PairwiseAddLong | NeonMiscOperation::PairwiseAddAccumulateLong => {
                let wide = 2 * esize;
                let source = self.elements(instr.m, registers, esize);
                let mut out = self.elements(instr.d, registers, wide);
                for i in 0..out.len() {
                    let x = if unsigned {
                        source[2 * i] as i64
                    } else {
                        Self::neon_signed(source[2 * i], esize)
                    };
                    let y = if unsigned {
                        source[2 * i + 1] as i64
                    } else {
                        Self::neon_signed(source[2 * i + 1], esize)
                    };
                    let sum = x.wrapping_add(y) as u64;
                    out[i] = if op == NeonMiscOperation::PairwiseAddAccumulateLong {
                        out[i].wrapping_add(sum)
                    } else {
                        sum
                    } & Self::neon_mask(wide);
                }
                self.set_elements(instr.d, &out, wide);
                return;
            }
            _ => {}
        }

        let source = self.elements(instr.m, registers, esize);
        let mut out = vec![0u64; source.len()];
        for i in 0..source.len() {
            let x = source[i];
            let s = Self::neon_signed(x, esize);
            let f = Self::neon_float(x);
            match op {
                NeonMiscOperation::Reverse64
                | NeonMiscOperation::Reverse32
                | NeonMiscOperation::Reverse16 => {
                    let group: i32 = match op {
                        NeonMiscOperation::Reverse64 => 64,
                        NeonMiscOperation::Reverse32 => 32,
                        _ => 16,
                    };
                    let per_group = group / esize;
                    let group_start = (i as i32 / per_group) * per_group;
                    let index =
                        group_start + per_group - 1 - (i as i32 - group_start);
                    out[i] = source[index as usize];
                }
                NeonMiscOperation::CountLeadingSignBits => {
                    let shifted = x << (64 - esize) as u32;
                    let value = if (shifted as i64) >= 0 { shifted } else { !shifted };
                    out[i] = (value.leading_zeros().min(esize as u32) - 1) as u64;
                }
                NeonMiscOperation::CountLeadingZeros => {
                    out[i] = if x == 0 {
                        esize as u64
                    } else {
                        (x.leading_zeros() as i32 - (64 - esize)) as u64
                    };
                }
                NeonMiscOperation::CountOnes => {
                    out[i] = x.count_ones() as u64;
                }
                NeonMiscOperation::Not => {
                    out[i] = !x & m;
                }
                NeonMiscOperation::SaturatingAbsolute => {
                    out[i] = self.neon_saturate(s.wrapping_abs(), esize, false);
                }
                NeonMiscOperation::SaturatingNegate => {
                    out[i] = self.neon_saturate(s.wrapping_neg(), esize, false);
                }
                NeonMiscOperation::CompareGreaterThanZero { float } => {
                    out[i] = if if float { f > 0.0 } else { s > 0 } { m } else { 0 };
                }
                NeonMiscOperation::CompareGreaterOrEqualZero { float } => {
                    out[i] = if if float { f >= 0.0 } else { s >= 0 } { m } else { 0 };
                }
                NeonMiscOperation::CompareEqualZero { float } => {
                    out[i] = if if float { f == 0.0 } else { s == 0 } { m } else { 0 };
                }
                NeonMiscOperation::CompareLessOrEqualZero { float } => {
                    out[i] = if if float { f <= 0.0 } else { s <= 0 } { m } else { 0 };
                }
                NeonMiscOperation::CompareLessThanZero { float } => {
                    out[i] = if if float { f < 0.0 } else { s < 0 } { m } else { 0 };
                }
                NeonMiscOperation::Absolute { float } => {
                    out[i] = if float {
                        x & 0x7FFF_FFFF
                    } else {
                        (if s < 0 { 0i64.wrapping_sub(s) } else { s } as u64) & m
                    };
                }
                NeonMiscOperation::Negate { float } => {
                    out[i] = if float {
                        x ^ 0x8000_0000
                    } else {
                        (0i64.wrapping_sub(s) as u64) & m
                    };
                }
                NeonMiscOperation::ReciprocalEstimate { float } => {
                    if float {
                        out[i] = Self::float_reciprocal_estimate(x);
                    } else if x & 0x8000_0000 == 0 {
                        out[i] = 0xFFFF_FFFF;
                    } else {
                        let estimate = Self::recip_estimate((x >> 23) as f64 / 512.0);
                        out[i] = (((estimate * 256.0) as u64).min(0xFFFF_FFFF) << 23) & 0xFFFF_FFFF;
                    }
                }
                NeonMiscOperation::ReciprocalSquareRootEstimate { float } => {
                    if float {
                        out[i] = Self::float_reciprocal_sqrt_estimate(x);
                    } else if x & 0xC000_0000 == 0 {
                        out[i] = 0xFFFF_FFFF;
                    } else {
                        let estimate = Self::recip_sqrt_estimate((x >> 23) as f64 / 512.0);
                        out[i] = (((estimate * 256.0) as u64).min(0xFFFF_FFFF) << 23) & 0xFFFF_FFFF;
                    }
                }
                NeonMiscOperation::ConvertToFloat => {
                    let value: f32 = if unsigned {
                        (x as u32) as f32
                    } else {
                        (x as u32 as i32) as f32
                    };
                    out[i] = Self::neon_bits(value);
                }
                NeonMiscOperation::ConvertFromFloat => {
                    out[i] = if f.is_nan() {
                        0
                    } else if unsigned {
                        if f <= 0.0 {
                            0
                        } else if f >= 4_294_967_296.0 {
                            0xFFFF_FFFF
                        } else {
                            (f as u32) as u64
                        }
                    } else if f >= 2_147_483_648.0 {
                        0x7FFF_FFFF
                    } else if f < -2_147_483_648.0 {
                        0x8000_0000
                    } else {
                        ((f as i32) as u32) as u64
                    };
                }
                _ => {}
            }
        }
        self.set_elements(instr.d, &out, esize);
    }

    fn execute_table_lookup(&mut self, extends: bool, length: i32, instr: &NeonInstruction) {
        let table = self.elements(instr.n, length, 8);
        let indices = self.elements(instr.m, 1, 8);
        let old = self.elements(instr.d, 1, 8);
        let mut out = vec![0u64; 8];
        for i in 0..8 {
            let index = indices[i] as usize;
            out[i] = if index < table.len() {
                table[index]
            } else if extends {
                old[i]
            } else {
                0
            };
        }
        self.set_elements(instr.d, &out, 8);
    }

    pub(crate) fn execute_bitwise_exclusive_or(&mut self, instr: VeorInstruction) {
        if instr.is_quad {
            let dn = instr.vn * 2;
            let dm = instr.vm * 2;
            let dd = instr.vd * 2;
            self.neon[dd] = self.neon[dn] ^ self.neon[dm];
            self.neon[dd + 1] = self.neon[dn + 1] ^ self.neon[dm + 1];
        } else {
            self.neon[instr.vd] = self.neon[instr.vn] ^ self.neon[instr.vm];
        }
    }

    pub(crate) fn execute_bitwise_or(&mut self, instr: VorrInstruction) {
        if instr.is_quad {
            let dn = instr.vn * 2;
            let dm = instr.vm * 2;
            let dd = instr.vd * 2;
            self.neon[dd] = self.neon[dn] | self.neon[dm];
            self.neon[dd + 1] = self.neon[dn + 1] | self.neon[dm + 1];
        } else {
            self.neon[instr.vd] = self.neon[instr.vn] | self.neon[instr.vm];
        }
    }

    pub(crate) fn execute_integer_add(&mut self, instr: VaddInstruction) {
        let lane_bits = instr.size.bits();
        let lane_count = 64 / lane_bits;
        let lane_mask: u64 = if lane_bits == 64 {
            u64::MAX
        } else {
            (1u64 << lane_bits) - 1
        };
        let d_count: usize = if instr.is_quad { 2 } else { 1 };
        let dd = if instr.is_quad { instr.vd * 2 } else { instr.vd };
        let dn = if instr.is_quad { instr.vn * 2 } else { instr.vn };
        let dm = if instr.is_quad { instr.vm * 2 } else { instr.vm };
        for lane in 0..d_count {
            let a = self.neon[dn + lane];
            let b = self.neon[dm + lane];
            let mut result: u64 = 0;
            for element in 0..lane_count {
                let offset = (element * lane_bits) as u32;
                let sum = (a >> offset).wrapping_add(b >> offset) & lane_mask;
                result |= sum << offset;
            }
            self.neon[dd + lane] = result;
        }
    }

    pub(crate) fn execute_vector_extract(&mut self, instr: VextInstruction) {
        let d_count: usize = if instr.is_quad { 2 } else { 1 };
        let dn = if instr.is_quad { instr.vn * 2 } else { instr.vn };
        let dm = if instr.is_quad { instr.vm * 2 } else { instr.vm };
        let dd = if instr.is_quad { instr.vd * 2 } else { instr.vd };
        let total = (d_count * 8) as i32;
        let (r0, r1) = {
            let neon = &self.neon;
            let byte = |index: i32| -> u64 {
                let index = index as usize;
                let source = if index < total as usize {
                    neon[dn + index / 8]
                } else {
                    neon[dm + (index - total as usize) / 8]
                };
                (source >> ((index % 8) * 8) as u32) & 0xFF
            };
            let mut r0: u64 = 0;
            let mut r1: u64 = 0;
            for position in 0..8i32 {
                r0 |= byte(instr.byte_offset + position) << ((position * 8) as u32);
                if d_count == 2 {
                    r1 |= byte(instr.byte_offset + 8 + position) << ((position * 8) as u32);
                }
            }
            (r0, r1)
        };
        self.neon[dd] = r0;
        if d_count == 2 {
            self.neon[dd + 1] = r1;
        }
    }

    pub(crate) fn execute_vector_shift_immediate(&mut self, instr: VectorShiftImmediateInstruction) {
        let lane_mask: u64 = if instr.element_bits == 64 {
            u64::MAX
        } else {
            (1u64 << instr.element_bits) - 1
        };
        let lane_count = 64 / instr.element_bits;
        let d_count: usize = if instr.is_quad { 2 } else { 1 };
        let dd = if instr.is_quad { instr.vd * 2 } else { instr.vd };
        let dm = if instr.is_quad { instr.vm * 2 } else { instr.vm };
        for lane in 0..d_count {
            let source = self.neon[dm + lane];
            let mut result: u64 = 0;
            for element in 0..lane_count {
                let offset = (element * instr.element_bits) as u32;
                let value = (source >> offset) & lane_mask;
                let shifted: u64 = match instr.direction {
                    VectorShiftDirection::Left => {
                        (value << (instr.shift_amount as u32)) & lane_mask
                    }
                    VectorShiftDirection::Right => {
                        if instr.unsigned {
                            value >> (instr.shift_amount as u32)
                        } else {
                            let sign_bit_set =
                                value & (1u64 << (instr.element_bits - 1)) != 0;
                            let sign_extended = if sign_bit_set {
                                value | !lane_mask
                            } else {
                                value
                            };
                            ((sign_extended as i64) >> instr.shift_amount) as u64 & lane_mask
                        }
                    }
                };
                result |= shifted << offset;
            }
            self.neon[dd + lane] = result;
        }
    }

    pub(crate) fn execute_element_load_store(&mut self, instr: ElementLoadStoreInstruction) {
        let base = self.operand_value(instr.rn);
        let mut address = base;
        for offset in 0..instr.register_count {
            let register = instr.first_register + offset;
            if instr.is_load {
                let low = match self.read_data(address, 4) {
                    Ok(v) => v,
                    Err(e) => {
                        self.handle_memory_error(e, address);
                        return;
                    }
                };
                let high = match self.read_data(address.wrapping_add(4), 4) {
                    Ok(v) => v,
                    Err(e) => {
                        self.handle_memory_error(e, address);
                        return;
                    }
                };
                self.neon[register] = low as u64 | ((high as u64) << 32);
            } else {
                let value = self.neon[register];
                if let Err(e) = self.write_data(value as u32, address, 4) {
                    self.handle_memory_error(e, address);
                    return;
                }
                if let Err(e) = self.write_data((value >> 32) as u32, address.wrapping_add(4), 4) {
                    self.handle_memory_error(e, address);
                    return;
                }
            }
            address = address.wrapping_add(8);
        }
        match instr.writeback {
            ElementLoadStoreWriteback::None => {}
            ElementLoadStoreWriteback::ByTransferSize => {
                self.registers[instr.rn] =
                    base.wrapping_add((instr.register_count as u32) * 8);
            }
            ElementLoadStoreWriteback::Register(rm) => {
                self.registers[instr.rn] = base.wrapping_add(self.operand_value(rm));
            }
        }
    }

    pub(crate) fn execute_reverse_elements(&mut self, instr: VrevInstruction) {
        let group_bits = instr.group_size.bits();
        let element_bits = instr.element_bits;
        let elements_per_group = group_bits / element_bits;
        let groups_per_lane = 64 / group_bits;
        let element_mask: u64 = if element_bits == 64 {
            u64::MAX
        } else {
            (1u64 << element_bits) - 1
        };
        let d_count: usize = if instr.is_quad { 2 } else { 1 };
        let dd = if instr.is_quad { instr.vd * 2 } else { instr.vd };
        let dm = if instr.is_quad { instr.vm * 2 } else { instr.vm };
        for lane in 0..d_count {
            let source = self.neon[dm + lane];
            let mut result: u64 = 0;
            for group in 0..groups_per_lane {
                for element in 0..elements_per_group {
                    let source_shift = (group * group_bits + element * element_bits) as u32;
                    let destination_element = elements_per_group - 1 - element;
                    let destination_shift =
                        (group * group_bits + destination_element * element_bits) as u32;
                    let value = (source >> source_shift) & element_mask;
                    result |= value << destination_shift;
                }
            }
            self.neon[dd + lane] = result;
        }
    }

    pub(crate) fn execute_neon_modified_immediate(&mut self, instr: NeonModifiedImmediateInstruction) {
        let count = if instr.is_quad { 2 } else { 1 };
        for d in instr.vd..(instr.vd + count) {
            match instr.operation {
                NeonModifiedImmediateOperation::Move => self.neon[d] = instr.imm64,
                NeonModifiedImmediateOperation::MoveNot => self.neon[d] = !instr.imm64,
                NeonModifiedImmediateOperation::Orr => self.neon[d] |= instr.imm64,
                NeonModifiedImmediateOperation::Bic => self.neon[d] &= !instr.imm64,
            }
        }
    }

    fn neon_load_element(&mut self, address: u32, ebytes: u32) -> Result<u64, MemoryAccessError> {
        let mut value: u64 = 0;
        for byte in 0..ebytes {
            let physical = self.translated_address(address.wrapping_add(byte), Access::Read)?;
            value |= (self.read_physical8(physical)? as u64) << (byte * 8);
        }
        Ok(value)
    }

    fn neon_store_element(
        &mut self,
        value: u64,
        address: u32,
        ebytes: u32,
    ) -> Result<(), MemoryAccessError> {
        for byte in 0..ebytes {
            let physical =
                self.translated_address(address.wrapping_add(byte), Access::Write)?;
            self.write_physical8((value >> (byte * 8)) as u8, physical)?;
        }
        Ok(())
    }

    pub(crate) fn execute_neon_structure_load_store(
        &mut self,
        instr: NeonStructureLoadStoreInstruction,
    ) {
        let base = self.registers[instr.rn];
        let ebytes = (instr.esize / 8) as u32;
        let mut address = base;
        let mut transferred: u32 = 0;
        let mut error: Option<MemoryAccessError> = None;
        let li = instr.esize;

        'outer: {
            match instr.form {
            NeonStructureForm::Multiple { registers, spacing } => {
                let lanes = 64 / li;
                for r in 0..registers {
                    for e in 0..lanes {
                        for k in 0..instr.elements {
                            let register = (instr.d as i32 + r + k * spacing) as usize;
                            if instr.is_load {
                                match self.neon_load_element(address, ebytes) {
                                    Ok(value) => {
                                        let idx = (register & 31) as usize;
                                        let shift = (e * li) as u32;
                                        let m = Self::neon_mask(li) << shift;
                                        self.neon[idx] =
                                            (self.neon[idx] & !m) | ((value << shift) & m);
                                    }
                                    Err(e) => {
                                        error = Some(e);
                                        break 'outer;
                                    }
                                }
                            } else {
                                let idx = (register & 31) as usize;
                                let value = (self.neon[idx] >> ((e * li) as u32))
                                    & Self::neon_mask(li);
                                if let Err(err) = self.neon_store_element(value, address, ebytes) {
                                    error = Some(err);
                                    break 'outer;
                                }
                            }
                            address = address.wrapping_add(ebytes);
                            transferred = transferred.wrapping_add(ebytes);
                        }
                    }
                }
            }
            NeonStructureForm::SingleLane { index, spacing } => {
                for k in 0..instr.elements {
                    let register = (instr.d as i32 + k * spacing) as usize;
                    if instr.is_load {
                        match self.neon_load_element(address, ebytes) {
                            Ok(value) => {
                                let idx = (register & 31) as usize;
                                let shift = (index * li) as u32;
                                let m = Self::neon_mask(li) << shift;
                                self.neon[idx] =
                                    (self.neon[idx] & !m) | ((value << shift) & m);
                            }
                            Err(e) => {
                                error = Some(e);
                                break 'outer;
                            }
                        }
                    } else {
                        let idx = (register & 31) as usize;
                        let value =
                            (self.neon[idx] >> ((index * li) as u32)) & Self::neon_mask(li);
                        if let Err(err) = self.neon_store_element(value, address, ebytes) {
                            error = Some(err);
                            break 'outer;
                        }
                    }
                    address = address.wrapping_add(ebytes);
                    transferred = transferred.wrapping_add(ebytes);
                }
            }
            NeonStructureForm::AllLanes { spacing, registers } => {
                let lanes = 64 / li;
                for k in 0..instr.elements {
                    let value = match self.neon_load_element(address, ebytes) {
                        Ok(v) => v,
                        Err(e) => {
                            error = Some(e);
                            break 'outer;
                        }
                    };
                    let mut replicated: u64 = 0;
                    for e in 0..lanes {
                        replicated |= value << ((e * li) as u32);
                    }
                    for r in 0..registers {
                        let register = (instr.d as i32 + k * spacing + r) as usize;
                        self.neon[register & 31] = replicated;
                    }
                    address = address.wrapping_add(ebytes);
                    transferred = transferred.wrapping_add(ebytes);
                }
            }
            }
        }

        if let Some(err) = error {
            self.handle_memory_error(err, address);
            return;
        }

        match instr.rm {
            15 => {}
            13 => self.registers[instr.rn] = base.wrapping_add(transferred),
            rm => self.registers[instr.rn] = base.wrapping_add(self.registers[rm]),
        }
    }
}
