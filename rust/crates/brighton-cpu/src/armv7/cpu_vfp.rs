//! VFPv3 execution for the CPU, ported from `ARMv7CPU+VFP.swift` (plus the
//! extension-register load/store and two-register transfers from
//! `ARMv7CPU.swift`).

use brighton_memory::MemoryAccessError;

use super::arm_instruction::*;
use super::condition::ArmCondition;
use super::cpu::Cpu;
use super::mmu::Access;
use super::registers::NeonRegisters;
use super::vfp_instruction::{
    VfpDataProcessingInstruction, VfpOperation, VfpTwoRegisterTransferInstruction,
};

impl ArmInstruction {
    /// The condition of an instruction that uses the VFP/Advanced SIMD unit,
    /// UNDEFINED while FPEXC.EN is clear, or `None` for any other instruction.
    pub fn floating_point_unit_condition(&self) -> Option<ArmCondition> {
        match self {
            ArmInstruction::VfpDataProcessing(instr) => Some(instr.condition),
            ArmInstruction::ExtensionRegisterLoadStore(instr) => Some(instr.condition),
            ArmInstruction::VfpTwoRegisterTransfer(instr) => Some(instr.condition),
            ArmInstruction::BitwiseExclusiveOr(_)
            | ArmInstruction::NeonModifiedImmediate(_)
            | ArmInstruction::BitwiseOr(_)
            | ArmInstruction::IntegerAdd(_)
            | ArmInstruction::VectorExtract(_)
            | ArmInstruction::VectorShiftImmediate(_)
            | ArmInstruction::ElementLoadStore(_)
            | ArmInstruction::ReverseElements(_)
            | ArmInstruction::Neon(_)
            | ArmInstruction::NeonStructureLoadStore(_) => Some(ArmCondition::Always),
            _ => None,
        }
    }
}

/// A VFP operand type: `f32` or `f64`, with the bit-level quieting
/// `FPProcessNaNs` needs.
pub trait VfpValue: Copy + PartialOrd {
    fn nan() -> Self;
    fn is_nan(self) -> bool;
    fn is_signaling_nan(self) -> bool;
    fn quieted_nan(self) -> Self;
    fn is_subnormal(self) -> bool;
    fn is_sign_negative(self) -> bool;
    fn neg(self) -> Self;
    fn add(self, other: Self) -> Self;
    fn sub(self, other: Self) -> Self;
    fn mul(self, other: Self) -> Self;
    fn div(self, other: Self) -> Self;
    fn sqrt(self) -> Self;
    fn zero() -> Self;
    fn to_f64(self) -> f64;
    fn from_f64(value: f64) -> Self;
    fn read(neon: &NeonRegisters, index: usize) -> Self;
    fn write(self, neon: &mut NeonRegisters, index: usize);
}

impl VfpValue for f32 {
    fn nan() -> Self {
        f32::from_bits(0x7FC0_0000)
    }
    fn is_nan(self) -> bool {
        f32::is_nan(self)
    }
    fn is_signaling_nan(self) -> bool {
        self.is_nan() && (self.to_bits() & 0x0040_0000) == 0
    }
    fn quieted_nan(self) -> Self {
        f32::from_bits(self.to_bits() | 0x0040_0000)
    }
    fn is_subnormal(self) -> bool {
        f32::is_subnormal(self)
    }
    fn is_sign_negative(self) -> bool {
        f32::is_sign_negative(self)
    }
    fn neg(self) -> Self {
        -self
    }
    fn add(self, other: Self) -> Self {
        self + other
    }
    fn sub(self, other: Self) -> Self {
        self - other
    }
    fn mul(self, other: Self) -> Self {
        self * other
    }
    fn div(self, other: Self) -> Self {
        self / other
    }
    fn sqrt(self) -> Self {
        f32::sqrt(self)
    }
    fn zero() -> Self {
        0.0
    }
    fn to_f64(self) -> f64 {
        self as f64
    }
    fn from_f64(value: f64) -> Self {
        value as f32
    }
    fn read(neon: &NeonRegisters, index: usize) -> Self {
        f32::from_bits(neon.single(index))
    }
    fn write(self, neon: &mut NeonRegisters, index: usize) {
        neon.set_single(index, self.to_bits());
    }
}

