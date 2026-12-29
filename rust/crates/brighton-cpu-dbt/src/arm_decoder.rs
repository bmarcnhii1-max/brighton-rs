//! `ARMDecoder`, ported from `engine/cpu/armv7/ARMDecoder.swift`.

use crate::arm_instruction::*;
use crate::bits::BitField32;
use crate::media::MediaDecoder;
use crate::neon::NEONDecoder;
use crate::shifter::{ARMCondition, ShiftType, ShifterOperand};
use crate::vfp::VFPDecoder;

pub struct ARMDecoder;

fn exclusive_access_size(op: u32) -> Option<usize> {
    match op {
        0b100 => Some(4),
        0b110 => Some(1),
        0b111 => Some(2),
        _ => None,
    }
}

impl ARMDecoder {
    pub fn decode(word: u32) -> ARMInstruction {
        let cond_bits = word.bit_field(31, 28);
        if cond_bits == 0b1111 {
            return Self::decode_unconditional_space(word);
        }
        let condition = ARMCondition::from_raw_bits(cond_bits);
        match word.bit_field(27, 26) {
            0b00 => Self::decode_data_processing_block(word, condition),
            0b01 => Self::decode_load_store_block(word, condition),
            0b10 => Self::decode_branch_or_block_transfer(word, condition),
            _ => Self::decode_coprocessor_block(word, condition),
        }
    }

