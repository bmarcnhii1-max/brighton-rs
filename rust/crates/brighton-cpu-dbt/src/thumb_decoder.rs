//! `ThumbDecoder`, ported from `engine/cpu/armv7/ThumbDecoder.swift`.

use crate::arm_decoder::ARMDecoder;
use crate::arm_instruction::*;
use crate::bits::{BitField16, BitField32};
use crate::media::MediaDecoder;
use crate::shifter::{ARMCondition, ShiftType, ShifterOperand};
use crate::thumb_instruction::*;

pub struct ThumbDecoder;

impl ThumbDecoder {
    pub fn is_thirty_two_bit_first_halfword(first_halfword: u16) -> bool {
        let top5 = first_halfword >> 11;
        top5 == 0b11101 || top5 == 0b11110 || top5 == 0b11111
    }

    pub fn decode(hw0: u16, hw1: u16) -> ThumbInstruction {
        if Self::is_thirty_two_bit_first_halfword(hw0) {
            let decoded = Self::decode32(hw0, hw1);
            if matches!(decoded, ThumbInstruction::Unsupported { .. }) {
                if let Some(media) = MediaDecoder::decode_thumb(hw0, hw1) {
                    return ThumbInstruction::ArmEquivalent(media);
                }
            }
            return decoded;
        }
        Self::decode16(hw0)
    }

