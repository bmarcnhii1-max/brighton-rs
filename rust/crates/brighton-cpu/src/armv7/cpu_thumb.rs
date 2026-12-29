//! The Thumb-state half of the CPU, ported from `ARMv7CPU+Thumb.swift`.

use super::alu::{self, AddResult};
use super::arm_instruction::ProcessorHint;
use super::condition::ArmCondition;
use super::cpu::Cpu;
use super::mmu::Access;
use super::shifter::{ShiftType, ShifterOperand};
use super::thumb_decoder::ThumbDecoder;
use super::thumb_instruction::*;

impl Cpu {
    fn thumb_operand_value(&self, register: usize, instruction_address: u32) -> u32 {
        if register == 15 {
            instruction_address.wrapping_add(4)
        } else {
            self.registers[register]
        }
    }

    /// `ITAdvance()` (ARM DDI 0406C A2.5.2).
    pub fn advance_thumb_it_state(&mut self) {
        if self.it_state & 0b111 == 0 {
            self.it_state = 0;
            return;
        }
        let low5 = self.it_state & 0x1F;
        self.it_state = (self.it_state & 0xE0) | ((low5 << 1) & 0x1F);
    }

    /// The condition the *next* Thumb instruction executes under.
    pub fn current_thumb_condition(&self) -> ArmCondition {
        if self.it_state & 0xF == 0 {
            return ArmCondition::Always;
        }
        ArmCondition::from_bits((self.it_state >> 4) as u32)
    }

    pub(crate) fn step_thumb(&mut self) {
        let instruction_address = self.registers.pc();
        self.current_instruction_address = instruction_address;
        self.current_instruction_it_state = self.it_state;
        let (physical_address, hw0) = match self.fetch_thumb_halfword(instruction_address) {
            Ok(value) => value,
            Err(memory_error) => {
                if !self.raise_prefetch_abort(memory_error) {
                    self.last_error = Some(super::cpu::CpuError::MemoryFault {
                        error: memory_error,
                        address: instruction_address,
                    });
                }
                return;
            }
        };

        let is_wide = ThumbDecoder::is_thirty_two_bit_first_halfword(hw0);
        let mut hw1: u16 = 0;
        if is_wide {
            match self.fetch_thumb_halfword(instruction_address.wrapping_add(2)) {
                Ok((_, value)) => hw1 = value,
                Err(memory_error) => {
                    if !self.raise_prefetch_abort(memory_error) {
                        self.last_error = Some(super::cpu::CpuError::MemoryFault {
                            error: memory_error,
                            address: instruction_address.wrapping_add(2),
                        });
                    }
                    return;
                }
            }
        }

        self.registers
            .set_pc(instruction_address.wrapping_add(if is_wide { 4 } else { 2 }));

        let instruction = self
            .instruction_cache
            .thumb_instruction(physical_address, hw0, hw1);

        match instruction {
            ThumbInstruction::ConditionalBranch(instr) => {
                // Bcond carries its own condition, never gated by ITSTATE.
                self.advance_thumb_it_state();
                if !self.cpsr.is_satisfied(instr.condition) {
                    return;
                }
                self.execute_thumb_conditional_branch(&instr, instruction_address);
            }
            ThumbInstruction::It(instr) => {
                self.it_state = (instr.first_condition << 4) | instr.mask;
            }
            ThumbInstruction::CompareBranch(instr) => {
                self.advance_thumb_it_state();
                self.execute_thumb_compare_branch(&instr, instruction_address);
            }
            ThumbInstruction::BranchWide(instr) => {
                let condition = if instr.condition == ArmCondition::Always {
                    self.current_thumb_condition()
                } else {
                    instr.condition
                };
                self.advance_thumb_it_state();
                if !self.cpsr.is_satisfied(condition) {
                    return;
                }
                self.execute_thumb_branch_wide(&instr, instruction_address);
            }
            other => {
                let condition = self.current_thumb_condition();
                self.current_thumb_instruction_is_conditional = condition != ArmCondition::Always;
                self.advance_thumb_it_state();
                if !self.cpsr.is_satisfied(condition) {
                    return;
                }
                self.execute_thumb(other, instruction_address);
            }
        }
    }

