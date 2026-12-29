//! The ARMv7 CPU core, ported from `ARMv7CPU.swift`.

use std::collections::{BTreeMap, HashMap, HashSet};

use brighton_memory::{MemoryAccessError, MemoryBus, TranslationFaultReason};

use super::arm_instruction::*;
use super::bits::bit;
use super::cp15::Cp15State;
use super::cpsr::Cpsr;
use super::instruction_cache::InstructionCache;
use super::mmu::{Access, ArmV7Mmu};
use super::registers::{NeonRegisters, Registers};
use super::shifter::ShifterOperand;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CpuError {
    UnsupportedInstruction { raw_word: u32, address: u32 },
    UndefinedInstruction { raw_word: u32, address: u32 },
    MemoryFault { error: MemoryAccessError, address: u32 },
    /// SCTLR.AFE needs an access-flag model that the MMU does not implement.
    UnimplementedHardwareFeature { description: String, address: u32 },
}

impl std::fmt::Display for CpuError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CpuError::UnsupportedInstruction { raw_word, address } => {
                write!(f, "unsupported instruction 0x{raw_word:08x} at 0x{address:08x}")
            }
            CpuError::UndefinedInstruction { raw_word, address } => {
                write!(f, "undefined instruction 0x{raw_word:08x} at 0x{address:08x}")
            }
            CpuError::MemoryFault { error, address } => {
                write!(f, "memory fault ({error}) at 0x{address:08x}")
            }
            CpuError::UnimplementedHardwareFeature { description, address } => {
                write!(f, "unimplemented hardware feature at 0x{address:08x}: {description}")
            }
        }
    }
}

impl std::error::Error for CpuError {}

/// The CPU schedules iOS devices without depending on a concrete SoC.
pub trait DeviceEventHandler {
    fn device_event_due(&mut self, virtual_time: u64);
}

pub struct Cpu {
    pub registers: Registers,
    pub cpsr: Cpsr,
    pub last_error: Option<CpuError>,
    pub cp15: Cp15State,
    pub neon: NeonRegisters,
    pub fpscr: u32,
    pub fpexc: u32,
    pub breakpoints: HashSet<u32>,
    pub native_functions: HashMap<u32, Box<dyn FnMut(&mut Cpu) -> bool>>,
    pub hit_breakpoint: Option<u32>,
    pub retired_instruction_count: u64,
    pub memory: Box<dyn MemoryBus>,
    is_running: bool,
    /// The address of the instruction currently executing.
    pub current_instruction_address: u32,
    pub irq_asserted: bool,
    pub fiq_asserted: bool,
    /// Instructions' worth of time skipped while idle in WFI.
    pub idle_instructions_skipped: u64,
    /// When the platform next needs to update device state, in `virtual_time` units.
    pub next_device_event_at: u64,
    pub device_event_handler: Option<Box<dyn DeviceEventHandler>>,
    /// Thumb's `ITSTATE`.
    pub it_state: u8,
    /// `it_state` as it was when the current instruction started.
    pub current_instruction_it_state: u8,
    pub current_thumb_instruction_is_conditional: bool,
    pub(crate) instruction_cache: InstructionCache,
    tlb_tags: Vec<u32>,
    tlb_pages: Vec<u32>,
    used_asids: [u64; 4],
    pub tlb_generation: u64,
    pub bus_accesses: u64,
    pub page_walks: u64,
    pub split_accesses: u64,
    pub tlb_flushes: u64,
    pub exclusive_monitor_address: Option<u32>,
    pub user_undefined_instruction_handler: Option<Box<dyn FnMut(u32, u32)>>,
    pub user_supervisor_call_filter: Option<Box<dyn FnMut(&mut Cpu) -> Option<u32>>>,
    pub recent_user_aborts: [(u32, u32, bool); 16],
    pub recent_user_abort_count: u64,
    idle_skip_limit: u64,
    pub idle_blocked: bool,
}

impl Cpu {
    pub const MODE_BITS_MASK: u32 = 0x1F;
    pub const USER_MODE_BITS: u32 = 0b10000;
    pub const SVC_MODE_BITS: u32 = 0b10011;
    pub const SYSTEM_MODE_BITS: u32 = 0b11111;
    pub const ABORT_MODE_BITS: u32 = 0b10111;
    pub const IRQ_MODE_BITS: u32 = 0b10010;
    pub const FIQ_MODE_BITS: u32 = 0b10001;
    pub const UNDEFINED_MODE_BITS: u32 = 0b11011;

    pub const ASYNC_ABORT_DISABLED_BIT: u32 = 1 << 8;
    pub const FPEXC_ENABLE_BIT: u32 = 1 << 30;

    /// Cortex-A8 (r3p2) identification values.
    pub const FPSID_VALUE: u32 = 0x4103_30C3;
    pub const MVFR0_VALUE: u32 = 0x1111_0222;
    pub const MVFR1_VALUE: u32 = 0x0001_1100;

    /// CPSR's ITSTATE fields: IT[1:0] in bits [26:25], IT[7:2] in [15:10].
    pub const IT_BITS_MASK: u32 = (0b11 << 25) | (0x3F << 10);

    pub const TLB_ENTRIES: usize = 8192;

    const SCTLR_MMU_ENABLE_BIT: u32 = 1 << 0;
    const SCTLR_ACCESS_FLAG_ENABLE_BIT: u32 = 1 << 29;
    const SCTLR_HIGH_VECTORS_BIT: u32 = 1 << 13;
    const DFSR_WRITE_NOT_READ_BIT: u32 = 1 << 11;
    const MSR_BYTE_MASKS: [u32; 4] = [0x0000_00FF, 0x0000_FF00, 0x00FF_0000, 0xFF00_0000];

    pub fn new(memory: Box<dyn MemoryBus>) -> Self {
        let mut cpu = Self {
            registers: Registers::new(),
            cpsr: Cpsr::default(),
            last_error: None,
            cp15: Cp15State::default(),
            neon: NeonRegisters::new(),
            fpscr: 0,
            fpexc: 0,
            breakpoints: HashSet::new(),
            native_functions: HashMap::new(),
            hit_breakpoint: None,
            retired_instruction_count: 0,
            memory,
            is_running: false,
            current_instruction_address: 0,
            irq_asserted: false,
            fiq_asserted: false,
            idle_instructions_skipped: 0,
            next_device_event_at: u64::MAX,
            device_event_handler: None,
            it_state: 0,
            current_instruction_it_state: 0,
            current_thumb_instruction_is_conditional: false,
            instruction_cache: InstructionCache::new(),
            tlb_tags: vec![0; 6 * Self::TLB_ENTRIES],
            tlb_pages: vec![0; 6 * Self::TLB_ENTRIES],
            used_asids: [0; 4],
            tlb_generation: 0,
            bus_accesses: 0,
            page_walks: 0,
            split_accesses: 0,
            tlb_flushes: 0,
            exclusive_monitor_address: None,
            user_undefined_instruction_handler: None,
            user_supervisor_call_filter: None,
            recent_user_aborts: [(0, 0, false); 16],
            recent_user_abort_count: 0,
            idle_skip_limit: u64::MAX,
            idle_blocked: false,
        };
        cpu.flush_tlb();
        cpu
    }

    pub fn reset(&mut self) {
        self.registers.reset();
        self.cpsr.reset();
        self.last_error = None;
        self.is_running = false;
        self.it_state = 0;
        self.flush_tlb();
    }

    pub fn load_initial_registers(&mut self, values: [u32; 16]) {
        for (index, value) in values.into_iter().enumerate() {
            self.registers[index] = value;
        }
    }

    /// Writes the whole register file (r0-r15, D0-D31, FPSCR/FPEXC and the
    /// banked words) in the 768-byte layout shared with translated code.
    pub fn export_raw_registers(&self, out: &mut [u8]) {
        assert!(out.len() >= 768);
        let out = &mut out[..768];
        self.registers.export_raw(out);
        for index in 0..32 {
            let value = self.neon.get(index).to_le_bytes();
            out[64 + index * 8..64 + index * 8 + 8].copy_from_slice(&value);
        }
        out[320..324].copy_from_slice(&self.fpscr.to_le_bytes());
        out[324..328].copy_from_slice(&self.fpexc.to_le_bytes());
    }

    /// Restores the register file from the 768-byte layout.
    pub fn import_raw_registers(&mut self, input: &[u8]) {
        assert!(input.len() >= 768);
        let input = &input[..768];
        self.registers.import_raw(input);
        for index in 0..32 {
            let mut bytes = [0u8; 8];
            bytes.copy_from_slice(&input[64 + index * 8..64 + index * 8 + 8]);
            self.neon.set(index, u64::from_le_bytes(bytes));
        }
        self.fpscr = u32::from_le_bytes([input[320], input[321], input[322], input[323]]);
        self.fpexc = u32::from_le_bytes([input[324], input[325], input[326], input[327]]);
    }

    pub fn virtual_time(&self) -> u64 {
        self.retired_instruction_count
            .wrapping_add(self.idle_instructions_skipped)
    }