    fn decode16(hw0: u16) -> ThumbInstruction {
        let top5 = hw0.bit_field16(15, 11);

        // Format 1: LSL/LSR/ASR Rd, Rm, #imm5
        if hw0.bit_field16(15, 13) == 0b000 && hw0.bit_field16(12, 11) != 0b11 {
            let shift_type = match hw0.bit_field16(12, 11) {
                0b00 => ShiftType::Lsl,
                0b01 => ShiftType::Lsr,
                _ => ShiftType::Asr,
            };
            return ThumbInstruction::ShiftImmediate(ThumbShiftImmediateInstruction {
                shift_type,
                rd: hw0.bit_field16(2, 0) as usize,
                rm: hw0.bit_field16(5, 3) as usize,
                imm5: hw0.bit_field16(10, 6) as u8,
            });
        }

        // Format 2: ADD/SUB Rd, Rn, Rm or #imm3
        if hw0.bit_field16(15, 11) == 0b00011 {
            let rd = hw0.bit_field16(2, 0) as usize;
            let rn = hw0.bit_field16(5, 3) as usize;
            let operand2 = if hw0.bit16(10) {
                ThumbAddSubOperand2::Immediate(u32::from(hw0.bit_field16(8, 6)))
            } else {
                ThumbAddSubOperand2::Register(hw0.bit_field16(8, 6) as usize)
            };
            return ThumbInstruction::AddSub(ThumbAddSubInstruction {
                is_sub: hw0.bit16(9),
                rd,
                rn,
                operand2,
            });
        }

        // Format 3: MOV/CMP/ADD/SUB Rd, #imm8
        if hw0.bit_field16(15, 13) == 0b001 {
            let op = match ThumbImmediateOp::from_raw(hw0.bit_field16(12, 11) as u8) {
                Some(op) => op,
                None => return ThumbInstruction::Undefined { raw_halfword: hw0, second_halfword: None },
            };
            return ThumbInstruction::Immediate(ThumbImmediateInstruction {
                op,
                rdn: hw0.bit_field16(10, 8) as usize,
                imm8: u32::from(hw0.bit_field16(7, 0)),
            });
        }

        // Format 4: two-register ALU ops
        if hw0.bit_field16(15, 10) == 0b010000 {
            let op = ThumbDataProcessingOp::from_raw(hw0.bit_field16(9, 6) as u8).unwrap();
            return ThumbInstruction::Alu(ThumbAluInstruction {
                op,
                rdn: hw0.bit_field16(2, 0) as usize,
                rm: hw0.bit_field16(5, 3) as usize,
            });
        }

        // Format 5: hi-register ADD/CMP/MOV and BX/BLX
        if hw0.bit_field16(15, 10) == 0b010001 {
            let op_bits = hw0.bit_field16(9, 8);
            let h1 = hw0.bit16(7);
            let rm = hw0.bit_field16(6, 3) as usize;
            if op_bits == 0b11 {
                return ThumbInstruction::BranchExchange(ThumbBranchExchangeInstruction {
                    rm,
                    link: h1,
                });
            }
            let op = match ThumbHiRegisterOp::from_raw(op_bits as u8) {
                Some(op) => op,
                None => return ThumbInstruction::Undefined { raw_halfword: hw0, second_halfword: None },
            };
            let rdn = (if h1 { 8 } else { 0 }) + hw0.bit_field16(2, 0) as usize;
            return ThumbInstruction::HiRegister(ThumbHiRegisterInstruction { op, rdn, rm });
        }

        // Format 6: LDR Rd, [PC, #imm8*4]
        if hw0.bit_field16(15, 11) == 0b01001 {
            return ThumbInstruction::LoadPCRelative(ThumbLoadPCRelativeInstruction {
                rt: hw0.bit_field16(10, 8) as usize,
                offset: u32::from(hw0.bit_field16(7, 0)) * 4,
            });
        }

        // Formats 7/8: register-offset load/store
        if hw0.bit_field16(15, 12) == 0b0101 {
            let op = ThumbLoadStoreRegisterOffsetOp::from_raw(hw0.bit_field16(11, 9) as u8).unwrap();
            return ThumbInstruction::LoadStoreRegisterOffset(ThumbLoadStoreRegisterOffsetInstruction {
                op,
                rd: hw0.bit_field16(2, 0) as usize,
                rn: hw0.bit_field16(5, 3) as usize,
                rm: hw0.bit_field16(8, 6) as usize,
            });
        }

        // Format 9: word/byte LDR/STR Rd, [Rn, #imm5]
        if hw0.bit_field16(15, 13) == 0b011 {
            let is_byte = hw0.bit16(12);
            let is_load = hw0.bit16(11);
            let imm5 = u32::from(hw0.bit_field16(10, 6));
            return ThumbInstruction::LoadStoreImmediate(ThumbLoadStoreImmediateInstruction {
                is_load,
                size: if is_byte { ThumbLoadStoreSize::Byte } else { ThumbLoadStoreSize::Word },
                rn: hw0.bit_field16(5, 3) as usize,
                rt: hw0.bit_field16(2, 0) as usize,
                offset: if is_byte { imm5 } else { imm5 * 4 },
            });
        }

        // Format 10: halfword LDRH/STRH Rd, [Rn, #imm5]
        if hw0.bit_field16(15, 12) == 0b1000 {
            return ThumbInstruction::LoadStoreImmediate(ThumbLoadStoreImmediateInstruction {
                is_load: hw0.bit16(11),
                size: ThumbLoadStoreSize::Halfword,
                rn: hw0.bit_field16(5, 3) as usize,
                rt: hw0.bit_field16(2, 0) as usize,
                offset: u32::from(hw0.bit_field16(10, 6)) * 2,
            });
        }

        // Format 11: SP-relative LDR/STR Rd, [SP, #imm8*4]
        if hw0.bit_field16(15, 12) == 0b1001 {
            return ThumbInstruction::LoadStoreImmediate(ThumbLoadStoreImmediateInstruction {
                is_load: hw0.bit16(11),
                size: ThumbLoadStoreSize::Word,
                rn: 13,
                rt: hw0.bit_field16(10, 8) as usize,
                offset: u32::from(hw0.bit_field16(7, 0)) * 4,
            });
        }

        // Format 12: ADD Rd, PC/SP, #imm8*4
        if hw0.bit_field16(15, 12) == 0b1010 {
            return ThumbInstruction::Address(ThumbAddressInstruction {
                uses_sp: hw0.bit16(11),
                rd: hw0.bit_field16(10, 8) as usize,
                imm8: u32::from(hw0.bit_field16(7, 0)),
            });
        }

        // Format 15: LDMIA/STMIA
        if hw0.bit_field16(15, 11) == 0b11001 {
            let rn = hw0.bit_field16(10, 8) as usize;
            let register_list = hw0.bit_field16(7, 0);
            return ThumbInstruction::BlockDataTransfer(ThumbBlockDataTransferInstruction {
                is_load: true,
                is_increment: true,
                writeback: !register_list.bit16(rn as u32),
                rn,
                register_list,
            });
        }
        if hw0.bit_field16(15, 11) == 0b11000 {
            let register_list = hw0.bit_field16(7, 0);
            if register_list == 0 {
                return ThumbInstruction::Unsupported { raw_halfword: hw0, second_halfword: None };
            }
            return ThumbInstruction::BlockDataTransfer(ThumbBlockDataTransferInstruction {
                is_load: false,
                is_increment: true,
                writeback: true,
                rn: hw0.bit_field16(10, 8) as usize,
                register_list,
            });
        }

        // the 1011-prefixed miscellaneous space
        if top5 == 0b10110 || top5 == 0b10111 {
            let selector = hw0.bit_field16(11, 8);
            match selector {
                0b0000 => {
                    return ThumbInstruction::AdjustStack(ThumbAdjustStackInstruction {
                        subtract: hw0.bit16(7),
                        imm7: u32::from(hw0.bit_field16(6, 0)),
                    });
                }
                0b0001 | 0b0011 | 0b1001 | 0b1011 => {
                    let branch_if_non_zero = hw0.bit16(11);
                    let i = if hw0.bit16(9) { 1u32 } else { 0 };
                    let imm5 = u32::from(hw0.bit_field16(7, 3));
                    return ThumbInstruction::CompareBranch(ThumbCompareBranchInstruction {
                        branch_if_non_zero,
                        rn: hw0.bit_field16(2, 0) as usize,
                        offset: (i << 6) | (imm5 << 1),
                    });
                }
                0b0010 => {
                    let kind = match ThumbExtendKind::from_raw(hw0.bit_field16(7, 6) as u8) {
                        Some(kind) => kind,
                        None => {
                            return ThumbInstruction::Unsupported { raw_halfword: hw0, second_halfword: None };
                        }
                    };
                    return ThumbInstruction::Extend(ThumbExtendInstruction {
                        kind,
                        rm: hw0.bit_field16(5, 3) as usize,
                        rd: hw0.bit_field16(2, 0) as usize,
                    });
                }
                0b0100 | 0b0101 => {
                    let include_lr = hw0.bit16(8);
                    let mut list = hw0.bit_field16(7, 0);
                    if include_lr {
                        list |= 1 << 14;
                    }
                    return ThumbInstruction::PushPop(ThumbPushPopInstruction {
                        is_load: false,
                        register_list: list,
                    });
                }
                0b1100 | 0b1101 => {
                    let include_pc = hw0.bit16(8);
                    let mut list = hw0.bit_field16(7, 0);
                    if include_pc {
                        list |= 1 << 15;
                    }
                    return ThumbInstruction::PushPop(ThumbPushPopInstruction {
                        is_load: true,
                        register_list: list,
                    });
                }
                0b1111 => {
                    let mask = hw0.bit_field16(3, 0);
                    if mask == 0 {
                        let hint = match ProcessorHint::from_raw(hw0.bit_field16(7, 4)) {
                            Some(hint) => hint,
                            None => {
                                return ThumbInstruction::Unsupported { raw_halfword: hw0, second_halfword: None };
                            }
                        };
                        return ThumbInstruction::Hint(hint);
                    }
                    return ThumbInstruction::It(ThumbItInstruction {
                        first_condition: hw0.bit_field16(7, 4) as u8,
                        mask: mask as u8,
                    });
                }
                0b0110 => {
                    if !(hw0.bit_field16(7, 5) == 0b011 && !hw0.bit16(3)) {
                        return ThumbInstruction::Unsupported { raw_halfword: hw0, second_halfword: None };
                    }
                    return ThumbInstruction::ArmEquivalent(ARMInstruction::ChangeProcessorState(
                        ChangeProcessorStateInstruction {
                            enable: !hw0.bit16(4),
                            affects_abort: hw0.bit16(2),
                            affects_irq: hw0.bit16(1),
                            affects_fiq: hw0.bit16(0),
                            changes_mode: false,
                            mode: 0,
                        },
                    ));
                }
                0b1010 => {
                    let kind = match ThumbReverseBytesKind::from_raw(hw0.bit_field16(7, 6) as u8) {
                        Some(kind) => kind,
                        None => {
                            return ThumbInstruction::Unsupported { raw_halfword: hw0, second_halfword: None };
                        }
                    };
                    return ThumbInstruction::ReverseBytes(ThumbReverseBytesInstruction {
                        kind,
                        rd: hw0.bit_field16(2, 0) as usize,
                        rm: hw0.bit_field16(5, 3) as usize,
                    });
                }
                _ => return ThumbInstruction::Unsupported { raw_halfword: hw0, second_halfword: None },
            }
        }

        // Format 16: conditional branch / SVC
        if hw0.bit_field16(15, 12) == 0b1101 {
            let cond_bits = hw0.bit_field16(11, 8);
            if cond_bits == 0b1111 {
                return ThumbInstruction::ArmEquivalent(ARMInstruction::SupervisorCall(
                    SupervisorCallInstruction {
                        condition: ARMCondition::Always,
                        immediate: u32::from(hw0 & 0xFF),
                    },
                ));
            }
            if cond_bits == 0b1110 {
                return ThumbInstruction::Unsupported { raw_halfword: hw0, second_halfword: None };
            }
            let imm8 = hw0.bit_field16(7, 0);
            let sign_extended = if imm8 & 0x80 != 0 {
                ((u32::from(imm8)) | 0xFFFF_FF00) as i32
            } else {
                i32::from(imm8)
            };
            return ThumbInstruction::ConditionalBranch(ThumbConditionalBranchInstruction {
                condition: ARMCondition::from_raw_bits(u32::from(cond_bits)),
                signed_offset: sign_extended << 1,
            });
        }

        // Format 18: unconditional branch
        if top5 == 0b11100 {
            let imm11 = hw0.bit_field16(10, 0);
            let sign_extended = if imm11 & 0x400 != 0 {
                ((u32::from(imm11)) | 0xFFFF_F800) as i32
            } else {
                i32::from(imm11)
            };
            return ThumbInstruction::Branch(ThumbBranchInstruction {
                signed_offset: sign_extended << 1,
            });
        }

        ThumbInstruction::Unsupported { raw_halfword: hw0, second_halfword: None }
    }