    fn execute_thumb(&mut self, instruction: ThumbInstruction, instruction_address: u32) {
        match instruction {
            ThumbInstruction::CoprocessorRegisterTransfer(instr) => {
                self.execute_coprocessor_register_transfer(instr, instruction_address);
            }
            ThumbInstruction::ShiftImmediate(instr) => self.execute_thumb_shift_immediate(&instr),
            ThumbInstruction::Immediate(instr) => self.execute_thumb_immediate(&instr),
            ThumbInstruction::AddSub(instr) => self.execute_thumb_add_sub(&instr),
            ThumbInstruction::Alu(instr) => self.execute_thumb_alu(&instr),
            ThumbInstruction::HiRegister(instr) => {
                self.execute_thumb_hi_register(&instr, instruction_address);
            }
            ThumbInstruction::BranchExchange(instr) => {
                self.execute_thumb_branch_exchange(&instr);
            }
            ThumbInstruction::LoadStoreImmediate(instr) => {
                self.execute_thumb_load_store_immediate(&instr);
            }
            ThumbInstruction::LoadPCRelative(instr) => {
                self.execute_thumb_load_pc_relative(&instr, instruction_address);
            }
            ThumbInstruction::LoadStoreRegisterOffset(instr) => {
                self.execute_thumb_load_store_register_offset(&instr);
            }
            ThumbInstruction::Address(instr) => {
                self.execute_thumb_address(&instr, instruction_address);
            }
            ThumbInstruction::AdjustStack(instr) => self.execute_thumb_adjust_stack(&instr),
            ThumbInstruction::PushPop(instr) => self.execute_thumb_push_pop(&instr),
            ThumbInstruction::MovWide(instr) => self.execute_thumb_mov_wide(&instr),
            ThumbInstruction::BitFieldExtract(instr) => {
                self.execute_thumb_bit_field_extract(&instr);
            }
            ThumbInstruction::AddWide(instr) => self.execute_thumb_add_wide(&instr),
            ThumbInstruction::Adr(instr) => {
                self.execute_thumb_adr(&instr, instruction_address);
            }
            ThumbInstruction::BitFieldInsert(instr) => {
                self.execute_thumb_bit_field_insert(&instr);
            }
            ThumbInstruction::DataProcessingImmediate(instr) => {
                self.execute_thumb_data_processing_immediate(&instr);
            }
            ThumbInstruction::DataProcessingShiftedRegister(instr) => {
                self.execute_thumb_data_processing_shifted_register(&instr);
            }
            ThumbInstruction::BranchLink(instr) => {
                self.execute_thumb_branch_link(&instr, instruction_address);
            }
            ThumbInstruction::LoadStoreWide(instr) => {
                self.execute_thumb_load_store_wide(&instr, instruction_address);
            }
            ThumbInstruction::LoadStoreRegister(instr) => {
                self.execute_thumb_load_store_register(&instr);
            }
            ThumbInstruction::BlockDataTransfer(instr) => {
                self.execute_thumb_block_data_transfer(&instr);
            }
            ThumbInstruction::TableBranch(instr) => {
                self.execute_thumb_table_branch(&instr, instruction_address);
            }
            ThumbInstruction::LoadStoreDual(instr) => self.execute_thumb_load_store_dual(&instr),
            ThumbInstruction::Umull(instr) => self.execute_thumb_umull(&instr),
            ThumbInstruction::Smull(instr) => self.execute_thumb_smull(&instr),
            ThumbInstruction::Mla(instr) => self.execute_thumb_mla(&instr),
            ThumbInstruction::Mls(instr) => self.execute_thumb_mls(&instr),
            ThumbInstruction::ReverseBytes(instr) => self.execute_thumb_reverse_bytes(&instr),
            ThumbInstruction::Mul(instr) => self.execute_thumb_mul(&instr),
            ThumbInstruction::AdvancedSimd(simd) => {
                self.execute(simd.instruction, simd.arm_form_word, instruction_address);
            }
            ThumbInstruction::ArmEquivalent(instruction) => {
                self.execute(instruction, 0, instruction_address);
            }
            ThumbInstruction::Smmul(instr) => self.execute_thumb_smmul(&instr),
            ThumbInstruction::PackHalfword(instr) => self.execute_thumb_pack_halfword(&instr),
            ThumbInstruction::Branch(instr) => {
                self.execute_thumb_branch(&instr, instruction_address);
            }
            ThumbInstruction::Extend(instr) => self.execute_thumb_extend(&instr),
            ThumbInstruction::ExtendWide(instr) => self.execute_thumb_extend_wide(&instr),
            ThumbInstruction::ShiftRegister(instr) => self.execute_thumb_shift_register(&instr),
            ThumbInstruction::Clz(instr) => self.execute_thumb_clz(&instr),
            ThumbInstruction::ReadApsr { rd } => {
                self.registers[rd] = self.cpsr.raw_value & 0xF80F_0000;
            }
            ThumbInstruction::WriteApsr { rn, mask } => {
                self.cpsr.raw_value =
                    (self.cpsr.raw_value & !mask) | (self.registers[rn] & mask);
            }
            ThumbInstruction::Rbit(instr) => self.execute_thumb_rbit(&instr),
            ThumbInstruction::MemoryBarrier => {}
            ThumbInstruction::ClearExclusive => {
                self.exclusive_monitor_address = None;
            }
            ThumbInstruction::Hint(hint) => {
                if hint == ProcessorHint::WaitForInterrupt {
                    self.wait_for_interrupt();
                }
            }
            ThumbInstruction::ConditionalBranch(_)
            | ThumbInstruction::It(_)
            | ThumbInstruction::CompareBranch(_)
            | ThumbInstruction::BranchWide(_) => {
                unreachable!("handled in step_thumb before reaching execute_thumb")
            }
            ThumbInstruction::Unsupported {
                raw_halfword,
                second_halfword,
            } => {
                let word = Self::combined_raw_word(raw_halfword, second_halfword);
                if !self.trap_in_user_mode(word, instruction_address) {
                    self.last_error = Some(super::cpu::CpuError::UnsupportedInstruction {
                        raw_word: word,
                        address: instruction_address,
                    });
                }
            }
            ThumbInstruction::Undefined {
                raw_halfword,
                second_halfword,
            } => {
                let word = Self::combined_raw_word(raw_halfword, second_halfword);
                if !self.trap_in_user_mode(word, instruction_address) {
                    self.last_error = Some(super::cpu::CpuError::UndefinedInstruction {
                        raw_word: word,
                        address: instruction_address,
                    });
                }
            }
        }
    }

    fn combined_raw_word(first: u16, second: Option<u16>) -> u32 {
        match second {
            None => first as u32,
            Some(second) => ((first as u32) << 16) | second as u32,
        }
    }

    fn set_nz(&mut self, result: u32) {
        self.cpsr.set_negative((result >> 31) & 1 != 0);
        self.cpsr.set_zero(result == 0);
    }

    fn set_nzcv(&mut self, result: AddResult) {
        self.cpsr.set_negative((result.value >> 31) & 1 != 0);
        self.cpsr.set_zero(result.value == 0);
        self.cpsr.set_carry(result.carry_out);
        self.cpsr.set_overflow(result.overflow);
    }

