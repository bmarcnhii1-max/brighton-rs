//! ARM-state instruction decoder, ported from `ARMDecoder.swift`.

use super::arm_instruction::*;
use super::bits::{bit, bit_field};
use super::condition::ArmCondition;
use super::media_decoder::MediaDecoder;
use super::neon_instruction::NeonDecoder;
use super::shifter::{ShiftType, ShifterOperand};
use super::vfp_decoder::VfpDecoder;

pub struct ArmDecoder;

impl ArmDecoder {
    pub fn decode(word: u32) -> ArmInstruction {
        let cond_bits = bit_field(word, 31, 28);
        if cond_bits == 0b1111 {
            // Not "never execute"; ARMv6+ repurposes this as the
            // "unconditional instruction extension" space.
            return Self::decode_unconditional_space(word);
        }
        let condition = ArmCondition::from_bits(cond_bits);
        match bit_field(word, 27, 26) {
            0b00 => Self::decode_data_processing_block(word, condition),
            0b01 => Self::decode_load_store_block(word, condition),
            0b10 => Self::decode_branch_or_block_transfer(word, condition),
            _ => Self::decode_coprocessor_block(word, condition),
        }
    }

    /// The LDREX/STREX family's bits[23:21]: word, byte, halfword.
    fn exclusive_access_size(op: u32) -> Option<usize> {
        match op {
            0b100 => Some(4),
            0b110 => Some(1),
            0b111 => Some(2),
            _ => None,
        }
    }