impl VfpValue for f64 {
    fn nan() -> Self {
        f64::from_bits(0x7FF8_0000_0000_0000)
    }
    fn is_nan(self) -> bool {
        f64::is_nan(self)
    }
    fn is_signaling_nan(self) -> bool {
        self.is_nan() && (self.to_bits() & 0x0008_0000_0000_0000) == 0
    }
    fn quieted_nan(self) -> Self {
        f64::from_bits(self.to_bits() | 0x0008_0000_0000_0000)
    }
    fn is_subnormal(self) -> bool {
        f64::is_subnormal(self)
    }
    fn is_sign_negative(self) -> bool {
        f64::is_sign_negative(self)
    }
    fn neg(self) -> Self {
        -self
    }
    fn add(self, other: Self) -> Self {
        self + other
    }
    fn sub(self, other: Self) -> Self {
        self - other
    }
    fn mul(self, other: Self) -> Self {
        self * other
    }
    fn div(self, other: Self) -> Self {
        self / other
    }
    fn sqrt(self) -> Self {
        f64::sqrt(self)
    }
    fn zero() -> Self {
        0.0
    }
    fn to_f64(self) -> f64 {
        self
    }
    fn from_f64(value: f64) -> Self {
        value
    }
    fn read(neon: &NeonRegisters, index: usize) -> Self {
        f64::from_bits(neon[index])
    }
    fn write(self, neon: &mut NeonRegisters, index: usize) {
        neon.set(index, self.to_bits());
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RoundingRule {
    Nearest,
    Up,
    Down,
    TowardZero,
}

impl Cpu {
    const FPSCR_FLUSH_TO_ZERO_BIT: u32 = 1 << 24;
    const FPSCR_DEFAULT_NAN_BIT: u32 = 1 << 25;

    pub fn floating_point_unit_enabled(&self) -> bool {
        self.fpexc & Self::FPEXC_ENABLE_BIT != 0
    }

    fn flush_to_zero(&self) -> bool {
        self.fpscr & Self::FPSCR_FLUSH_TO_ZERO_BIT != 0
    }

    fn default_nan_flag(&self) -> bool {
        self.fpscr & Self::FPSCR_DEFAULT_NAN_BIT != 0
    }

    fn fpscr_rounding_rule(&self) -> RoundingRule {
        match (self.fpscr >> 22) & 0b11 {
            0b01 => RoundingRule::Up,
            0b10 => RoundingRule::Down,
            0b11 => RoundingRule::TowardZero,
            _ => RoundingRule::Nearest,
        }
    }

    fn flush_input<T: VfpValue>(&self, value: T) -> T {
        if self.flush_to_zero() && value.is_subnormal() {
            if value.is_sign_negative() {
                T::zero().neg()
            } else {
                T::zero()
            }
        } else {
            value
        }
    }

    fn flush_output<T: VfpValue>(&self, value: T) -> T {
        if value.is_nan() && self.default_nan_flag() {
            return T::nan();
        }
        self.flush_input(value)
    }

    fn process_nans<T: VfpValue>(&self, a: T, b: T) -> Option<T> {
        let nan = if a.is_signaling_nan() {
            Some(a)
        } else if b.is_signaling_nan() {
            Some(b)
        } else if a.is_nan() {
            Some(a)
        } else if b.is_nan() {
            Some(b)
        } else {
            None
        };
        nan.map(|value| {
            if self.default_nan_flag() {
                T::nan()
            } else {
                value.quieted_nan()
            }
        })
    }

    fn fp_result<T: VfpValue>(&self, a: T, b: T, operation: fn(T, T) -> T) -> T {
        if let Some(nan) = self.process_nans(a, b) {
            return nan;
        }
        self.flush_output(operation(a, b))
    }

    /// VFPv3 coprocessor 10/11 `MCR`/`MRC` encodings. Returns `false` for any
    /// other coprocessor/opcode.
    pub(crate) fn execute_vfp_register_transfer(
        &mut self,
        instr: &CoprocessorRegisterTransferInstruction,
    ) -> bool {
        if instr.coprocessor != 10 && instr.coprocessor != 11 {
            return false;
        }
        let privileged =
            self.cpsr.raw_value & Self::MODE_BITS_MASK != Self::USER_MODE_BITS;

        if instr.coprocessor == 10 && instr.opc1 == 0b111 {
            // VMRS/VMSR
            let register = instr.crn;
            let is_fpscr = register == 0b0001;
            let accessible = if is_fpscr {
                self.floating_point_unit_enabled()
            } else {
                true
            };
            if !(is_fpscr || privileged) || !accessible {
                self.raise_undefined_instruction();
                return true;
            }
            if instr.is_load {
                let value: u32 = match register {
                    0b0000 => Self::FPSID_VALUE,
                    0b0001 => self.fpscr,
                    0b0110 => Self::MVFR1_VALUE,
                    0b0111 => Self::MVFR0_VALUE,
                    0b1000 => self.fpexc,
                    _ => {
                        self.raise_undefined_instruction();
                        return true;
                    }
                };
                if instr.rt == 15 {
                    if !is_fpscr {
                        self.raise_undefined_instruction();
                        return true;
                    }
                    self.cpsr.raw_value =
                        (self.cpsr.raw_value & 0x0FFF_FFFF) | (self.fpscr & 0xF000_0000);
                } else {
                    self.registers[instr.rt] = value;
                }
            } else {
                let value = self.registers[instr.rt];
                match register {
                    0b0001 => self.fpscr = value,
                    0b1000 => self.fpexc = value & Self::FPEXC_ENABLE_BIT,
                    0b0000 | 0b0110 | 0b0111 => {}
                    _ => self.raise_undefined_instruction(),
                }
            }
            return true;
        }

        if !self.floating_point_unit_enabled() {
            self.raise_undefined_instruction();
            return true;
        }

        let n_bit = (instr.opc2 >> 2) & 1;
        if instr.coprocessor == 10 {
            // VMOV Rt <-> Sn
            if !(instr.opc1 == 0 && instr.opc2 & 0b11 == 0 && instr.crm == 0) {
                self.raise_undefined_instruction();
                return true;
            }
            let s = ((instr.crn << 1) | n_bit) as usize;
            if instr.is_load {
                self.registers[instr.rt] = self.neon.single(s);
            } else {
                self.neon.set_single(s, self.registers[instr.rt]);
            }
            return true;
        }

        // Coprocessor 11: scalars. D register = N:Vn
        let d_index = ((n_bit << 4) | instr.crn) as usize;
        let selector = ((instr.opc1 & 0b11) << 2) | (instr.opc2 & 0b11);
        if !instr.is_load && instr.opc1 & 0b100 != 0 {
            self.execute_vdup_from_core(d_index, instr.opc1, instr.opc2, instr.rt);
            return true;
        }
        let (size, lane): (i32, i32);
        if selector & 0b1000 != 0 {
            size = 8;
            lane = selector & 0b111;
        } else if selector & 0b0001 != 0 {
            size = 16;
            lane = (selector >> 1) & 0b11;
        } else if selector & 0b0011 == 0 {
            size = 32;
            lane = (selector >> 2) & 1;
        } else {
            self.raise_undefined_instruction();
            return true;
        }
        let shift = (size * lane) as u32;
        let mask: u64 = if size == 32 {
            0xFFFF_FFFF
        } else {
            (1u64 << size) - 1
        };
        if instr.is_load {
            let unsigned = instr.opc1 & 0b100 != 0;
            if unsigned && size == 32 {
                self.raise_undefined_instruction();
                return true;
            }
            let raw = (self.neon[d_index] >> shift) & mask;
            if unsigned || size == 32 {
                self.registers[instr.rt] = raw as u32;
            } else {
                let sign_bit = 1u64 << (size - 1);
                let value = (raw ^ sign_bit).wrapping_sub(sign_bit) as i64;
                self.registers[instr.rt] = value as u32;
            }
        } else {
            let rt = self.registers[instr.rt] as u64;
            self.neon[d_index] = (self.neon[d_index] & !(mask << shift)) | ((rt & mask) << shift);
        }
        true
    }

    fn execute_vdup_from_core(&mut self, d_index: usize, opc1: i32, opc2: i32, rt: usize) {
        let b = (opc1 >> 1) & 1;
        let e = opc2 & 1;
        let is_quad = opc1 & 1 != 0;
        let value = self.registers[rt] as u64;
        let pattern: u64 = match (b, e) {
            (0, 0) => value | (value << 32),
            (0, 1) => (value & 0xFFFF).wrapping_mul(0x0001_0001_0001_0001),
            (1, 0) => (value & 0xFF).wrapping_mul(0x0101_0101_0101_0101),
            _ => {
                self.raise_undefined_instruction();
                return;
            }
        };
        if is_quad && d_index & 1 != 0 {
            self.raise_undefined_instruction();
            return;
        }
        self.neon[d_index] = pattern;
        if is_quad {
            self.neon[d_index + 1] = pattern;
        }
    }

    pub(crate) fn execute_vfp_data_processing(&mut self, instr: &VfpDataProcessingInstruction) {
        if instr.is_double {
            self.execute_vfp_arithmetic::<f64>(instr);
        } else {
            self.execute_vfp_arithmetic::<f32>(instr);
        }
    }

    fn execute_vfp_arithmetic<T: VfpValue>(&mut self, instr: &VfpDataProcessingInstruction) {
        match &instr.operation {
            VfpOperation::MultiplyAccumulate {
                negate_product,
                negate_accumulator,
            } => {
                let n = T::read(&self.neon, instr.n);
                let m = T::read(&self.neon, instr.m);
                let mut product = self.fp_result(n, m, T::mul);
                if *negate_product {
                    product = product.neg();
                }
                let mut accumulator = T::read(&self.neon, instr.d);
                if *negate_accumulator {
                    accumulator = accumulator.neg();
                }
                let result = self.fp_result(accumulator, product, T::add);
                T::write(result, &mut self.neon, instr.d);
            }
            VfpOperation::Multiply => {
                let n = T::read(&self.neon, instr.n);
                let m = T::read(&self.neon, instr.m);
                let result = self.fp_result(n, m, T::mul);
                T::write(result, &mut self.neon, instr.d);
            }
            VfpOperation::NegatedMultiply => {
                let n = T::read(&self.neon, instr.n);
                let m = T::read(&self.neon, instr.m);
                let result = self.fp_result(n, m, T::mul).neg();
                T::write(result, &mut self.neon, instr.d);
            }
            VfpOperation::Add => {
                let n = T::read(&self.neon, instr.n);
                let m = T::read(&self.neon, instr.m);
                let result = self.fp_result(n, m, T::add);
                T::write(result, &mut self.neon, instr.d);
            }
            VfpOperation::Subtract => {
                let n = T::read(&self.neon, instr.n);
                let m = T::read(&self.neon, instr.m);
                let result = self.fp_result(n, m, T::sub);
                T::write(result, &mut self.neon, instr.d);
            }
            VfpOperation::Divide => {
                let n = T::read(&self.neon, instr.n);
                let m = T::read(&self.neon, instr.m);
                let result = self.fp_result(n, m, T::div);
                T::write(result, &mut self.neon, instr.d);
            }
            VfpOperation::MoveImmediate(bits) => {
                if instr.is_double {
                    self.neon[instr.d] = *bits;
                } else {
                    self.neon.set_single(instr.d, *bits as u32);
                }
            }
            VfpOperation::Move => {
                if instr.is_double {
                    self.neon[instr.d] = self.neon[instr.m];
                } else {
                    let value = self.neon.single(instr.m);
                    self.neon.set_single(instr.d, value);
                }
            }
            VfpOperation::Absolute => {
                if instr.is_double {
                    self.neon[instr.d] = self.neon[instr.m] & !(1u64 << 63);
                } else {
                    let value = self.neon.single(instr.m) & !(1u32 << 31);
                    self.neon.set_single(instr.d, value);
                }
            }
            VfpOperation::Negate => {
                if instr.is_double {
                    self.neon[instr.d] = self.neon[instr.m] ^ (1u64 << 63);
                } else {
                    let value = self.neon.single(instr.m) ^ (1u32 << 31);
                    self.neon.set_single(instr.d, value);
                }
            }
            VfpOperation::SquareRoot => {
                let x = T::read(&self.neon, instr.m);
                let result = if x.is_nan() {
                    self.process_nans(x, x).unwrap_or(x)
                } else {
                    self.flush_output(x.sqrt())
                };
                T::write(result, &mut self.neon, instr.d);
            }
            VfpOperation::Compare { with_zero } => {
                let a = T::read(&self.neon, instr.d);
                let b = if *with_zero {
                    T::zero()
                } else {
                    T::read(&self.neon, instr.m)
                };
                let nzcv: u32 = if a.is_nan() || b.is_nan() {
                    0b0011
                } else if a == b {
                    0b0110
                } else if a < b {
                    0b1000
                } else {
                    0b0010
                };
                self.fpscr = (self.fpscr & 0x0FFF_FFFF) | (nzcv << 28);
            }
            VfpOperation::ConvertPrecision => {
                if instr.is_double {
                    let value = T::read(&self.neon, instr.m);
                    let single: f32 = self.flush_output(value.to_f64() as f32);
                    self.neon.set_single(instr.d, single.to_bits());
                } else {
                    let value = T::read(&self.neon, instr.m);
                    let double: f64 = self.flush_output(value.to_f64());
                    self.neon.set(instr.d, double.to_bits());
                }
            }
            VfpOperation::ConvertFromInteger { signed } => {
                let raw = self.neon.single(instr.m);
                let rule = self.fpscr_rounding_rule();
                if instr.is_double {
                    let exact: f64 = if *signed {
                        (raw as i32) as f64
                    } else {
                        raw as f64
                    };
                    let value: f64 = self.flush_output(exact);
                    self.neon.set(instr.d, value.to_bits());
                } else {
                    let exact: f64 = if *signed {
                        (raw as i32) as f64
                    } else {
                        raw as f64
                    };
                    let rounded: f32 = Self::round_to_single(exact, rule);
                    let value: f32 = self.flush_output(rounded);
                    self.neon.set_single(instr.d, value.to_bits());
                }
            }
            VfpOperation::ConvertToInteger {
                signed,
                round_toward_zero,
            } => {
                let value: f64 = T::read(&self.neon, instr.m).to_f64();
                let rule = if *round_toward_zero {
                    RoundingRule::TowardZero
                } else {
                    self.fpscr_rounding_rule()
                };
                let rounded = Self::round_to_integer(value, rule);
                let result: u32 = if value.is_nan() {
                    0
                } else if *signed {
                    if rounded >= 2_147_483_647.0 {
                        i32::MAX as u32
                    } else if rounded <= -2_147_483_648.0 {
                        i32::MIN as u32
                    } else {
                        (rounded as i32) as u32
                    }
                } else if rounded >= 4_294_967_295.0 {
                    u32::MAX
                } else if rounded <= 0.0 {
                    0
                } else {
                    rounded as u32
                };
                self.neon.set_single(instr.d, result);
            }
        }
    }

    fn round_to_integer(value: f64, rule: RoundingRule) -> f64 {
        match rule {
            RoundingRule::Nearest => value.round_ties_even(),
            RoundingRule::Up => value.ceil(),
            RoundingRule::Down => value.floor(),
            RoundingRule::TowardZero => value.trunc(),
        }
    }

    /// Rounds an exactly-representable double to single precision under `rule`.
    fn round_to_single(value: f64, rule: RoundingRule) -> f32 {
        let nearest = value as f32;
        if rule == RoundingRule::Nearest || (nearest as f64) == value {
            return nearest;
        }
        let above = (nearest as f64) > value;
        match rule {
            RoundingRule::Up => {
                if above {
                    nearest
                } else {
                    nearest.next_up()
                }
            }
            RoundingRule::Down => {
                if above {
                    nearest.next_down()
                } else {
                    nearest
                }
            }
            _ => {
                if (value > 0.0) == above {
                    if above {
                        nearest.next_down()
                    } else {
                        nearest.next_up()
                    }
                } else {
                    nearest
                }
            }
        }
    }

    pub(crate) fn execute_vfp_two_register_transfer(
        &mut self,
        instr: VfpTwoRegisterTransferInstruction,
    ) {
        if instr.is_double {
            if instr.to_core {
                let value = self.neon[instr.extension_register];
                self.registers[instr.rt] = value as u32;
                self.registers[instr.rt2] = (value >> 32) as u32;
            } else {
                self.neon[instr.extension_register] =
                    (self.registers[instr.rt] as u64) | ((self.registers[instr.rt2] as u64) << 32);
            }
        } else if instr.to_core {
            let extension = instr.extension_register;
            self.registers[instr.rt] = self.neon.single(extension);
            self.registers[instr.rt2] = self.neon.single(extension + 1);
        } else {
            let extension = instr.extension_register;
            let rt = self.registers[instr.rt];
            let rt2 = self.registers[instr.rt2];
            self.neon.set_single(extension, rt);
            self.neon.set_single(extension + 1, rt2);
        }
    }

    pub(crate) fn execute_extension_register_load_store(
        &mut self,
        instr: ExtensionRegisterLoadStoreInstruction,
    ) {
        let base = self.address_base(instr.rn);
        let span = (instr.word_count as u32) * 4;
        let start_address: u32 = match instr.addressing {
            ExtensionAddressing::Offset { offset, add } => {
                if add {
                    base.wrapping_add(offset)
                } else {
                    base.wrapping_sub(offset)
                }
            }
            ExtensionAddressing::IncrementAfter { .. } => base,
            ExtensionAddressing::DecrementBefore => base.wrapping_sub(span),
        };

        let mut address = start_address;
        let access = if instr.is_load {
            Access::Read
        } else {
            Access::Write
        };
        for index in instr.first_register..(instr.first_register + instr.register_count) {
            let result = self.extension_load_store_transfer(instr, index, address, access);
            if let Err(error) = result {
                self.handle_memory_error(error, address);
                return;
            }
            if instr.is_double {
                address = address.wrapping_add(8);
            } else {
                address = address.wrapping_add(4);
            }
        }

        match instr.addressing {
            ExtensionAddressing::IncrementAfter { writeback: true } => {
                self.registers[instr.rn] = base.wrapping_add(span);
            }
            ExtensionAddressing::DecrementBefore => {
                self.registers[instr.rn] = base.wrapping_sub(span);
            }
            _ => {}
        }
    }

    fn extension_load_store_transfer(
        &mut self,
        instr: ExtensionRegisterLoadStoreInstruction,
        index: usize,
        address: u32,
        access: Access,
    ) -> Result<(), MemoryAccessError> {
        let low = self.translated_address(address, access)?;
        if instr.is_double {
            let high = self.translated_address(address.wrapping_add(4), access)?;
            if instr.is_load {
                let low_value = self.read_physical32(low)? as u64;
                let high_value = self.read_physical32(high)? as u64;
                self.neon[index] = low_value | (high_value << 32);
            } else {
                let value = self.neon[index];
                self.write_physical32(value as u32, low)?;
                self.write_physical32((value >> 32) as u32, high)?;
            }
        } else if instr.is_load {
            let value = self.read_physical32(low)?;
            self.neon.set_single(index, value);
        } else {
            let value = self.neon.single(index);
            self.write_physical32(value, low)?;
        }
        Ok(())
    }
}