    fn decode32(hw0: u16, hw1: u16) -> ThumbInstruction {
        match hw0.bit_field16(15, 11) {
            0b11101 => match hw0.bit_field16(10, 9) {
                0b00 => Self::decode32_load_store_multiple(hw0, hw1),
                0b01 => Self::decode32_data_processing_shifted_register(hw0, hw1),
                0b10 => {
                    if hw1.bit_field16(11, 9) == 0b101 {
                        let arm_form = (u32::from(hw0) << 16) | u32::from(hw1);
                        Self::decode32_advanced_simd(arm_form, hw0, hw1)
                    } else {
                        ThumbInstruction::Unsupported { raw_halfword: hw0, second_halfword: Some(hw1) }
                    }
                }
                0b11 => {
                    if hw0.bit_field16(11, 8) == 0b1110 && hw1.bit16(4) {
                        return Self::decode32_coprocessor(hw0, hw1);
                    }
                    let arm_form = (u32::from(hw0) << 16) | u32::from(hw1);
                    if hw0.bit_field16(11, 8) == 0b1110 && hw1.bit_field16(11, 9) == 0b101 {
                        return Self::decode32_advanced_simd(arm_form, hw0, hw1);
                    }
                    if hw0.bit_field16(11, 8) == 0b1111 {
                        let arm_form = Self::advanced_simd_data_processing_arm_form(hw0, hw1);
                        return Self::decode32_advanced_simd(arm_form, hw0, hw1);
                    }
                    ThumbInstruction::Unsupported { raw_halfword: hw0, second_halfword: Some(hw1) }
                }
                _ => ThumbInstruction::Unsupported { raw_halfword: hw0, second_halfword: Some(hw1) },
            },
            0b11110 => {
                if hw0 == 0xF3EF && hw1 & 0xF0FF == 0x8000 {
                    let rd = hw1.bit_field16(11, 8) as usize;
                    if rd == 13 || rd == 15 {
                        return ThumbInstruction::Undefined { raw_halfword: hw0, second_halfword: Some(hw1) };
                    }
                    return ThumbInstruction::ReadAPSR { rd };
                }
                if hw0 & 0xFFF0 == 0xF380 && hw1 & 0xF3FF == 0x8000 && hw1 & 0x0C00 != 0 {
                    let rn = (hw0 & 0xF) as usize;
                    if rn == 13 || rn == 15 {
                        return ThumbInstruction::Undefined { raw_halfword: hw0, second_halfword: Some(hw1) };
                    }
                    let flags: u32 = if hw1.bit16(11) { 0xF800_0000 } else { 0 };
                    let ge: u32 = if hw1.bit16(10) { 0x000F_0000 } else { 0 };
                    return ThumbInstruction::WriteAPSR { rn, mask: flags | ge };
                }
                Self::decode32_data_processing_or_branch(hw0, hw1)
            }
            0b11111 => {
                if hw0.bit16(10) {
                    if hw0.bit_field16(9, 8) == 0b11 {
                        let arm_form = Self::advanced_simd_data_processing_arm_form(hw0, hw1);
                        return Self::decode32_advanced_simd(arm_form, hw0, hw1);
                    }
                    return ThumbInstruction::Unsupported { raw_halfword: hw0, second_halfword: Some(hw1) };
                }
                match hw0.bit_field16(9, 8) {
                    0b00 => Self::decode32_load_store_single(hw0, hw1),
                    0b01 => {
                        if !hw0.bit16(4) {
                            let arm_form = 0xF400_0000
                                | (u32::from(hw0 & 0xFF) << 16)
                                | u32::from(hw1);
                            return Self::decode32_advanced_simd(arm_form, hw0, hw1);
                        }
                        Self::decode32_load_store_signed_byte(hw0, hw1)
                    }
                    0b10 => Self::decode32_extend_or_shift(hw0, hw1),
                    0b11 => Self::decode32_long_multiply(hw0, hw1),
                    _ => ThumbInstruction::Unsupported { raw_halfword: hw0, second_halfword: Some(hw1) },
                }
            }
            _ => ThumbInstruction::Unsupported { raw_halfword: hw0, second_halfword: Some(hw1) },
        }
    }