    pub fn step(&mut self) {
        if self.last_error.is_some() {
            return;
        }
        if self.cpsr.thumb_state() {
            self.step_thumb();
            return;
        }

        let instruction_address = self.registers.pc();
        self.current_instruction_address = instruction_address;
        self.current_instruction_it_state = 0;
        let (physical_address, word) = match self.fetch_arm_word(instruction_address) {
            Ok(value) => value,
            Err(memory_error) => {
                if !self.raise_prefetch_abort(memory_error) {
                    self.last_error = Some(CpuError::MemoryFault {
                        error: memory_error,
                        address: instruction_address,
                    });
                }
                return;
            }
        };

        // Advance to the next instruction *before* executing.
        self.registers.set_pc(instruction_address.wrapping_add(4));
        self.current_instruction_it_state = 0;

        let instruction = self
            .instruction_cache
            .arm_instruction(physical_address, word);
        self.execute(instruction, word, instruction_address);
    }

    pub fn run(&mut self) {
        self.is_running = true;
        while self.is_running && self.last_error.is_none() {
            self.service_devices_and_interrupts();
            self.run_one_unit();
        }
    }

    /// Runs until `last_error` is set, `stop()` is called, or `max_units`
    /// fetch-decode-execute units (or `deadline` virtual time) have run.
    pub fn run_for(&mut self, max_units: usize, deadline: u64) -> usize {
        self.is_running = true;
        self.idle_blocked = false;
        self.hit_breakpoint = None;
        let previous_skip_limit = self.idle_skip_limit;
        if deadline != u64::MAX && deadline > 0 {
            self.idle_skip_limit = std::cmp::min(self.idle_skip_limit, deadline - 1);
        }
        let mut units_run = 0usize;
        while self.is_running && self.last_error.is_none() && units_run < max_units {
            let current = self.virtual_time();
            if current >= deadline {
                break;
            }
            self.service_devices_and_interrupts();
            let pc = self.registers.pc();
            if self.breakpoints.contains(&pc) {
                self.hit_breakpoint = Some(pc);
                break;
            }
            if self.native_functions.contains_key(&pc) {
                let mut function = self.native_functions.remove(&pc).unwrap();
                let handled = function(self);
                self.native_functions.insert(pc, function);
                if handled {
                    let return_address = self.registers.lr();
                    self.cpsr.set_thumb_state(return_address & 1 != 0);
                    self.registers.set_pc(return_address & !1);
                    self.retired_instruction_count =
                        self.retired_instruction_count.wrapping_add(1);
                    units_run += 1;
                    continue;
                }
            }
            self.run_one_unit();
            units_run += 1;
        }
        self.idle_skip_limit = previous_skip_limit;
        units_run
    }

    pub fn run_max_units(&mut self, max_units: usize) -> usize {
        self.run_for(max_units, u64::MAX)
    }

    pub fn stop(&mut self) {
        self.is_running = false;
    }

    fn run_one_unit(&mut self) {
        self.step();
        self.retired_instruction_count = self.retired_instruction_count.wrapping_add(1);
    }

    // ---------------------------------------------------------------------
    // Banking / mode switching
    // ---------------------------------------------------------------------

    fn bank_key(mode_bits: u32) -> u32 {
        match mode_bits {
            Self::USER_MODE_BITS | Self::SYSTEM_MODE_BITS => Self::USER_MODE_BITS,
            _ => mode_bits,
        }
    }

    pub fn banked_sp(&self) -> BTreeMap<u32, u32> {
        self.registers.banked_sp_snapshot()
    }

    pub fn banked_lr(&self) -> BTreeMap<u32, u32> {
        self.registers.banked_lr_snapshot()
    }

    pub fn fiq_r8_to_r12(&self) -> [u32; 5] {
        self.registers.fiq_r8_to_r12()
    }

    pub fn shared_r8_to_r12(&self) -> [u32; 5] {
        self.registers.shared_r8_to_r12()
    }

    pub fn switch_processor_mode(&mut self, old_mode_bits: u32, new_mode_bits: u32) {
        let old_key = Self::bank_key(old_mode_bits);
        let new_key = Self::bank_key(new_mode_bits);
        if old_key == new_key {
            return;
        }
        let sp = self.registers.sp();
        let lr = self.registers.lr();
        self.registers.set_banked_stack_pointer(sp, old_key);
        self.registers.set_banked_link_register(lr, old_key);
        let new_sp = self.registers.banked_stack_pointer(new_key);
        let new_lr = self.registers.banked_link_register(new_key);
        self.registers.set_sp(new_sp);
        self.registers.set_lr(new_lr);

        let leaving_fiq = old_key == Self::FIQ_MODE_BITS;
        let entering_fiq = new_key == Self::FIQ_MODE_BITS;
        if leaving_fiq != entering_fiq {
            for index in 0..5 {
                let register = 8 + index;
                if entering_fiq {
                    self.registers.shared_bank[index] = self.registers[register];
                    self.registers[register] = self.registers.fiq_bank[index];
                } else {
                    self.registers.fiq_bank[index] = self.registers[register];
                    self.registers[register] = self.registers.shared_bank[index];
                }
            }
        }
    }

    pub fn saved_program_status(&self, mode_bits: u32) -> Option<u32> {
        self.registers.saved_program_status(mode_bits)
    }

    pub fn set_saved_program_status(&mut self, value: u32, mode_bits: u32) {
        self.registers.set_saved_program_status(value, mode_bits);
    }

    // ---------------------------------------------------------------------
    // Device / interrupt servicing
    // ---------------------------------------------------------------------

    pub fn service_devices_and_interrupts(&mut self) {
        if self.virtual_time() >= self.next_device_event_at {
            let vt = self.virtual_time();
            if let Some(handler) = self.device_event_handler.as_mut() {
                handler.device_event_due(vt);
            }
        }
        if self.fiq_asserted && !self.cpsr.fiq_disabled() {
            self.take_interrupt(true);
        } else if self.irq_asserted && !self.cpsr.irq_disabled() {
            self.take_interrupt(false);
        }
    }

    fn take_interrupt(&mut self, is_fiq: bool) {
        let saved_cpsr = Self::cpsr_with_it_state(self.cpsr.raw_value, self.it_state);
        let new_mode_bits = if is_fiq {
            Self::FIQ_MODE_BITS
        } else {
            Self::IRQ_MODE_BITS
        };
        let return_address = self.registers.pc();

        self.switch_processor_mode(saved_cpsr & Self::MODE_BITS_MASK, new_mode_bits);
        self.set_saved_program_status(saved_cpsr, new_mode_bits);

        self.registers.set_lr(return_address.wrapping_add(4));
        self.cpsr.raw_value =
            (saved_cpsr & !Self::MODE_BITS_MASK & !Self::IT_BITS_MASK) | new_mode_bits;
        self.it_state = 0;
        self.cpsr.set_thumb_state(false);
        self.cpsr.set_irq_disabled(true);
        self.cpsr.raw_value |= Self::ASYNC_ABORT_DISABLED_BIT;
        if is_fiq {
            self.cpsr.set_fiq_disabled(true);
        }

        self.registers.set_pc(
            self.exception_vector_base_address()
                .wrapping_add(if is_fiq { 0x1C } else { 0x18 }),
        );
    }

    pub fn wait_for_interrupt(&mut self) {
        if self.irq_asserted || self.fiq_asserted || self.next_device_event_at <= self.virtual_time()
        {
            return;
        }
        let target = std::cmp::min(self.next_device_event_at, self.idle_skip_limit);
        let now = self.virtual_time();
        if target > now {
            self.idle_instructions_skipped = self
                .idle_instructions_skipped
                .wrapping_add(target - now);
        }
        if target < self.next_device_event_at {
            self.idle_blocked = true;
            self.is_running = false;
        }
    }

    pub fn exception_vector_base_address(&self) -> u32 {
        let sctlr = self.cp15.read(15, 0, 1, 0, 0);
        if sctlr & Self::SCTLR_HIGH_VECTORS_BIT != 0 {
            0xFFFF_0000
        } else {
            0x0000_0000
        }
    }

    // ---------------------------------------------------------------------
    // CPSR ITSTATE helpers
    // ---------------------------------------------------------------------

    pub fn cpsr_with_it_state(raw: u32, it: u8) -> u32 {
        (raw & !Self::IT_BITS_MASK)
            | ((it as u32 & 0b11) << 25)
            | (((it as u32) >> 2) << 10)
    }

    pub fn it_state_from_cpsr(raw: u32) -> u8 {
        (((raw >> 25) & 0b11) | (((raw >> 10) & 0x3F) << 2)) as u8
    }

    // ---------------------------------------------------------------------
    // Memory / MMU / TLB
    // ---------------------------------------------------------------------

    pub fn mmu_enabled(&self) -> bool {
        self.cp15.sctlr & Self::SCTLR_MMU_ENABLE_BIT != 0
    }

    pub fn tlb_tag_context(&self) -> u32 {
        ((self.cp15.ttbcr & 7) << 9) | ((self.cp15.context_id & 0xFF) << 1) | 1
    }

    fn mark_asid_used(&mut self) {
        let asid = (self.cp15.context_id & 0xFF) as usize;
        self.used_asids[asid >> 6] |= 1u64 << (asid & 63);
    }