    fn decode_data_processing_block(word: u32, condition: ArmCondition) -> ArmInstruction {
        // BX Rm / BLX Rm
        if bit_field(word, 27, 4) == 0x12_FFF1 || bit_field(word, 27, 4) == 0x12_FFF3 {
            return ArmInstruction::BranchExchange(BranchExchangeInstruction {
                condition,
                link: bit_field(word, 27, 4) == 0x12_FFF3,
                rm: bit_field(word, 3, 0) as usize,
            });
        }

        // MOVW/MOVT (ARMv6T2+)
        if bit_field(word, 27, 20) == 0b0011_0000 || bit_field(word, 27, 20) == 0b0011_0100 {
            let imm16 = ((bit_field(word, 19, 16) << 12) | bit_field(word, 11, 0)) as u16;
            return ArmInstruction::MovWide(MovWideInstruction {
                condition,
                is_top: bit(word, 22),
                rd: bit_field(word, 15, 12) as usize,
                imm16,
            });
        }

        let immediate_operand = bit(word, 25);

        // SWP/SWPB
        if word & 0x0FB0_0FF0 == 0x0100_0090 {
            let rd = bit_field(word, 15, 12) as usize;
            let rn = bit_field(word, 19, 16) as usize;
            let rm = bit_field(word, 3, 0) as usize;
            if rd == 15 || rn == 15 || rm == 15 || rn == rd || rn == rm {
                return ArmInstruction::Undefined { raw_word: word };
            }
            return ArmInstruction::Swap(SwapInstruction {
                condition,
                rd,
                rn,
                rm,
                is_byte: bit(word, 22),
            });
        }

        if !immediate_operand && bit(word, 4) && bit(word, 7) {
            // Multiply / extra-load-store space.
            let sh = bit_field(word, 6, 5);
            if sh == 0 {
                // Synchronization primitives: LDREX/STREX family.
                if bit_field(word, 27, 24) == 0b0001
                    && bit(word, 23)
                    && bit(word, 20)
                    && bit_field(word, 11, 8) == 0b1111
                    && bit_field(word, 3, 0) == 0b1111
                {
                    let rt = bit_field(word, 15, 12) as usize;
                    let rn = bit_field(word, 19, 16) as usize;
                    if bit_field(word, 23, 21) == 0b101 {
                        return ArmInstruction::LoadExclusiveDouble(LoadExclusiveDoubleInstruction {
                            condition,
                            rt,
                            rt2: rt + 1,
                            rn,
                        });
                    }
                    if let Some(size) = Self::exclusive_access_size(bit_field(word, 23, 21)) {
                        return ArmInstruction::LoadExclusive(LoadExclusiveInstruction {
                            condition,
                            rt,
                            rn,
                            size,
                            offset: 0,
                        });
                    }
                }
                if bit_field(word, 27, 24) == 0b0001
                    && bit(word, 23)
                    && !bit(word, 20)
                    && bit_field(word, 11, 4) == 0b1111_1001
                {
                    let rd = bit_field(word, 15, 12) as usize;
                    let rt = bit_field(word, 3, 0) as usize;
                    let rn = bit_field(word, 19, 16) as usize;
                    if bit_field(word, 23, 21) == 0b101 {
                        return ArmInstruction::StoreExclusiveDouble(StoreExclusiveDoubleInstruction {
                            condition,
                            rd,
                            rt,
                            rt2: rt + 1,
                            rn,
                        });
                    }
                    if let Some(size) = Self::exclusive_access_size(bit_field(word, 23, 21)) {
                        return ArmInstruction::StoreExclusive(StoreExclusiveInstruction {
                            condition,
                            rd,
                            rt,
                            rn,
                            size,
                            offset: 0,
                        });
                    }
                }
                if bit_field(word, 27, 24) == 0 && bit_field(word, 7, 4) == 0b1001 {
                    // Multiply family.
                    let op = bit_field(word, 23, 20);
                    let kind = match op {
                        0b0000 | 0b0001 => MultiplyKind::Mul,
                        0b0010 | 0b0011 => MultiplyKind::Mla,
                        0b0100 => MultiplyKind::Umaal,
                        0b0110 => MultiplyKind::Mls,
                        0b1000 | 0b1001 => MultiplyKind::Umull,
                        0b1010 | 0b1011 => MultiplyKind::Umlal,
                        0b1100 | 0b1101 => MultiplyKind::Smull,
                        0b1110 | 0b1111 => MultiplyKind::Smlal,
                        _ => return ArmInstruction::Undefined { raw_word: word },
                    };
                    return ArmInstruction::Multiply(MultiplyInstruction {
                        condition,
                        kind,
                        set_flags: op & 1 == 1 && kind != MultiplyKind::Umaal,
                        rd: bit_field(word, 19, 16) as usize,
                        ra: bit_field(word, 15, 12) as usize,
                        rm: bit_field(word, 3, 0) as usize,
                        rs: bit_field(word, 11, 8) as usize,
                    });
                }
                return ArmInstruction::Unsupported { raw_word: word };
            }
            let is_load = bit(word, 20);

            let offset: HalfwordTransferOffset = if bit(word, 22) {
                HalfwordTransferOffset::Immediate(
                    (bit_field(word, 11, 8) << 4) | bit_field(word, 3, 0),
                )
            } else {
                if bit_field(word, 11, 8) != 0 {
                    return ArmInstruction::Unsupported { raw_word: word };
                }
                HalfwordTransferOffset::Register(bit_field(word, 3, 0) as usize)
            };

            if !is_load && (sh == 0b10 || sh == 0b11) {
                // LDRD/STRD
                if bit_field(word, 15, 12) & 1 != 0 {
                    return ArmInstruction::Undefined { raw_word: word };
                }
                return ArmInstruction::LoadStoreDual(LoadStoreDualInstruction {
                    condition,
                    is_load: sh == 0b10,
                    pre_indexed: bit(word, 24),
                    add_offset: bit(word, 23),
                    writeback: bit(word, 21),
                    rn: bit_field(word, 19, 16) as usize,
                    rt: bit_field(word, 15, 12) as usize,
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
            if !is_load && kind != HalfwordTransferKind::UnsignedHalfword {
                return ArmInstruction::Unsupported { raw_word: word };
            }

            return ArmInstruction::HalfwordDataTransfer(HalfwordDataTransferInstruction {
                condition,
                is_load,
                kind,
                pre_indexed: bit(word, 24),
                add_offset: bit(word, 23),
                writeback: bit(word, 21),
                rn: bit_field(word, 19, 16) as usize,
                rd: bit_field(word, 15, 12) as usize,
                offset,
            });
        }

        let Some(op) = DataProcessingOp::from_bits(bit_field(word, 24, 21)) else {
            return ArmInstruction::Undefined { raw_word: word };
        };

        let set_flags = bit(word, 20);
        let rn = bit_field(word, 19, 16) as usize;
        let rd = bit_field(word, 15, 12) as usize;

        if !set_flags && op.is_comparison() {
            // CLZ
            if bit_field(word, 27, 20) == 0x16
                && bit_field(word, 19, 16) == 0b1111
                && bit_field(word, 11, 4) == 0b1111_0001
            {
                return ArmInstruction::Clz(ClzInstruction {
                    condition,
                    rd,
                    rm: bit_field(word, 3, 0) as usize,
                });
            }

            // Halfword multiplies and QADD/QSUB/QDADD/QDSUB.
            if (!immediate_operand && (bit(word, 7) && !bit(word, 4)))
                || bit_field(word, 7, 4) == 0b0101
            {
                if let Some(media) = MediaDecoder::decode_miscellaneous(word, condition) {
                    return media;
                }
            }

            // MRS/MSR
            let is_spsr = bit(word, 22);
            if bit(word, 21) {
                let field_mask = bit_field(word, 19, 16) as u8;
                // Empty-mask CPSR MSR (immediate) is the hint space.
                if immediate_operand && !is_spsr && field_mask == 0 {
                    if bit_field(word, 15, 8) != 0xF0 {
                        return ArmInstruction::Unsupported { raw_word: word };
                    }
                    let Some(hint) = ProcessorHint::from_bits(bit_field(word, 7, 0)) else {
                        return ArmInstruction::Unsupported { raw_word: word };
                    };
                    return ArmInstruction::Hint(HintInstruction { condition, hint });
                }
                let source: MsrSource = if immediate_operand {
                    let rotate_amount = bit_field(word, 11, 8) * 2;
                    let imm8 = bit_field(word, 7, 0);
                    MsrSource::Immediate(ShifterOperand::rotate_right(imm8, rotate_amount))
                } else {
                    if bit_field(word, 11, 4) != 0 {
                        return ArmInstruction::Unsupported { raw_word: word };
                    }
                    MsrSource::Register(bit_field(word, 3, 0) as usize)
                };
                return ArmInstruction::MoveToStatusRegister(MsrInstruction {
                    condition,
                    is_spsr,
                    field_mask,
                    source,
                });
            } else {
                if immediate_operand
                    || bit_field(word, 19, 16) != 0b1111
                    || bit_field(word, 11, 0) != 0
                {
                    return ArmInstruction::Unsupported { raw_word: word };
                }
                return ArmInstruction::MoveFromStatusRegister(MrsInstruction {
                    condition,
                    is_spsr,
                    rd,
                });
            }
        }

        let operand2: ShifterOperand;
        if immediate_operand {
            let rotate_amount = bit_field(word, 11, 8) * 2;
            let imm8 = bit_field(word, 7, 0);
            let rotated = ShifterOperand::rotate_right(imm8, rotate_amount);
            let forced_carry_out = if rotate_amount == 0 {
                None
            } else {
                Some(bit(rotated, 31))
            };
            operand2 = ShifterOperand::Immediate {
                value: rotated,
                forced_carry_out,
            };
        } else {
            if bit(word, 4) {
                if bit(word, 7) {
                    return ArmInstruction::Unsupported { raw_word: word };
                }
                let Some(shift_type) = ShiftType::from_bits(bit_field(word, 6, 5)) else {
                    return ArmInstruction::Unsupported { raw_word: word };
                };
                operand2 = ShifterOperand::ShiftedRegisterByRegister {
                    rm: bit_field(word, 3, 0) as usize,
                    shift_type,
                    rs: bit_field(word, 11, 8) as usize,
                };
                return ArmInstruction::DataProcessing(DataProcessingInstruction {
                    condition,
                    op,
                    set_flags,
                    rn,
                    rd,
                    operand2,
                });
            }
            let Some(shift_type) = ShiftType::from_bits(bit_field(word, 6, 5)) else {
                return ArmInstruction::Unsupported { raw_word: word };
            };
            operand2 = ShifterOperand::ShiftedRegister {
                rm: bit_field(word, 3, 0) as usize,
                shift_type,
                shift_amount: bit_field(word, 11, 7) as u8,
            };
        }

        ArmInstruction::DataProcessing(DataProcessingInstruction {
            condition,
            op,
            set_flags,
            rn,
            rd,
            operand2,
        })
    }

    fn decode_load_store_block(word: u32, condition: ArmCondition) -> ArmInstruction {
        let offset: LoadStoreOffset;
        if bit(word, 25) {
            if bit(word, 4) {
                return Self::decode_media_instructions(word, condition);
            }
            let Some(shift_type) = ShiftType::from_bits(bit_field(word, 6, 5)) else {
                return ArmInstruction::Unsupported { raw_word: word };
            };
            offset = LoadStoreOffset::Register {
                rm: bit_field(word, 3, 0) as usize,
                shift_type,
                shift_amount: bit_field(word, 11, 7) as u8,
            };
        } else {
            offset = LoadStoreOffset::Immediate(bit_field(word, 11, 0));
        }

        ArmInstruction::LoadStore(LoadStoreInstruction {
            condition,
            is_load: bit(word, 20),
            is_byte: bit(word, 22),
            pre_indexed: bit(word, 24),
            add_offset: bit(word, 23),
            writeback: bit(word, 21),
            rn: bit_field(word, 19, 16) as usize,
            rd: bit_field(word, 15, 12) as usize,
            offset,
        })
    }

    fn decode_branch_or_block_transfer(word: u32, condition: ArmCondition) -> ArmInstruction {
        if !bit(word, 25) {
            return ArmInstruction::BlockDataTransfer(BlockDataTransferInstruction {
                condition,
                is_load: bit(word, 20),
                pre_indexed: bit(word, 24),
                add_offset: bit(word, 23),
                writeback: bit(word, 21),
                rn: bit_field(word, 19, 16) as usize,
                register_list: bit_field(word, 15, 0) as u16,
                user_registers: bit(word, 22),
            });
        }

        let imm24 = bit_field(word, 23, 0);
        let sign_extended = if bit(imm24, 23) {
            (imm24 | 0xFF00_0000) as i32
        } else {
            imm24 as i32
        };
        let signed_offset = sign_extended << 2;

        ArmInstruction::Branch(BranchInstruction {
            condition,
            link: bit(word, 24),
            signed_offset,
        })
    }

    fn decode_media_instructions(word: u32, condition: ArmCondition) -> ArmInstruction {
        if bit_field(word, 27, 20) == 0b0110_0110
            && bit_field(word, 7, 5) == 0b111
            && bit_field(word, 11, 8) == 0b1111
        {
            return ArmInstruction::UqSub8(UqSub8Instruction {
                condition,
                rd: bit_field(word, 15, 12) as usize,
                rn: bit_field(word, 19, 16) as usize,
                rm: bit_field(word, 3, 0) as usize,
            });
        }
        if bit_field(word, 27, 20) == 0b0110_1011
            && bit_field(word, 11, 8) == 0b1111
            && bit_field(word, 7, 4) == 0b0011
            && bit_field(word, 19, 16) == 0b1111
        {
            return ArmInstruction::Rev(RevInstruction {
                condition,
                rd: bit_field(word, 15, 12) as usize,
                rm: bit_field(word, 3, 0) as usize,
            });
        }
        if bit_field(word, 27, 21) == 0b0111110 {
            let msb = bit_field(word, 20, 16) as i32;
            let lsb = bit_field(word, 11, 7) as i32;
            if msb < lsb {
                return ArmInstruction::Unsupported { raw_word: word };
            }
            let rn = bit_field(word, 3, 0);
            return ArmInstruction::BitFieldInsert(BitFieldInsertInstruction {
                condition,
                rd: bit_field(word, 15, 12) as usize,
                source_register: if rn == 0b1111 { None } else { Some(rn as usize) },
                lsb,
                width: msb - lsb + 1,
            });
        }
        if bit_field(word, 27, 21) == 0b0111111
            && bit_field(word, 6, 4) == 0b101
            && bit_field(word, 11, 7) + bit_field(word, 20, 16) < 32
        {
            let width_minus_1 = bit_field(word, 20, 16);
            return ArmInstruction::BitFieldExtract(BitFieldExtractInstruction {
                condition,
                rd: bit_field(word, 15, 12) as usize,
                rn: bit_field(word, 3, 0) as usize,
                lsb: bit_field(word, 11, 7) as i32,
                width: (width_minus_1 + 1) as i32,
            });
        }
        MediaDecoder::decode(word, condition).unwrap_or(ArmInstruction::Unsupported { raw_word: word })
    }

    fn decode_coprocessor_block(word: u32, condition: ArmCondition) -> ArmInstruction {
        if bit_field(word, 27, 25) == 0b110 && bit_field(word, 11, 9) == 0b101 {
            return Self::decode_extension_register_load_store(word, condition);
        }

        if bit_field(word, 27, 24) == 0b1111 {
            return ArmInstruction::SupervisorCall(SupervisorCallInstruction {
                condition,
                immediate: bit_field(word, 23, 0),
            });
        }

        if bit_field(word, 27, 24) == 0b1110 && !bit(word, 4) && bit_field(word, 11, 9) == 0b101 {
            return VfpDecoder::decode_data_processing(word, condition);
        }

        if !(bit_field(word, 27, 24) == 0b1110 && bit(word, 4)) {
            return ArmInstruction::Unsupported { raw_word: word };
        }

        ArmInstruction::CoprocessorRegisterTransfer(CoprocessorRegisterTransferInstruction {
            condition,
            is_load: bit(word, 20),
            coprocessor: bit_field(word, 11, 8) as i32,
            opc1: bit_field(word, 23, 21) as i32,
            rt: bit_field(word, 15, 12) as usize,
            crn: bit_field(word, 19, 16) as i32,
            crm: bit_field(word, 3, 0) as i32,
            opc2: bit_field(word, 7, 5) as i32,
        })
    }

    fn decode_unconditional_space(word: u32) -> ArmInstruction {
        // PLD (immediate)
        if bit_field(word, 27, 24) == 0b0101
            && !bit(word, 21)
            && bit(word, 20)
            && bit_field(word, 15, 12) == 0b1111
        {
            return ArmInstruction::MemoryBarrier;
        }

        // SRS
        if word & 0x0E5F_FFE0 == 0x084D_0500 {
            return ArmInstruction::StoreReturnState(StoreReturnStateInstruction {
                increment: bit(word, 23),
                before: bit(word, 24),
                writeback: bit(word, 21),
                mode: bit_field(word, 4, 0),
            });
        }
        // RFE
        if word & 0x0E50_FFFF == 0x0810_0A00 {
            return ArmInstruction::ReturnFromException(ReturnFromExceptionInstruction {
                increment: bit(word, 23),
                before: bit(word, 24),
                writeback: bit(word, 21),
                rn: bit_field(word, 19, 16) as usize,
            });
        }

        // BLX (immediate)
        if bit_field(word, 27, 25) == 0b101 {
            let h = bit(word, 24);
            let imm24 = bit_field(word, 23, 0);
            let sign_extended = if bit(imm24, 23) {
                (imm24 | 0xFF00_0000) as i32
            } else {
                imm24 as i32
            };
            let signed_offset = (sign_extended << 2) | if h { 2 } else { 0 };
            return ArmInstruction::BranchLinkExchangeImmediate(
                BranchLinkExchangeImmediateInstruction { signed_offset },
            );
        }

        // CPS
        if bit_field(word, 27, 20) == 0b0001_0000 {
            let imod = bit_field(word, 19, 18);
            let mmod = bit(word, 17);
            if !(imod == 0b10 || imod == 0b11 || mmod) {
                return ArmInstruction::Unsupported { raw_word: word };
            }
            return ArmInstruction::ChangeProcessorState(ChangeProcessorStateInstruction {
                enable: imod == 0b10,
                affects_abort: bit(word, 8),
                affects_irq: bit(word, 7),
                affects_fiq: bit(word, 6),
                changes_mode: mmod,
                mode: bit_field(word, 4, 0),
            });
        }

        // DSB/DMB/ISB and CLREX
        if bit_field(word, 27, 8) == 0x5_7FF0 {
            let barrier_kind = bit_field(word, 7, 4);
            if barrier_kind == 0b0001 && bit_field(word, 3, 0) == 0xF {
                return ArmInstruction::ClearExclusive;
            }
            if !(0b0100..=0b0110).contains(&barrier_kind) {
                return ArmInstruction::Unsupported { raw_word: word };
            }
            return ArmInstruction::MemoryBarrier;
        }

        // Advanced SIMD one register and a modified immediate.
        if bit_field(word, 31, 25) == 0b1111_001
            && bit(word, 23)
            && bit_field(word, 21, 19) == 0
            && !bit(word, 7)
            && bit(word, 4)
        {
            return Self::decode_neon_modified_immediate(word);
        }

        // VLD1/VST1 (multiple single elements) and friends.
        if bit_field(word, 27, 23) == 0b01000 && !bit(word, 20) {
            let register_count: usize = match bit_field(word, 11, 8) {
                0b0111 => 1,
                0b1010 => 2,
                0b0110 => 3,
                0b0010 => 4,
                _ => return NeonDecoder::decode_structure_load_store(word),
            };
            let rm = bit_field(word, 3, 0);
            let writeback = match rm {
                0b1111 => ElementLoadStoreWriteback::None,
                0b1101 => ElementLoadStoreWriteback::ByTransferSize,
                _ => ElementLoadStoreWriteback::Register(rm as usize),
            };
            let d = if bit(word, 22) { 1usize << 4 } else { 0 };
            let first_register = d | bit_field(word, 15, 12) as usize;
            if first_register + register_count > 32 {
                return ArmInstruction::Undefined { raw_word: word };
            }
            return ArmInstruction::ElementLoadStore(ElementLoadStoreInstruction {
                is_load: bit(word, 21),
                rn: bit_field(word, 19, 16) as usize,
                first_register,
                register_count,
                writeback,
            });
        }

        // Single structure to one lane / to all lanes.
        if bit_field(word, 27, 23) == 0b01001 && !bit(word, 20) {
            return NeonDecoder::decode_structure_load_store(word);
        }

        // VREV16/VREV32/VREV64
        if bit_field(word, 31, 23) == 0b1_1110_0111
            && bit_field(word, 21, 20) == 0b11
            && bit_field(word, 17, 16) == 0b00
            && bit_field(word, 11, 9) == 0b000
            && !bit(word, 4)
        {
            let Some(group_size) = VrevGroupSize::from_bits(bit_field(word, 8, 7)) else {
                return ArmInstruction::Unsupported { raw_word: word };
            };
            let size_field = bit_field(word, 19, 18);
            if size_field == 0b11 {
                return ArmInstruction::Unsupported { raw_word: word };
            }
            let is_quad = bit(word, 6);
            let d_field = ((if bit(word, 22) { 1usize << 4 } else { 0 })
                | bit_field(word, 15, 12) as usize) as usize;
            let m_field = (if bit(word, 5) { 1usize << 4 } else { 0 })
                | bit_field(word, 3, 0) as usize;
            return ArmInstruction::ReverseElements(VrevInstruction {
                group_size,
                element_bits: (8 << size_field) as i32,
                vd: if is_quad { d_field >> 1 } else { d_field },
                vm: if is_quad { m_field >> 1 } else { m_field },
                is_quad,
            });
        }

        // VEOR/VORR (and the generic NEON data-processing space).
        if bit_field(word, 31, 25) == 0b1111_001
            && !bit(word, 23)
            && bit_field(word, 11, 8) == 0b0001
            && bit(word, 4)
        {
            let is_quad = bit(word, 6);
            let d_field = (if bit(word, 22) { 1usize << 4 } else { 0 })
                | bit_field(word, 15, 12) as usize;
            let n_field = (if bit(word, 7) { 1usize << 4 } else { 0 })
                | bit_field(word, 19, 16) as usize;
            let m_field = (if bit(word, 5) { 1usize << 4 } else { 0 })
                | bit_field(word, 3, 0) as usize;
            let vd = if is_quad { d_field >> 1 } else { d_field };
            let vn = if is_quad { n_field >> 1 } else { n_field };
            let vm = if is_quad { m_field >> 1 } else { m_field };
            if bit(word, 24) && bit_field(word, 21, 20) == 0b00 {
                return ArmInstruction::BitwiseExclusiveOr(VeorInstruction {
                    vd,
                    vn,
                    vm,
                    is_quad,
                });
            }
            if !bit(word, 24) && bit_field(word, 21, 20) == 0b10 {
                return ArmInstruction::BitwiseOr(VorrInstruction {
                    vd,
                    vn,
                    vm,
                    is_quad,
                });
            }
            return NeonDecoder::decode_data_processing(word);
        }

        // VADD.I<size>
        if bit_field(word, 31, 25) == 0b1111_001
            && !bit(word, 23)
            && bit_field(word, 11, 8) == 0b1000
            && !bit(word, 24)
            && !bit(word, 4)
        {
            let Some(size) = NeonElementSize::from_bits(bit_field(word, 21, 20)) else {
                return NeonDecoder::decode_data_processing(word);
            };
            let is_quad = bit(word, 6);
            let d_field = (if bit(word, 22) { 1usize << 4 } else { 0 })
                | bit_field(word, 15, 12) as usize;
            let n_field = (if bit(word, 7) { 1usize << 4 } else { 0 })
                | bit_field(word, 19, 16) as usize;
            let m_field = (if bit(word, 5) { 1usize << 4 } else { 0 })
                | bit_field(word, 3, 0) as usize;
            return ArmInstruction::IntegerAdd(VaddInstruction {
                size,
                vd: if is_quad { d_field >> 1 } else { d_field },
                vn: if is_quad { n_field >> 1 } else { n_field },
                vm: if is_quad { m_field >> 1 } else { m_field },
                is_quad,
            });
        }

        // VEXT
        if bit_field(word, 31, 24) == 0b1111_0010
            && bit(word, 23)
            && bit_field(word, 21, 20) == 0b11
            && !bit(word, 4)
        {
            let is_quad = bit(word, 6);
            let d_field = (if bit(word, 22) { 1usize << 4 } else { 0 })
                | bit_field(word, 15, 12) as usize;
            let n_field = (if bit(word, 7) { 1usize << 4 } else { 0 })
                | bit_field(word, 19, 16) as usize;
            let m_field = (if bit(word, 5) { 1usize << 4 } else { 0 })
                | bit_field(word, 3, 0) as usize;
            return ArmInstruction::VectorExtract(VextInstruction {
                vd: if is_quad { d_field >> 1 } else { d_field },
                vn: if is_quad { n_field >> 1 } else { n_field },
                vm: if is_quad { m_field >> 1 } else { m_field },
                is_quad,
                byte_offset: bit_field(word, 11, 8) as i32,
            });
        }

        // VSHL/VSHR (immediate)
        if bit_field(word, 31, 25) == 0b1111_001
            && bit(word, 23)
            && bit(word, 4)
            && !bit(word, 7)
        {
            let opc = bit_field(word, 11, 8);
            let unsigned = bit(word, 24);
            let direction = if opc == 0b0101 && !unsigned {
                VectorShiftDirection::Left
            } else if opc == 0b0000 {
                VectorShiftDirection::Right
            } else {
                return NeonDecoder::decode_data_processing(word);
            };
            let imm6 = bit_field(word, 21, 16) as i32;
            let element_bits: i32 = if imm6 & 0b10_0000 != 0 {
                32
            } else if imm6 & 0b01_0000 != 0 {
                16
            } else if imm6 & 0b00_1000 != 0 {
                8
            } else {
                return NeonDecoder::decode_data_processing(word);
            };
            let shift_amount = if direction == VectorShiftDirection::Left {
                imm6 - element_bits
            } else {
                2 * element_bits - imm6
            };
            let is_quad = bit(word, 6);
            let d_field = (if bit(word, 22) { 1usize << 4 } else { 0 })
                | bit_field(word, 15, 12) as usize;
            let m_field = (if bit(word, 5) { 1usize << 4 } else { 0 })
                | bit_field(word, 3, 0) as usize;
            return ArmInstruction::VectorShiftImmediate(VectorShiftImmediateInstruction {
                direction,
                unsigned,
                element_bits,
                shift_amount,
                vd: if is_quad { d_field >> 1 } else { d_field },
                vm: if is_quad { m_field >> 1 } else { m_field },
                is_quad,
            });
        }

        // Everything else in the Advanced SIMD data-processing space.
        if bit_field(word, 31, 25) == 0b1111_001 {
            return NeonDecoder::decode_data_processing(word);
        }

        ArmInstruction::Unsupported { raw_word: word }
    }

    fn decode_neon_modified_immediate(word: u32) -> ArmInstruction {
        let op = bit(word, 5);
        let cmode = bit_field(word, 11, 8);
        let is_quad = bit(word, 6);
        let vd = ((if bit(word, 22) { 0b1_0000 } else { 0 }) | bit_field(word, 15, 12)) as usize;
        if is_quad && vd & 1 == 1 {
            return ArmInstruction::Undefined { raw_word: word };
        }
        let imm8 = (if bit(word, 24) { 0x80 } else { 0 })
            | (bit_field(word, 18, 16) << 4)
            | bit_field(word, 3, 0);

        let is_orr_or_bic_shape = cmode & 0b1001 == 0b0001 || cmode & 0b1101 == 0b1001;
        let operation: NeonModifiedImmediateOperation;
        if !op {
            operation = if is_orr_or_bic_shape {
                NeonModifiedImmediateOperation::Orr
            } else {
                NeonModifiedImmediateOperation::Move
            };
        } else if cmode == 0b1111 {
            return ArmInstruction::Undefined { raw_word: word };
        } else if cmode == 0b1110 {
            operation = NeonModifiedImmediateOperation::Move; // VMOV.I64
        } else {
            operation = if is_orr_or_bic_shape {
                NeonModifiedImmediateOperation::Bic
            } else {
                NeonModifiedImmediateOperation::MoveNot
            };
        }

        ArmInstruction::NeonModifiedImmediate(NeonModifiedImmediateInstruction {
            operation,
            vd,
            is_quad,
            imm64: Self::advanced_simd_expand_immediate(op, cmode, imm8),
        })
    }

    /// `AdvSIMDExpandImm` (ARM DDI 0406C A7.4.6)
    pub fn advanced_simd_expand_immediate(op: bool, cmode: u32, imm8: u32) -> u64 {
        fn replicate32(value: u32) -> u64 {
            (value as u64) | ((value as u64) << 32)
        }
        fn replicate16(value: u32) -> u64 {
            let v = (value & 0xFFFF) as u64;
            v | (v << 16) | (v << 32) | (v << 48)
        }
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
                    (imm8 as u64).wrapping_mul(0x0101_0101_0101_0101)
                } else if cmode & 1 == 0 {
                    let mut result: u64 = 0;
                    for b in 0..8u32 {
                        if imm8 & (1 << b) != 0 {
                            result |= 0xFFu64 << ((b as u64) * 8);
                        }
                    }
                    result
                } else {
                    // cmode 1111, op 0: single-precision float immediate
                    let b6 = (imm8 >> 6) & 1;
                    let imm32 = (((imm8 >> 7) & 1) << 31)
                        | ((b6 ^ 1) << 30)
                        | ((if b6 == 1 { 0b11111 } else { 0 }) << 25)
                        | ((imm8 & 0x3F) << 19);
                    replicate32(imm32)
                }
            }
        }
    }