    fn decode32_coprocessor(hw0: u16, hw1: u16) -> ThumbInstruction {
        ThumbInstruction::CoprocessorRegisterTransfer(CoprocessorRegisterTransferInstruction {
            condition: ARMCondition::Always,
            is_load: hw0.bit16(4),
            coprocessor: hw1.bit_field16(11, 8) as usize,
            opc1: hw0.bit_field16(7, 5) as usize,
            rt: hw1.bit_field16(15, 12) as usize,
            crn: hw0.bit_field16(3, 0) as usize,
            crm: hw1.bit_field16(3, 0) as usize,
            opc2: hw1.bit_field16(7, 5) as usize,
        })
    }

    fn decode32_advanced_simd(word: u32, hw0: u16, hw1: u16) -> ThumbInstruction {
        let decoded = ARMDecoder::decode(word);
        match decoded {
            ARMInstruction::Unsupported { .. } => {
                ThumbInstruction::Unsupported { raw_halfword: hw0, second_halfword: Some(hw1) }
            }
            ARMInstruction::Undefined { .. } => {
                ThumbInstruction::Undefined { raw_halfword: hw0, second_halfword: Some(hw1) }
            }
            instruction => ThumbInstruction::AdvancedSIMD(ThumbAdvancedSIMDInstruction {
                arm_form_word: word,
                instruction,
            }),
        }
    }

    fn advanced_simd_data_processing_arm_form(hw0: u16, hw1: u16) -> u32 {
        0xF200_0000
            | (if hw0.bit16(12) { 1 << 24 } else { 0 })
            | (u32::from(hw0 & 0xFF) << 16)
            | u32::from(hw1)
    }

    fn decode32_data_processing_shifted_register(hw0: u16, hw1: u16) -> ThumbInstruction {
        let imm3 = hw1.bit_field16(14, 12);
        let imm2 = hw1.bit_field16(7, 6);
        let shift_amount = ((imm3 << 2) | imm2) as u8;

        if hw0.bit_field16(8, 5) == 0b0110 && !hw1.bit16(4) {
            return ThumbInstruction::PackHalfword(ThumbPackHalfwordInstruction {
                use_top_bottom: hw1.bit16(5),
                rn: hw0.bit_field16(3, 0) as usize,
                rd: hw1.bit_field16(11, 8) as usize,
                rm: hw1.bit_field16(3, 0) as usize,
                shift_amount,
            });
        }

        let op = match ThumbModifiedImmediateOp::from_raw(hw0.bit_field16(8, 5) as u8) {
            Some(op) => op,
            None => return ThumbInstruction::Unsupported { raw_halfword: hw0, second_halfword: Some(hw1) },
        };
        let shift_type = match ShiftType::from_raw(hw1.bit_field16(5, 4) as u8) {
            Some(shift_type) => shift_type,
            None => return ThumbInstruction::Unsupported { raw_halfword: hw0, second_halfword: Some(hw1) },
        };
        ThumbInstruction::DataProcessingShiftedRegister(ThumbDataProcessingShiftedRegisterInstruction {
            op,
            set_flags: hw0.bit16(4),
            rn: hw0.bit_field16(3, 0) as usize,
            rd: hw1.bit_field16(11, 8) as usize,
            rm: hw1.bit_field16(3, 0) as usize,
            shift_type,
            shift_amount,
        })
    }

    fn decode32_load_store_multiple(hw0: u16, hw1: u16) -> ThumbInstruction {
        if hw0.bit16(6) {
            return Self::decode32_table_branch(hw0, hw1);
        }
        if hw0.bit_field16(15, 9) != 0b111_0100 {
            return ThumbInstruction::Unsupported { raw_halfword: hw0, second_halfword: Some(hw1) };
        }
        let is_increment: bool;
        match hw0.bit_field16(8, 7) {
            0b01 => is_increment = true,
            0b10 => is_increment = false,
            _ => {
                let increment = hw0.bit_field16(8, 7) == 0b11;
                let writeback = hw0.bit16(5);
                if !hw0.bit16(4) && hw0.bit_field16(3, 0) == 0b1101 && hw1 & 0xFFE0 == 0xC000 {
                    return ThumbInstruction::ArmEquivalent(ARMInstruction::StoreReturnState(
                        StoreReturnStateInstruction {
                            increment,
                            before: !increment,
                            writeback,
                            mode: u32::from(hw1 & 0x1F),
                        },
                    ));
                }
                if hw0.bit16(4) && hw1 == 0xC000 {
                    return ThumbInstruction::ArmEquivalent(ARMInstruction::ReturnFromException(
                        ReturnFromExceptionInstruction {
                            increment,
                            before: !increment,
                            writeback,
                            rn: hw0.bit_field16(3, 0) as usize,
                        },
                    ));
                }
                return ThumbInstruction::Unsupported { raw_halfword: hw0, second_halfword: Some(hw1) };
            }
        }
        ThumbInstruction::BlockDataTransfer(ThumbBlockDataTransferInstruction {
            is_load: hw0.bit16(4),
            is_increment,
            writeback: hw0.bit16(5),
            rn: hw0.bit_field16(3, 0) as usize,
            register_list: hw1,
        })
    }

    fn decode32_table_branch(hw0: u16, hw1: u16) -> ThumbInstruction {
        if hw0.bit_field16(15, 4) == 0b1110_1000_1101 && hw1.bit_field16(15, 5) == 0b111_1000_0000 {
            return ThumbInstruction::TableBranch(ThumbTableBranchInstruction {
                rn: hw0.bit_field16(3, 0) as usize,
                rm: hw1.bit_field16(3, 0) as usize,
                is_halfword: hw1.bit16(4),
            });
        }
        if let Some(exclusive) = Self::decode32_exclusive(hw0, hw1) {
            return ThumbInstruction::ArmEquivalent(exclusive);
        }
        if !(hw0.bit16(8) || hw0.bit16(5)) {
            return ThumbInstruction::Unsupported { raw_halfword: hw0, second_halfword: Some(hw1) };
        }
        ThumbInstruction::LoadStoreDual(ThumbLoadStoreDualInstruction {
            is_load: hw0.bit16(4),
            rn: hw0.bit_field16(3, 0) as usize,
            rt: hw1.bit_field16(15, 12) as usize,
            rt2: hw1.bit_field16(11, 8) as usize,
            pre_indexed: hw0.bit16(8),
            add_offset: hw0.bit16(7),
            writeback: hw0.bit16(5),
            offset: u32::from(hw1.bit_field16(7, 0)) * 4,
        })
    }