    fn execute_thumb_shift_immediate(&mut self, instr: &ThumbShiftImmediateInstruction) {
        let resolved = ShifterOperand::apply_shift(
            instr.shift_type,
            self.registers[instr.rm],
            instr.imm5,
            self.cpsr.carry(),
        );
        self.registers[instr.rd] = resolved.value;
        if !self.current_thumb_instruction_is_conditional {
            self.cpsr.set_negative((resolved.value >> 31) & 1 != 0);
            self.cpsr.set_zero(resolved.value == 0);
            self.cpsr.set_carry(resolved.carry_out);
        }
    }

    fn execute_thumb_immediate(&mut self, instr: &ThumbImmediateInstruction) {
        match instr.op {
            ThumbImmediateOp::Mov => {
                self.registers[instr.rdn] = instr.imm8;
                if !self.current_thumb_instruction_is_conditional {
                    self.set_nz(instr.imm8);
                }
            }
            ThumbImmediateOp::Cmp => {
                let r = alu::subtract(self.registers[instr.rdn], instr.imm8);
                self.set_nzcv(r);
            }
            ThumbImmediateOp::Add => {
                let r = alu::add(self.registers[instr.rdn], instr.imm8);
                self.registers[instr.rdn] = r.value;
                if !self.current_thumb_instruction_is_conditional {
                    self.set_nzcv(r);
                }
            }
            ThumbImmediateOp::Sub => {
                let r = alu::subtract(self.registers[instr.rdn], instr.imm8);
                self.registers[instr.rdn] = r.value;
                if !self.current_thumb_instruction_is_conditional {
                    self.set_nzcv(r);
                }
            }
        }
    }

    fn execute_thumb_add_sub(&mut self, instr: &ThumbAddSubInstruction) {
        let rn = self.registers[instr.rn];
        let operand2 = match instr.operand2 {
            ThumbAddSubOperand2::Register(rm) => self.registers[rm],
            ThumbAddSubOperand2::Immediate(imm3) => imm3,
        };
        let r = if instr.is_sub {
            alu::subtract(rn, operand2)
        } else {
            alu::add(rn, operand2)
        };
        self.registers[instr.rd] = r.value;
        if !self.current_thumb_instruction_is_conditional {
            self.set_nzcv(r);
        }
    }

    fn execute_thumb_alu(&mut self, instr: &ThumbAluInstruction) {
        let rdn = self.registers[instr.rdn];
        let rm = self.registers[instr.rm];
        let sets_flags = !self.current_thumb_instruction_is_conditional;
        match instr.op {
            ThumbDataProcessingOp::And => {
                self.registers[instr.rdn] = rdn & rm;
                if sets_flags {
                    let v = self.registers[instr.rdn];
                    self.set_nz(v);
                }
            }
            ThumbDataProcessingOp::Eor => {
                self.registers[instr.rdn] = rdn ^ rm;
                if sets_flags {
                    let v = self.registers[instr.rdn];
                    self.set_nz(v);
                }
            }
            ThumbDataProcessingOp::Orr => {
                self.registers[instr.rdn] = rdn | rm;
                if sets_flags {
                    let v = self.registers[instr.rdn];
                    self.set_nz(v);
                }
            }
            ThumbDataProcessingOp::Bic => {
                self.registers[instr.rdn] = rdn & !rm;
                if sets_flags {
                    let v = self.registers[instr.rdn];
                    self.set_nz(v);
                }
            }
            ThumbDataProcessingOp::Mvn => {
                self.registers[instr.rdn] = !rm;
                if sets_flags {
                    let v = self.registers[instr.rdn];
                    self.set_nz(v);
                }
            }
            ThumbDataProcessingOp::Tst => {
                self.set_nz(rdn & rm);
            }
            ThumbDataProcessingOp::Lsl
            | ThumbDataProcessingOp::Lsr
            | ThumbDataProcessingOp::Asr
            | ThumbDataProcessingOp::Ror => {
                let shift_type = match instr.op {
                    ThumbDataProcessingOp::Lsl => ShiftType::Lsl,
                    ThumbDataProcessingOp::Lsr => ShiftType::Lsr,
                    ThumbDataProcessingOp::Asr => ShiftType::Asr,
                    _ => ShiftType::Ror,
                };
                let resolved = ShifterOperand::apply_register_specified_shift(
                    shift_type,
                    rdn,
                    rm & 0xFF,
                    self.cpsr.carry(),
                );
                self.registers[instr.rdn] = resolved.value;
                if sets_flags {
                    self.cpsr.set_negative((resolved.value >> 31) & 1 != 0);
                    self.cpsr.set_zero(resolved.value == 0);
                    self.cpsr.set_carry(resolved.carry_out);
                }
            }
            ThumbDataProcessingOp::Adc => {
                let r = alu::add_with_carry(rdn, rm, self.cpsr.carry());
                self.registers[instr.rdn] = r.value;
                if sets_flags {
                    self.set_nzcv(r);
                }
            }
            ThumbDataProcessingOp::Sbc => {
                let r = alu::subtract_with_carry(rdn, rm, self.cpsr.carry());
                self.registers[instr.rdn] = r.value;
                if sets_flags {
                    self.set_nzcv(r);
                }
            }
            ThumbDataProcessingOp::Rsb => {
                let r = alu::subtract(0, rm);
                self.registers[instr.rdn] = r.value;
                if sets_flags {
                    self.set_nzcv(r);
                }
            }
            ThumbDataProcessingOp::Cmp => {
                let r = alu::subtract(rdn, rm);
                self.set_nzcv(r);
            }
            ThumbDataProcessingOp::Cmn => {
                let r = alu::add(rdn, rm);
                self.set_nzcv(r);
            }
            ThumbDataProcessingOp::Mul => {
                self.registers[instr.rdn] = rdn.wrapping_mul(rm);
                if sets_flags {
                    let v = self.registers[instr.rdn];
                    self.set_nz(v);
                }
            }
        }
    }