    fn decode_data_processing_block(word: u32, condition: ARMCondition) -> ARMInstruction {
        if word.bit_field(27, 4) == 0x12_FFF1 || word.bit_field(27, 4) == 0x12_FFF3 {
            return ARMInstruction::BranchExchange(BranchExchangeInstruction {
                condition,
                link: word.bit_field(27, 4) == 0x12_FFF3,
                rm: word.bit_field(3, 0) as usize,
            });
        }

        if word.bit_field(27, 20) == 0b0011_0000 || word.bit_field(27, 20) == 0b0011_0100 {
            let imm16 = ((word.bit_field(19, 16) << 12) | word.bit_field(11, 0)) as u16;
            return ARMInstruction::MovWide(MovWideInstruction {
                condition,
                is_top: word.bit(22),
                rd: word.bit_field(15, 12) as usize,
                imm16,
            });
        }

        let immediate_operand = word.bit(25);

        if word & 0x0FB0_0FF0 == 0x0100_0090 {
            let rd = word.bit_field(15, 12) as usize;
            let rn = word.bit_field(19, 16) as usize;
            let rm = word.bit_field(3, 0) as usize;
            if rd == 15 || rn == 15 || rm == 15 || rn == rd || rn == rm {
                return ARMInstruction::Undefined { raw_word: word };
            }
            return ARMInstruction::Swap(SwapInstruction {
                condition,
                rd,
                rn,
                rm,
                is_byte: word.bit(22),
            });
        }

        if !immediate_operand && word.bit(4) && word.bit(7) {
            let sh = word.bit_field(6, 5);
            if sh == 0 {
                // Synchronization primitives
                if word.bit_field(27, 24) == 0b0001
                    && word.bit(23)
                    && word.bit(20)
                    && word.bit_field(11, 8) == 0b1111
                    && word.bit_field(3, 0) == 0b1111
                {
                    let rt = word.bit_field(15, 12) as usize;
                    let rn = word.bit_field(19, 16) as usize;
                    if word.bit_field(23, 21) == 0b101 {
                        return ARMInstruction::LoadExclusiveDouble(LoadExclusiveDoubleInstruction {
                            condition,
                            rt,
                            rt2: rt + 1,
                            rn,
                        });
                    }
                    if let Some(size) = exclusive_access_size(word.bit_field(23, 21)) {
                        return ARMInstruction::LoadExclusive(LoadExclusiveInstruction {
                            condition,
                            rt,
                            rn,
                            size,
                            offset: 0,
                        });
                    }
                }
                if word.bit_field(27, 24) == 0b0001
                    && word.bit(23)
                    && !word.bit(20)
                    && word.bit_field(11, 4) == 0b1111_1001
                {
                    let rd = word.bit_field(15, 12) as usize;
                    let rt = word.bit_field(3, 0) as usize;
                    let rn = word.bit_field(19, 16) as usize;
                    if word.bit_field(23, 21) == 0b101 {
                        return ARMInstruction::StoreExclusiveDouble(StoreExclusiveDoubleInstruction {
                            condition,
                            rd,
                            rt,
                            rt2: rt + 1,
                            rn,
                        });
                    }
                    if let Some(size) = exclusive_access_size(word.bit_field(23, 21)) {
                        return ARMInstruction::StoreExclusive(StoreExclusiveInstruction {
                            condition,
                            rd,
                            rt,
                            rn,
                            size,
                            offset: 0,
                        });
                    }
                }
                if word.bit_field(27, 24) == 0 && word.bit_field(7, 4) == 0b1001 {
                    let op = word.bit_field(23, 20);
                    let kind = match op {
                        0b0000 | 0b0001 => MultiplyInstructionKind::Mul,
                        0b0010 | 0b0011 => MultiplyInstructionKind::Mla,
                        0b0100 => MultiplyInstructionKind::Umaal,
                        0b0110 => MultiplyInstructionKind::Mls,
                        0b1000 | 0b1001 => MultiplyInstructionKind::Umull,
                        0b1010 | 0b1011 => MultiplyInstructionKind::Umlal,
                        0b1100 | 0b1101 => MultiplyInstructionKind::Smull,
                        0b1110 | 0b1111 => MultiplyInstructionKind::Smlal,
                        _ => return ARMInstruction::Undefined { raw_word: word },
                    };
                    return ARMInstruction::Multiply(MultiplyInstruction {
                        condition,
                        kind,
                        set_flags: op & 1 == 1 && kind != MultiplyInstructionKind::Umaal,
                        rd: word.bit_field(19, 16) as usize,
                        ra: word.bit_field(15, 12) as usize,
                        rm: word.bit_field(3, 0) as usize,
                        rs: word.bit_field(11, 8) as usize,
                    });
                }
                return ARMInstruction::Unsupported { raw_word: word };
            }
            let is_load = word.bit(20);
            let offset: HalfwordTransferOffset;
            if word.bit(22) {
                offset = HalfwordTransferOffset::Immediate(
                    (word.bit_field(11, 8) << 4) | word.bit_field(3, 0),
                );
            } else {
                if word.bit_field(11, 8) != 0 {
                    return ARMInstruction::Unsupported { raw_word: word };
                }
                offset = HalfwordTransferOffset::Register(word.bit_field(3, 0) as usize);
            }

            if !is_load && (sh == 0b10 || sh == 0b11) {
                if word.bit_field(15, 12) & 1 != 0 {
                    return ARMInstruction::Undefined { raw_word: word };
                }
                return ARMInstruction::LoadStoreDual(LoadStoreDualInstruction {
                    condition,
                    is_load: sh == 0b10,
                    pre_indexed: word.bit(24),
                    add_offset: word.bit(23),
                    writeback: word.bit(21),
                    rn: word.bit_field(19, 16) as usize,
                    rt: word.bit_field(15, 12) as usize,
                    offset,
                });
            }

            let kind = if sh == 0b01 {
                HalfwordTransferKind::UnsignedHalfword
            } else if sh == 0b10 {
                HalfwordTransferKind::SignedByte
            } else {
                HalfwordTransferKind::SignedHalfword
            };
            if !(is_load || kind == HalfwordTransferKind::UnsignedHalfword) {
                return ARMInstruction::Unsupported { raw_word: word };
            }

            return ARMInstruction::HalfwordDataTransfer(HalfwordDataTransferInstruction {
                condition,
                is_load,
                kind,
                pre_indexed: word.bit(24),
                add_offset: word.bit(23),
                writeback: word.bit(21),
                rn: word.bit_field(19, 16) as usize,
                rd: word.bit_field(15, 12) as usize,
                offset,
            });
        }

        let op = match DataProcessingOp::from_raw(word.bit_field(24, 21) as u8) {
            Some(op) => op,
            None => return ARMInstruction::Undefined { raw_word: word },
        };
        let set_flags = word.bit(20);
        let rn = word.bit_field(19, 16) as usize;
        let rd = word.bit_field(15, 12) as usize;

        if !set_flags && op.is_comparison() {
            if word.bit_field(27, 20) == 0x16
                && word.bit_field(19, 16) == 0b1111
                && word.bit_field(11, 4) == 0b1111_0001
            {
                return ARMInstruction::Clz(ClzInstruction {
                    condition,
                    rd,
                    rm: word.bit_field(3, 0) as usize,
                });
            }

            if !immediate_operand
                && ((word.bit(7) && !word.bit(4)) || word.bit_field(7, 4) == 0b0101)
            {
                if let Some(media) = MediaDecoder::decode_miscellaneous(word, condition) {
                    return media;
                }
            }

            let is_spsr = word.bit(22);
            if word.bit(21) {
                let field_mask = word.bit_field(19, 16) as u8;
                if immediate_operand && !is_spsr && field_mask == 0 {
                    if word.bit_field(15, 8) != 0xF0 {
                        return ARMInstruction::Unsupported { raw_word: word };
                    }
                    let hint = match ProcessorHint::from_raw(word.bit_field(7, 0) as u16) {
                        Some(hint) => hint,
                        None => return ARMInstruction::Unsupported { raw_word: word },
                    };
                    return ARMInstruction::Hint(HintInstruction { condition, hint });
                }
                let source: MSRSource;
                if immediate_operand {
                    let rotate_amount = word.bit_field(11, 8) * 2;
                    let imm8 = word.bit_field(7, 0);
                    source = MSRSource::Immediate(ShifterOperand::rotate_right(imm8, rotate_amount));
                } else {
                    if word.bit_field(11, 4) != 0 {
                        return ARMInstruction::Unsupported { raw_word: word };
                    }
                    source = MSRSource::Register(word.bit_field(3, 0) as usize);
                }
                return ARMInstruction::MoveToStatusRegister(MSRInstruction {
                    condition,
                    is_spsr,
                    field_mask,
                    source,
                });
            } else {
                if immediate_operand
                    || word.bit_field(19, 16) != 0b1111
                    || word.bit_field(11, 0) != 0
                {
                    return ARMInstruction::Unsupported { raw_word: word };
                }
                return ARMInstruction::MoveFromStatusRegister(MRSInstruction {
                    condition,
                    is_spsr,
                    rd,
                });
            }
        }

        let operand2: ShifterOperand;
        if immediate_operand {
            let rotate_amount = word.bit_field(11, 8) * 2;
            let imm8 = word.bit_field(7, 0);
            let rotated = ShifterOperand::rotate_right(imm8, rotate_amount);
            let forced_carry_out = if rotate_amount == 0 { None } else { Some(rotated.bit(31)) };
            operand2 = ShifterOperand::Immediate { value: rotated, forced_carry_out };
        } else {
            if word.bit(4) {
                if word.bit(7) {
                    return ARMInstruction::Unsupported { raw_word: word };
                }
                let shift_type = match ShiftType::from_raw(word.bit_field(6, 5) as u8) {
                    Some(shift_type) => shift_type,
                    None => return ARMInstruction::Unsupported { raw_word: word },
                };
                operand2 = ShifterOperand::ShiftedRegisterByRegister {
                    rm: word.bit_field(3, 0) as usize,
                    shift_type,
                    rs: word.bit_field(11, 8) as usize,
                };
                return ARMInstruction::DataProcessing(DataProcessingInstruction {
                    condition,
                    op,
                    set_flags,
                    rn,
                    rd,
                    operand2,
                });
            }
            let shift_type = match ShiftType::from_raw(word.bit_field(6, 5) as u8) {
                Some(shift_type) => shift_type,
                None => return ARMInstruction::Unsupported { raw_word: word },
            };
            operand2 = ShifterOperand::ShiftedRegister {
                rm: word.bit_field(3, 0) as usize,
                shift_type,
                shift_amount: word.bit_field(11, 7) as u8,
            };
        }

        ARMInstruction::DataProcessing(DataProcessingInstruction {
            condition,
            op,
            set_flags,
            rn,
            rd,
            operand2,
        })
    }