    fn decode32_exclusive(hw0: u16, hw1: u16) -> Option<ARMInstruction> {
        let rn = hw0.bit_field16(3, 0) as usize;
        let rt = hw1.bit_field16(15, 12) as usize;
        let field = hw1.bit_field16(11, 8) as usize;
        match hw0.bit_field16(15, 4) {
            0b1110_1000_0101 => {
                if field != 0b1111 {
                    return None;
                }
                Some(ARMInstruction::LoadExclusive(LoadExclusiveInstruction {
                    condition: ARMCondition::Always,
                    rt,
                    rn,
                    size: 4,
                    offset: u32::from(hw1.bit_field16(7, 0)) * 4,
                }))
            }
            0b1110_1000_0100 => Some(ARMInstruction::StoreExclusive(StoreExclusiveInstruction {
                condition: ARMCondition::Always,
                rd: field,
                rt,
                rn,
                size: 4,
                offset: u32::from(hw1.bit_field16(7, 0)) * 4,
            })),
            0b1110_1000_1101 => {
                if hw1.bit_field16(3, 0) != 0b1111 {
                    return None;
                }
                match hw1.bit_field16(7, 4) {
                    0b0100 if field == 0b1111 => Some(ARMInstruction::LoadExclusive(
                        LoadExclusiveInstruction {
                            condition: ARMCondition::Always,
                            rt,
                            rn,
                            size: 1,
                            offset: 0,
                        },
                    )),
                    0b0101 if field == 0b1111 => Some(ARMInstruction::LoadExclusive(
                        LoadExclusiveInstruction {
                            condition: ARMCondition::Always,
                            rt,
                            rn,
                            size: 2,
                            offset: 0,
                        },
                    )),
                    0b0111 => Some(ARMInstruction::LoadExclusiveDouble(
                        LoadExclusiveDoubleInstruction {
                            condition: ARMCondition::Always,
                            rt,
                            rt2: field,
                            rn,
                        },
                    )),
                    _ => None,
                }
            }
            0b1110_1000_1100 => {
                let rd = hw1.bit_field16(3, 0) as usize;
                match hw1.bit_field16(7, 4) {
                    0b0100 if field == 0b1111 => Some(ARMInstruction::StoreExclusive(
                        StoreExclusiveInstruction {
                            condition: ARMCondition::Always,
                            rd,
                            rt,
                            rn,
                            size: 1,
                            offset: 0,
                        },
                    )),
                    0b0101 if field == 0b1111 => Some(ARMInstruction::StoreExclusive(
                        StoreExclusiveInstruction {
                            condition: ARMCondition::Always,
                            rd,
                            rt,
                            rn,
                            size: 2,
                            offset: 0,
                        },
                    )),
                    0b0111 => Some(ARMInstruction::StoreExclusiveDouble(
                        StoreExclusiveDoubleInstruction {
                            condition: ARMCondition::Always,
                            rd,
                            rt,
                            rt2: field,
                            rn,
                        },
                    )),
                    _ => None,
                }
            }
            _ => None,
        }
    }

    fn decode32_load_store_single(hw0: u16, hw1: u16) -> ThumbInstruction {
        if hw0.bit_field16(15, 8) != 0b1111_1000 {
            return ThumbInstruction::Unsupported { raw_halfword: hw0, second_halfword: Some(hw1) };
        }
        let is_byte: bool;
        let is_halfword: bool;
        match hw0.bit_field16(6, 5) {
            0b10 => {
                is_byte = false;
                is_halfword = false;
            }
            0b00 => {
                is_byte = true;
                is_halfword = false;
            }
            0b01 => {
                is_byte = false;
                is_halfword = true;
            }
            _ => return ThumbInstruction::Unsupported { raw_halfword: hw0, second_halfword: Some(hw1) },
        }
        let is_load = hw0.bit16(4);
        let rn = hw0.bit_field16(3, 0) as usize;
        let rt = hw1.bit_field16(15, 12) as usize;
        if is_load && rt == 15 && (is_byte || is_halfword) {
            return ThumbInstruction::MemoryBarrier;
        }
        if rn == 15 {
            return Self::decode32_load_literal(hw0, hw1, is_load, is_byte, is_halfword, false);
        }
        if hw0.bit16(7) {
            return ThumbInstruction::LoadStoreWide(ThumbLoadStoreWideInstruction {
                is_load,
                is_byte,
                is_halfword,
                is_signed: false,
                rn,
                rt,
                pre_indexed: true,
                add_offset: true,
                writeback: false,
                offset: u32::from(hw1.bit_field16(11, 0)),
            });
        }
        if hw1.bit16(11) {
            return ThumbInstruction::LoadStoreWide(ThumbLoadStoreWideInstruction {
                is_load,
                is_byte,
                is_halfword,
                is_signed: false,
                rn,
                rt,
                pre_indexed: hw1.bit16(10),
                add_offset: hw1.bit16(9),
                writeback: hw1.bit16(8),
                offset: u32::from(hw1.bit_field16(7, 0)),
            });
        }
        if hw1.bit_field16(11, 6) != 0 {
            return ThumbInstruction::Unsupported { raw_halfword: hw0, second_halfword: Some(hw1) };
        }
        ThumbInstruction::LoadStoreRegister(ThumbLoadStoreRegisterInstruction {
            is_load,
            is_byte,
            is_halfword,
            is_signed: false,
            rn,
            rt,
            rm: hw1.bit_field16(3, 0) as usize,
            shift_amount: hw1.bit_field16(5, 4) as usize,
        })
    }

