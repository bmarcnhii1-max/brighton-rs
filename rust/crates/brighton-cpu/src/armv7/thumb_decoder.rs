//! Thumb/Thumb-2 instruction decoder, ported from `ThumbDecoder.swift`.

use super::arm_instruction::{
    ArmInstruction, ChangeProcessorStateInstruction, CoprocessorRegisterTransferInstruction,
    LoadExclusiveDoubleInstruction, LoadExclusiveInstruction, ProcessorHint, ReturnFromExceptionInstruction,
    StoreExclusiveDoubleInstruction, StoreExclusiveInstruction, StoreReturnStateInstruction,
    SupervisorCallInstruction,
};
use super::bits::{bit, bit16, bit_field16};
use super::condition::ArmCondition;
use super::media_decoder::MediaDecoder;
use super::shifter::{ShiftType, ShifterOperand};
use super::thumb_instruction::*;

pub struct ThumbDecoder;

impl ThumbDecoder {
    /// Whether `first_halfword` opens a 32-bit Thumb-2 instruction.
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
        let top5 = hw0 >> 11;

        // Format 1: LSL/LSR/ASR Rd, Rm, #imm5
        if bit_field16(hw0, 15, 13) == 0b000 && bit_field16(hw0, 12, 11) != 0b11 {
            let op = bit_field16(hw0, 12, 11);
            let shift_type = if op == 0b00 {
                ShiftType::Lsl
            } else if op == 0b01 {
                ShiftType::Lsr
            } else {
                ShiftType::Asr
            };
            return ThumbInstruction::ShiftImmediate(ThumbShiftImmediateInstruction {
                shift_type,
                rd: bit_field16(hw0, 2, 0) as usize,
                rm: bit_field16(hw0, 5, 3) as usize,
                imm5: bit_field16(hw0, 10, 6) as u8,
            });
        }

        // Format 2: ADD/SUB Rd, Rn, Rm (register) or Rd, Rn, #imm3
        if bit_field16(hw0, 15, 11) == 0b00011 {
            let rd = bit_field16(hw0, 2, 0) as usize;
            let rn = bit_field16(hw0, 5, 3) as usize;
            let operand2 = if bit16(hw0, 10) {
                ThumbAddSubOperand2::Immediate(bit_field16(hw0, 8, 6) as u32)
            } else {
                ThumbAddSubOperand2::Register(bit_field16(hw0, 8, 6) as usize)
            };
            return ThumbInstruction::AddSub(ThumbAddSubInstruction {
                is_sub: bit16(hw0, 9),
                rd,
                rn,
                operand2,
            });
        }

        // Format 3: MOV/CMP/ADD/SUB Rd, #imm8
        if bit_field16(hw0, 15, 13) == 0b001 {
            let Some(op) = ThumbImmediateOp::from_bits(bit_field16(hw0, 12, 11) as u32) else {
                return ThumbInstruction::Undefined {
                    raw_halfword: hw0,
                    second_halfword: None,
                };
            };
            return ThumbInstruction::Immediate(ThumbImmediateInstruction {
                op,
                rdn: bit_field16(hw0, 10, 8) as usize,
                imm8: bit_field16(hw0, 7, 0) as u32,
            });
        }

        // Format 4: two-register ALU ops
        if bit_field16(hw0, 15, 10) == 0b010000 {
            let Some(op) = ThumbDataProcessingOp::from_bits(bit_field16(hw0, 9, 6) as u32) else {
                return ThumbInstruction::Undefined {
                    raw_halfword: hw0,
                    second_halfword: None,
                };
            };
            return ThumbInstruction::Alu(ThumbAluInstruction {
                op,
                rdn: bit_field16(hw0, 2, 0) as usize,
                rm: bit_field16(hw0, 5, 3) as usize,
            });
        }

        // Format 5: hi-register ADD/CMP/MOV, and BX/BLX (register)
        if bit_field16(hw0, 15, 10) == 0b010001 {
            let op_bits = bit_field16(hw0, 9, 8);
            let h1 = bit16(hw0, 7);
            let rm = bit_field16(hw0, 6, 3) as usize;
            if op_bits == 0b11 {
                return ThumbInstruction::BranchExchange(ThumbBranchExchangeInstruction {
                    rm,
                    link: h1,
                });
            }
            let Some(op) = ThumbHiRegisterOp::from_bits(op_bits as u32) else {
                return ThumbInstruction::Undefined {
                    raw_halfword: hw0,
                    second_halfword: None,
                };
            };
            let rdn = (if h1 { 8 } else { 0 }) + bit_field16(hw0, 2, 0) as usize;
            return ThumbInstruction::HiRegister(ThumbHiRegisterInstruction { op, rdn, rm });
        }

        // Format 6: LDR Rd, [PC, #imm8*4]
        if bit_field16(hw0, 15, 11) == 0b01001 {
            return ThumbInstruction::LoadPCRelative(ThumbLoadPCRelativeInstruction {
                rt: bit_field16(hw0, 10, 8) as usize,
                offset: bit_field16(hw0, 7, 0) as u32 * 4,
            });
        }

        // Formats 7/8: register-offset loads/stores
        if bit_field16(hw0, 15, 12) == 0b0101 {
            let Some(op) =
                ThumbLoadStoreRegisterOffsetOp::from_bits(bit_field16(hw0, 11, 9) as u32)
            else {
                return ThumbInstruction::Undefined {
                    raw_halfword: hw0,
                    second_halfword: None,
                };
            };
            return ThumbInstruction::LoadStoreRegisterOffset(
                ThumbLoadStoreRegisterOffsetInstruction {
                    op,
                    rd: bit_field16(hw0, 2, 0) as usize,
                    rn: bit_field16(hw0, 5, 3) as usize,
                    rm: bit_field16(hw0, 8, 6) as usize,
                },
            );
        }

        // Format 9: word/byte LDR/STR Rd, [Rn, #imm5]
        if bit_field16(hw0, 15, 13) == 0b011 {
            let is_byte = bit16(hw0, 12);
            let is_load = bit16(hw0, 11);
            let imm5 = bit_field16(hw0, 10, 6) as u32;
            return ThumbInstruction::LoadStoreImmediate(ThumbLoadStoreImmediateInstruction {
                is_load,
                size: if is_byte {
                    ThumbLoadStoreSize::Byte
                } else {
                    ThumbLoadStoreSize::Word
                },
                rn: bit_field16(hw0, 5, 3) as usize,
                rt: bit_field16(hw0, 2, 0) as usize,
                offset: if is_byte { imm5 } else { imm5 * 4 },
            });
        }