    fn decode_load_store_block(word: u32, condition: ARMCondition) -> ARMInstruction {
        let offset: LoadStoreOffset;
        if word.bit(25) {
            if word.bit(4) {
                return Self::decode_media_instructions(word, condition);
            }
            let shift_type = match ShiftType::from_raw(word.bit_field(6, 5) as u8) {
                Some(shift_type) => shift_type,
                None => return ARMInstruction::Unsupported { raw_word: word },
            };
            offset = LoadStoreOffset::Register {
                rm: word.bit_field(3, 0) as usize,
                shift_type,
                shift_amount: word.bit_field(11, 7) as u8,
            };
        } else {
            offset = LoadStoreOffset::Immediate(word.bit_field(11, 0));
        }

        ARMInstruction::LoadStore(LoadStoreInstruction {
            condition,
            is_load: word.bit(20),
            is_byte: word.bit(22),
            pre_indexed: word.bit(24),
            add_offset: word.bit(23),
            writeback: word.bit(21),
            rn: word.bit_field(19, 16) as usize,
            rd: word.bit_field(15, 12) as usize,
            offset,
        })
    }

    fn decode_branch_or_block_transfer(word: u32, condition: ARMCondition) -> ARMInstruction {
        if !word.bit(25) {
            return ARMInstruction::BlockDataTransfer(BlockDataTransferInstruction {
                condition,
                is_load: word.bit(20),
                pre_indexed: word.bit(24),
                add_offset: word.bit(23),
                writeback: word.bit(21),
                rn: word.bit_field(19, 16) as usize,
                register_list: word.bit_field(15, 0) as u16,
                user_registers: word.bit(22),
            });
        }

        let imm24 = word.bit_field(23, 0);
        let sign_extended = if imm24.bit(23) { (imm24 | 0xFF00_0000) as i32 } else { imm24 as i32 };
        let signed_offset = sign_extended << 2;
        ARMInstruction::Branch(BranchInstruction {
            condition,
            link: word.bit(24),
            signed_offset,
        })
    }