    fn decode32_load_literal(
        hw0: u16,
        hw1: u16,
        is_load: bool,
        is_byte: bool,
        is_halfword: bool,
        is_signed: bool,
    ) -> ThumbInstruction {
        if !is_load {
            return ThumbInstruction::Undefined { raw_halfword: hw0, second_halfword: Some(hw1) };
        }
        ThumbInstruction::LoadStoreWide(ThumbLoadStoreWideInstruction {
            is_load: true,
            is_byte,
            is_halfword,
            is_signed,
            rn: 15,
            rt: hw1.bit_field16(15, 12) as usize,
            pre_indexed: true,
            add_offset: hw0.bit16(7),
            writeback: false,
            offset: u32::from(hw1.bit_field16(11, 0)),
        })
    }

    fn decode32_load_store_signed_byte(hw0: u16, hw1: u16) -> ThumbInstruction {
        if hw0.bit_field16(15, 8) != 0b1111_1001 {
            return ThumbInstruction::Unsupported { raw_halfword: hw0, second_halfword: Some(hw1) };
        }
        let is_halfword = match hw0.bit_field16(6, 5) {
            0b00 => false,
            0b01 => true,
            _ => return ThumbInstruction::Unsupported { raw_halfword: hw0, second_halfword: Some(hw1) },
        };
        let rn = hw0.bit_field16(3, 0) as usize;
        let rt = hw1.bit_field16(15, 12) as usize;
        if rt == 15 {
            return ThumbInstruction::MemoryBarrier;
        }
        if rn == 15 {
            return Self::decode32_load_literal(hw0, hw1, true, !is_halfword, is_halfword, true);
        }
        if hw0.bit16(7) {
            return ThumbInstruction::LoadStoreWide(ThumbLoadStoreWideInstruction {
                is_load: true,
                is_byte: !is_halfword,
                is_halfword,
                is_signed: true,
                rn,
                rt,
                pre_indexed: true,
                add_offset: true,
                writeback: false,
                offset: u32::from(hw1.bit_field16(11, 0)),
            });
        }
        if !hw1.bit16(11) && hw1.bit_field16(11, 6) == 0 {
            return ThumbInstruction::LoadStoreRegister(ThumbLoadStoreRegisterInstruction {
                is_load: true,
                is_byte: !is_halfword,
                is_halfword,
                is_signed: true,
                rn,
                rt,
                rm: hw1.bit_field16(3, 0) as usize,
                shift_amount: hw1.bit_field16(5, 4) as usize,
            });
        }
        if !hw1.bit16(11) {
            return ThumbInstruction::Unsupported { raw_halfword: hw0, second_halfword: Some(hw1) };
        }
        ThumbInstruction::LoadStoreWide(ThumbLoadStoreWideInstruction {
            is_load: true,
            is_byte: !is_halfword,
            is_halfword,
            is_signed: true,
            rn,
            rt,
            pre_indexed: hw1.bit16(10),
            add_offset: hw1.bit16(9),
            writeback: hw1.bit16(8),
            offset: u32::from(hw1.bit_field16(7, 0)),
        })
    }

    fn decode32_extend_or_shift(hw0: u16, hw1: u16) -> ThumbInstruction {
        if hw1.bit_field16(7, 4) == 0 {
            if hw1.bit_field16(15, 12) != 0b1111 {
                return ThumbInstruction::Unsupported { raw_halfword: hw0, second_halfword: Some(hw1) };
            }
            let shift_type = match ShiftType::from_raw(hw0.bit_field16(7, 5) as u8) {
                Some(shift_type) => shift_type,
                None => return ThumbInstruction::Unsupported { raw_halfword: hw0, second_halfword: Some(hw1) },
            };
            return ThumbInstruction::ShiftRegister(ThumbShiftRegisterInstruction {
                shift_type,
                rd: hw1.bit_field16(11, 8) as usize,
                rn: hw0.bit_field16(3, 0) as usize,
                rm: hw1.bit_field16(3, 0) as usize,
                sets_flags: hw0.bit_field16(4, 4) == 1,
            });
        }
        if hw1.bit_field16(15, 12) != 0b1111 {
            return ThumbInstruction::Unsupported { raw_halfword: hw0, second_halfword: Some(hw1) };
        }
        if hw0.bit_field16(7, 4) == 0b1001 && hw1.bit_field16(7, 4) == 0b1010 {
            return ThumbInstruction::Rbit(ThumbRbitInstruction {
                rd: hw1.bit_field16(11, 8) as usize,
                rm: hw1.bit_field16(3, 0) as usize,
            });
        }
        if hw0.bit_field16(7, 4) == 0b1001 && hw1.bit_field16(7, 6) == 0b10 {
            if let Some(kind) = ThumbReverseBytesKind::from_raw(hw1.bit_field16(5, 4) as u8) {
                return ThumbInstruction::ReverseBytes(ThumbReverseBytesInstruction {
                    kind,
                    rd: hw1.bit_field16(11, 8) as usize,
                    rm: hw1.bit_field16(3, 0) as usize,
                });
            }
        }
        let op1 = hw0.bit_field16(7, 4);
        if op1 <= 0b0101 && hw1.bit_field16(7, 6) == 0b10 {
            let kinds = [
                ThumbExtendKind::SignedHalfword,
                ThumbExtendKind::UnsignedHalfword,
                ThumbExtendKind::SignedByte16,
                ThumbExtendKind::UnsignedByte16,
                ThumbExtendKind::SignedByte,
                ThumbExtendKind::UnsignedByte,
            ];
            let rn = hw0.bit_field16(3, 0) as usize;
            return ThumbInstruction::ExtendWide(ThumbExtendWideInstruction {
                kind: kinds[op1 as usize],
                rd: hw1.bit_field16(11, 8) as usize,
                rm: hw1.bit_field16(3, 0) as usize,
                rotate: hw1.bit_field16(5, 4) as usize,
                rn: if rn == 15 { None } else { Some(rn) },
            });
        }
        if hw1.bit_field16(7, 4) != 0b1000 {
            return ThumbInstruction::Unsupported { raw_halfword: hw0, second_halfword: Some(hw1) };
        }
        match op1 {
            0b1011 => ThumbInstruction::Clz(ThumbClzInstruction {
                rd: hw1.bit_field16(11, 8) as usize,
                rm: hw1.bit_field16(3, 0) as usize,
            }),
            _ => ThumbInstruction::Unsupported { raw_halfword: hw0, second_halfword: Some(hw1) },
        }
    }