    fn decode_extension_register_load_store(word: u32, condition: ArmCondition) -> ArmInstruction {
        let p = bit(word, 24);
        let u = bit(word, 23);
        let d = bit(word, 22);
        let w = bit(word, 21);
        let l = bit(word, 20);
        let is_double = bit(word, 8);
        let vd = bit_field(word, 15, 12) as usize;
        let rn = bit_field(word, 19, 16) as usize;
        let imm8 = bit_field(word, 7, 0) as usize;
        let first_register = if is_double {
            (if d { 16 } else { 0 }) | vd
        } else {
            (vd << 1) | (if d { 1 } else { 0 })
        };

        if !p && !u {
            // 64-bit transfers live at P=0,U=0,D=1,W=0
            if !(d && !w && bit_field(word, 7, 6) == 0 && bit(word, 4)) {
                return ArmInstruction::Undefined { raw_word: word };
            }
            let m = bit(word, 5);
            let vm = bit_field(word, 3, 0) as usize;
            return ArmInstruction::VfpTwoRegisterTransfer(
                super::vfp_instruction::VfpTwoRegisterTransferInstruction {
                    condition,
                    to_core: l,
                    is_double,
                    rt: vd,
                    rt2: rn,
                    extension_register: if is_double {
                        (if m { 16 } else { 0 }) | vm
                    } else {
                        (vm << 1) | (if m { 1 } else { 0 })
                    },
                },
            );
        }

        let addressing: ExtensionAddressing;
        let mut register_count = if is_double { imm8 / 2 } else { imm8 };
        let mut word_count = imm8;
        if p && !w {
            addressing = ExtensionAddressing::Offset {
                offset: (imm8 as u32) * 4,
                add: u,
            };
            register_count = 1;
            word_count = if is_double { 2 } else { 1 };
        } else if !p && u {
            addressing = ExtensionAddressing::IncrementAfter { writeback: w };
        } else if p && !u && w {
            addressing = ExtensionAddressing::DecrementBefore;
        } else {
            return ArmInstruction::Undefined { raw_word: word };
        }
        if register_count == 0 || first_register + register_count > 32 {
            return ArmInstruction::Unsupported { raw_word: word };
        }

        ArmInstruction::ExtensionRegisterLoadStore(ExtensionRegisterLoadStoreInstruction {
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