    fn decode_media_instructions(word: u32, condition: ARMCondition) -> ARMInstruction {
        if word.bit_field(27, 20) == 0b0110_0110
            && word.bit_field(7, 5) == 0b111
            && word.bit_field(11, 8) == 0b1111
        {
            return ARMInstruction::Uqsub8(UQSub8Instruction {
                condition,
                rd: word.bit_field(15, 12) as usize,
                rn: word.bit_field(19, 16) as usize,
                rm: word.bit_field(3, 0) as usize,
            });
        }
        if word.bit_field(27, 20) == 0b0110_1011
            && word.bit_field(11, 8) == 0b1111
            && word.bit_field(7, 4) == 0b0011
            && word.bit_field(19, 16) == 0b1111
        {
            return ARMInstruction::Rev(RevInstruction {
                condition,
                rd: word.bit_field(15, 12) as usize,
                rm: word.bit_field(3, 0) as usize,
            });
        }
        if word.bit_field(27, 21) == 0b0111110 {
            let msb = word.bit_field(20, 16);
            let lsb = word.bit_field(11, 7);
            if msb < lsb {
                return ARMInstruction::Unsupported { raw_word: word };
            }
            let rn = word.bit_field(3, 0);
            return ARMInstruction::BitFieldInsert(BitFieldInsertInstruction {
                condition,
                rd: word.bit_field(15, 12) as usize,
                source_register: if rn == 0b1111 { None } else { Some(rn as usize) },
                lsb: lsb as usize,
                width: (msb - lsb + 1) as usize,
            });
        }
        if word.bit_field(27, 21) == 0b0111111
            && word.bit_field(6, 4) == 0b101
            && word.bit_field(11, 7) + word.bit_field(20, 16) < 32
        {
            let width_minus1 = word.bit_field(20, 16);
            return ARMInstruction::BitFieldExtract(BitFieldExtractInstruction {
                condition,
                rd: word.bit_field(15, 12) as usize,
                rn: word.bit_field(3, 0) as usize,
                lsb: word.bit_field(11, 7) as usize,
                width: (width_minus1 + 1) as usize,
            });
        }
        MediaDecoder::decode(word, condition)
            .unwrap_or(ARMInstruction::Unsupported { raw_word: word })
    }