    fn decode32_long_multiply(hw0: u16, hw1: u16) -> ThumbInstruction {
        if hw0.bit_field16(15, 8) != 0b1111_1011 {
            return ThumbInstruction::Unsupported { raw_halfword: hw0, second_halfword: Some(hw1) };
        }
        match hw0.bit_field16(7, 4) {
            0b1010 if hw1.bit_field16(7, 4) == 0 => ThumbInstruction::Umull(ThumbUmullInstruction {
                rd_lo: hw1.bit_field16(15, 12) as usize,
                rd_hi: hw1.bit_field16(11, 8) as usize,
                rn: hw0.bit_field16(3, 0) as usize,
                rm: hw1.bit_field16(3, 0) as usize,
            }),
            0b1000 if hw1.bit_field16(7, 4) == 0 => ThumbInstruction::Smull(ThumbSmullInstruction {
                rd_lo: hw1.bit_field16(15, 12) as usize,
                rd_hi: hw1.bit_field16(11, 8) as usize,
                rn: hw0.bit_field16(3, 0) as usize,
                rm: hw1.bit_field16(3, 0) as usize,
            }),
            0b0000 if hw1.bit_field16(7, 4) == 0b0001 => ThumbInstruction::Mls(ThumbMlsInstruction {
                rd: hw1.bit_field16(11, 8) as usize,
                rn: hw0.bit_field16(3, 0) as usize,
                rm: hw1.bit_field16(3, 0) as usize,
                ra: hw1.bit_field16(15, 12) as usize,
            }),
            0b0000 if hw1.bit_field16(7, 4) == 0 => {
                if hw1.bit_field16(15, 12) == 0b1111 {
                    ThumbInstruction::Mul(ThumbMulInstruction {
                        rd: hw1.bit_field16(11, 8) as usize,
                        rn: hw0.bit_field16(3, 0) as usize,
                        rm: hw1.bit_field16(3, 0) as usize,
                    })
                } else {
                    ThumbInstruction::Mla(ThumbMlaInstruction {
                        rd: hw1.bit_field16(11, 8) as usize,
                        rn: hw0.bit_field16(3, 0) as usize,
                        rm: hw1.bit_field16(3, 0) as usize,
                        ra: hw1.bit_field16(15, 12) as usize,
                    })
                }
            }
            0b0101 if hw1.bit_field16(7, 4) == 0 => {
                if hw1.bit_field16(15, 12) != 0b1111 {
                    return ThumbInstruction::Unsupported { raw_halfword: hw0, second_halfword: Some(hw1) };
                }
                ThumbInstruction::Smmul(ThumbSmmulInstruction {
                    rd: hw1.bit_field16(11, 8) as usize,
                    rn: hw0.bit_field16(3, 0) as usize,
                    rm: hw1.bit_field16(3, 0) as usize,
                })
            }
            _ => ThumbInstruction::Unsupported { raw_halfword: hw0, second_halfword: Some(hw1) },
        }
    }