    pub fn flush_tlb(&mut self) {
        self.tlb_generation = self.tlb_generation.wrapping_add(1);
        self.tlb_flushes = self.tlb_flushes.wrapping_add(1);
        self.tlb_tags.iter_mut().for_each(|entry| *entry = 0);
        self.used_asids = [0; 4];
        self.instruction_cache.forget_page();
    }

    fn maintain_tlb(&mut self, opc2: i32, value: u32) {
        match opc2 {
            1 | 3 => self.invalidate_tlb_page(value & 0xFFFF_F000),
            2 => self.invalidate_tlb_asid(value & 0xFF),
            _ => self.flush_tlb(),
        }
    }

    fn invalidate_tlb_page(&mut self, page: u32) {
        self.tlb_generation = self.tlb_generation.wrapping_add(1);
        let virtual_page = page >> 12;
        for word in 0..4 {
            let mut active = self.used_asids[word];
            while active != 0 {
                let trailing = active.trailing_zeros();
                let asid = (word as u32) * 64 + trailing;
                active &= active - 1;
                let index = ((virtual_page ^ ((asid.wrapping_mul(0x9E37_79B1)) >> 20))
                    & (Self::TLB_ENTRIES as u32 - 1)) as usize;
                for bank in 0..6 {
                    let slot = bank * Self::TLB_ENTRIES + index;
                    if self.tlb_tags[slot] & 0xFFFF_F000 == page {
                        self.tlb_tags[slot] = 0;
                    }
                }
            }
        }
        self.instruction_cache.forget_page();
    }

    fn invalidate_tlb_asid(&mut self, asid: u32) {
        self.tlb_generation = self.tlb_generation.wrapping_add(1);
        let tag = (asid << 1) | 1;
        for slot in 0..(6 * Self::TLB_ENTRIES) {
            if self.tlb_tags[slot] & 0x1FF == tag {
                self.tlb_tags[slot] = 0;
            }
        }
        self.used_asids[(asid >> 6) as usize] &= !(1u64 << (asid & 63));
        self.instruction_cache.forget_page();
    }

    pub fn note_tlb_invalidated(&mut self) {
        self.tlb_generation = self.tlb_generation.wrapping_add(1);
        self.instruction_cache.forget_page();
    }

    fn fetch_context(&self) -> u32 {
        if !self.mmu_enabled() {
            return 0;
        }
        1 | (if self.cpsr.raw_value & Self::MODE_BITS_MASK == Self::USER_MODE_BITS {
            2
        } else {
            0
        }) | ((self.cp15.context_id & 0xFF) << 8)
            | ((self.cp15.ttbcr & 7) << 16)
    }

    pub fn translated_address(
        &mut self,
        virtual_address: u32,
        access: Access,
    ) -> Result<u32, MemoryAccessError> {
        if !self.mmu_enabled() {
            return Ok(virtual_address);
        }
        let user = self.cpsr.raw_value & Self::MODE_BITS_MASK == Self::USER_MODE_BITS;
        let kind: u32 = match access {
            Access::Read => 0,
            Access::Write => 2,
            Access::Execute => 4,
        };
        let asid = self.cp15.context_id & 0xFF;
        let asid_mix = asid.wrapping_mul(0x9E37_79B1);
        let page_index =
            ((virtual_address >> 12) ^ (asid_mix >> 20)) & (Self::TLB_ENTRIES as u32 - 1);
        let slot = (((kind + if user { 1 } else { 0 }) as usize) * Self::TLB_ENTRIES)
            + page_index as usize;
        let tag = (virtual_address & 0xFFFF_F000) | self.tlb_tag_context();
        if self.tlb_tags[slot] == tag {
            return Ok(self.tlb_pages[slot] | (virtual_address & 0xFFF));
        }
        self.page_walks = self.page_walks.wrapping_add(1);
        let physical = ArmV7Mmu::translate_with_registers(
            virtual_address,
            access,
            self.cp15.ttbcr,
            self.cp15.ttbr0,
            self.cp15.ttbr1,
            self.cp15.dacr,
            &mut *self.memory,
            !user,
        )?;
        self.tlb_tags[slot] = tag;
        self.mark_asid_used();
        self.tlb_pages[slot] = physical & 0xFFFF_F000;
        Ok(physical)
    }

    fn fetch_location(&mut self, address: u32) -> Result<u32, MemoryAccessError> {
        let context = self.fetch_context();
        if (address & !0xFFF) != self.instruction_cache.page_virtual()
            || context != self.instruction_cache.page_context()
        {
            let physical = self.translated_address(address, Access::Execute)? & !0xFFF;
            self.instruction_cache
                .set_page(address & !0xFFF, context, physical);
        }
        let offset = address & 0xFFF;
        Ok(self.instruction_cache.page_physical() | offset)
    }

    pub(crate) fn fetch_arm_word(
        &mut self,
        address: u32,
    ) -> Result<(u32, u32), MemoryAccessError> {
        let physical = self.fetch_location(address)?;
        let word = self.read_physical32(physical)?;
        Ok((physical, word))
    }

    pub(crate) fn fetch_thumb_halfword(
        &mut self,
        address: u32,
    ) -> Result<(u32, u16), MemoryAccessError> {
        let physical = self.fetch_location(address)?;
        let hw = self.read_physical16(physical)?;
        Ok((physical, hw))
    }

    pub fn read_physical32(&mut self, physical: u32) -> Result<u32, MemoryAccessError> {
        self.bus_accesses = self.bus_accesses.wrapping_add(1);
        self.memory.read_word32(physical)
    }

    pub fn read_physical16(&mut self, physical: u32) -> Result<u16, MemoryAccessError> {
        self.bus_accesses = self.bus_accesses.wrapping_add(1);
        self.memory.read_word16(physical)
    }

    pub fn read_physical8(&mut self, physical: u32) -> Result<u8, MemoryAccessError> {
        self.bus_accesses = self.bus_accesses.wrapping_add(1);
        self.memory.read_byte(physical)
    }

    pub fn write_physical32(&mut self, value: u32, physical: u32) -> Result<(), MemoryAccessError> {
        self.bus_accesses = self.bus_accesses.wrapping_add(1);
        self.memory.write_word32(value, physical)
    }

    pub fn write_physical16(&mut self, value: u16, physical: u32) -> Result<(), MemoryAccessError> {
        self.bus_accesses = self.bus_accesses.wrapping_add(1);
        self.memory.write_word16(value, physical)
    }

    pub fn write_physical8(&mut self, value: u8, physical: u32) -> Result<(), MemoryAccessError> {
        self.bus_accesses = self.bus_accesses.wrapping_add(1);
        self.memory.write_byte(value, physical)
    }

    fn splits_across_pages(&self, virtual_address: u32, width: usize) -> bool {
        self.mmu_enabled() && (virtual_address & 0xFFF) as usize + width > 0x1000
    }

    fn byte_physical_addresses(
        &mut self,
        virtual_address: u32,
        width: usize,
        access: Access,
    ) -> Result<Vec<u32>, MemoryAccessError> {
        let first = self.translated_address(virtual_address, access)?;
        let boundary = 0x1000 - (virtual_address & 0xFFF) as usize;
        let second = self.translated_address(
            virtual_address.wrapping_add(boundary as u32),
            access,
        )?;
        Ok((0..width)
            .map(|index| {
                if index < boundary {
                    first.wrapping_add(index as u32)
                } else {
                    second.wrapping_add((index - boundary) as u32)
                }
            })
            .collect())
    }

    pub fn read_data(
        &mut self,
        virtual_address: u32,
        width: usize,
    ) -> Result<u32, MemoryAccessError> {
        if self.splits_across_pages(virtual_address, width) {
            self.split_accesses = self.split_accesses.wrapping_add(1);
            let addresses = self.byte_physical_addresses(virtual_address, width, Access::Read)?;
            let mut value: u32 = 0;
            for (index, physical) in addresses.into_iter().enumerate() {
                value |= (self.read_physical8(physical)? as u32) << (8 * index);
            }
            return Ok(value);
        }
        let physical = self.translated_address(virtual_address, Access::Read)?;
        match width {
            1 => Ok(self.read_physical8(physical)? as u32),
            2 => Ok(self.read_physical16(physical)? as u32),
            _ => self.read_physical32(physical),
        }
    }

    pub fn write_data(
        &mut self,
        value: u32,
        virtual_address: u32,
        width: usize,
    ) -> Result<(), MemoryAccessError> {
        if self.splits_across_pages(virtual_address, width) {
            self.split_accesses = self.split_accesses.wrapping_add(1);
            let addresses =
                self.byte_physical_addresses(virtual_address, width, Access::Write)?;
            for (index, physical) in addresses.into_iter().enumerate() {
                self.write_physical8((value >> (8 * index)) as u8, physical)?;
            }
            return Ok(());
        }
        let physical = self.translated_address(virtual_address, Access::Write)?;
        match width {
            1 => self.write_physical8(value as u8, physical),
            2 => self.write_physical16(value as u16, physical),
            _ => self.write_physical32(value, physical),
        }
    }

    // ---------------------------------------------------------------------
    // Exception handling
    // ---------------------------------------------------------------------