    fn execute_thumb_extend(&mut self, instr: &ThumbExtendInstruction) {
        let value = self.registers[instr.rm];
        match instr.kind {
            ThumbExtendKind::SignedHalfword => {
                self.registers[instr.rd] = ((value as u16 as i16) as i32) as u32;
            }
            ThumbExtendKind::SignedByte => {
                self.registers[instr.rd] = ((value as u8 as i8) as i32) as u32;
            }
            ThumbExtendKind::UnsignedHalfword => {
                self.registers[instr.rd] = value & 0xFFFF;
            }
            ThumbExtendKind::UnsignedByte => {
                self.registers[instr.rd] = value & 0xFF;
            }
            ThumbExtendKind::UnsignedByte16 | ThumbExtendKind::SignedByte16 => {
                unreachable!("SXTB16/UXTB16 have no Thumb16 encoding")
            }
        }
    }

    fn execute_thumb_shift_register(&mut self, instr: &ThumbShiftRegisterInstruction) {
        let amount = self.registers[instr.rm] & 0xFF;
        let result = ShifterOperand::apply_register_specified_shift(
            instr.shift_type,
            self.registers[instr.rn],
            amount,
            self.cpsr.carry(),
        );
        self.registers[instr.rd] = result.value;
        if instr.sets_flags {
            self.cpsr.set_negative((result.value >> 31) & 1 != 0);
            self.cpsr.set_zero(result.value == 0);
            self.cpsr.set_carry(result.carry_out);
        }
    }

    fn execute_thumb_clz(&mut self, instr: &ThumbClzInstruction) {
        self.registers[instr.rd] = self.registers[instr.rm].leading_zeros();
    }

    fn execute_thumb_rbit(&mut self, instr: &ThumbRbitInstruction) {
        self.registers[instr.rd] = self.registers[instr.rm].reverse_bits();
    }

    fn execute_thumb_extend_wide(&mut self, instr: &ThumbExtendWideInstruction) {
        let rotate_bits = (instr.rotate * 8) as u32;
        let source = self.registers[instr.rm];
        let rotated = if rotate_bits == 0 {
            source
        } else {
            (source >> rotate_bits) | (source << (32 - rotate_bits))
        };
        let addend = instr.rn.map(|r| self.registers[r]).unwrap_or(0);

        match instr.kind {
            ThumbExtendKind::SignedHalfword => {
                self.registers[instr.rd] =
                    addend.wrapping_add(((rotated as u16 as i16) as i32) as u32);
            }
            ThumbExtendKind::SignedByte => {
                self.registers[instr.rd] =
                    addend.wrapping_add(((rotated as u8 as i8) as i32) as u32);
            }
            ThumbExtendKind::UnsignedHalfword => {
                self.registers[instr.rd] = addend.wrapping_add(rotated & 0xFFFF);
            }
            ThumbExtendKind::UnsignedByte => {
                self.registers[instr.rd] = addend.wrapping_add(rotated & 0xFF);
            }
            ThumbExtendKind::UnsignedByte16 | ThumbExtendKind::SignedByte16 => {
                let signed = instr.kind == ThumbExtendKind::SignedByte16;
                let lane = |byte: u32| -> u16 {
                    if signed {
                        ((byte as u8 as i8) as i16) as u16
                    } else {
                        (byte & 0xFF) as u16
                    }
                };
                let low = (addend as u16).wrapping_add(lane(rotated));
                let high = ((addend >> 16) as u16).wrapping_add(lane(rotated >> 16));
                self.registers[instr.rd] = (low as u32) | ((high as u32) << 16);
            }
        }
    }

    fn execute_thumb_hi_register(
        &mut self,
        instr: &ThumbHiRegisterInstruction,
        instruction_address: u32,
    ) {
        let rdn_value = self.thumb_operand_value(instr.rdn, instruction_address);
        let rm_value = self.thumb_operand_value(instr.rm, instruction_address);
        match instr.op {
            ThumbHiRegisterOp::Cmp => {
                let r = alu::subtract(rdn_value, rm_value);
                self.set_nzcv(r);
            }
            ThumbHiRegisterOp::Add => {
                let value = rdn_value.wrapping_add(rm_value);
                self.write_thumb_result(value, instr.rdn);
            }
            ThumbHiRegisterOp::Mov => {
                self.write_thumb_result(rm_value, instr.rdn);
            }
        }
    }

    fn write_thumb_result(&mut self, value: u32, register: usize) {
        if register == 15 {
            self.registers.set_pc(value & !1);
        } else {
            self.registers[register] = value;
        }
    }

    fn execute_thumb_branch_exchange(&mut self, instr: &ThumbBranchExchangeInstruction) {
        let target = self.registers[instr.rm];
        if instr.link {
            self.registers.set_lr(self.registers.pc() | 1);
        }
        self.cpsr.set_thumb_state((target & 1) != 0);
        self.registers.set_pc(target & !1);
    }

    fn execute_thumb_load_store_immediate(&mut self, instr: &ThumbLoadStoreImmediateInstruction) {
        let address = self.registers[instr.rn].wrapping_add(instr.offset);
        let width = match instr.size {
            ThumbLoadStoreSize::Word => 4,
            ThumbLoadStoreSize::Byte => 1,
            ThumbLoadStoreSize::Halfword => 2,
        };
        if instr.is_load {
            match self.read_data(address, width) {
                Ok(value) => self.registers[instr.rt] = value,
                Err(error) => self.handle_memory_error(error, address),
            }
        } else if let Err(error) = self.write_data(self.registers[instr.rt], address, width) {
            self.handle_memory_error(error, address);
        }
    }

    fn execute_thumb_load_pc_relative(
        &mut self,
        instr: &ThumbLoadPCRelativeInstruction,
        instruction_address: u32,
    ) {
        let address = ((instruction_address.wrapping_add(4)) & !3).wrapping_add(instr.offset);
        match self
            .translated_address(address, Access::Read)
            .and_then(|physical| self.read_physical32(physical))
        {
            Ok(value) => self.registers[instr.rt] = value,
            Err(error) => self.handle_memory_error(error, address),
        }
    }