    fn decode_coprocessor_block(word: u32, condition: ARMCondition) -> ARMInstruction {
        if word.bit_field(27, 25) == 0b110 && word.bit_field(11, 9) == 0b101 {
            return Self::decode_extension_register_load_store(word, condition);
        }

        if word.bit_field(27, 24) == 0b1111 {
            return ARMInstruction::SupervisorCall(SupervisorCallInstruction {
                condition,
                immediate: word.bit_field(23, 0),
            });
        }

        if word.bit_field(27, 24) == 0b1110 && !word.bit(4) && word.bit_field(11, 9) == 0b101 {
            return VFPDecoder::decode_data_processing(word, condition);
        }

        if !(word.bit_field(27, 24) == 0b1110 && word.bit(4)) {
            return ARMInstruction::Unsupported { raw_word: word };
        }

        ARMInstruction::CoprocessorRegisterTransfer(CoprocessorRegisterTransferInstruction {
            condition,
            is_load: word.bit(20),
            coprocessor: word.bit_field(11, 8) as usize,
            opc1: word.bit_field(23, 21) as usize,
            rt: word.bit_field(15, 12) as usize,
            crn: word.bit_field(19, 16) as usize,
            crm: word.bit_field(3, 0) as usize,
            opc2: word.bit_field(7, 5) as usize,
        })
    }