    pub(crate) fn handle_memory_error(&mut self, error: MemoryAccessError, fault_address: u32) {
        if !self.raise_data_abort(error, fault_address) {
            self.last_error = Some(CpuError::MemoryFault {
                error,
                address: fault_address,
            });
        }
    }

    pub fn is_permanently_undefined(word: u32, thumb: bool) -> bool {
        if thumb {
            if word <= 0xFFFF {
                return word & 0xFF00 == 0xDE00;
            }
            return word & 0xFFF0_F000 == 0xF7F0_A000;
        }
        word & 0x0FF0_00F0 == 0x07F0_00F0
    }

    pub fn trap_in_user_mode(&mut self, raw_word: u32, address: u32) -> bool {
        if Self::is_permanently_undefined(raw_word, self.cpsr.thumb_state()) {
            self.raise_undefined_instruction();
            return true;
        }
        if self.cpsr.raw_value & Self::MODE_BITS_MASK != Self::USER_MODE_BITS {
            return false;
        }
        if let Some(handler) = self.user_undefined_instruction_handler.as_mut() {
            handler(address, raw_word);
        }
        self.raise_undefined_instruction();
        true
    }

    pub fn raise_undefined_instruction(&mut self) {
        let thumb = self.cpsr.thumb_state();
        let saved_cpsr = Self::cpsr_with_it_state(
            self.cpsr.raw_value,
            if thumb { self.current_instruction_it_state } else { 0 },
        );
        self.switch_processor_mode(
            saved_cpsr & Self::MODE_BITS_MASK,
            Self::UNDEFINED_MODE_BITS,
        );
        self.set_saved_program_status(saved_cpsr, Self::UNDEFINED_MODE_BITS);
        self.registers
            .set_lr(self.current_instruction_address.wrapping_add(if thumb { 2 } else { 4 }));
        self.cpsr.raw_value =
            (saved_cpsr & !Self::MODE_BITS_MASK & !Self::IT_BITS_MASK)
                | Self::UNDEFINED_MODE_BITS;
        self.it_state = 0;
        self.cpsr.set_thumb_state(false);
        self.cpsr.set_irq_disabled(true);
        self.registers
            .set_pc(self.exception_vector_base_address().wrapping_add(0x04));
    }

    pub fn raise_prefetch_abort(&mut self, error: MemoryAccessError) -> bool {
        let MemoryAccessError::TranslationFault {
            virtual_address,
            reason,
            ..
        } = error
        else {
            return false;
        };
        if !self.mmu_enabled() {
            return false;
        }
        let saved_cpsr = Self::cpsr_with_it_state(
            self.cpsr.raw_value,
            if self.cpsr.thumb_state() {
                self.current_instruction_it_state
            } else {
                0
            },
        );
        self.switch_processor_mode(saved_cpsr & Self::MODE_BITS_MASK, Self::ABORT_MODE_BITS);
        self.set_saved_program_status(saved_cpsr, Self::ABORT_MODE_BITS);
        self.registers
            .set_lr(self.current_instruction_address.wrapping_add(4));
        self.cpsr.raw_value = (saved_cpsr & !Self::MODE_BITS_MASK & !Self::IT_BITS_MASK)
            | Self::ABORT_MODE_BITS
            | Self::ASYNC_ABORT_DISABLED_BIT;
        self.it_state = 0;
        self.cpsr.set_thumb_state(false);
        self.cpsr.set_irq_disabled(true);

        self.cp15.write(15, 0, 6, 0, 2, virtual_address);
        self.cp15
            .write(15, 0, 5, 0, 1, Self::data_fault_status(reason));

        self.registers
            .set_pc(self.exception_vector_base_address().wrapping_add(0x0C));
        true
    }

    pub fn raise_data_abort(&mut self, error: MemoryAccessError, _fault_address: u32) -> bool {
        let MemoryAccessError::TranslationFault {
            virtual_address,
            reason,
            is_write,
        } = error
        else {
            return false;
        };
        if !self.mmu_enabled() {
            return false;
        }
        if self.cpsr.raw_value & Self::MODE_BITS_MASK == Self::USER_MODE_BITS {
            let index = (self.recent_user_abort_count % self.recent_user_aborts.len() as u64) as usize;
            self.recent_user_aborts[index] =
                (self.current_instruction_address, virtual_address, is_write);
            self.recent_user_abort_count = self.recent_user_abort_count.wrapping_add(1);
        }
        let saved_cpsr = Self::cpsr_with_it_state(
            self.cpsr.raw_value,
            if self.cpsr.thumb_state() {
                self.current_instruction_it_state
            } else {
                0
            },
        );
        let old_mode_bits = saved_cpsr & Self::MODE_BITS_MASK;

        self.switch_processor_mode(old_mode_bits, Self::ABORT_MODE_BITS);
        self.set_saved_program_status(saved_cpsr, Self::ABORT_MODE_BITS);

        self.registers
            .set_lr(self.current_instruction_address.wrapping_add(8));
        self.cpsr.raw_value = (saved_cpsr & !Self::MODE_BITS_MASK & !Self::IT_BITS_MASK)
            | Self::ABORT_MODE_BITS
            | Self::ASYNC_ABORT_DISABLED_BIT;
        self.it_state = 0;
        self.cpsr.set_thumb_state(false);
        self.cpsr.set_irq_disabled(true);

        self.cp15.write(15, 0, 6, 0, 0, virtual_address);
        self.cp15.write(
            15,
            0,
            5,
            0,
            0,
            Self::data_fault_status(reason) | if is_write { Self::DFSR_WRITE_NOT_READ_BIT } else { 0 },
        );

        self.registers
            .set_pc(self.exception_vector_base_address().wrapping_add(0x10));
        true
    }

    fn data_fault_status(reason: TranslationFaultReason) -> u32 {
        match reason {
            TranslationFaultReason::SectionTranslation => 0b00101,
            TranslationFaultReason::PageTranslation => 0b00111,
            TranslationFaultReason::DomainFault { is_page } => {
                if is_page {
                    0b01011
                } else {
                    0b01001
                }
            }
            TranslationFaultReason::PermissionFault { is_page } => {
                if is_page {
                    0b01111
                } else {
                    0b01101
                }
            }
        }
    }

    fn cp15_write_affects_translation(crn: i32, opc2: i32) -> bool {
        crn == 1 || crn == 3 || (crn == 2 && opc2 == 1)
    }

    pub fn take_supervisor_call(&mut self) {
        if self.cpsr.raw_value & Self::MODE_BITS_MASK == Self::USER_MODE_BITS {
            let mut filter = self.user_supervisor_call_filter.take();
            let mut handled = None;
            if let Some(function) = filter.as_mut() {
                handled = function(self);
            }
            self.user_supervisor_call_filter = filter;
            if let Some(result) = handled {
                self.registers[0] = result;
                self.cpsr.raw_value &= !(1 << 29);
                return;
            }
        }
        let saved_cpsr = Self::cpsr_with_it_state(
            self.cpsr.raw_value,
            if self.cpsr.thumb_state() { self.it_state } else { 0 },
        );
        self.switch_processor_mode(saved_cpsr & Self::MODE_BITS_MASK, Self::SVC_MODE_BITS);
        self.set_saved_program_status(saved_cpsr, Self::SVC_MODE_BITS);
        self.registers.set_lr(self.registers.pc());
        self.cpsr.raw_value =
            (saved_cpsr & !Self::MODE_BITS_MASK & !Self::IT_BITS_MASK) | Self::SVC_MODE_BITS;
        self.it_state = 0;
        self.cpsr.set_thumb_state(false);
        self.cpsr.set_irq_disabled(true);
        self.registers
            .set_pc(self.exception_vector_base_address().wrapping_add(0x08));
    }

    pub fn return_from_exception(&mut self, address: u32, saved_cpsr: u32) {
        let old_mode_bits = self.cpsr.raw_value & Self::MODE_BITS_MASK;
        self.cpsr.raw_value = saved_cpsr & !Self::IT_BITS_MASK;
        self.it_state = Self::it_state_from_cpsr(saved_cpsr);
        self.switch_processor_mode(old_mode_bits, self.cpsr.raw_value & Self::MODE_BITS_MASK);
        self.registers.set_pc(
            address
                & if self.cpsr.thumb_state() {
                    !1u32
                } else {
                    !3u32
                },
        );
    }

    pub fn return_from_supervisor_call(&mut self, result: u32, success: bool) {
        let spsr = self
            .saved_program_status(Self::SVC_MODE_BITS)
            .unwrap_or(self.cpsr.raw_value);
        let return_address = self.registers.lr();
        let mut user_cpsr = spsr;
        if success {
            user_cpsr &= !(1 << 29);
        } else {
            user_cpsr |= 1 << 29;
        }
        self.registers[0] = result;
        self.return_from_exception(return_address, user_cpsr);
    }

    fn user_bank_register(&self, index: usize) -> u32 {
        let mode = self.cpsr.raw_value & Self::MODE_BITS_MASK;
        if Self::bank_key(mode) == Self::USER_MODE_BITS {
            return self.registers[index];
        }
        match index {
            13 => self.registers.banked_stack_pointer(Self::USER_MODE_BITS),
            14 => self.registers.banked_link_register(Self::USER_MODE_BITS),
            8..=12 if mode == Self::FIQ_MODE_BITS => self.registers.shared_bank[index - 8],
            _ => self.registers[index],
        }
    }