        // Format 10: halfword LDRH/STRH Rd, [Rn, #imm5 * 2]
        if bit_field16(hw0, 15, 12) == 0b1000 {
            return ThumbInstruction::LoadStoreImmediate(ThumbLoadStoreImmediateInstruction {
                is_load: bit16(hw0, 11),
                size: ThumbLoadStoreSize::Halfword,
                rn: bit_field16(hw0, 5, 3) as usize,
                rt: bit_field16(hw0, 2, 0) as usize,
                offset: bit_field16(hw0, 10, 6) as u32 * 2,
            });
        }

        // Format 11: SP-relative LDR/STR Rd, [SP, #imm8*4]
        if bit_field16(hw0, 15, 12) == 0b1001 {
            return ThumbInstruction::LoadStoreImmediate(ThumbLoadStoreImmediateInstruction {
                is_load: bit16(hw0, 11),
                size: ThumbLoadStoreSize::Word,
                rn: 13, // Registers::SP_INDEX
                rt: bit_field16(hw0, 10, 8) as usize,
                offset: bit_field16(hw0, 7, 0) as u32 * 4,
            });
        }

        // Format 12: ADD Rd, PC/SP, #imm8*4
        if bit_field16(hw0, 15, 12) == 0b1010 {
            return ThumbInstruction::Address(ThumbAddressInstruction {
                uses_sp: bit16(hw0, 11),
                rd: bit_field16(hw0, 10, 8) as usize,
                imm8: bit_field16(hw0, 7, 0) as u32,
            });
        }

        // Format 15: LDMIA/STMIA
        if bit_field16(hw0, 15, 11) == 0b11001 {
            let rn = bit_field16(hw0, 10, 8) as usize;
            let register_list = bit_field16(hw0, 7, 0);
            return ThumbInstruction::BlockDataTransfer(ThumbBlockDataTransferInstruction {
                is_load: true,
                is_increment: true,
                writeback: !bit16(register_list, rn as u32),
                rn,
                register_list,
            });
        }
        if bit_field16(hw0, 15, 11) == 0b11000 {
            let register_list = bit_field16(hw0, 7, 0);
            if register_list == 0 {
                return ThumbInstruction::Unsupported {
                    raw_halfword: hw0,
                    second_halfword: None,
                };
            }
            return ThumbInstruction::BlockDataTransfer(ThumbBlockDataTransferInstruction {
                is_load: false,
                is_increment: true,
                writeback: true,
                rn: bit_field16(hw0, 10, 8) as usize,
                register_list,
            });
        }

        // 1011-prefixed miscellaneous space
        if top5 == 0b10110 || top5 == 0b10111 {
            let selector = bit_field16(hw0, 11, 8);
            match selector {
                0b0000 => {
                    // Format 13: ADD/SUB SP, #imm7*4
                    return ThumbInstruction::AdjustStack(ThumbAdjustStackInstruction {
                        subtract: bit16(hw0, 7),
                        imm7: bit_field16(hw0, 6, 0) as u32,
                    });
                }
                0b0001 | 0b0011 | 0b1001 | 0b1011 => {
                    let branch_if_non_zero = bit16(hw0, 11);
                    let i: u32 = if bit16(hw0, 9) { 1 } else { 0 };
                    let imm5 = bit_field16(hw0, 7, 3) as u32;
                    return ThumbInstruction::CompareBranch(ThumbCompareBranchInstruction {
                        branch_if_non_zero,
                        rn: bit_field16(hw0, 2, 0) as usize,
                        offset: (i << 6) | (imm5 << 1),
                    });
                }
                0b0010 => {
                    let Some(kind) = ThumbExtendKind::from_bits(bit_field16(hw0, 7, 6) as u32)
                    else {
                        return ThumbInstruction::Unsupported {
                            raw_halfword: hw0,
                            second_halfword: None,
                        };
                    };
                    return ThumbInstruction::Extend(ThumbExtendInstruction {
                        kind,
                        rm: bit_field16(hw0, 5, 3) as usize,
                        rd: bit_field16(hw0, 2, 0) as usize,
                    });
                }
                0b0100 | 0b0101 => {
                    let include_lr = bit16(hw0, 8);
                    let mut list = bit_field16(hw0, 7, 0);
                    if include_lr {
                        list |= 1 << 14;
                    }
                    return ThumbInstruction::PushPop(ThumbPushPopInstruction {
                        is_load: false,
                        register_list: list,
                    });
                }
                0b1100 | 0b1101 => {
                    let include_pc = bit16(hw0, 8);
                    let mut list = bit_field16(hw0, 7, 0);
                    if include_pc {
                        list |= 1 << 15;
                    }
                    return ThumbInstruction::PushPop(ThumbPushPopInstruction {
                        is_load: true,
                        register_list: list,
                    });
                }
                0b1111 => {
                    let mask = bit_field16(hw0, 3, 0) as u8;
                    if mask == 0 {
                        let Some(hint) =
                            ProcessorHint::from_bits(bit_field16(hw0, 7, 4) as u32)
                        else {
                            return ThumbInstruction::Unsupported {
                                raw_halfword: hw0,
                                second_halfword: None,
                            };
                        };
                        return ThumbInstruction::Hint(hint);
                    }
                    return ThumbInstruction::It(ThumbItInstruction {
                        first_condition: bit_field16(hw0, 7, 4) as u8,
                        mask,
                    });
                }
                0b0110 => {
                    // CPS (16-bit): 0110 011 im 0 A I F
                    if bit_field16(hw0, 7, 5) != 0b011 || bit16(hw0, 3) {
                        return ThumbInstruction::Unsupported {
                            raw_halfword: hw0,
                            second_halfword: None,
                        };
                    }
                    return ThumbInstruction::ArmEquivalent(ArmInstruction::ChangeProcessorState(
                        ChangeProcessorStateInstruction {
                            enable: !bit16(hw0, 4),
                            affects_abort: bit16(hw0, 2),
                            affects_irq: bit16(hw0, 1),
                            affects_fiq: bit16(hw0, 0),
                            changes_mode: false,
                            mode: 0,
                        },
                    ));
                }
                0b1010 => {
                    let Some(kind) =
                        ThumbReverseBytesKind::from_bits(bit_field16(hw0, 7, 6) as u32)
                    else {
                        return ThumbInstruction::Unsupported {
                            raw_halfword: hw0,
                            second_halfword: None,
                        };
                    };
                    return ThumbInstruction::ReverseBytes(ThumbReverseBytesInstruction {
                        kind,
                        rd: bit_field16(hw0, 2, 0) as usize,
                        rm: bit_field16(hw0, 5, 3) as usize,
                    });
                }
                _ => {
                    return ThumbInstruction::Unsupported {
                        raw_halfword: hw0,
                        second_halfword: None,
                    };
                }
            }
        }