    fn execute_thumb_load_store_register_offset(
        &mut self,
        instr: &ThumbLoadStoreRegisterOffsetInstruction,
    ) {
        let address = self.registers[instr.rn].wrapping_add(self.registers[instr.rm]);
        let result = match instr.op {
            ThumbLoadStoreRegisterOffsetOp::Str => {
                self.write_data(self.registers[instr.rd], address, 4)
            }
            ThumbLoadStoreRegisterOffsetOp::Strh => {
                self.write_data(self.registers[instr.rd], address, 2)
            }
            ThumbLoadStoreRegisterOffsetOp::Strb => {
                self.write_data(self.registers[instr.rd], address, 1)
            }
            ThumbLoadStoreRegisterOffsetOp::Ldr => self
                .read_data(address, 4)
                .map(|v| self.registers[instr.rd] = v),
            ThumbLoadStoreRegisterOffsetOp::Ldrh => self
                .read_data(address, 2)
                .map(|v| self.registers[instr.rd] = v),
            ThumbLoadStoreRegisterOffsetOp::Ldrb => self
                .read_data(address, 1)
                .map(|v| self.registers[instr.rd] = v),
            ThumbLoadStoreRegisterOffsetOp::Ldrsb => self
                .read_data(address, 1)
                .map(|v| self.registers[instr.rd] = ((v as u8 as i8) as i32) as u32),
            ThumbLoadStoreRegisterOffsetOp::Ldrsh => self
                .read_data(address, 2)
                .map(|v| self.registers[instr.rd] = ((v as u16 as i16) as i32) as u32),
        };
        if let Err(error) = result {
            self.handle_memory_error(error, address);
        }
    }

    fn execute_thumb_address(&mut self, instr: &ThumbAddressInstruction, instruction_address: u32) {
        let base = if instr.uses_sp {
            self.registers.sp()
        } else {
            (instruction_address.wrapping_add(4)) & !3
        };
        self.registers[instr.rd] = base.wrapping_add(instr.imm8.wrapping_mul(4));
    }

    fn execute_thumb_adjust_stack(&mut self, instr: &ThumbAdjustStackInstruction) {
        let delta = instr.imm7.wrapping_mul(4);
        let sp = self.registers.sp();
        self.registers.set_sp(if instr.subtract {
            sp.wrapping_sub(delta)
        } else {
            sp.wrapping_add(delta)
        });
    }

    fn execute_thumb_push_pop(&mut self, instr: &ThumbPushPopInstruction) {
        let block = ThumbBlockDataTransferInstruction {
            is_load: instr.is_load,
            is_increment: instr.is_load,
            writeback: true,
            rn: 13,
            register_list: instr.register_list,
        };
        self.execute_thumb_block_data_transfer(&block);
    }

    fn execute_thumb_block_data_transfer(&mut self, instr: &ThumbBlockDataTransferInstruction) {
        let base_value = self.registers[instr.rn];
        let count = instr.register_list.count_ones();
        if count == 0 {
            return;
        }
        let transfer_size = count * 4;
        let mut address = if instr.is_increment {
            base_value
        } else {
            base_value.wrapping_sub(transfer_size)
        };

        for index in 0..16usize {
            if (instr.register_list >> index) & 1 != 1 {
                continue;
            }
            let physical_address = match self.translated_address(
                address,
                if instr.is_load {
                    Access::Read
                } else {
                    Access::Write
                },
            ) {
                Ok(value) => value,
                Err(error) => {
                    self.handle_memory_error(error, address);
                    return;
                }
            };
            if instr.is_load {
                let value = match self.read_physical32(physical_address) {
                    Ok(value) => value,
                    Err(error) => {
                        self.handle_memory_error(error, address);
                        return;
                    }
                };
                if index == 15 {
                    self.cpsr.set_thumb_state((value & 1) != 0);
                    self.registers.set_pc(value & !1);
                } else {
                    self.registers[index] = value;
                }
            } else if let Err(error) =
                self.write_physical32(self.registers[index], physical_address)
            {
                self.handle_memory_error(error, address);
                return;
            }
            address = address.wrapping_add(4);
        }

        if instr.writeback {
            self.registers[instr.rn] = if instr.is_increment {
                base_value.wrapping_add(transfer_size)
            } else {
                base_value.wrapping_sub(transfer_size)
            };
        }
    }

    fn execute_thumb_table_branch(
        &mut self,
        instr: &ThumbTableBranchInstruction,
        instruction_address: u32,
    ) {
        let base = if instr.rn == 15 {
            instruction_address.wrapping_add(4)
        } else {
            self.registers[instr.rn]
        };
        let index_address = if instr.is_halfword {
            base.wrapping_add(self.registers[instr.rm].wrapping_mul(2))
        } else {
            base.wrapping_add(self.registers[instr.rm])
        };
        let table_value = match self.read_data(index_address, if instr.is_halfword { 2 } else { 1 }) {
            Ok(value) => value,
            Err(error) => {
                self.handle_memory_error(error, index_address);
                return;
            }
        };
        self.registers
            .set_pc((instruction_address.wrapping_add(4)).wrapping_add(table_value.wrapping_mul(2)));
    }