    fn decode_unconditional_space(word: u32) -> ARMInstruction {
        if word.bit_field(27, 24) == 0b0101
            && !word.bit(21)
            && word.bit(20)
            && word.bit_field(15, 12) == 0b1111
        {
            return ARMInstruction::MemoryBarrier;
        }

        if word & 0x0E5F_FFE0 == 0x084D_0500 {
            return ARMInstruction::StoreReturnState(StoreReturnStateInstruction {
                increment: word.bit(23),
                before: word.bit(24),
                writeback: word.bit(21),
                mode: word.bit_field(4, 0),
            });
        }
        if word & 0x0E50_FFFF == 0x0810_0A00 {
            return ARMInstruction::ReturnFromException(ReturnFromExceptionInstruction {
                increment: word.bit(23),
                before: word.bit(24),
                writeback: word.bit(21),
                rn: word.bit_field(19, 16) as usize,
            });
        }

        if word.bit_field(27, 25) == 0b101 {
            let h = word.bit(24);
            let imm24 = word.bit_field(23, 0);
            let sign_extended = if imm24.bit(23) { (imm24 | 0xFF00_0000) as i32 } else { imm24 as i32 };
            let signed_offset = (sign_extended << 2) | if h { 2 } else { 0 };
            return ARMInstruction::BranchLinkExchangeImmediate(BranchLinkExchangeImmediateInstruction {
                signed_offset,
            });
        }

        if word.bit_field(27, 20) == 0b0001_0000 {
            let imod = word.bit_field(19, 18);
            let mmod = word.bit(17);
            if !(imod == 0b10 || imod == 0b11 || mmod) {
                return ARMInstruction::Unsupported { raw_word: word };
            }
            return ARMInstruction::ChangeProcessorState(ChangeProcessorStateInstruction {
                enable: imod == 0b10,
                affects_abort: word.bit(8),
                affects_irq: word.bit(7),
                affects_fiq: word.bit(6),
                changes_mode: mmod,
                mode: word.bit_field(4, 0),
            });
        }

        if word.bit_field(27, 8) == 0x5_7FF0 {
            let barrier_kind = word.bit_field(7, 4);
            if barrier_kind == 0b0001 && word.bit_field(3, 0) == 0xF {
                return ARMInstruction::ClearExclusive;
            }
            if !(0b0100..=0b0110).contains(&barrier_kind) {
                return ARMInstruction::Unsupported { raw_word: word };
            }
            return ARMInstruction::MemoryBarrier;
        }

        if word.bit_field(31, 25) == 0b1111_001
            && word.bit(23)
            && word.bit_field(21, 19) == 0
            && !word.bit(7)
            && word.bit(4)
        {
            return Self::decode_neon_modified_immediate(word);
        }

        if word.bit_field(27, 23) == 0b01000 && !word.bit(20) {
            let register_count = match word.bit_field(11, 8) {
                0b0111 => 1,
                0b1010 => 2,
                0b0110 => 3,
                0b0010 => 4,
                _ => return NEONDecoder::decode_structure_load_store(word),
            };
            let rm = word.bit_field(3, 0);
            let writeback = match rm {
                0b1111 => ElementLoadStoreWriteback::None,
                0b1101 => ElementLoadStoreWriteback::ByTransferSize,
                _ => ElementLoadStoreWriteback::Register(rm as usize),
            };
            let d = if word.bit(22) { 1 << 4 } else { 0 };
            let first_register = (d | word.bit_field(15, 12)) as usize;
            if first_register + register_count > 32 {
                return ARMInstruction::Undefined { raw_word: word };
            }
            return ARMInstruction::ElementLoadStore(ElementLoadStoreInstruction {
                is_load: word.bit(21),
                rn: word.bit_field(19, 16) as usize,
                first_register,
                register_count,
                writeback,
            });
        }

        if word.bit_field(27, 23) == 0b01001 && !word.bit(20) {
            return NEONDecoder::decode_structure_load_store(word);
        }

        if word.bit_field(31, 23) == 0b1_1110_0111
            && word.bit_field(21, 20) == 0b11
            && word.bit_field(17, 16) == 0b00
            && word.bit_field(11, 9) == 0b000
            && !word.bit(4)
        {
            let group_size = match VREVGroupSize::from_raw(word.bit_field(8, 7) as u8) {
                Some(group_size) => group_size,
                None => return ARMInstruction::Unsupported { raw_word: word },
            };
            let size_field = word.bit_field(19, 18);
            if size_field == 0b11 {
                return ARMInstruction::Unsupported { raw_word: word };
            }
            let is_quad = word.bit(6);
            let d_field = ((if word.bit(22) { 1 << 4 } else { 0 }) | word.bit_field(15, 12)) as usize;
            let m_field = ((if word.bit(5) { 1 << 4 } else { 0 }) | word.bit_field(3, 0)) as usize;
            return ARMInstruction::ReverseElements(VREVInstruction {
                group_size,
                element_bits: 8 << size_field,
                vd: if is_quad { d_field >> 1 } else { d_field },
                vm: if is_quad { m_field >> 1 } else { m_field },
                is_quad,
            });
        }

        if word.bit_field(31, 25) == 0b1111_001
            && !word.bit(23)
            && word.bit_field(11, 8) == 0b0001
            && word.bit(4)
        {
            let is_quad = word.bit(6);
            let d_field = ((if word.bit(22) { 1 << 4 } else { 0 }) | word.bit_field(15, 12)) as usize;
            let n_field = ((if word.bit(7) { 1 << 4 } else { 0 }) | word.bit_field(19, 16)) as usize;
            let m_field = ((if word.bit(5) { 1 << 4 } else { 0 }) | word.bit_field(3, 0)) as usize;
            let vd = if is_quad { d_field >> 1 } else { d_field };
            let vn = if is_quad { n_field >> 1 } else { n_field };
            let vm = if is_quad { m_field >> 1 } else { m_field };
            if word.bit(24) && word.bit_field(21, 20) == 0b00 {
                return ARMInstruction::BitwiseExclusiveOr(VEORInstruction { vd, vn, vm, is_quad });
            }
            if !word.bit(24) && word.bit_field(21, 20) == 0b10 {
                return ARMInstruction::BitwiseOr(VORRInstruction { vd, vn, vm, is_quad });
            }
            return NEONDecoder::decode_data_processing(word);
        }

        if word.bit_field(31, 25) == 0b1111_001
            && !word.bit(23)
            && word.bit_field(11, 8) == 0b1000
            && !word.bit(24)
            && !word.bit(4)
        {
            let size = match ElementSize::from_raw(word.bit_field(21, 20) as u8) {
                Some(size) => size,
                None => return NEONDecoder::decode_data_processing(word),
            };
            let is_quad = word.bit(6);
            let d_field = ((if word.bit(22) { 1 << 4 } else { 0 }) | word.bit_field(15, 12)) as usize;
            let n_field = ((if word.bit(7) { 1 << 4 } else { 0 }) | word.bit_field(19, 16)) as usize;
            let m_field = ((if word.bit(5) { 1 << 4 } else { 0 }) | word.bit_field(3, 0)) as usize;
            return ARMInstruction::IntegerAdd(VADDInstruction {
                size,
                vd: if is_quad { d_field >> 1 } else { d_field },
                vn: if is_quad { n_field >> 1 } else { n_field },
                vm: if is_quad { m_field >> 1 } else { m_field },
                is_quad,
            });
        }

        if word.bit_field(31, 24) == 0b1111_0010
            && word.bit(23)
            && word.bit_field(21, 20) == 0b11
            && !word.bit(4)
        {
            let is_quad = word.bit(6);
            let d_field = ((if word.bit(22) { 1 << 4 } else { 0 }) | word.bit_field(15, 12)) as usize;
            let n_field = ((if word.bit(7) { 1 << 4 } else { 0 }) | word.bit_field(19, 16)) as usize;
            let m_field = ((if word.bit(5) { 1 << 4 } else { 0 }) | word.bit_field(3, 0)) as usize;
            return ARMInstruction::VectorExtract(VEXTInstruction {
                vd: if is_quad { d_field >> 1 } else { d_field },
                vn: if is_quad { n_field >> 1 } else { n_field },
                vm: if is_quad { m_field >> 1 } else { m_field },
                is_quad,
                byte_offset: word.bit_field(11, 8) as usize,
            });
        }

        if word.bit_field(31, 25) == 0b1111_001
            && word.bit(23)
            && word.bit(4)
            && !word.bit(7)
        {
            let opc = word.bit_field(11, 8);
            let unsigned = word.bit(24);
            let direction: ShiftDirection;
            if opc == 0b0101 && !unsigned {
                direction = ShiftDirection::Left;
            } else if opc == 0b0000 {
                direction = ShiftDirection::Right;
            } else {
                return NEONDecoder::decode_data_processing(word);
            }
            let imm6 = word.bit_field(21, 16) as usize;
            let element_bits: usize;
            if imm6 & 0b10_0000 != 0 {
                element_bits = 32;
            } else if imm6 & 0b01_0000 != 0 {
                element_bits = 16;
            } else if imm6 & 0b00_1000 != 0 {
                element_bits = 8;
            } else {
                return NEONDecoder::decode_data_processing(word);
            }
            let shift_amount = if direction == ShiftDirection::Left {
                imm6 - element_bits
            } else {
                2 * element_bits - imm6
            };
            let is_quad = word.bit(6);
            let d_field = ((if word.bit(22) { 1 << 4 } else { 0 }) | word.bit_field(15, 12)) as usize;
            let m_field = ((if word.bit(5) { 1 << 4 } else { 0 }) | word.bit_field(3, 0)) as usize;
            return ARMInstruction::VectorShiftImmediate(VectorShiftImmediateInstruction {
                direction,
                unsigned,
                element_bits,
                shift_amount,
                vd: if is_quad { d_field >> 1 } else { d_field },
                vm: if is_quad { m_field >> 1 } else { m_field },
                is_quad,
            });
        }

        if word.bit_field(31, 25) == 0b1111_001 {
            return NEONDecoder::decode_data_processing(word);
        }

        ARMInstruction::Unsupported { raw_word: word }
    }

