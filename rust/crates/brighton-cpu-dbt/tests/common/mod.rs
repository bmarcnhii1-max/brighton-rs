#![allow(dead_code)]

use std::collections::HashMap;
use std::collections::HashSet;
use std::sync::Arc;

use brighton_cpu_dbt::cp15::CP15State;
use brighton_cpu_dbt::dbt_engine::{DbtCpu, MemoryAccess};
use brighton_cpu_dbt::translated_block::TranslationSettings;

pub struct FakeCpu {
    pub ram: Vec<u8>,
    pub ram_base: u32,
    pub virtual_base: u32,
    pub registers: [u32; 16],
    pub cpsr: u32,
    pub thumb: bool,
    pub it_state: u8,
    pub retired: u64,
    pub idle_blocked: bool,
    pub idle_skipped: u64,
    pub next_device: u64,
    pub last_error: bool,
    pub irq_asserted: bool,
    pub fiq_asserted: bool,
    pub fpexc: u32,
    pub fpscr: u32,
    pub monitor: Option<u32>,
    pub cp15: CP15State,
    pub exception_vectors: u32,
    pub tlb_generation: u64,
    pub tlb_flushes: u64,
    pub bus_accesses: u64,
    pub page_walks: u64,
    pub split_accesses: u64,
    pub withhold_calls: Vec<u32>,
    pub restore_calls: Vec<u32>,
    pub data: HashMap<usize, u8>,
}

impl FakeCpu {
    pub fn new(ram_length: usize) -> Self {
        Self {
            ram: vec![0; ram_length],
            ram_base: 0,
            virtual_base: 0,
            registers: [0; 16],
            cpsr: 0xD3,
            thumb: false,
            it_state: 0,
            retired: 0,
            idle_blocked: false,
            idle_skipped: 0,
            next_device: u64::MAX,
            last_error: false,
            irq_asserted: false,
            fiq_asserted: false,
            fpexc: 0,
            fpscr: 0,
            monitor: None,
            cp15: CP15State::default(),
            exception_vectors: 0,
            tlb_generation: 0,
            tlb_flushes: 0,
            bus_accesses: 0,
            page_walks: 0,
            split_accesses: 0,
            withhold_calls: Vec::new(),
            restore_calls: Vec::new(),
            data: HashMap::new(),
        }
    }

    pub fn write_word32(&mut self, address: u32, value: u32) {
        let offset = (address.wrapping_sub(self.ram_base)) as usize;
        self.ram[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
    }

    pub fn write_word16(&mut self, address: u32, value: u16) {
        let offset = (address.wrapping_sub(self.ram_base)) as usize;
        self.ram[offset..offset + 2].copy_from_slice(&value.to_le_bytes());
    }

    pub fn read_word32(&self, address: u32) -> u32 {
        let offset = (address.wrapping_sub(self.ram_base)) as usize;
        u32::from_le_bytes([
            self.ram[offset],
            self.ram[offset + 1],
            self.ram[offset + 2],
            self.ram[offset + 3],
        ])
    }

    pub fn set_mmu(&mut self, sctlr: u32, ttbr0: u32, ttbcr: u32, dacr: u32) {
        self.cp15.write(15, 0, 1, 0, 0, sctlr);
        self.cp15.write(15, 0, 2, 0, 0, ttbr0);
        self.cp15.write(15, 0, 2, 0, 2, ttbcr);
        self.cp15.write(15, 0, 3, 0, 0, dacr);
    }
}

impl DbtCpu for FakeCpu {
    fn ram_range(&self) -> Option<(u32, u32)> {
        Some((self.ram_base, self.ram.len() as u32))
    }

    fn page_bytes(&self, physical_page: u32) -> Option<Vec<u8>> {
        let offset = physical_page.wrapping_sub(self.ram_base) as usize;
        if offset + 4096 <= self.ram.len() {
            Some(self.ram[offset..offset + 4096].to_vec())
        } else {
            None
        }
    }

    fn translated_address(&self, virtual_address: u32, _access: MemoryAccess) -> Option<u32> {
        let physical = virtual_address.wrapping_sub(self.virtual_base);
        if (physical as usize) < self.ram.len() {
            Some(physical)
        } else {
            None
        }
    }

    fn registers(&self) -> &[u32; 16] {
        &self.registers
    }

    fn registers_mut(&mut self) -> &mut [u32; 16] {
        &mut self.registers
    }

    fn registers_address(&self) -> u64 {
        0x1000
    }

    fn cp15(&self) -> &CP15State {
        &self.cp15
    }

    fn cp15_mut(&mut self) -> &mut CP15State {
        &mut self.cp15
    }

    fn cpsr_raw(&self) -> u32 {
        self.cpsr
    }

    fn set_cpsr_raw(&mut self, value: u32) {
        self.cpsr = value;
    }