    fn set_user_bank_register(&mut self, index: usize, value: u32) {
        let mode = self.cpsr.raw_value & Self::MODE_BITS_MASK;
        if Self::bank_key(mode) == Self::USER_MODE_BITS {
            self.registers[index] = value;
            return;
        }
        match index {
            13 => self.registers.set_banked_stack_pointer(value, Self::USER_MODE_BITS),
            14 => self.registers.set_banked_link_register(value, Self::USER_MODE_BITS),
            8..=12 if mode == Self::FIQ_MODE_BITS => self.registers.shared_bank[index - 8] = value,
            _ => self.registers[index] = value,
        }
    }

    fn stack_pointer(&self, for_mode: u32) -> u32 {
        if Self::bank_key(for_mode)
            == Self::bank_key(self.cpsr.raw_value & Self::MODE_BITS_MASK)
        {
            self.registers.sp()
        } else {
            self.registers.banked_stack_pointer(Self::bank_key(for_mode))
        }
    }

    fn set_stack_pointer(&mut self, value: u32, for_mode: u32) {
        if Self::bank_key(for_mode)
            == Self::bank_key(self.cpsr.raw_value & Self::MODE_BITS_MASK)
        {
            self.registers.set_sp(value);
        } else {
            self.registers
                .set_banked_stack_pointer(value, Self::bank_key(for_mode));
        }
    }

    fn return_state_address(base: u32, increment: bool, before: bool) -> u32 {
        if increment {
            if before {
                base.wrapping_add(4)
            } else {
                base
            }
        } else if before {
            base.wrapping_sub(8)
        } else {
            base.wrapping_sub(4)
        }
    }

    pub(crate) fn operand_value(&self, register: usize) -> u32 {
        if register == Registers::PC_INDEX {
            self.registers.pc_for_operand_read()
        } else {
            self.registers[register]
        }
    }

    // ---------------------------------------------------------------------
    // ARM instruction execution
    // ---------------------------------------------------------------------

    pub(crate) fn execute(
        &mut self,
        instruction: ArmInstruction,
        _raw_word: u32,
        instruction_address: u32,
    ) {
        if self.fpexc & Self::FPEXC_ENABLE_BIT == 0 {
            if let Some(condition) = instruction.floating_point_unit_condition() {
                if self.cpsr.is_satisfied(condition) {
                    self.raise_undefined_instruction();
                }
                return;
            }
        }
        match instruction {
            ArmInstruction::Swap(instr) => {
                if self.cpsr.is_satisfied(instr.condition) {
                    self.execute_swap(instr);
                }
            }
            ArmInstruction::DataProcessing(instr) => {
                if self.cpsr.is_satisfied(instr.condition) {
                    self.execute_data_processing(instr);
                }
            }
            ArmInstruction::Branch(instr) => {
                if self.cpsr.is_satisfied(instr.condition) {
                    self.execute_branch(instr);
                }
            }
            ArmInstruction::BranchExchange(instr) => {
                if self.cpsr.is_satisfied(instr.condition) {
                    self.execute_branch_exchange(instr);
                }
            }
            ArmInstruction::BranchLinkExchangeImmediate(instr) => {
                self.execute_branch_link_exchange_immediate(instr);
            }
            ArmInstruction::LoadStore(instr) => {
                if self.cpsr.is_satisfied(instr.condition) {
                    self.execute_load_store(instr);
                }
            }
            ArmInstruction::BlockDataTransfer(instr) => {
                if self.cpsr.is_satisfied(instr.condition) {
                    self.execute_block_data_transfer(instr);
                }
            }
            ArmInstruction::HalfwordDataTransfer(instr) => {
                if self.cpsr.is_satisfied(instr.condition) {
                    self.execute_halfword_data_transfer(instr);
                }
            }
            ArmInstruction::LoadStoreDual(instr) => {
                if self.cpsr.is_satisfied(instr.condition) {
                    self.execute_load_store_dual(instr);
                }
            }
            ArmInstruction::MovWide(instr) => {
                if self.cpsr.is_satisfied(instr.condition) {
                    self.execute_mov_wide(instr);
                }
            }
            ArmInstruction::MoveFromStatusRegister(instr) => {
                if self.cpsr.is_satisfied(instr.condition) {
                    self.execute_move_from_status_register(instr);
                }
            }
            ArmInstruction::MoveToStatusRegister(instr) => {
                if self.cpsr.is_satisfied(instr.condition) {
                    self.execute_move_to_status_register(instr);
                }
            }
            ArmInstruction::CoprocessorRegisterTransfer(instr) => {
                if self.cpsr.is_satisfied(instr.condition) {
                    self.execute_coprocessor_register_transfer(instr, instruction_address);
                }
            }
            ArmInstruction::ChangeProcessorState(instr) => {
                self.execute_change_processor_state(instr);
            }
            ArmInstruction::UqSub8(instr) => {
                if self.cpsr.is_satisfied(instr.condition) {
                    self.execute_uqsub8(instr);
                }
            }
            ArmInstruction::Rev(instr) => {
                if self.cpsr.is_satisfied(instr.condition) {
                    self.execute_rev(instr);
                }
            }
            ArmInstruction::BitFieldInsert(instr) => {
                if self.cpsr.is_satisfied(instr.condition) {
                    self.execute_bit_field_insert(instr);
                }
            }
            ArmInstruction::BitFieldExtract(instr) => {
                if self.cpsr.is_satisfied(instr.condition) {
                    self.execute_bit_field_extract(instr);
                }
            }
            ArmInstruction::Multiply(instr) => {
                if self.cpsr.is_satisfied(instr.condition) {
                    self.execute_multiply(instr);
                }
            }
            ArmInstruction::Clz(instr) => {
                if self.cpsr.is_satisfied(instr.condition) {
                    self.execute_clz(instr);
                }
            }
            ArmInstruction::LoadExclusiveDouble(instr) => {
                if self.cpsr.is_satisfied(instr.condition) {
                    self.execute_load_exclusive_double(instr);
                }
            }
            ArmInstruction::StoreExclusiveDouble(instr) => {
                if self.cpsr.is_satisfied(instr.condition) {
                    self.execute_store_exclusive_double(instr);
                }
            }
            ArmInstruction::LoadExclusive(instr) => {
                if self.cpsr.is_satisfied(instr.condition) {
                    self.execute_load_exclusive(instr);
                }
            }
            ArmInstruction::StoreExclusive(instr) => {
                if self.cpsr.is_satisfied(instr.condition) {
                    self.execute_store_exclusive(instr);
                }
            }
            ArmInstruction::MemoryBarrier => {}
            ArmInstruction::ClearExclusive => {
                self.exclusive_monitor_address = None;
            }
            ArmInstruction::BitwiseExclusiveOr(instr) => {
                self.execute_bitwise_exclusive_or(instr);
            }
            ArmInstruction::NeonModifiedImmediate(instr) => {
                self.execute_neon_modified_immediate(instr);
            }
            ArmInstruction::BitwiseOr(instr) => {
                self.execute_bitwise_or(instr);
            }
            ArmInstruction::IntegerAdd(instr) => {
                self.execute_integer_add(instr);
            }
            ArmInstruction::VectorExtract(instr) => {
                self.execute_vector_extract(instr);
            }
            ArmInstruction::VectorShiftImmediate(instr) => {
                self.execute_vector_shift_immediate(instr);
            }
            ArmInstruction::ElementLoadStore(instr) => {
                self.execute_element_load_store(instr);
            }
            ArmInstruction::ReverseElements(instr) => {
                self.execute_reverse_elements(instr);
            }
            ArmInstruction::ExtensionRegisterLoadStore(instr) => {
                if self.cpsr.is_satisfied(instr.condition) {
                    self.execute_extension_register_load_store(instr);
                }
            }
            ArmInstruction::VfpTwoRegisterTransfer(instr) => {
                if self.cpsr.is_satisfied(instr.condition) {
                    self.execute_vfp_two_register_transfer(instr);
                }
            }
            ArmInstruction::VfpDataProcessing(instr) => {
                if self.cpsr.is_satisfied(instr.condition) {
                    self.execute_vfp_data_processing(&instr);
                }
            }
            ArmInstruction::Neon(instr) => {
                self.execute_neon(instr);
            }
            ArmInstruction::Media(instr) => {
                if self.cpsr.is_satisfied(instr.condition) {
                    self.execute_media(instr);
                }
            }
            ArmInstruction::NeonStructureLoadStore(instr) => {
                self.execute_neon_structure_load_store(instr);
            }
            ArmInstruction::Hint(instr) => {
                if self.cpsr.is_satisfied(instr.condition)
                    && instr.hint == ProcessorHint::WaitForInterrupt
                {
                    self.wait_for_interrupt();
                }
            }
            ArmInstruction::SupervisorCall(instr) => {
                if self.cpsr.is_satisfied(instr.condition) {
                    self.take_supervisor_call();
                }
            }
            ArmInstruction::StoreReturnState(instr) => {
                self.execute_store_return_state(instr);
            }
            ArmInstruction::ReturnFromException(instr) => {
                self.execute_return_from_exception(instr);
            }
            ArmInstruction::Unsupported { raw_word } => {
                if !self.trap_in_user_mode(raw_word, instruction_address) {
                    self.last_error = Some(CpuError::UnsupportedInstruction {
                        raw_word,
                        address: instruction_address,
                    });
                }
            }
            ArmInstruction::Undefined { raw_word } => {
                if !self.trap_in_user_mode(raw_word, instruction_address) {
                    self.last_error = Some(CpuError::UndefinedInstruction {
                        raw_word,
                        address: instruction_address,
                    });
                }
            }
        }
    }