    fn decode_neon_modified_immediate(word: u32) -> ARMInstruction {
        let op = word.bit(5);
        let cmode = word.bit_field(11, 8);
        let is_quad = word.bit(6);
        let vd = ((if word.bit(22) { 0b1_0000 } else { 0 }) | word.bit_field(15, 12)) as usize;
        if is_quad && vd & 1 == 1 {
            return ARMInstruction::Undefined { raw_word: word };
        }
        let imm8 = (if word.bit(24) { 0x80u32 } else { 0 })
            | (word.bit_field(18, 16) << 4)
            | word.bit_field(3, 0);
        let is_orr_or_bic_shape = cmode & 0b1001 == 0b0001 || cmode & 0b1101 == 0b1001;
        let operation: NEONModifiedImmediateOperation;
        if !op {
            operation = if is_orr_or_bic_shape {
                NEONModifiedImmediateOperation::Orr
            } else {
                NEONModifiedImmediateOperation::Move
            };
        } else if cmode == 0b1111 {
            return ARMInstruction::Undefined { raw_word: word };
        } else if cmode == 0b1110 {
            operation = NEONModifiedImmediateOperation::Move;
        } else {
            operation = if is_orr_or_bic_shape {
                NEONModifiedImmediateOperation::Bic
            } else {
                NEONModifiedImmediateOperation::MoveNot
            };
        }
        ARMInstruction::NeonModifiedImmediate(NEONModifiedImmediateInstruction {
            operation,
            vd,
            is_quad,
            imm64: Self::advanced_simd_expand_immediate(op, cmode, imm8),
        })
    }