    fn decode32_data_processing_or_branch(hw0: u16, hw1: u16) -> ThumbInstruction {
        let is_branch_or_misc = hw1.bit16(15);

        if !is_branch_or_misc {
            if hw0.bit16(9) {
                let op_field = hw0.bit_field16(9, 4);
                if op_field & 0b110111 == 0b100100 {
                    let is_top = hw0.bit16(7);
                    let imm4 = hw0.bit_field16(3, 0);
                    let i = if hw0.bit16(10) { 1u32 } else { 0 };
                    let imm3 = hw1.bit_field16(14, 12);
                    let imm8 = hw1.bit_field16(7, 0);
                    let imm16 = (u32::from(imm4) << 12)
                        | (i << 11)
                        | (u32::from(imm3) << 8)
                        | u32::from(imm8);
                    return ThumbInstruction::MovWide(ThumbMovWideInstruction {
                        is_top,
                        rd: hw1.bit_field16(11, 8) as usize,
                        imm16: imm16 as u16,
                    });
                }
                if op_field == 0b111100 || op_field == 0b110100 {
                    let imm3 = hw1.bit_field16(14, 12);
                    let imm2 = hw1.bit_field16(7, 6);
                    let lsb = ((imm3 << 2) | imm2) as usize;
                    let width_minus1 = hw1.bit_field16(4, 0);
                    return ThumbInstruction::BitFieldExtract(ThumbBitFieldExtractInstruction {
                        signed: op_field == 0b110100,
                        rd: hw1.bit_field16(11, 8) as usize,
                        rn: hw0.bit_field16(3, 0) as usize,
                        lsb,
                        width: width_minus1 as usize + 1,
                    });
                }
                if op_field == 0b100000 || op_field == 0b101010 {
                    let subtract = op_field == 0b101010;
                    let rn = hw0.bit_field16(3, 0);
                    let i = if hw0.bit16(10) { 1u32 } else { 0 };
                    let imm3 = hw1.bit_field16(14, 12);
                    let imm8 = hw1.bit_field16(7, 0);
                    let imm12 = (i << 11) | (u32::from(imm3) << 8) | u32::from(imm8);
                    if rn == 0b1111 {
                        return ThumbInstruction::Adr(ThumbAdrInstruction {
                            rd: hw1.bit_field16(11, 8) as usize,
                            imm12: imm12 as u16,
                            subtract,
                        });
                    }
                    return ThumbInstruction::AddWide(ThumbAddWideInstruction {
                        rd: hw1.bit_field16(11, 8) as usize,
                        rn: rn as usize,
                        imm12: imm12 as u16,
                        subtract,
                    });
                }
                if op_field == 0b110110 {
                    let msb = hw1.bit_field16(4, 0) as usize;
                    let lsb = ((hw1.bit_field16(14, 12) as usize) << 2)
                        | hw1.bit_field16(7, 6) as usize;
                    if msb < lsb {
                        return ThumbInstruction::Unsupported { raw_halfword: hw0, second_halfword: Some(hw1) };
                    }
                    let rn = hw0.bit_field16(3, 0);
                    return ThumbInstruction::BitFieldInsert(ThumbBitFieldInsertInstruction {
                        rd: hw1.bit_field16(11, 8) as usize,
                        source_register: if rn == 0b1111 { None } else { Some(rn as usize) },
                        lsb,
                        width: msb - lsb + 1,
                    });
                }
                return ThumbInstruction::Unsupported { raw_halfword: hw0, second_halfword: Some(hw1) };
            }

            let op = match ThumbModifiedImmediateOp::from_raw(hw0.bit_field16(8, 5) as u8) {
                Some(op) => op,
                None => return ThumbInstruction::Unsupported { raw_halfword: hw0, second_halfword: Some(hw1) },
            };
            let i = if hw0.bit16(10) { 1u32 } else { 0 };
            let imm3 = hw1.bit_field16(14, 12);
            let imm8 = hw1.bit_field16(7, 0);
            let imm32 = Self::expand_modified_immediate(i, u32::from(imm3), u32::from(imm8));
            let is_rotated = (i << 1) | u32::from(imm3 >> 2) != 0;
            return ThumbInstruction::DataProcessingImmediate(
                ThumbDataProcessingImmediateInstruction {
                    op,
                    set_flags: hw0.bit16(4),
                    rn: hw0.bit_field16(3, 0) as usize,
                    rd: hw1.bit_field16(11, 8) as usize,
                    imm32,
                    immediate_carry_out: if is_rotated { Some(imm32.bit(31)) } else { None },
                },
            );
        }

        let branch_kind = hw1.bit_field16(15, 14);
        if branch_kind == 0b11 {
            let switches_to_arm = !hw1.bit16(12);
            let offset = Self::decode_bl_offset(hw0, hw1);
            return ThumbInstruction::BranchLink(ThumbBranchLinkInstruction {
                switches_to_arm,
                signed_offset: offset,
            });
        }
        if branch_kind == 0b10 && hw1.bit16(12) {
            let offset = Self::decode_bl_offset(hw0, hw1);
            return ThumbInstruction::BranchWide(ThumbBranchWideInstruction {
                condition: ARMCondition::Always,
                signed_offset: offset,
            });
        }
        if branch_kind == 0b10 && !hw1.bit16(12) {
            let cond_bits = hw0.bit_field16(9, 6);
            if cond_bits == 0b1110 || cond_bits == 0b1111 {
                if hw0 == 0xF3BF
                    && hw1.bit_field16(15, 8) == 0x8F
                    && (0b0100..=0b0110).contains(&hw1.bit_field16(7, 4))
                {
                    return ThumbInstruction::MemoryBarrier;
                }
                if hw0 == 0xF3BF && hw1 == 0x8F2F {
                    return ThumbInstruction::ClearExclusive;
                }
                if hw0 == 0xF3AF && hw1 & 0xD700 == 0x8000 {
                    if hw1 & 0xFF <= 4 {
                        if let Some(hint) = ProcessorHint::from_raw(hw1 & 0xFF) {
                            return ThumbInstruction::Hint(hint);
                        }
                    }
                    return ThumbInstruction::Unsupported { raw_halfword: hw0, second_halfword: Some(hw1) };
                }
                return ThumbInstruction::Unsupported { raw_halfword: hw0, second_halfword: Some(hw1) };
            }
            let offset = Self::decode_conditional_bw_offset(hw0, hw1);
            return ThumbInstruction::BranchWide(ThumbBranchWideInstruction {
                condition: ARMCondition::from_raw_bits(u32::from(cond_bits)),
                signed_offset: offset,
            });
        }

        ThumbInstruction::Unsupported { raw_halfword: hw0, second_halfword: Some(hw1) }
    }

    fn decode_bl_offset(hw0: u16, hw1: u16) -> i32 {
        let s = if hw0.bit16(10) { 1u32 } else { 0 };
        let imm10 = u32::from(hw0.bit_field16(9, 0));
        let j1 = if hw1.bit16(13) { 1u32 } else { 0 };
        let j2 = if hw1.bit16(11) { 1u32 } else { 0 };
        let imm11 = u32::from(hw1.bit_field16(10, 0));
        let i1 = 1 - (j1 ^ s);
        let i2 = 1 - (j2 ^ s);
        let mut imm25 = (s << 24) | (i1 << 23) | (i2 << 22) | (imm10 << 12) | (imm11 << 1);
        if s != 0 {
            imm25 = imm25.wrapping_sub(1 << 25);
        }
        imm25 as i32
    }

    fn decode_conditional_bw_offset(hw0: u16, hw1: u16) -> i32 {
        let s = if hw0.bit16(10) { 1u32 } else { 0 };
        let imm6 = u32::from(hw0.bit_field16(5, 0));
        let j1 = if hw1.bit16(13) { 1u32 } else { 0 };
        let j2 = if hw1.bit16(11) { 1u32 } else { 0 };
        let imm11 = u32::from(hw1.bit_field16(10, 0));
        let mut imm21 = (s << 20) | (j2 << 19) | (j1 << 18) | (imm6 << 12) | (imm11 << 1);
        if s != 0 {
            imm21 = imm21.wrapping_sub(1 << 21);
        }
        imm21 as i32
    }

    pub fn expand_modified_immediate(i: u32, imm3: u32, imm8: u32) -> u32 {
        let top2 = (i << 1) | (imm3 >> 2);
        if top2 == 0 {
            let selector = imm3 & 0b11;
            match selector {
                0b00 => imm8,
                0b01 => (imm8 << 16) | imm8,
                0b10 => (imm8 << 24) | (imm8 << 8),
                _ => (imm8 << 24) | (imm8 << 16) | (imm8 << 8) | imm8,
            }
        } else {
            let rotate_amount = (i << 4) | (imm3 << 1) | (imm8 >> 7);
            let unrotated: u32 = 0x80 | (imm8 & 0x7F);
            ShifterOperand::rotate_right(unrotated, rotate_amount)
        }
    }
}