        // Format 16: conditional branch, SVC, UDF
        if bit_field16(hw0, 15, 12) == 0b1101 {
            let cond_bits = bit_field16(hw0, 11, 8);
            if cond_bits == 0b1111 {
                return ThumbInstruction::ArmEquivalent(ArmInstruction::SupervisorCall(
                    SupervisorCallInstruction {
                        condition: ArmCondition::Always,
                        immediate: (hw0 & 0xFF) as u32,
                    },
                ));
            }
            if cond_bits == 0b1110 {
                return ThumbInstruction::Unsupported {
                    raw_halfword: hw0,
                    second_halfword: None,
                };
            }
            let imm8 = bit_field16(hw0, 7, 0);
            let sign_extended = if imm8 & 0x80 != 0 {
                (imm8 as u32 | 0xFFFF_FF00) as i32
            } else {
                imm8 as i32
            };
            return ThumbInstruction::ConditionalBranch(ThumbConditionalBranchInstruction {
                condition: ArmCondition::from_bits(cond_bits as u32),
                signed_offset: sign_extended << 1,
            });
        }

        // Format 18: unconditional branch
        if top5 == 0b11100 {
            let imm11 = bit_field16(hw0, 10, 0);
            let sign_extended = if imm11 & 0x400 != 0 {
                (imm11 as u32 | 0xFFFF_F800) as i32
            } else {
                imm11 as i32
            };
            return ThumbInstruction::Branch(ThumbBranchInstruction {
                signed_offset: sign_extended << 1,
            });
        }