    /// `AdvSIMDExpandImm`
    pub fn advanced_simd_expand_immediate(op: bool, cmode: u32, imm8: u32) -> u64 {
        let replicate32 = |value: u32| -> u64 { u64::from(value) | (u64::from(value) << 32) };
        let replicate16 = |value: u32| -> u64 {
            let v = u64::from(value & 0xFFFF);
            v | (v << 16) | (v << 32) | (v << 48)
        };
        match cmode >> 1 {
            0b000 => replicate32(imm8),
            0b001 => replicate32(imm8 << 8),
            0b010 => replicate32(imm8 << 16),
            0b011 => replicate32(imm8 << 24),
            0b100 => replicate16(imm8),
            0b101 => replicate16(imm8 << 8),
            0b110 => replicate32(if cmode & 1 == 0 {
                (imm8 << 8) | 0xFF
            } else {
                (imm8 << 16) | 0xFFFF
            }),
            _ => {
                if cmode & 1 == 0 && !op {
                    u64::from(imm8) * 0x0101_0101_0101_0101
                } else if cmode & 1 == 0 {
                    let mut result: u64 = 0;
                    for bit in 0..8u32 {
                        if imm8 & (1 << bit) != 0 {
                            result |= 0xFFu64 << (u64::from(bit) * 8);
                        }
                    }
                    result
                } else {
                    let b6 = (imm8 >> 6) & 1;
                    let imm32 = ((imm8 >> 7) & 1) << 31
                        | (b6 ^ 1) << 30
                        | (if b6 == 1 { 0b11111 } else { 0 }) << 25
                        | (imm8 & 0x3F) << 19;
                    replicate32(imm32)
                }
            }
        }
    }

    fn decode_extension_register_load_store(word: u32, condition: ARMCondition) -> ARMInstruction {
        let p = word.bit(24);
        let u = word.bit(23);
        let d = word.bit(22);
        let w = word.bit(21);
        let l = word.bit(20);
        let is_double = word.bit(8);
        let vd = word.bit_field(15, 12) as usize;
        let rn = word.bit_field(19, 16) as usize;
        let imm8 = word.bit_field(7, 0) as usize;
        let first_register = if is_double {
            (if d { 16 } else { 0 }) | vd
        } else {
            (vd << 1) | usize::from(d)
        };

        if !p && !u {
            if !(d && !w && word.bit_field(7, 6) == 0 && word.bit(4)) {
                return ARMInstruction::Undefined { raw_word: word };
            }
            let m = word.bit(5);
            let vm = word.bit_field(3, 0) as usize;
            return ARMInstruction::VfpTwoRegisterTransfer(VFPTwoRegisterTransferInstruction {
                condition,
                to_core: l,
                is_double,
                rt: vd,
                rt2: rn,
                extension_register: if is_double {
                    (if m { 16 } else { 0 }) | vm
                } else {
                    (vm << 1) | usize::from(m)
                },
            });
        }

        let addressing: ExtensionRegisterLoadStoreAddressing;
        let mut register_count = if is_double { imm8 / 2 } else { imm8 };
        let mut word_count = imm8;
        if p && !w {
            addressing = ExtensionRegisterLoadStoreAddressing::Offset {
                offset: (imm8 as u32) * 4,
                add: u,
            };
            register_count = 1;
            word_count = if is_double { 2 } else { 1 };
        } else if !p && u {
            addressing = ExtensionRegisterLoadStoreAddressing::IncrementAfter { writeback: w };
        } else if p && !u && w {
            addressing = ExtensionRegisterLoadStoreAddressing::DecrementBefore;
        } else {
            return ARMInstruction::Undefined { raw_word: word };
        }
        if !(register_count > 0 && first_register + register_count <= 32) {
            return ARMInstruction::Unsupported { raw_word: word };
        }

        ARMInstruction::ExtensionRegisterLoadStore(ExtensionRegisterLoadStoreInstruction {
            condition,
            is_load: l,
            is_double,
            rn,
            first_register,
            register_count,
            word_count,
            addressing,
        })
    }
}

