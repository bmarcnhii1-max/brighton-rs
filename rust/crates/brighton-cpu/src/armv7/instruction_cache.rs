//! Fetching and decoding without redoing either for every instruction,
//! ported from `InstructionCache.swift`.

use super::arm_decoder::ArmDecoder;
use super::arm_instruction::ArmInstruction;
use super::thumb_decoder::ThumbDecoder;
use super::thumb_instruction::ThumbInstruction;

#[derive(Clone)]
struct ThumbEntry {
    address: u32,
    bits: u32,
    instruction: ThumbInstruction,
}

#[derive(Clone)]
struct ArmEntry {
    address: u32,
    bits: u32,
    instruction: ArmInstruction,
}

pub struct InstructionCache {
    entries: usize,
    thumb: Vec<ThumbEntry>,
    arm: Vec<ArmEntry>,
    page_virtual: u32,
    page_context: u32,
    page_physical: u32,
}

impl InstructionCache {
    pub fn new() -> Self {
        let entries = 1 << 16;
        // Address 1 is never an instruction's (both states align to 2).
        let thumb = vec![
            ThumbEntry {
                address: 1,
                bits: 0,
                instruction: ThumbDecoder::decode(0, 0),
            };
            entries
        ];
        let arm = vec![
            ArmEntry {
                address: 1,
                bits: 0,
                instruction: ArmDecoder::decode(0),
            };
            entries
        ];
        Self {
            entries,
            thumb,
            arm,
            page_virtual: 1,
            page_context: 0,
            page_physical: 0,
        }
    }

    pub fn forget_page(&mut self) {
        self.page_virtual = 1;
        // page_host is always absent in this pure-safe implementation
    }

    pub fn set_page(&mut self, virtual_page: u32, context: u32, physical: u32) {
        self.page_virtual = virtual_page;
        self.page_context = context;
        self.page_physical = physical;
    }

    pub fn page_virtual(&self) -> u32 {
        self.page_virtual
    }

    pub fn page_context(&self) -> u32 {
        self.page_context
    }

    pub fn page_physical(&self) -> u32 {
        self.page_physical
    }

    #[inline]
    pub fn thumb_instruction(&mut self, physical: u32, hw0: u16, hw1: u16) -> ThumbInstruction {
        let bits = hw0 as u32 | ((hw1 as u32) << 16);
        let index = ((physical >> 1) & (self.entries as u32 - 1)) as usize;
        let entry = &mut self.thumb[index];
        if entry.address == physical && entry.bits == bits {
            return entry.instruction;
        }
        let instruction = ThumbDecoder::decode(hw0, hw1);
        *entry = ThumbEntry {
            address: physical,
            bits,
            instruction,
        };
        instruction
    }

    #[inline]
    pub fn arm_instruction(&mut self, physical: u32, word: u32) -> ArmInstruction {
        let index = ((physical >> 2) & (self.entries as u32 - 1)) as usize;
        let entry = &mut self.arm[index];
        if entry.address == physical && entry.bits == word {
            return entry.instruction;
        }
        let instruction = ArmDecoder::decode(word);
        *entry = ArmEntry {
            address: physical,
            bits: word,
            instruction,
        };
        instruction
    }
}

impl Default for InstructionCache {
    fn default() -> Self {
        Self::new()
    }
}