    fn execute_thumb_load_store_dual(&mut self, instr: &ThumbLoadStoreDualInstruction) {
        let base = self.registers[instr.rn];
        let offset_address = if instr.add_offset {
            base.wrapping_add(instr.offset)
        } else {
            base.wrapping_sub(instr.offset)
        };
        let transfer_address = if instr.pre_indexed {
            offset_address
        } else {
            base
        };
        let access = if instr.is_load {
            Access::Read
        } else {
            Access::Write
        };
        let result: Result<(), brighton_memory::MemoryAccessError> = (|| {
            let physical = self.translated_address(transfer_address, access)?;
            let second_physical =
                self.translated_address(transfer_address.wrapping_add(4), access)?;
            if instr.is_load {
                self.registers[instr.rt] = self.read_physical32(physical)?;
                self.registers[instr.rt2] = self.read_physical32(second_physical)?;
            } else {
                self.write_physical32(self.registers[instr.rt], physical)?;
                self.write_physical32(self.registers[instr.rt2], second_physical)?;
            }
            Ok(())
        })();
        if let Err(error) = result {
            self.handle_memory_error(error, transfer_address);
            return;
        }
        if instr.pre_indexed {
            if instr.writeback {
                self.registers[instr.rn] = offset_address;
            }
        } else {
            self.registers[instr.rn] = offset_address;
        }
    }

    fn execute_thumb_umull(&mut self, instr: &ThumbUmullInstruction) {
        let product =
            (self.registers[instr.rn] as u64).wrapping_mul(self.registers[instr.rm] as u64);
        self.registers[instr.rd_lo] = product as u32;
        self.registers[instr.rd_hi] = (product >> 32) as u32;
    }

    fn execute_thumb_smull(&mut self, instr: &ThumbSmullInstruction) {
        let product = ((self.registers[instr.rn] as i32) as i64)
            .wrapping_mul((self.registers[instr.rm] as i32) as i64);
        let bits = product as u64;
        self.registers[instr.rd_lo] = bits as u32;
        self.registers[instr.rd_hi] = (bits >> 32) as u32;
    }

    fn execute_thumb_mla(&mut self, instr: &ThumbMlaInstruction) {
        self.registers[instr.rd] = self.registers[instr.rn]
            .wrapping_mul(self.registers[instr.rm])
            .wrapping_add(self.registers[instr.ra]);
    }

    fn execute_thumb_mls(&mut self, instr: &ThumbMlsInstruction) {
        self.registers[instr.rd] = self.registers[instr.ra]
            .wrapping_sub(self.registers[instr.rn].wrapping_mul(self.registers[instr.rm]));
    }

    fn execute_thumb_reverse_bytes(&mut self, instr: &ThumbReverseBytesInstruction) {
        let value = self.registers[instr.rm];
        let b0 = value & 0xFF;
        let b1 = (value >> 8) & 0xFF;
        let b2 = (value >> 16) & 0xFF;
        let b3 = (value >> 24) & 0xFF;
        self.registers[instr.rd] = match instr.kind {
            ThumbReverseBytesKind::Word => (b0 << 24) | (b1 << 16) | (b2 << 8) | b3,
            ThumbReverseBytesKind::HalfwordWise => (b2 << 24) | (b3 << 16) | (b0 << 8) | b1,
            ThumbReverseBytesKind::SignedHalfword => {
                let half = ((b0 << 8) | b1) as u16;
                ((half as i16) as i32) as u32
            }
        };
    }

    fn execute_thumb_mul(&mut self, instr: &ThumbMulInstruction) {
        self.registers[instr.rd] =
            self.registers[instr.rn].wrapping_mul(self.registers[instr.rm]);
    }

    fn execute_thumb_smmul(&mut self, instr: &ThumbSmmulInstruction) {
        let product = ((self.registers[instr.rn] as i32) as i64)
            .wrapping_mul((self.registers[instr.rm] as i32) as i64);
        self.registers[instr.rd] = (product >> 32) as u32;
    }

    fn execute_thumb_pack_halfword(&mut self, instr: &ThumbPackHalfwordInstruction) {
        let rn = self.registers[instr.rn];
        let rm = self.registers[instr.rm];
        if instr.use_top_bottom {
            let amount = if instr.shift_amount == 0 {
                32
            } else {
                instr.shift_amount as i32
            };
            let shifted = (rm as i32) >> amount.min(31);
            let sign_extended = if amount >= 32 {
                if (rm >> 31) & 1 != 0 {
                    u32::MAX
                } else {
                    0
                }
            } else {
                shifted as u32
            };
            self.registers[instr.rd] = (rn & 0xFFFF_0000) | (sign_extended & 0x0000_FFFF);
        } else {
            let shifted = rm << (instr.shift_amount as u32);
            self.registers[instr.rd] = (shifted & 0xFFFF_0000) | (rn & 0x0000_FFFF);
        }
    }

    fn execute_thumb_conditional_branch(
        &mut self,
        instr: &ThumbConditionalBranchInstruction,
        instruction_address: u32,
    ) {
        self.registers.set_pc(
            (instruction_address.wrapping_add(4) as i32)
                .wrapping_add(instr.signed_offset) as u32,
        );
    }

    fn execute_thumb_branch(&mut self, instr: &ThumbBranchInstruction, instruction_address: u32) {
        self.registers.set_pc(
            (instruction_address.wrapping_add(4) as i32)
                .wrapping_add(instr.signed_offset) as u32,
        );
    }

    fn execute_thumb_compare_branch(
        &mut self,
        instr: &ThumbCompareBranchInstruction,
        instruction_address: u32,
    ) {
        let take_branch = if instr.branch_if_non_zero {
            self.registers[instr.rn] != 0
        } else {
            self.registers[instr.rn] == 0
        };
        if !take_branch {
            return;
        }
        self.registers
            .set_pc(instruction_address.wrapping_add(4).wrapping_add(instr.offset));
    }

    fn execute_thumb_branch_link(
        &mut self,
        instr: &ThumbBranchLinkInstruction,
        instruction_address: u32,
    ) {
        let base = if instr.switches_to_arm {
            (instruction_address.wrapping_add(4)) & !3
        } else {
            instruction_address.wrapping_add(4)
        };
        let target = (base as i32).wrapping_add(instr.signed_offset) as u32;
        self.registers.set_lr(self.registers.pc() | 1);
        if instr.switches_to_arm {
            self.cpsr.set_thumb_state(false);
            self.registers.set_pc(target & !3);
        } else {
            self.registers.set_pc(target);
        }
    }