        ThumbInstruction::Unsupported {
            raw_halfword: hw0,
            second_halfword: None,
        }
    }

    fn decode32(hw0: u16, hw1: u16) -> ThumbInstruction {
        match bit_field16(hw0, 15, 11) {
            0b11101 => match bit_field16(hw0, 10, 9) {
                0b00 => Self::decode32_load_store_multiple(hw0, hw1),
                0b01 => Self::decode32_data_processing_shifted_register(hw0, hw1),
                0b10 => {
                    if bit_field16(hw1, 11, 9) == 0b101 {
                        return Self::decode32_advanced_simd(
                            ((hw0 as u32) << 16) | hw1 as u32,
                            hw0,
                            hw1,
                        );
                    }
                    ThumbInstruction::Unsupported {
                        raw_halfword: hw0,
                        second_halfword: Some(hw1),
                    }
                }
                0b11 => {
                    if bit_field16(hw0, 11, 8) == 0b1110 && bit16(hw1, 4) {
                        return Self::decode32_coprocessor(hw0, hw1);
                    }
                    if bit_field16(hw0, 11, 8) == 0b1110 && bit_field16(hw1, 11, 9) == 0b101 {
                        return Self::decode32_advanced_simd(
                            ((hw0 as u32) << 16) | hw1 as u32,
                            hw0,
                            hw1,
                        );
                    }
                    if bit_field16(hw0, 11, 8) == 0b1111 {
                        return Self::decode32_advanced_simd(
                            Self::advanced_simd_data_processing_arm_form(hw0, hw1),
                            hw0,
                            hw1,
                        );
                    }
                    ThumbInstruction::Unsupported {
                        raw_halfword: hw0,
                        second_halfword: Some(hw1),
                    }
                }
                _ => ThumbInstruction::Unsupported {
                    raw_halfword: hw0,
                    second_halfword: Some(hw1),
                },
            },
            0b11110 => {
                if hw0 == 0xF3EF && hw1 & 0xF0FF == 0x8000 {
                    let rd = bit_field16(hw1, 11, 8) as usize;
                    if rd == 13 || rd == 15 {
                        return ThumbInstruction::Undefined {
                            raw_halfword: hw0,
                            second_halfword: Some(hw1),
                        };
                    }
                    return ThumbInstruction::ReadApsr { rd };
                }
                if hw0 & 0xFFF0 == 0xF380 && hw1 & 0xF3FF == 0x8000 && hw1 & 0x0C00 != 0 {
                    let rn = (hw0 & 0xF) as usize;
                    if rn == 13 || rn == 15 {
                        return ThumbInstruction::Undefined {
                            raw_halfword: hw0,
                            second_halfword: Some(hw1),
                        };
                    }
                    let flags: u32 = if bit16(hw1, 11) { 0xF800_0000 } else { 0 };
                    let ge: u32 = if bit16(hw1, 10) { 0x000F_0000 } else { 0 };
                    return ThumbInstruction::WriteApsr {
                        rn,
                        mask: flags | ge,
                    };
                }
                Self::decode32_data_processing_or_branch(hw0, hw1)
            }
            0b11111 => {
                if bit16(hw0, 10) {
                    if bit_field16(hw0, 9, 8) == 0b11 {
                        return Self::decode32_advanced_simd(
                            Self::advanced_simd_data_processing_arm_form(hw0, hw1),
                            hw0,
                            hw1,
                        );
                    }
                    return ThumbInstruction::Unsupported {
                        raw_halfword: hw0,
                        second_halfword: Some(hw1),
                    };
                }
                match bit_field16(hw0, 9, 8) {
                    0b00 => Self::decode32_load_store_single(hw0, hw1),
                    0b01 => {
                        if !bit16(hw0, 4) {
                            let arm_form = 0xF400_0000
                                | ((hw0 & 0xFF) as u32) << 16
                                | hw1 as u32;
                            return Self::decode32_advanced_simd(arm_form, hw0, hw1);
                        }
                        Self::decode32_load_store_signed_byte(hw0, hw1)
                    }
                    0b10 => Self::decode32_extend_or_shift(hw0, hw1),
                    0b11 => Self::decode32_long_multiply(hw0, hw1),
                    _ => ThumbInstruction::Unsupported {
                        raw_halfword: hw0,
                        second_halfword: Some(hw1),
                    },
                }
            }
            _ => ThumbInstruction::Unsupported {
                raw_halfword: hw0,
                second_halfword: Some(hw1),
            },
        }
    }

    fn decode32_coprocessor(hw0: u16, hw1: u16) -> ThumbInstruction {
        ThumbInstruction::CoprocessorRegisterTransfer(CoprocessorRegisterTransferInstruction {
            condition: ArmCondition::Always,
            is_load: bit16(hw0, 4),
            coprocessor: bit_field16(hw1, 11, 8) as i32,
            opc1: bit_field16(hw0, 7, 5) as i32,
            rt: bit_field16(hw1, 15, 12) as usize,
            crn: bit_field16(hw0, 3, 0) as i32,
            crm: bit_field16(hw1, 3, 0) as i32,
            opc2: bit_field16(hw1, 7, 5) as i32,
        })
    }

    fn decode32_advanced_simd(
        arm_form: u32,
        hw0: u16,
        hw1: u16,
    ) -> ThumbInstruction {
        let decoded = super::arm_decoder::ArmDecoder::decode(arm_form);
        match decoded {
            ArmInstruction::Unsupported { .. } => ThumbInstruction::Unsupported {
                raw_halfword: hw0,
                second_halfword: Some(hw1),
            },
            ArmInstruction::Undefined { .. } => ThumbInstruction::Undefined {
                raw_halfword: hw0,
                second_halfword: Some(hw1),
            },
            other => ThumbInstruction::AdvancedSimd(ThumbAdvancedSimdInstruction {
                arm_form_word: arm_form,
                instruction: other,
            }),
        }
    }

    fn advanced_simd_data_processing_arm_form(hw0: u16, hw1: u16) -> u32 {
        0xF200_0000
            | (if bit16(hw0, 12) { 1 << 24 } else { 0 })
            | ((hw0 & 0xFF) as u32) << 16
            | hw1 as u32
    }

    fn decode32_data_processing_shifted_register(hw0: u16, hw1: u16) -> ThumbInstruction {
        let imm3 = bit_field16(hw1, 14, 12);
        let imm2 = bit_field16(hw1, 7, 6);
        let shift_amount = ((imm3 << 2) | imm2) as u8;

        if bit_field16(hw0, 8, 5) == 0b0110 && !bit16(hw1, 4) {
            return ThumbInstruction::PackHalfword(ThumbPackHalfwordInstruction {
                use_top_bottom: bit16(hw1, 5),
                rn: bit_field16(hw0, 3, 0) as usize,
                rd: bit_field16(hw1, 11, 8) as usize,
                rm: bit_field16(hw1, 3, 0) as usize,
                shift_amount,
            });
        }

        let Some(op) = ThumbModifiedImmediateOp::from_bits(bit_field16(hw0, 8, 5) as u32) else {
            return ThumbInstruction::Unsupported {
                raw_halfword: hw0,
                second_halfword: Some(hw1),
            };
        };
        let Some(shift_type) = ShiftType::from_bits(bit_field16(hw1, 5, 4) as u32) else {
            return ThumbInstruction::Unsupported {
                raw_halfword: hw0,
                second_halfword: Some(hw1),
            };
        };
        ThumbInstruction::DataProcessingShiftedRegister(
            ThumbDataProcessingShiftedRegisterInstruction {
                op,
                set_flags: bit16(hw0, 4),
                rn: bit_field16(hw0, 3, 0) as usize,
                rd: bit_field16(hw1, 11, 8) as usize,
                rm: bit_field16(hw1, 3, 0) as usize,
                shift_type,
                shift_amount,
            },
        )
    }

    fn decode32_load_store_multiple(hw0: u16, hw1: u16) -> ThumbInstruction {
        if bit16(hw0, 6) {
            return Self::decode32_table_branch(hw0, hw1);
        }
        if bit_field16(hw0, 15, 9) != 0b111_0100 {
            return ThumbInstruction::Unsupported {
                raw_halfword: hw0,
                second_halfword: Some(hw1),
            };
        }
        let is_increment: bool;
        match bit_field16(hw0, 8, 7) {
            0b01 => is_increment = true,
            0b10 => is_increment = false,
            _ => {
                let increment = bit_field16(hw0, 8, 7) == 0b11;
                let writeback = bit16(hw0, 5);
                if !bit16(hw0, 4) && bit_field16(hw0, 3, 0) == 0b1101 && hw1 & 0xFFE0 == 0xC000 {
                    return ThumbInstruction::ArmEquivalent(ArmInstruction::StoreReturnState(
                        StoreReturnStateInstruction {
                            increment,
                            before: !increment,
                            writeback,
                            mode: (hw1 & 0x1F) as u32,
                        },
                    ));
                }
                if bit16(hw0, 4) && hw1 == 0xC000 {
                    return ThumbInstruction::ArmEquivalent(ArmInstruction::ReturnFromException(
                        ReturnFromExceptionInstruction {
                            increment,
                            before: !increment,
                            writeback,
                            rn: bit_field16(hw0, 3, 0) as usize,
                        },
                    ));
                }
                return ThumbInstruction::Unsupported {
                    raw_halfword: hw0,
                    second_halfword: Some(hw1),
                };
            }
        }
        ThumbInstruction::BlockDataTransfer(ThumbBlockDataTransferInstruction {
            is_load: bit16(hw0, 4),
            is_increment,
            writeback: bit16(hw0, 5),
            rn: bit_field16(hw0, 3, 0) as usize,
            register_list: hw1,
        })
    }

    fn decode32_table_branch(hw0: u16, hw1: u16) -> ThumbInstruction {
        if bit_field16(hw0, 15, 4) == 0b1110_1000_1101 && bit_field16(hw1, 15, 5) == 0b111_1000_0000
        {
            return ThumbInstruction::TableBranch(ThumbTableBranchInstruction {
                rn: bit_field16(hw0, 3, 0) as usize,
                rm: bit_field16(hw1, 3, 0) as usize,
                is_halfword: bit16(hw1, 4),
            });
        }
        if let Some(exclusive) = Self::decode32_exclusive(hw0, hw1) {
            return ThumbInstruction::ArmEquivalent(exclusive);
        }
        if !(bit16(hw0, 8) || bit16(hw0, 5)) {
            return ThumbInstruction::Unsupported {
                raw_halfword: hw0,
                second_halfword: Some(hw1),
            };
        }
        ThumbInstruction::LoadStoreDual(ThumbLoadStoreDualInstruction {
            is_load: bit16(hw0, 4),
            rn: bit_field16(hw0, 3, 0) as usize,
            rt: bit_field16(hw1, 15, 12) as usize,
            rt2: bit_field16(hw1, 11, 8) as usize,
            pre_indexed: bit16(hw0, 8),
            add_offset: bit16(hw0, 7),
            writeback: bit16(hw0, 5),
            offset: bit_field16(hw1, 7, 0) as u32 * 4,
        })
    }

    fn decode32_exclusive(hw0: u16, hw1: u16) -> Option<ArmInstruction> {
        let rn = bit_field16(hw0, 3, 0) as usize;
        let rt = bit_field16(hw1, 15, 12) as usize;
        let field = bit_field16(hw1, 11, 8);
        match bit_field16(hw0, 15, 4) {
            0b1110_1000_0101 => {
                if field != 0b1111 {
                    return None;
                }
                Some(ArmInstruction::LoadExclusive(LoadExclusiveInstruction {
                    condition: ArmCondition::Always,
                    rt,
                    rn,
                    size: 4,
                    offset: bit_field16(hw1, 7, 0) as u32 * 4,
                }))
            }
            0b1110_1000_0100 => Some(ArmInstruction::StoreExclusive(StoreExclusiveInstruction {
                condition: ArmCondition::Always,
                rd: field as usize,
                rt,
                rn,
                size: 4,
                offset: bit_field16(hw1, 7, 0) as u32 * 4,
            })),
            0b1110_1000_1101 => {
                if bit_field16(hw1, 3, 0) != 0b1111 {
                    return None;
                }
                match bit_field16(hw1, 7, 4) {
                    0b0100 if field == 0b1111 => {
                        Some(ArmInstruction::LoadExclusive(LoadExclusiveInstruction {
                            condition: ArmCondition::Always,
                            rt,
                            rn,
                            size: 1,
                            offset: 0,
                        }))
                    }
                    0b0101 if field == 0b1111 => {
                        Some(ArmInstruction::LoadExclusive(LoadExclusiveInstruction {
                            condition: ArmCondition::Always,
                            rt,
                            rn,
                            size: 2,
                            offset: 0,
                        }))
                    }
                    0b0111 => Some(ArmInstruction::LoadExclusiveDouble(
                        LoadExclusiveDoubleInstruction {
                            condition: ArmCondition::Always,
                            rt,
                            rt2: field as usize,
                            rn,
                        },
                    )),
                    _ => None,
                }
            }
            0b1110_1000_1100 => {
                let rd = bit_field16(hw1, 3, 0) as usize;
                match bit_field16(hw1, 7, 4) {
                    0b0100 if field == 0b1111 => {
                        Some(ArmInstruction::StoreExclusive(StoreExclusiveInstruction {
                            condition: ArmCondition::Always,
                            rd,
                            rt,
                            rn,
                            size: 1,
                            offset: 0,
                        }))
                    }
                    0b0101 if field == 0b1111 => {
                        Some(ArmInstruction::StoreExclusive(StoreExclusiveInstruction {
                            condition: ArmCondition::Always,
                            rd,
                            rt,
                            rn,
                            size: 2,
                            offset: 0,
                        }))
                    }
                    0b0111 => Some(ArmInstruction::StoreExclusiveDouble(
                        StoreExclusiveDoubleInstruction {
                            condition: ArmCondition::Always,
                            rd,
                            rt,
                            rt2: field as usize,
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
        if bit_field16(hw0, 15, 8) != 0b1111_1000 {
            return ThumbInstruction::Unsupported {
                raw_halfword: hw0,
                second_halfword: Some(hw1),
            };
        }
        let (is_byte, is_halfword): (bool, bool) = match bit_field16(hw0, 6, 5) {
            0b10 => (false, false),
            0b00 => (true, false),
            0b01 => (false, true),
            _ => {
                return ThumbInstruction::Unsupported {
                    raw_halfword: hw0,
                    second_halfword: Some(hw1),
                };
            }
        };
        let is_load = bit16(hw0, 4);
        let rn = bit_field16(hw0, 3, 0) as usize;
        let rt = bit_field16(hw1, 15, 12) as usize;
        if is_load && rt == 15 && (is_byte || is_halfword) {
            return ThumbInstruction::MemoryBarrier;
        }
        if rn == 15 {
            return Self::decode32_load_literal(hw0, hw1, is_load, is_byte, is_halfword, false);
        }
        if bit16(hw0, 7) {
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
                offset: bit_field16(hw1, 11, 0) as u32,
            });
        }
        if bit16(hw1, 11) {
            return ThumbInstruction::LoadStoreWide(ThumbLoadStoreWideInstruction {
                is_load,
                is_byte,
                is_halfword,
                is_signed: false,
                rn,
                rt,
                pre_indexed: bit16(hw1, 10),
                add_offset: bit16(hw1, 9),
                writeback: bit16(hw1, 8),
                offset: bit_field16(hw1, 7, 0) as u32,
            });
        }
        if bit_field16(hw1, 11, 6) != 0 {
            return ThumbInstruction::Unsupported {
                raw_halfword: hw0,
                second_halfword: Some(hw1),
            };
        }
        ThumbInstruction::LoadStoreRegister(ThumbLoadStoreRegisterInstruction {
            is_load,
            is_byte,
            is_halfword,
            is_signed: false,
            rn,
            rt,
            rm: bit_field16(hw1, 3, 0) as usize,
            shift_amount: bit_field16(hw1, 5, 4) as i32,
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
            return ThumbInstruction::Undefined {
                raw_halfword: hw0,
                second_halfword: Some(hw1),
            };
        }
        ThumbInstruction::LoadStoreWide(ThumbLoadStoreWideInstruction {
            is_load: true,
            is_byte,
            is_halfword,
            is_signed,
            rn: 15,
            rt: bit_field16(hw1, 15, 12) as usize,
            pre_indexed: true,
            add_offset: bit16(hw0, 7),
            writeback: false,
            offset: bit_field16(hw1, 11, 0) as u32,
        })
    }

    fn decode32_load_store_signed_byte(hw0: u16, hw1: u16) -> ThumbInstruction {
        if bit_field16(hw0, 15, 8) != 0b1111_1001 {
            return ThumbInstruction::Unsupported {
                raw_halfword: hw0,
                second_halfword: Some(hw1),
            };
        }
        let is_halfword: bool = match bit_field16(hw0, 6, 5) {
            0b00 => false,
            0b01 => true,
            _ => {
                return ThumbInstruction::Unsupported {
                    raw_halfword: hw0,
                    second_halfword: Some(hw1),
                };
            }
        };
        let rn = bit_field16(hw0, 3, 0) as usize;
        let rt = bit_field16(hw1, 15, 12) as usize;
        if rt == 15 {
            return ThumbInstruction::MemoryBarrier;
        }
        if rn == 15 {
            return Self::decode32_load_literal(hw0, hw1, true, !is_halfword, is_halfword, true);
        }
        if bit16(hw0, 7) {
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
                offset: bit_field16(hw1, 11, 0) as u32,
            });
        }
        if !bit16(hw1, 11) && bit_field16(hw1, 11, 6) == 0 {
            return ThumbInstruction::LoadStoreRegister(ThumbLoadStoreRegisterInstruction {
                is_load: true,
                is_byte: !is_halfword,
                is_halfword,
                is_signed: true,
                rn,
                rt,
                rm: bit_field16(hw1, 3, 0) as usize,
                shift_amount: bit_field16(hw1, 5, 4) as i32,
            });
        }
        if !bit16(hw1, 11) {
            return ThumbInstruction::Unsupported {
                raw_halfword: hw0,
                second_halfword: Some(hw1),
            };
        }
        ThumbInstruction::LoadStoreWide(ThumbLoadStoreWideInstruction {
            is_load: true,
            is_byte: !is_halfword,
            is_halfword,
            is_signed: true,
            rn,
            rt,
            pre_indexed: bit16(hw1, 10),
            add_offset: bit16(hw1, 9),
            writeback: bit16(hw1, 8),
            offset: bit_field16(hw1, 7, 0) as u32,
        })
    }

    fn decode32_extend_or_shift(hw0: u16, hw1: u16) -> ThumbInstruction {
        if bit_field16(hw1, 7, 4) == 0 {
            if bit_field16(hw1, 15, 12) != 0b1111 {
                return ThumbInstruction::Unsupported {
                    raw_halfword: hw0,
                    second_halfword: Some(hw1),
                };
            }
            let Some(shift_type) = ShiftType::from_bits(bit_field16(hw0, 7, 5) as u32) else {
                return ThumbInstruction::Unsupported {
                    raw_halfword: hw0,
                    second_halfword: Some(hw1),
                };
            };
            return ThumbInstruction::ShiftRegister(ThumbShiftRegisterInstruction {
                shift_type,
                rd: bit_field16(hw1, 11, 8) as usize,
                rn: bit_field16(hw0, 3, 0) as usize,
                rm: bit_field16(hw1, 3, 0) as usize,
                sets_flags: bit_field16(hw0, 4, 4) == 1,
            });
        }
        if bit_field16(hw1, 15, 12) != 0b1111 {
            return ThumbInstruction::Unsupported {
                raw_halfword: hw0,
                second_halfword: Some(hw1),
            };
        }
        if bit_field16(hw0, 7, 4) == 0b1001 && bit_field16(hw1, 7, 4) == 0b1010 {
            return ThumbInstruction::Rbit(ThumbRbitInstruction {
                rd: bit_field16(hw1, 11, 8) as usize,
                rm: bit_field16(hw1, 3, 0) as usize,
            });
        }
        if bit_field16(hw0, 7, 4) == 0b1001 && bit_field16(hw1, 7, 6) == 0b10 {
            if let Some(kind) = ThumbReverseBytesKind::from_bits(bit_field16(hw1, 5, 4) as u32) {
                return ThumbInstruction::ReverseBytes(ThumbReverseBytesInstruction {
                    kind,
                    rd: bit_field16(hw1, 11, 8) as usize,
                    rm: bit_field16(hw1, 3, 0) as usize,
                });
            }
        }
        let op1 = bit_field16(hw0, 7, 4);
        if op1 <= 0b0101 && bit_field16(hw1, 7, 6) == 0b10 {
            let kinds = [
                ThumbExtendKind::SignedHalfword,
                ThumbExtendKind::UnsignedHalfword,
                ThumbExtendKind::SignedByte16,
                ThumbExtendKind::UnsignedByte16,
                ThumbExtendKind::SignedByte,
                ThumbExtendKind::UnsignedByte,
            ];
            let rn = bit_field16(hw0, 3, 0) as usize;
            return ThumbInstruction::ExtendWide(ThumbExtendWideInstruction {
                kind: kinds[op1 as usize],
                rd: bit_field16(hw1, 11, 8) as usize,
                rm: bit_field16(hw1, 3, 0) as usize,
                rotate: bit_field16(hw1, 5, 4) as i32,
                rn: if rn == 15 { None } else { Some(rn) },
            });
        }
        if bit_field16(hw1, 7, 4) != 0b1000 {
            return ThumbInstruction::Unsupported {
                raw_halfword: hw0,
                second_halfword: Some(hw1),
            };
        }
        match op1 {
            0b1011 => ThumbInstruction::Clz(ThumbClzInstruction {
                rd: bit_field16(hw1, 11, 8) as usize,
                rm: bit_field16(hw1, 3, 0) as usize,
            }),
            _ => ThumbInstruction::Unsupported {
                raw_halfword: hw0,
                second_halfword: Some(hw1),
            },
        }
    }

    fn decode32_long_multiply(hw0: u16, hw1: u16) -> ThumbInstruction {
        if bit_field16(hw0, 15, 8) != 0b1111_1011 {
            return ThumbInstruction::Unsupported {
                raw_halfword: hw0,
                second_halfword: Some(hw1),
            };
        }
        match bit_field16(hw0, 7, 4) {
            0b1010 if bit_field16(hw1, 7, 4) == 0 => {
                ThumbInstruction::Umull(ThumbUmullInstruction {
                    rd_lo: bit_field16(hw1, 15, 12) as usize,
                    rd_hi: bit_field16(hw1, 11, 8) as usize,
                    rn: bit_field16(hw0, 3, 0) as usize,
                    rm: bit_field16(hw1, 3, 0) as usize,
                })
            }
            0b1000 if bit_field16(hw1, 7, 4) == 0 => {
                ThumbInstruction::Smull(ThumbSmullInstruction {
                    rd_lo: bit_field16(hw1, 15, 12) as usize,
                    rd_hi: bit_field16(hw1, 11, 8) as usize,
                    rn: bit_field16(hw0, 3, 0) as usize,
                    rm: bit_field16(hw1, 3, 0) as usize,
                })
            }
            0b0000 if bit_field16(hw1, 7, 4) == 0b0001 => {
                ThumbInstruction::Mls(ThumbMlsInstruction {
                    rd: bit_field16(hw1, 11, 8) as usize,
                    rn: bit_field16(hw0, 3, 0) as usize,
                    rm: bit_field16(hw1, 3, 0) as usize,
                    ra: bit_field16(hw1, 15, 12) as usize,
                })
            }
            0b0000 if bit_field16(hw1, 7, 4) == 0 => {
                if bit_field16(hw1, 15, 12) == 0b1111 {
                    ThumbInstruction::Mul(ThumbMulInstruction {
                        rd: bit_field16(hw1, 11, 8) as usize,
                        rn: bit_field16(hw0, 3, 0) as usize,
                        rm: bit_field16(hw1, 3, 0) as usize,
                    })
                } else {
                    ThumbInstruction::Mla(ThumbMlaInstruction {
                        rd: bit_field16(hw1, 11, 8) as usize,
                        rn: bit_field16(hw0, 3, 0) as usize,
                        rm: bit_field16(hw1, 3, 0) as usize,
                        ra: bit_field16(hw1, 15, 12) as usize,
                    })
                }
            }
            0b0101 if bit_field16(hw1, 7, 4) == 0 => {
                if bit_field16(hw1, 15, 12) != 0b1111 {
                    return ThumbInstruction::Unsupported {
                        raw_halfword: hw0,
                        second_halfword: Some(hw1),
                    };
                }
                ThumbInstruction::Smmul(ThumbSmmulInstruction {
                    rd: bit_field16(hw1, 11, 8) as usize,
                    rn: bit_field16(hw0, 3, 0) as usize,
                    rm: bit_field16(hw1, 3, 0) as usize,
                })
            }
            _ => ThumbInstruction::Unsupported {
                raw_halfword: hw0,
                second_halfword: Some(hw1),
            },
        }
    }

    fn decode32_data_processing_or_branch(hw0: u16, hw1: u16) -> ThumbInstruction {
        let is_branch_or_misc = bit16(hw1, 15);

        if !is_branch_or_misc {
            if bit16(hw0, 9) {
                let op_field = bit_field16(hw0, 9, 4);
                if op_field & 0b110111 == 0b100100 {
                    // MOVW/MOVT
                    let is_top = bit16(hw0, 7);
                    let imm4 = bit_field16(hw0, 3, 0) as u32;
                    let i: u32 = if bit16(hw0, 10) { 1 } else { 0 };
                    let imm3 = bit_field16(hw1, 14, 12) as u32;
                    let imm8 = bit_field16(hw1, 7, 0) as u32;
                    let imm16 = (imm4 << 12) | (i << 11) | (imm3 << 8) | imm8;
                    return ThumbInstruction::MovWide(ThumbMovWideInstruction {
                        is_top,
                        rd: bit_field16(hw1, 11, 8) as usize,
                        imm16: imm16 as u16,
                    });
                }
                if op_field == 0b111100 || op_field == 0b110100 {
                    // UBFX / SBFX
                    let imm3 = bit_field16(hw1, 14, 12) as i32;
                    let imm2 = bit_field16(hw1, 7, 6) as i32;
                    let lsb = (imm3 << 2) | imm2;
                    let width_minus_1 = bit_field16(hw1, 4, 0) as i32;
                    return ThumbInstruction::BitFieldExtract(ThumbBitFieldExtractInstruction {
                        signed: op_field == 0b110100,
                        rd: bit_field16(hw1, 11, 8) as usize,
                        rn: bit_field16(hw0, 3, 0) as usize,
                        lsb,
                        width: width_minus_1 + 1,
                    });
                }
                if op_field == 0b100000 || op_field == 0b101010 {
                    // ADDW/SUBW; Rn == 1111 is ADR
                    let subtract = op_field == 0b101010;
                    let rn = bit_field16(hw0, 3, 0);
                    let i: u32 = if bit16(hw0, 10) { 1 } else { 0 };
                    let imm3 = bit_field16(hw1, 14, 12) as u32;
                    let imm8 = bit_field16(hw1, 7, 0) as u32;
                    let imm12 = (i << 11) | (imm3 << 8) | imm8;
                    if rn == 0b1111 {
                        return ThumbInstruction::Adr(ThumbAdrInstruction {
                            rd: bit_field16(hw1, 11, 8) as usize,
                            imm12: imm12 as u16,
                            subtract,
                        });
                    }
                    return ThumbInstruction::AddWide(ThumbAddWideInstruction {
                        rd: bit_field16(hw1, 11, 8) as usize,
                        rn: rn as usize,
                        imm12: imm12 as u16,
                        subtract,
                    });
                }
                if op_field == 0b110110 {
                    // BFI/BFC
                    let msb = bit_field16(hw1, 4, 0) as i32;
                    let lsb = ((bit_field16(hw1, 14, 12) as i32) << 2)
                        | bit_field16(hw1, 7, 6) as i32;
                    if msb < lsb {
                        return ThumbInstruction::Unsupported {
                            raw_halfword: hw0,
                            second_halfword: Some(hw1),
                        };
                    }
                    let rn = bit_field16(hw0, 3, 0);
                    return ThumbInstruction::BitFieldInsert(ThumbBitFieldInsertInstruction {
                        rd: bit_field16(hw1, 11, 8) as usize,
                        source_register: if rn == 0b1111 { None } else { Some(rn as usize) },
                        lsb,
                        width: msb - lsb + 1,
                    });
                }
                return ThumbInstruction::Unsupported {
                    raw_halfword: hw0,
                    second_halfword: Some(hw1),
                };
            }

            let Some(op) = ThumbModifiedImmediateOp::from_bits(bit_field16(hw0, 8, 5) as u32)
            else {
                return ThumbInstruction::Unsupported {
                    raw_halfword: hw0,
                    second_halfword: Some(hw1),
                };
            };
            let i: u32 = if bit16(hw0, 10) { 1 } else { 0 };
            let imm3 = bit_field16(hw1, 14, 12) as u32;
            let imm8 = bit_field16(hw1, 7, 0) as u32;
            let imm32 = Self::expand_modified_immediate(i, imm3, imm8);
            let is_rotated = (i << 1) | (imm3 >> 2) != 0;
            return ThumbInstruction::DataProcessingImmediate(
                ThumbDataProcessingImmediateInstruction {
                    op,
                    set_flags: bit16(hw0, 4),
                    rn: bit_field16(hw0, 3, 0) as usize,
                    rd: bit_field16(hw1, 11, 8) as usize,
                    imm32,
                    immediate_carry_out: if is_rotated { Some(bit(imm32, 31)) } else { None },
                },
            );
        }

        // Branch/misc family.
        let branch_kind = bit_field16(hw1, 15, 14);
        if branch_kind == 0b11 {
            let switches_to_arm = !bit16(hw1, 12);
            let offset = Self::decode_bl_offset(hw0, hw1);
            return ThumbInstruction::BranchLink(ThumbBranchLinkInstruction {
                switches_to_arm,
                signed_offset: offset,
            });
        }
        if branch_kind == 0b10 && bit16(hw1, 12) {
            let offset = Self::decode_bl_offset(hw0, hw1);
            return ThumbInstruction::BranchWide(ThumbBranchWideInstruction {
                condition: ArmCondition::Always,
                signed_offset: offset,
            });
        }
        if branch_kind == 0b10 && !bit16(hw1, 12) {
            let cond_bits = bit_field16(hw0, 9, 6);
            if cond_bits == 0b1110 || cond_bits == 0b1111 {
                if hw0 == 0xF3BF
                    && bit_field16(hw1, 15, 8) == 0x8F
                    && (0b0100..=0b0110).contains(&bit_field16(hw1, 7, 4))
                {
                    return ThumbInstruction::MemoryBarrier;
                }
                if hw0 == 0xF3BF && hw1 == 0x8F2F {
                    return ThumbInstruction::ClearExclusive;
                }
                if hw0 == 0xF3AF && hw1 & 0xD700 == 0x8000 {
                    if hw1 & 0xFF <= 4 {
                        if let Some(hint) = ProcessorHint::from_bits((hw1 & 0xFF) as u32) {
                            return ThumbInstruction::Hint(hint);
                        }
                    }
                    return ThumbInstruction::Unsupported {
                        raw_halfword: hw0,
                        second_halfword: Some(hw1),
                    };
                }
                return ThumbInstruction::Unsupported {
                    raw_halfword: hw0,
                    second_halfword: Some(hw1),
                };
            }
            let offset = Self::decode_conditional_bw_offset(hw0, hw1);
            return ThumbInstruction::BranchWide(ThumbBranchWideInstruction {
                condition: ArmCondition::from_bits(cond_bits as u32),
                signed_offset: offset,
            });
        }

        ThumbInstruction::Unsupported {
            raw_halfword: hw0,
            second_halfword: Some(hw1),
        }
    }

    fn decode_bl_offset(hw0: u16, hw1: u16) -> i32 {
        let s: u32 = if bit16(hw0, 10) { 1 } else { 0 };
        let imm10 = bit_field16(hw0, 9, 0) as u32;
        let j1: u32 = if bit16(hw1, 13) { 1 } else { 0 };
        let j2: u32 = if bit16(hw1, 11) { 1 } else { 0 };
        let imm11 = bit_field16(hw1, 10, 0) as u32;
        let i1 = 1 - (j1 ^ s);
        let i2 = 1 - (j2 ^ s);
        let mut imm25 = (s << 24) | (i1 << 23) | (i2 << 22) | (imm10 << 12) | (imm11 << 1);
        if s != 0 {
            imm25 = imm25.wrapping_sub(1 << 25);
        }
        imm25 as i32
    }

    fn decode_conditional_bw_offset(hw0: u16, hw1: u16) -> i32 {
        let s: u32 = if bit16(hw0, 10) { 1 } else { 0 };
        let imm6 = bit_field16(hw0, 5, 0) as u32;
        let j1: u32 = if bit16(hw1, 13) { 1 } else { 0 };
        let j2: u32 = if bit16(hw1, 11) { 1 } else { 0 };
        let imm11 = bit_field16(hw1, 10, 0) as u32;
        let mut imm21 = (s << 20) | (j2 << 19) | (j1 << 18) | (imm6 << 12) | (imm11 << 1);
        if s != 0 {
            imm21 = imm21.wrapping_sub(1 << 21);
        }
        imm21 as i32
    }

    /// Thumb-2's "modified immediate" 12-bit encoding (`i:imm3:imm8`).
    pub fn expand_modified_immediate(i: u32, imm3: u32, imm8: u32) -> u32 {
        let top2 = (i << 1) | (imm3 >> 2);
        if top2 == 0 {
            let selector = imm3 & 0b11;
            return match selector {
                0b00 => imm8,
                0b01 => (imm8 << 16) | imm8,
                0b10 => (imm8 << 24) | (imm8 << 8),
                _ => (imm8 << 24) | (imm8 << 16) | (imm8 << 8) | imm8,
            };
        }
        let rotate_amount = (i << 4) | (imm3 << 1) | (imm8 >> 7);
        let unrotated: u32 = 0x80 | (imm8 & 0x7F);
        ShifterOperand::rotate_right(unrotated, rotate_amount)
    }
}