    fn thumb(&self) -> bool {
        self.thumb
    }

    fn set_thumb(&mut self, value: bool) {
        self.thumb = value;
    }

    fn irq_disabled(&self) -> bool {
        self.cpsr & 0x80 != 0
    }

    fn fiq_disabled(&self) -> bool {
        self.cpsr & 0x40 != 0
    }

    fn it_state(&self) -> u8 {
        self.it_state
    }

    fn set_it_state(&mut self, value: u8) {
        self.it_state = value;
    }

    fn retired_instruction_count(&self) -> u64 {
        self.retired
    }

    fn set_retired_instruction_count(&mut self, value: u64) {
        self.retired = value;
    }

    fn idle_blocked(&self) -> bool {
        self.idle_blocked
    }

    fn idle_instructions_skipped(&self) -> u64 {
        self.idle_skipped
    }

    fn next_device_event_at(&self) -> u64 {
        self.next_device
    }

    fn last_error_present(&self) -> bool {
        self.last_error
    }

    fn mmu_enabled(&self) -> bool {
        self.cp15.sctlr & 1 != 0
    }

    fn irq_asserted(&self) -> bool {
        self.irq_asserted
    }

    fn fiq_asserted(&self) -> bool {
        self.fiq_asserted
    }

    fn fpexc(&self) -> u32 {
        self.fpexc
    }

    fn fpscr(&self) -> u32 {
        self.fpscr
    }

    fn exclusive_monitor_address(&self) -> Option<u32> {
        self.monitor
    }

    fn set_exclusive_monitor_address(&mut self, value: Option<u32>) {
        self.monitor = value;
    }

    fn exception_vector_base_address(&self) -> u32 {
        self.exception_vectors
    }

    fn tlb_tag_context(&self) -> u32 {
        (self.cp15.ttbcr & 7) << 9 | (self.cp15.context_id & 0xFF) << 1 | 1
    }

    fn mark_asid_used(&mut self) {}

    fn flush_tlb(&mut self) {
        self.tlb_generation += 1;
        self.tlb_flushes += 1;
    }

    fn note_tlb_invalidated(&mut self) {
        self.tlb_generation += 1;
    }

    fn withhold_write_hosts(&mut self, physical_page: u32) {
        self.withhold_calls.push(physical_page);
    }

    fn restore_write_hosts(&mut self, physical_page: u32) {
        self.restore_calls.push(physical_page);
    }

    fn tlb_generation(&self) -> u64 {
        self.tlb_generation
    }

    fn tlb_flushes(&self) -> u64 {
        self.tlb_flushes
    }

    fn bus_accesses(&self) -> u64 {
        self.bus_accesses
    }

    fn page_walks(&self) -> u64 {
        self.page_walks
    }

    fn split_accesses(&self) -> u64 {
        self.split_accesses
    }

    fn tlb_tags_address(&self, bank: usize) -> u64 {
        0x10000 + bank as u64
    }

    fn tlb_hosts_address(&self, bank: usize) -> u64 {
        0x20000 + bank as u64
    }

    fn tlb_pages_address(&self, bank: usize) -> u64 {
        0x30000 + bank as u64
    }

    fn as_any_mut(&mut self) -> Option<&mut dyn std::any::Any> {
        Some(self)
    }
}

pub fn arm_page(words: &[u32]) -> Vec<u8> {
    let mut bytes = vec![0u8; 4096];
    for (index, word) in words.iter().enumerate() {
        bytes[index * 4..index * 4 + 4].copy_from_slice(&word.to_le_bytes());
    }
    bytes
}

pub fn thumb_page(halfwords: &[u16]) -> Vec<u8> {
    let mut bytes = vec![0u8; 4096];
    for (index, halfword) in halfwords.iter().enumerate() {
        bytes[index * 2..index * 2 + 2].copy_from_slice(&halfword.to_le_bytes());
    }
    bytes
}

pub fn thumb_word_page(word: u32, at_halfword: usize) -> Vec<u8> {
    let mut halfwords = vec![0xE7FEu16; 8];
    halfwords[at_halfword] = (word >> 16) as u16;
    halfwords[at_halfword + 1] = word as u16;
    thumb_page(&halfwords)
}

pub fn settings_with(refill: Option<Vec<usize>>, snippets: HashMap<u32, (usize, u32)>, stops: HashSet<u32>) -> TranslationSettings {
    TranslationSettings::new(
        stops,
        snippets,
        40,
        90,
        140,
        170,
        refill.unwrap_or_default(),
    )
}

pub fn settings_simple() -> Arc<TranslationSettings> {
    Arc::new(TranslationSettings::new(
        HashSet::new(),
        HashMap::new(),
        0x10,
        0x20,
        0x30,
        0x40,
        Vec::new(),
    ))
}