    fn execute_mov_wide(&mut self, instr: MovWideInstruction) {
        if instr.is_top {
            self.registers[instr.rd] =
                (self.registers[instr.rd] & 0x0000_FFFF) | ((instr.imm16 as u32) << 16);
        } else {
            self.registers[instr.rd] = instr.imm16 as u32;
        }
    }

    fn execute_move_from_status_register(&mut self, instr: MrsInstruction) {
        if instr.is_spsr {
            self.registers[instr.rd] =
                self.saved_program_status(self.cpsr.raw_value & Self::MODE_BITS_MASK)
                    .unwrap_or(0);
        } else {
            self.registers[instr.rd] = self.cpsr.raw_value;
        }
    }

    fn execute_move_to_status_register(&mut self, instr: MsrInstruction) {
        let value = match instr.source {
            MsrSource::Register(rm) => self.operand_value(rm),
            MsrSource::Immediate(imm) => imm,
        };
        let mut write_mask: u32 = 0;
        for bit_index in 0..4 {
            if instr.field_mask & (1 << bit_index) != 0 {
                write_mask |= Self::MSR_BYTE_MASKS[bit_index];
            }
        }

        if instr.is_spsr {
            let mode_bits = self.cpsr.raw_value & Self::MODE_BITS_MASK;
            let old = self.saved_program_status(mode_bits).unwrap_or(0);
            self.set_saved_program_status(
                (old & !write_mask) | (value & write_mask),
                mode_bits,
            );
            return;
        }

        let old_mode_bits = self.cpsr.raw_value & Self::MODE_BITS_MASK;
        self.cpsr.raw_value = (self.cpsr.raw_value & !write_mask) | (value & write_mask);
        if write_mask & 0x0000_00FF != 0 {
            let new_mode_bits = self.cpsr.raw_value & Self::MODE_BITS_MASK;
            self.switch_processor_mode(old_mode_bits, new_mode_bits);
        }
    }

    pub(crate) fn execute_coprocessor_register_transfer(
        &mut self,
        instr: CoprocessorRegisterTransferInstruction,
        instruction_address: u32,
    ) {
        if self.execute_vfp_register_transfer(&instr) {
            return;
        }
        if instr.is_load {
            let value = self
                .cp15
                .read(instr.coprocessor, instr.opc1, instr.crn, instr.crm, instr.opc2);
            if instr.rt == Registers::PC_INDEX {
                return;
            }
            self.registers[instr.rt] = value;
        } else {
            let value = self.operand_value(instr.rt);

            if instr.coprocessor == 15
                && instr.opc1 == 0
                && instr.crn == 1
                && instr.crm == 0
                && instr.opc2 == 0
                && value & Self::SCTLR_ACCESS_FLAG_ENABLE_BIT != 0
            {
                self.last_error = Some(CpuError::UnimplementedHardwareFeature {
                    description: "ios enabled SCTLR.AFE (access-flag AP model) — only the legacy 3-bit AP model is implemented".to_string(),
                    address: instruction_address,
                });
                return;
            }

            self.cp15
                .write(instr.coprocessor, instr.opc1, instr.crn, instr.crm, instr.opc2, value);
            if instr.coprocessor == 15 && instr.opc1 == 0 && instr.crn == 8 {
                self.maintain_tlb(instr.opc2, value);
            } else if instr.coprocessor == 15
                && Self::cp15_write_affects_translation(instr.crn, instr.opc2)
            {
                self.flush_tlb();
            }
        }
    }

    fn execute_change_processor_state(&mut self, instr: ChangeProcessorStateInstruction) {
        if self.cpsr.raw_value & Self::MODE_BITS_MASK == Self::USER_MODE_BITS {
            return;
        }
        if instr.affects_irq {
            self.cpsr.set_irq_disabled(!instr.enable);
        }
        if instr.affects_fiq {
            self.cpsr.set_fiq_disabled(!instr.enable);
        }
        if instr.affects_abort {
            if instr.enable {
                self.cpsr.raw_value &= !Self::ASYNC_ABORT_DISABLED_BIT;
            } else {
                self.cpsr.raw_value |= Self::ASYNC_ABORT_DISABLED_BIT;
            }
        }
        if instr.changes_mode {
            let old_mode_bits = self.cpsr.raw_value & Self::MODE_BITS_MASK;
            self.cpsr.raw_value =
                (self.cpsr.raw_value & !Self::MODE_BITS_MASK) | (instr.mode & Self::MODE_BITS_MASK);
            self.switch_processor_mode(old_mode_bits, instr.mode & Self::MODE_BITS_MASK);
        }
    }

    fn execute_uqsub8(&mut self, instr: UqSub8Instruction) {
        let rn = self.registers[instr.rn];
        let rm = self.registers[instr.rm];
        let mut result: u32 = 0;
        for byte_index in 0..4 {
            let shift = byte_index * 8;
            let a = ((rn >> shift) & 0xFF) as i32;
            let b = ((rm >> shift) & 0xFF) as i32;
            let clamped = (a - b).max(0) as u32;
            result |= clamped << shift;
        }
        self.registers[instr.rd] = result;
    }

    fn execute_rev(&mut self, instr: RevInstruction) {
        self.registers[instr.rd] = self.registers[instr.rm].swap_bytes();
    }

    fn execute_bit_field_insert(&mut self, instr: BitFieldInsertInstruction) {
        let source_value = instr
            .source_register
            .map(|r| self.registers[r])
            .unwrap_or(0);
        let width = instr.width as u32;
        let lsb = instr.lsb as u32;
        let mask: u32 = if width >= 32 {
            0xFFFF_FFFF
        } else {
            (1u32 << width) - 1
        };
        let shifted_mask = mask << lsb;
        self.registers[instr.rd] =
            (self.registers[instr.rd] & !shifted_mask) | ((source_value & mask) << lsb);
    }

    fn execute_bit_field_extract(&mut self, instr: BitFieldExtractInstruction) {
        let width = instr.width as u32;
        let mask: u32 = if width >= 32 {
            0xFFFF_FFFF
        } else {
            (1u32 << width) - 1
        };
        self.registers[instr.rd] = (self.registers[instr.rn] >> (instr.lsb as u32)) & mask;
    }

    fn execute_multiply(&mut self, instr: MultiplyInstruction) {
        let m = self.registers[instr.rm];
        let s = self.registers[instr.rs];

        if !instr.kind.is_long() {
            let product = m.wrapping_mul(s);
            let result = match instr.kind {
                MultiplyKind::Mla => product.wrapping_add(self.registers[instr.ra]),
                MultiplyKind::Mls => self.registers[instr.ra].wrapping_sub(product),
                _ => product,
            };
            self.registers[instr.rd] = result;
            if instr.set_flags {
                self.cpsr.set_negative(bit(result, 31));
                self.cpsr.set_zero(result == 0);
            }
            return;
        }

        let accumulator =
            ((self.registers[instr.rd] as u64) << 32) | self.registers[instr.ra] as u64;
        let unsigned_product = (m as u64).wrapping_mul(s as u64);
        let signed_product =
            ((m as i32 as i64).wrapping_mul(s as i32 as i64)) as u64;
        let result: u64 = match instr.kind {
            MultiplyKind::Umull => unsigned_product,
            MultiplyKind::Umlal => unsigned_product.wrapping_add(accumulator),
            MultiplyKind::Smull => signed_product,
            MultiplyKind::Smlal => signed_product.wrapping_add(accumulator),
            _ => unsigned_product
                .wrapping_add(self.registers[instr.rd] as u64)
                .wrapping_add(self.registers[instr.ra] as u64),
        };
        self.registers[instr.ra] = result as u32;
        self.registers[instr.rd] = (result >> 32) as u32;
        if instr.set_flags {
            self.cpsr.set_negative(result >> 63 == 1);
            self.cpsr.set_zero(result == 0);
        }
    }

    fn execute_clz(&mut self, instr: ClzInstruction) {
        self.registers[instr.rd] = self.registers[instr.rm].leading_zeros();
    }

    fn execute_swap(&mut self, instr: SwapInstruction) {
        let address = self.registers[instr.rn];
        match self.execute_swap_inner(instr, address) {
            Ok(()) => {}
            Err(error) => self.handle_memory_error(error, address),
        }
    }

    fn execute_swap_inner(
        &mut self,
        instr: SwapInstruction,
        address: u32,
    ) -> Result<(), MemoryAccessError> {
        if !instr.is_byte && address & 3 != 0 {
            return Err(MemoryAccessError::Misaligned { address, width: 4 });
        }
        let source = self.translated_address(address, Access::Read)?;
        let target = self.translated_address(address, Access::Write)?;
        let value = if instr.is_byte {
            self.read_physical8(source)? as u32
        } else {
            self.read_physical32(source)?
        };
        if instr.is_byte {
            self.write_physical8(self.registers[instr.rm] as u8, target)?;
        } else {
            self.write_physical32(self.registers[instr.rm], target)?;
        }
        self.registers[instr.rd] = value;
        Ok(())
    }