    fn execute_thumb_branch_wide(
        &mut self,
        instr: &ThumbBranchWideInstruction,
        instruction_address: u32,
    ) {
        self.registers.set_pc(
            (instruction_address.wrapping_add(4) as i32)
                .wrapping_add(instr.signed_offset) as u32,
        );
    }

    fn execute_thumb_mov_wide(&mut self, instr: &ThumbMovWideInstruction) {
        if instr.is_top {
            self.registers[instr.rd] = (self.registers[instr.rd] & 0x0000_FFFF)
                | ((instr.imm16 as u32) << 16);
        } else {
            self.registers[instr.rd] = instr.imm16 as u32;
        }
    }

    fn execute_thumb_bit_field_extract(&mut self, instr: &ThumbBitFieldExtractInstruction) {
        let extracted = self.registers[instr.rn] >> (instr.lsb as u32);
        if instr.signed {
            let shift = (32 - instr.width) as u32;
            self.registers[instr.rd] =
                ((extracted.wrapping_shl(shift) as i32) >> shift) as u32;
        } else {
            let mask: u32 = if instr.width >= 32 {
                0xFFFF_FFFF
            } else {
                (1u32 << instr.width) - 1
            };
            self.registers[instr.rd] = extracted & mask;
        }
    }

    fn execute_thumb_add_wide(&mut self, instr: &ThumbAddWideInstruction) {
        let imm = instr.imm12 as u32;
        self.registers[instr.rd] = if instr.subtract {
            self.registers[instr.rn].wrapping_sub(imm)
        } else {
            self.registers[instr.rn].wrapping_add(imm)
        };
    }

    fn execute_thumb_adr(&mut self, instr: &ThumbAdrInstruction, instruction_address: u32) {
        let base = (instruction_address.wrapping_add(4)) & !3;
        self.registers[instr.rd] = if instr.subtract {
            base.wrapping_sub(instr.imm12 as u32)
        } else {
            base.wrapping_add(instr.imm12 as u32)
        };
    }

    fn execute_thumb_bit_field_insert(&mut self, instr: &ThumbBitFieldInsertInstruction) {
        let source_value = instr
            .source_register
            .map(|r| self.registers[r])
            .unwrap_or(0);
        let mask: u32 = if instr.width >= 32 {
            0xFFFF_FFFF
        } else {
            (1u32 << instr.width) - 1
        };
        let shifted_mask = mask << (instr.lsb as u32);
        self.registers[instr.rd] = (self.registers[instr.rd] & !shifted_mask)
            | ((source_value & mask) << (instr.lsb as u32));
    }

    fn execute_thumb_data_processing_immediate(
        &mut self,
        instr: &ThumbDataProcessingImmediateInstruction,
    ) {
        let rn = self.registers[instr.rn];
        let result: u32;
        let mut arithmetic_result: Option<AddResult> = None;

        let is_comparison = instr.set_flags
            && instr.rd == 15
            && matches!(
                instr.op,
                ThumbModifiedImmediateOp::And
                    | ThumbModifiedImmediateOp::Eor
                    | ThumbModifiedImmediateOp::Add
                    | ThumbModifiedImmediateOp::Sub
            );
        let is_move = instr.op == ThumbModifiedImmediateOp::Orr && instr.rn == 15;
        let is_mvn = instr.op == ThumbModifiedImmediateOp::Orn && instr.rn == 15;

        match instr.op {
            ThumbModifiedImmediateOp::And => result = rn & instr.imm32,
            ThumbModifiedImmediateOp::Bic => result = rn & !instr.imm32,
            ThumbModifiedImmediateOp::Orr => {
                result = if is_move { instr.imm32 } else { rn | instr.imm32 }
            }
            ThumbModifiedImmediateOp::Orn => {
                result = if is_mvn {
                    !instr.imm32
                } else {
                    rn | !instr.imm32
                }
            }
            ThumbModifiedImmediateOp::Eor => result = rn ^ instr.imm32,
            ThumbModifiedImmediateOp::Add => {
                let r = alu::add(rn, instr.imm32);
                arithmetic_result = Some(r);
                result = r.value;
            }
            ThumbModifiedImmediateOp::Adc => {
                let r = alu::add_with_carry(rn, instr.imm32, self.cpsr.carry());
                arithmetic_result = Some(r);
                result = r.value;
            }
            ThumbModifiedImmediateOp::Sbc => {
                let r = alu::subtract_with_carry(rn, instr.imm32, self.cpsr.carry());
                arithmetic_result = Some(r);
                result = r.value;
            }
            ThumbModifiedImmediateOp::Rsb => {
                let r = alu::subtract(instr.imm32, rn);
                arithmetic_result = Some(r);
                result = r.value;
            }
            ThumbModifiedImmediateOp::Sub => {
                let r = alu::subtract(rn, instr.imm32);
                arithmetic_result = Some(r);
                result = r.value;
            }
        }
        if !is_comparison {
            if instr.rd == 15 {
                self.write_thumb_result(result, instr.rd);
            } else {
                self.registers[instr.rd] = result;
            }
        }

        if !instr.set_flags {
            return;
        }
        if let Some(arithmetic) = arithmetic_result {
            self.set_nzcv(arithmetic);
        } else {
            self.set_nz(result);
            if let Some(carry) = instr.immediate_carry_out {
                self.cpsr.set_carry(carry);
            }
        }
    }