    fn execute_load_exclusive(&mut self, instr: LoadExclusiveInstruction) {
        let address = self
            .operand_value(instr.rn)
            .wrapping_add(instr.offset);
        match self.execute_load_exclusive_inner(&instr, address) {
            Ok(()) => {}
            Err(error) => self.handle_memory_error(error, address),
        }
    }

    fn execute_load_exclusive_inner(
        &mut self,
        instr: &LoadExclusiveInstruction,
        address: u32,
    ) -> Result<(), MemoryAccessError> {
        let physical = self.translated_address(address, Access::Read)?;
        let value = match instr.size {
            1 => self.read_physical8(physical)? as u32,
            2 => self.read_physical16(physical)? as u32,
            _ => self.read_physical32(physical)?,
        };
        self.registers[instr.rt] = value;
        self.exclusive_monitor_address = Some(address);
        Ok(())
    }

    fn execute_load_exclusive_double(&mut self, instr: LoadExclusiveDoubleInstruction) {
        let address = self.operand_value(instr.rn);
        match self.execute_load_exclusive_double_inner(&instr, address) {
            Ok(()) => {}
            Err(error) => self.handle_memory_error(error, address),
        }
    }

    fn execute_load_exclusive_double_inner(
        &mut self,
        instr: &LoadExclusiveDoubleInstruction,
        address: u32,
    ) -> Result<(), MemoryAccessError> {
        let low = self.translated_address(address, Access::Read)?;
        let high = self.translated_address(address.wrapping_add(4), Access::Read)?;
        self.registers[instr.rt] = self.read_physical32(low)?;
        self.registers[instr.rt2] = self.read_physical32(high)?;
        self.exclusive_monitor_address = Some(address);
        Ok(())
    }

    fn execute_store_exclusive(&mut self, instr: StoreExclusiveInstruction) {
        let address = self
            .operand_value(instr.rn)
            .wrapping_add(instr.offset);
        if !self.take_exclusive_monitor(address) {
            self.registers[instr.rd] = 1;
            return;
        }
        match self.execute_store_exclusive_inner(&instr, address) {
            Ok(()) => self.registers[instr.rd] = 0,
            Err(error) => self.handle_memory_error(error, address),
        }
    }

    fn execute_store_exclusive_inner(
        &mut self,
        instr: &StoreExclusiveInstruction,
        address: u32,
    ) -> Result<(), MemoryAccessError> {
        let physical = self.translated_address(address, Access::Write)?;
        let value = self.registers[instr.rt];
        match instr.size {
            1 => self.write_physical8(value as u8, physical),
            2 => self.write_physical16(value as u16, physical),
            _ => self.write_physical32(value, physical),
        }
    }

    fn execute_store_exclusive_double(&mut self, instr: StoreExclusiveDoubleInstruction) {
        let address = self.operand_value(instr.rn);
        if !self.take_exclusive_monitor(address) {
            self.registers[instr.rd] = 1;
            return;
        }
        match self.execute_store_exclusive_double_inner(&instr, address) {
            Ok(()) => self.registers[instr.rd] = 0,
            Err(error) => self.handle_memory_error(error, address),
        }
    }

    fn execute_store_exclusive_double_inner(
        &mut self,
        instr: &StoreExclusiveDoubleInstruction,
        address: u32,
    ) -> Result<(), MemoryAccessError> {
        let low = self.translated_address(address, Access::Write)?;
        let high = self.translated_address(address.wrapping_add(4), Access::Write)?;
        self.write_physical32(self.registers[instr.rt], low)?;
        self.write_physical32(self.registers[instr.rt2], high)?;
        Ok(())
    }

    fn take_exclusive_monitor(&mut self, address: u32) -> bool {
        let matches = self.exclusive_monitor_address == Some(address);
        self.exclusive_monitor_address = None;
        matches
    }

    fn execute_data_processing(&mut self, instr: DataProcessingInstruction) {
        let shifted = instr
            .operand2
            .resolve(&self.registers, self.cpsr.carry());
        let rn_value = if instr.op.uses_rn() {
            self.operand_value(instr.rn)
        } else {
            0
        };

        let result: u32;
        let mut arithmetic_carry = shifted.carry_out;
        let mut arithmetic_overflow = self.cpsr.overflow();

        match instr.op {
            DataProcessingOp::And | DataProcessingOp::Tst => {
                result = rn_value & shifted.value;
            }
            DataProcessingOp::Eor | DataProcessingOp::Teq => {
                result = rn_value ^ shifted.value;
            }
            DataProcessingOp::Orr => result = rn_value | shifted.value,
            DataProcessingOp::Bic => result = rn_value & !shifted.value,
            DataProcessingOp::Mov => result = shifted.value,
            DataProcessingOp::Mvn => result = !shifted.value,
            DataProcessingOp::Add | DataProcessingOp::Cmn => {
                let r = super::alu::add(rn_value, shifted.value);
                result = r.value;
                arithmetic_carry = r.carry_out;
                arithmetic_overflow = r.overflow;
            }
            DataProcessingOp::Adc => {
                let r = super::alu::add_with_carry(rn_value, shifted.value, self.cpsr.carry());
                result = r.value;
                arithmetic_carry = r.carry_out;
                arithmetic_overflow = r.overflow;
            }
            DataProcessingOp::Sub | DataProcessingOp::Cmp => {
                let r = super::alu::subtract(rn_value, shifted.value);
                result = r.value;
                arithmetic_carry = r.carry_out;
                arithmetic_overflow = r.overflow;
            }
            DataProcessingOp::Sbc => {
                let r = super::alu::subtract_with_carry(rn_value, shifted.value, self.cpsr.carry());
                result = r.value;
                arithmetic_carry = r.carry_out;
                arithmetic_overflow = r.overflow;
            }
            DataProcessingOp::Rsb => {
                let r = super::alu::subtract(shifted.value, rn_value);
                result = r.value;
                arithmetic_carry = r.carry_out;
                arithmetic_overflow = r.overflow;
            }
            DataProcessingOp::Rsc => {
                let r = super::alu::subtract_with_carry(shifted.value, rn_value, self.cpsr.carry());
                result = r.value;
                arithmetic_carry = r.carry_out;
                arithmetic_overflow = r.overflow;
            }
        }

        if !instr.op.is_comparison() {
            self.registers[instr.rd] = result;
        }

        let mode_bits_before_write = self.cpsr.raw_value & Self::MODE_BITS_MASK;
        let is_exception_return = instr.set_flags
            && instr.rd == Registers::PC_INDEX
            && !instr.op.is_comparison()
            && mode_bits_before_write != Self::USER_MODE_BITS
            && mode_bits_before_write != Self::SYSTEM_MODE_BITS
            && self.saved_program_status(mode_bits_before_write).is_some();

        if instr.set_flags && !is_exception_return {
            if instr.rd != Registers::PC_INDEX || instr.op.is_comparison() {
                self.cpsr.set_negative(bit(result, 31));
                self.cpsr.set_zero(result == 0);
                self.cpsr.set_carry(if instr.op.is_logical() {
                    shifted.carry_out
                } else {
                    arithmetic_carry
                });
                if !instr.op.is_logical() {
                    self.cpsr.set_overflow(arithmetic_overflow);
                }
            }
        }

        if instr.rd == Registers::PC_INDEX && !instr.op.is_comparison() {
            if is_exception_return {
                if let Some(saved_cpsr) = self.saved_program_status(mode_bits_before_write) {
                    self.cpsr.raw_value = saved_cpsr & !Self::IT_BITS_MASK;
                    self.it_state = Self::it_state_from_cpsr(saved_cpsr);
                    let new_mode = self.cpsr.raw_value & Self::MODE_BITS_MASK;
                    self.switch_processor_mode(mode_bits_before_write, new_mode);
                    self.registers.set_pc(result);
                }
            } else {
                self.cpsr.set_thumb_state(bit(result, 0));
                self.registers.set_pc(result & !1);
            }
        }
    }

    fn execute_branch(&mut self, instr: BranchInstruction) {
        let target = (self.registers.pc_for_operand_read() as i32)
            .wrapping_add(instr.signed_offset) as u32;
        if instr.link {
            self.registers.set_lr(self.registers.pc());
        }
        self.registers.set_pc(target);
    }

    fn execute_branch_exchange(&mut self, instr: BranchExchangeInstruction) {
        let target = self.operand_value(instr.rm);
        if instr.link {
            self.registers.set_lr(self.registers.pc());
        }
        self.cpsr.set_thumb_state(bit(target, 0));
        self.registers.set_pc(target & !1);
    }

    fn execute_branch_link_exchange_immediate(
        &mut self,
        instr: BranchLinkExchangeImmediateInstruction,
    ) {
        let target = (self.registers.pc_for_operand_read() as i32)
            .wrapping_add(instr.signed_offset) as u32;
        self.registers.set_lr(self.registers.pc());
        self.cpsr.set_thumb_state(true);
        self.registers.set_pc(target);
    }

    fn execute_block_data_transfer(&mut self, instr: BlockDataTransferInstruction) {
        let base_value = self.operand_value(instr.rn);
        let count = instr.register_list.count_ones();
        if count == 0 {
            return;
        }
        let transfer_size = count * 4;

        let start_address = if instr.add_offset {
            if instr.pre_indexed {
                base_value.wrapping_add(4)
            } else {
                base_value
            }
        } else if instr.pre_indexed {
            base_value.wrapping_sub(transfer_size)
        } else {
            base_value.wrapping_sub(transfer_size).wrapping_add(4)
        };

        let is_exception_return = instr.user_registers
            && instr.is_load
            && (instr.register_list & (1 << Registers::PC_INDEX)) != 0;
        let uses_user_bank = instr.user_registers && !is_exception_return;
        let mut loaded_pc: Option<u32> = None;

        let mut address = start_address;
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
                if index == Registers::PC_INDEX {
                    loaded_pc = Some(value);
                } else if uses_user_bank {
                    self.set_user_bank_register(index, value);
                } else {
                    self.registers[index] = value;
                }
            } else {
                let value = if uses_user_bank {
                    self.user_bank_register(index)
                } else {
                    self.operand_value(index)
                };
                if let Err(error) = self.write_physical32(value, physical_address) {
                    self.handle_memory_error(error, address);
                    return;
                }
            }
            address = address.wrapping_add(4);
        }

        if instr.writeback {
            self.registers[instr.rn] = if instr.add_offset {
                base_value.wrapping_add(transfer_size)
            } else {
                base_value.wrapping_sub(transfer_size)
            };
        }

        if let Some(loaded_pc) = loaded_pc {
            let current_mode = self.cpsr.raw_value & Self::MODE_BITS_MASK;
            let mut restored = false;
            if is_exception_return {
                if let Some(spsr) = self.saved_program_status(current_mode) {
                    self.return_from_exception(loaded_pc, spsr);
                    restored = true;
                }
            }
            if !restored {
                self.cpsr.set_thumb_state(bit(loaded_pc, 0));
                self.registers.set_pc(loaded_pc & !1);
            }
        }
    }

    fn execute_load_store(&mut self, instr: LoadStoreInstruction) {
        let base = self.operand_value(instr.rn);
        let offset_value: u32 = match instr.offset {
            LoadStoreOffset::Immediate(value) => value,
            LoadStoreOffset::Register {
                rm,
                shift_type,
                shift_amount,
            } => ShifterOperand::ShiftedRegister {
                rm,
                shift_type,
                shift_amount,
            }
            .resolve(&self.registers, self.cpsr.carry())
            .value,
        };
        let offset_address = if instr.add_offset {
            base.wrapping_add(offset_value)
        } else {
            base.wrapping_sub(offset_value)
        };
        let transfer_address = if instr.pre_indexed {
            offset_address
        } else {
            base
        };
        let width = if instr.is_byte { 1 } else { 4 };

        if instr.is_load {
            match self.read_data(transfer_address, width) {
                Ok(value) => {
                    if instr.rd == Registers::PC_INDEX {
                        self.cpsr.set_thumb_state(bit(value, 0));
                        self.registers.set_pc(value & !1);
                    } else {
                        self.registers[instr.rd] = value;
                    }
                }
                Err(error) => {
                    self.handle_memory_error(error, transfer_address);
                    return;
                }
            }
        } else {
            let value = self.operand_value(instr.rd);
            if let Err(error) = self.write_data(value, transfer_address, width) {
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

    fn execute_halfword_data_transfer(&mut self, instr: HalfwordDataTransferInstruction) {
        let base = self.operand_value(instr.rn);
        let offset_value: u32 = match instr.offset {
            HalfwordTransferOffset::Immediate(value) => value,
            HalfwordTransferOffset::Register(rm) => self.operand_value(rm),
        };
        let offset_address = if instr.add_offset {
            base.wrapping_add(offset_value)
        } else {
            base.wrapping_sub(offset_value)
        };
        let transfer_address = if instr.pre_indexed {
            offset_address
        } else {
            base
        };

        if instr.is_load {
            let result = match instr.kind {
                HalfwordTransferKind::UnsignedHalfword => self.read_data(transfer_address, 2),
                HalfwordTransferKind::SignedByte => self
                    .read_data(transfer_address, 1)
                    .map(|v| (v as u8 as i8 as i32) as u32),
                HalfwordTransferKind::SignedHalfword => self
                    .read_data(transfer_address, 2)
                    .map(|v| (v as u16 as i16 as i32) as u32),
            };
            match result {
                Ok(value) => self.registers[instr.rd] = value,
                Err(error) => {
                    self.handle_memory_error(error, transfer_address);
                    return;
                }
            }
        } else {
            let value = self.operand_value(instr.rd);
            if let Err(error) = self.write_data(value, transfer_address, 2) {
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

    fn execute_load_store_dual(&mut self, instr: LoadStoreDualInstruction) {
        let base = self.operand_value(instr.rn);
        let offset_value: u32 = match instr.offset {
            HalfwordTransferOffset::Immediate(value) => value,
            HalfwordTransferOffset::Register(rm) => self.operand_value(rm),
        };
        let offset_address = if instr.add_offset {
            base.wrapping_add(offset_value)
        } else {
            base.wrapping_sub(offset_value)
        };
        let transfer_address = if instr.pre_indexed {
            offset_address
        } else {
            base
        };
        let rt2 = instr.rt + 1;
        let access = if instr.is_load {
            Access::Read
        } else {
            Access::Write
        };

        match self.execute_load_store_dual_inner(instr, transfer_address, rt2, access) {
            Ok(()) => {}
            Err(error) => {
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

    fn execute_load_store_dual_inner(
        &mut self,
        instr: LoadStoreDualInstruction,
        transfer_address: u32,
        rt2: usize,
        access: Access,
    ) -> Result<(), MemoryAccessError> {
        let physical_address = self.translated_address(transfer_address, access)?;
        let second_address = transfer_address.wrapping_add(4);
        let second_physical_address = self.translated_address(second_address, access)?;
        if instr.is_load {
            self.registers[instr.rt] = self.read_physical32(physical_address)?;
            self.registers[rt2] = self.read_physical32(second_physical_address)?;
        } else {
            self.write_physical32(self.registers[instr.rt], physical_address)?;
            self.write_physical32(self.registers[rt2], second_physical_address)?;
        }
        Ok(())
    }

    pub(crate) fn address_base(&self, rn: usize) -> u32 {
        if rn != Registers::PC_INDEX {
            return self.registers[rn];
        }
        self.current_instruction_address
            .wrapping_add(if self.cpsr.thumb_state() { 4 } else { 8 })
            & !3
    }

    fn execute_store_return_state(&mut self, instr: StoreReturnStateInstruction) {
        let current_mode = self.cpsr.raw_value & Self::MODE_BITS_MASK;
        let Some(spsr) = self.saved_program_status(current_mode) else {
            return;
        };
        let base = self.stack_pointer(instr.mode);
        let address = Self::return_state_address(base, instr.increment, instr.before);
        let lr = self.registers.lr();
        match self.execute_store_return_state_inner(address, lr, spsr) {
            Ok(()) => {}
            Err(error) => {
                self.handle_memory_error(error, address);
                return;
            }
        }
        if instr.writeback {
            let new_sp = if instr.increment {
                base.wrapping_add(8)
            } else {
                base.wrapping_sub(8)
            };
            self.set_stack_pointer(new_sp, instr.mode);
        }
    }

    fn execute_store_return_state_inner(
        &mut self,
        address: u32,
        lr: u32,
        spsr: u32,
    ) -> Result<(), MemoryAccessError> {
        let first = self.translated_address(address, Access::Write)?;
        self.write_physical32(lr, first)?;
        let second = self.translated_address(address.wrapping_add(4), Access::Write)?;
        self.write_physical32(spsr, second)?;
        Ok(())
    }

    fn execute_return_from_exception(&mut self, instr: ReturnFromExceptionInstruction) {
        if self.cpsr.raw_value & Self::MODE_BITS_MASK == Self::USER_MODE_BITS {
            return;
        }
        let base = self.registers[instr.rn];
        let address = Self::return_state_address(base, instr.increment, instr.before);
        match self.read_return_state_inner(address) {
            Ok((new_pc, new_cpsr)) => {
                if instr.writeback {
                    self.registers[instr.rn] = if instr.increment {
                        base.wrapping_add(8)
                    } else {
                        base.wrapping_sub(8)
                    };
                }
                self.return_from_exception(new_pc, new_cpsr);
            }
            Err(error) => self.handle_memory_error(error, address),
        }
    }

    fn read_return_state_inner(&mut self, address: u32) -> Result<(u32, u32), MemoryAccessError> {
        let first = self.translated_address(address, Access::Read)?;
        let new_pc = self.read_physical32(first)?;
        let second = self.translated_address(address.wrapping_add(4), Access::Read)?;
        let new_cpsr = self.read_physical32(second)?;
        Ok((new_pc, new_cpsr))
    }
}