    fn execute_thumb_data_processing_shifted_register(
        &mut self,
        instr: &ThumbDataProcessingShiftedRegisterInstruction,
    ) {
        let rn = self.registers[instr.rn];
        let shifted = ShifterOperand::apply_shift(
            instr.shift_type,
            self.registers[instr.rm],
            instr.shift_amount,
            self.cpsr.carry(),
        );
        let operand2 = shifted.value;
        let result: u32;
        let mut arithmetic_result: Option<AddResult> = None;

        let is_comparison = instr.set_flags
            && instr.rd == 15
            && matches!(
                instr.op,
                ThumbModifiedImmediateOp::And
                    | ThumbModifiedImmediateOp::Eor
                    | ThumbModifiedImmediateOp::Add
                    | ThumbModifiedImmediateOp::Sub
            );
        let is_move = instr.op == ThumbModifiedImmediateOp::Orr && instr.rn == 15;
        let is_mvn = instr.op == ThumbModifiedImmediateOp::Orn && instr.rn == 15;

        match instr.op {
            ThumbModifiedImmediateOp::And => result = rn & operand2,
            ThumbModifiedImmediateOp::Bic => result = rn & !operand2,
            ThumbModifiedImmediateOp::Orr => {
                result = if is_move { operand2 } else { rn | operand2 }
            }
            ThumbModifiedImmediateOp::Orn => {
                result = if is_mvn { !operand2 } else { rn | !operand2 }
            }
            ThumbModifiedImmediateOp::Eor => result = rn ^ operand2,
            ThumbModifiedImmediateOp::Add => {
                let r = alu::add(rn, operand2);
                arithmetic_result = Some(r);
                result = r.value;
            }
            ThumbModifiedImmediateOp::Adc => {
                let r = alu::add_with_carry(rn, operand2, self.cpsr.carry());
                arithmetic_result = Some(r);
                result = r.value;
            }
            ThumbModifiedImmediateOp::Sbc => {
                let r = alu::subtract_with_carry(rn, operand2, self.cpsr.carry());
                arithmetic_result = Some(r);
                result = r.value;
            }
            ThumbModifiedImmediateOp::Rsb => {
                let r = alu::subtract(operand2, rn);
                arithmetic_result = Some(r);
                result = r.value;
            }
            ThumbModifiedImmediateOp::Sub => {
                let r = alu::subtract(rn, operand2);
                arithmetic_result = Some(r);
                result = r.value;
            }
        }
        if !is_comparison {
            self.write_thumb_result(result, instr.rd);
        }

        if !instr.set_flags {
            return;
        }
        if let Some(arithmetic) = arithmetic_result {
            self.set_nzcv(arithmetic);
        } else {
            self.cpsr.set_negative((result >> 31) & 1 != 0);
            self.cpsr.set_zero(result == 0);
            self.cpsr.set_carry(shifted.carry_out);
        }
    }

    fn execute_thumb_load_store_wide(
        &mut self,
        instr: &ThumbLoadStoreWideInstruction,
        instruction_address: u32,
    ) {
        let base = if instr.rn == 15 {
            (instruction_address.wrapping_add(4)) & !3
        } else {
            self.registers[instr.rn]
        };
        let offset_address = if instr.add_offset {
            base.wrapping_add(instr.offset)
        } else {
            base.wrapping_sub(instr.offset)
        };
        let transfer_address = if instr.pre_indexed {
            offset_address
        } else {
            base
        };

        if instr.is_load {
            let value_result = if instr.is_byte {
                self.read_data(transfer_address, 1)
            } else if instr.is_halfword {
                self.read_data(transfer_address, 2)
            } else {
                self.read_data(transfer_address, 4)
            };
            match value_result {
                Ok(mut value) => {
                    if instr.is_signed {
                        value = if instr.is_halfword {
                            ((value as u16 as i16) as i32) as u32
                        } else {
                            ((value as u8 as i8) as i32) as u32
                        };
                    }
                    if instr.rt == 15 {
                        self.cpsr.set_thumb_state((value & 1) != 0);
                        self.registers.set_pc(value & !1);
                    } else {
                        self.registers[instr.rt] = value;
                    }
                }
                Err(error) => {
                    self.handle_memory_error(error, transfer_address);
                    return;
                }
            }
        } else {
            let width = if instr.is_byte {
                1
            } else if instr.is_halfword {
                2
            } else {
                4
            };
            if let Err(error) = self.write_data(self.registers[instr.rt], transfer_address, width)
            {
                self.handle_memory_error(error, transfer_address);
                return;
            }
        }

        if instr.pre_indexed {
            if instr.writeback {
                self.registers[instr.rn] = offset_address;
            }
        } else {
            self.registers[instr.rn] = offset_address;
        }
    }

    fn execute_thumb_load_store_register(&mut self, instr: &ThumbLoadStoreRegisterInstruction) {
        let offset = ShifterOperand::apply_shift(
            ShiftType::Lsl,
            self.registers[instr.rm],
            instr.shift_amount as u8,
            self.cpsr.carry(),
        )
        .value;
        let address = self.registers[instr.rn].wrapping_add(offset);

        if instr.is_load {
            let value_result = if instr.is_byte {
                self.read_data(address, 1)
            } else if instr.is_halfword {
                self.read_data(address, 2)
            } else {
                self.read_data(address, 4)
            };
            match value_result {
                Ok(mut value) => {
                    if instr.is_signed {
                        value = if instr.is_halfword {
                            ((value as u16 as i16) as i32) as u32
                        } else {
                            ((value as u8 as i8) as i32) as u32
                        };
                    }
                    if instr.rt == 15 && !instr.is_byte && !instr.is_halfword {
                        self.cpsr.set_thumb_state((value & 1) != 0);
                        self.registers.set_pc(value & !1);
                    } else {
                        self.registers[instr.rt] = value;
                    }
                }
                Err(error) => {
                    self.handle_memory_error(error, address);
                    return;
                }
            }
        } else {
            let width = if instr.is_byte {
                1
            } else if instr.is_halfword {
                2
            } else {
                4
            };
            if let Err(error) = self.write_data(self.registers[instr.rt], address, width) {
                self.handle_memory_error(error, address);
            }
        }
    }
}
