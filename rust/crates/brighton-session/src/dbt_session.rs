//! Wires the executable x86-64 DBT backend into the Rust session.
//!
//! `SessionDbtCpu` adapts `brighton-cpu::armv7::Cpu` to the `DbtCpu` trait the
//! ported engine expects. Translated code (and the bundled in-place
//! interpreter) work on a raw 768-byte register block with the same layout as
//! Swift's `Registers.storage`; the block is exported from the CPU before each
//! native entry and imported back afterwards. Six TLB banks with host page
//! pointers live here too, and a `CodeWatchBus` wrapper records stores into
//! pages that hold translated code so the engine can invalidate them.

use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::rc::Rc;

use brighton_cpu::armv7::{Access as CpuAccess, Cp15State as CpuCp15, Cpu};
use brighton_cpu_dbt::constants::cpu::TLB_ENTRIES;
use brighton_cpu_dbt::cp15::CP15State;
use brighton_cpu_dbt::dbt_engine::{
    DbtCpu, MemoryAccess, RunResult, Statistics,
};
#[cfg(any(
    all(target_arch = "x86_64", any(target_os = "windows", target_os = "linux", target_os = "macos")),
    all(target_arch = "aarch64", any(target_os = "android", target_os = "linux", target_os = "macos"))
))]
use brighton_cpu_dbt::dbt_engine::{DBTEngine, EngineOptions};
#[cfg(any(
    all(target_arch = "x86_64", any(target_os = "windows", target_os = "linux", target_os = "macos")),
    all(target_arch = "aarch64", any(target_os = "android", target_os = "linux", target_os = "macos"))
))]
use brighton_cpu_dbt::rust_block_translator::RustBlockTranslator;
#[cfg(all(target_arch = "x86_64", any(target_os = "windows", target_os = "linux", target_os = "macos")))]
use brighton_cpu_dbt_x64::{ExecutableJit, X64Compiler, X64Host};
#[cfg(all(target_arch = "aarch64", any(target_os = "android", target_os = "linux", target_os = "macos")))]
use brighton_cpu_dbt_x64::{A64Compiler, A64Host, ExecutableJit};
use brighton_memory::{FastPathRegion, MemoryAccessError, MemoryBus, SharedSegmentedMemoryBus};

const BANKS: usize = 6;
const SLOTS: usize = BANKS * TLB_ENTRIES;
const REGISTER_BLOCK_BYTES: usize = 768;

/// State shared by the CPU memory-bus watcher and the DBT CPU adapter.
pub struct DbtShared {
    /// one bit per RAM page, set while translated code lives on that page
    code_pages: Box<[u64]>,
    dirty_pages: Vec<u32>,
    ram_base: u32,
    ram_length: u32,
    ram_pointer: u64,
}

impl DbtShared {
    pub fn new(ram_base: u32, ram_length: u32, ram_pointer: u64) -> Self {
        let pages = ((ram_length as usize) >> 12).max(1);
        Self {
            code_pages: vec![0u64; (pages + 63) / 64].into_boxed_slice(),
            dirty_pages: Vec::new(),
            ram_base,
            ram_length,
            ram_pointer,
        }
    }

    pub fn ram_pointer(&self) -> u64 {
        self.ram_pointer
    }

    fn page_index(&self, physical: u32) -> Option<usize> {
        if self.ram_length < 0x1000 {
            return None;
        }
        let offset = physical.wrapping_sub(self.ram_base);
        if offset > self.ram_length - 0x1000 {
            return None;
        }
        Some((offset >> 12) as usize)
    }

    fn is_code_page(&self, physical: u32) -> bool {
        let Some(index) = self.page_index(physical) else {
            return false;
        };
        self.code_pages[index >> 6] & (1u64 << (index & 63)) != 0
    }

    fn set_code_page(&mut self, physical: u32, value: bool) -> bool {
        let Some(index) = self.page_index(physical) else {
            return false;
        };
        let bit = 1u64 << (index & 63);
        let word = index >> 6;
        let previous = self.code_pages[word] & bit != 0;
        if value {
            self.code_pages[word] |= bit;
        } else {
            self.code_pages[word] &= !bit;
        }
        previous != value
    }

    fn clear_all(&mut self) {
        for word in self.code_pages.iter_mut() {
            *word = 0;
        }
        self.dirty_pages.clear();
    }

    fn note_write(&mut self, address: u32, length: u32) {
        if length == 0 {
            return;
        }
        let mut page = address & 0xFFFF_F000;
        let last = address.wrapping_add(length - 1) & 0xFFFF_F000;
        loop {
            if self.is_code_page(page) && !self.dirty_pages.contains(&page) {
                self.dirty_pages.push(page);
            }
            if page == last {
                break;
            }
            page = page.wrapping_add(0x1000);
        }
    }

    fn take_dirty(&mut self) -> Vec<u32> {
        std::mem::take(&mut self.dirty_pages)
    }
}

/// MemoryBus wrapper that records interpreter stores into pages holding
/// translated code (the Rust CPU has no code-page write hook of its own).
pub struct CodeWatchBus {
    inner: SharedSegmentedMemoryBus,
    shared: Rc<RefCell<DbtShared>>,
}

impl CodeWatchBus {
    pub fn new(inner: SharedSegmentedMemoryBus, shared: Rc<RefCell<DbtShared>>) -> Self {
        Self { inner, shared }
    }

    fn watched(&self, address: u32, length: u32, result: Result<(), MemoryAccessError>) -> Result<(), MemoryAccessError> {
        if result.is_ok() {
            self.shared.borrow_mut().note_write(address, length);
        }
        result
    }
}

impl MemoryBus for CodeWatchBus {
    fn length(&self) -> usize {
        self.inner.length()
    }

    fn window(&self) -> Option<(u32, u64)> {
        self.inner.window()
    }

    fn read_byte(&mut self, address: u32) -> Result<u8, MemoryAccessError> {
        self.inner.read_byte(address)
    }

    fn read_word16(&mut self, address: u32) -> Result<u16, MemoryAccessError> {
        self.inner.read_word16(address)
    }

    fn read_word32(&mut self, address: u32) -> Result<u32, MemoryAccessError> {
        self.inner.read_word32(address)
    }

    fn write_byte(&mut self, value: u8, address: u32) -> Result<(), MemoryAccessError> {
        let result = self.inner.write_byte(value, address);
        self.watched(address, 1, result)
    }

    fn write_word16(&mut self, value: u16, address: u32) -> Result<(), MemoryAccessError> {
        let result = self.inner.write_word16(value, address);
        self.watched(address, 2, result)
    }

    fn write_word32(&mut self, value: u32, address: u32) -> Result<(), MemoryAccessError> {
        let result = self.inner.write_word32(value, address);
        self.watched(address, 4, result)
    }

    fn write_bytes(&mut self, bytes: &[u8], address: u32) -> Result<(), MemoryAccessError> {
        let length = bytes.len() as u32;
        let result = self.inner.write_bytes(bytes, address);
        self.watched(address, length, result)
    }

    fn read_bytes(&mut self, count: usize, address: u32) -> Result<Vec<u8>, MemoryAccessError> {
        self.inner.read_bytes(count, address)
    }

    fn fast_path_region(&mut self, address: u32) -> Option<FastPathRegion> {
        self.inner.fast_path_region(address)
    }
}

#[repr(C, align(64))]
struct RawRegisters {
    bytes: [u8; REGISTER_BLOCK_BYTES],
}

impl RawRegisters {
    fn new() -> Box<Self> {
        Box::new(Self {
            bytes: [0u8; REGISTER_BLOCK_BYTES],
        })
    }

    fn read_u32(&self, offset: usize) -> u32 {
        u32::from_le_bytes([
            self.bytes[offset],
            self.bytes[offset + 1],
            self.bytes[offset + 2],
            self.bytes[offset + 3],
        ])
    }
}

/// `DbtCpu` implementation backed by the real session CPU.
pub struct SessionDbtCpu {
    cpu: Rc<RefCell<Cpu>>,
    raw: Box<RawRegisters>,
    /// Raw words last written to the real CPU, to skip copying unchanged
    /// state back on every engine entry.
    applied_raw: Box<RawRegisters>,
    applied_cpsr: u32,
    applied_it_state: u8,
    applied_retired: u64,
    applied_monitor: Option<u32>,
    applied_cp15: CP15State,
    shared: Rc<RefCell<DbtShared>>,
    cp15: CP15State,
    cpsr: u32,
    thumb: bool,
    it_state: u8,
    retired: u64,
    monitor: Option<u32>,
    idle_blocked: bool,
    idle_instructions_skipped: u64,
    next_device_event_at: u64,
    last_error_present: bool,
    irq_asserted: bool,
    fiq_asserted: bool,
    bus_accesses: u64,
    page_walks: u64,
    split_accesses: u64,
    tlb_tags: Box<[u32]>,
    tlb_pages: Box<[u32]>,
    tlb_hosts: Box<[usize]>,
    used_asids: [u64; 4],
    tlb_generation: u64,
    tlb_flushes: u64,
    seen_cpu_tlb_generation: Cell<u64>,
    pending_cpu_tlb_flush: Cell<bool>,
}

impl SessionDbtCpu {
    pub fn new(cpu: Rc<RefCell<Cpu>>, shared: Rc<RefCell<DbtShared>>) -> Self {
        let seen_cpu_tlb_generation = cpu.borrow().tlb_generation;
        let mut adapter = Self {
            cpu,
            raw: RawRegisters::new(),
            applied_raw: RawRegisters::new(),
            applied_cpsr: 0,
            applied_it_state: 0,
            applied_retired: 0,
            applied_monitor: None,
            applied_cp15: CP15State::default(),
            shared,
            cp15: CP15State::default(),
            cpsr: 0,
            thumb: false,
            it_state: 0,
            retired: 0,
            monitor: None,
            idle_blocked: false,
            idle_instructions_skipped: 0,
            next_device_event_at: u64::MAX,
            last_error_present: false,
            irq_asserted: false,
            fiq_asserted: false,
            bus_accesses: 0,
            page_walks: 0,
            split_accesses: 0,
            tlb_tags: vec![0u32; SLOTS].into_boxed_slice(),
            tlb_pages: vec![0u32; SLOTS].into_boxed_slice(),
            tlb_hosts: vec![0usize; SLOTS].into_boxed_slice(),
            used_asids: [0; 4],
            tlb_generation: 0,
            tlb_flushes: 0,
            seen_cpu_tlb_generation: Cell::new(seen_cpu_tlb_generation),
            pending_cpu_tlb_flush: Cell::new(false),
        };
        let cpu_source = adapter.cpu.clone();
        adapter.read_from_cpu(&cpu_source.borrow());
        adapter
    }

    fn read_from_cpu(&mut self, cpu: &Cpu) {
        cpu.export_raw_registers(&mut self.raw.bytes);
        self.cpsr = cpu.cpsr.raw_value;
        self.thumb = cpu.cpsr.thumb_state();
        self.it_state = cpu.it_state;
        self.retired = cpu.retired_instruction_count;
        self.monitor = cpu.exclusive_monitor_address;
        cp15_from_cpu(&cpu.cp15, &mut self.cp15);
        self.idle_blocked = cpu.idle_blocked;
        self.idle_instructions_skipped = cpu.idle_instructions_skipped;
        self.next_device_event_at = cpu.next_device_event_at;
        self.last_error_present = cpu.last_error.is_some();
        self.irq_asserted = cpu.irq_asserted;
        self.fiq_asserted = cpu.fiq_asserted;
        self.bus_accesses = cpu.bus_accesses;
        self.page_walks = cpu.page_walks;
        self.split_accesses = cpu.split_accesses;
        // The CPU now holds exactly the exported state.
        self.applied_raw.bytes.copy_from_slice(&self.raw.bytes);
        self.applied_cpsr = self.cpsr;
        self.applied_it_state = self.it_state;
        self.applied_retired = self.retired;
        self.applied_monitor = self.monitor;
        copy_cp15_public(&self.cp15, &mut self.applied_cp15);
    }

    fn apply_to_cpu(&mut self, cpu: &mut Cpu) {
        let non_core_changed = self.raw.bytes[64..] != self.applied_raw.bytes[64..];
        if non_core_changed {
            cpu.import_raw_registers(&self.raw.bytes);
        } else {
            let registers = self.registers();
            for index in 0..16 {
                if cpu.registers[index] != registers[index] {
                    cpu.registers[index] = registers[index];
                }
            }
        }
        self.applied_raw.bytes.copy_from_slice(&self.raw.bytes);
        if self.cpsr != self.applied_cpsr || self.thumb != (self.cpsr & 0x20 != 0) {
            cpu.cpsr.raw_value = self.cpsr;
            cpu.cpsr.set_thumb_state(self.thumb);
            self.applied_cpsr = self.cpsr;
        }
        if self.it_state != self.applied_it_state {
            cpu.it_state = self.it_state;
            self.applied_it_state = self.it_state;
        }
        if self.retired != self.applied_retired {
            cpu.retired_instruction_count = self.retired;
            self.applied_retired = self.retired;
        }
        if self.monitor != self.applied_monitor {
            cpu.exclusive_monitor_address = self.monitor;
            self.applied_monitor = self.monitor;
        }
        if !cp15_public_eq(&self.cp15, &self.applied_cp15) {
            cp15_to_cpu(&self.cp15, &mut cpu.cp15);
            copy_cp15_public(&self.cp15, &mut self.applied_cp15);
        }
    }

    fn refresh_from_cpu(&mut self) {
        let source = self.cpu.clone();
        let cpu = source.borrow();
        if cpu.tlb_generation != self.seen_cpu_tlb_generation.get() {
            // the CPU ran outside the engine (a fallback chunk, deopt or
            // hook) and did TLB maintenance: its software TLB is authoritative
            self.seen_cpu_tlb_generation.set(cpu.tlb_generation);
            self.clear_local_tlb();
            self.tlb_generation = self.tlb_generation.wrapping_add(1);
        }
        self.read_from_cpu(&cpu);
    }

    fn flush_pending_cpu_tlb(&self) {
        if self.pending_cpu_tlb_flush.replace(false) {
            let source = self.cpu.clone();
            let mut cpu = source.borrow_mut();
            cpu.flush_tlb();
            self.seen_cpu_tlb_generation.set(cpu.tlb_generation);
        }
    }

    fn apply_into_cpu(&mut self) {
        let source = self.cpu.clone();
        let mut cpu = source.borrow_mut();
        self.apply_to_cpu(&mut cpu);
    }

    fn clear_local_tlb(&mut self) {
        self.tlb_tags.iter_mut().for_each(|entry| *entry = 0);
        self.tlb_pages.iter_mut().for_each(|entry| *entry = 0);
        self.tlb_hosts.iter_mut().for_each(|entry| *entry = 0);
        self.used_asids = [0; 4];
    }

    fn host_pointer(&self, physical_page: u32) -> usize {
        let shared = self.shared.borrow();
        let offset = physical_page.wrapping_sub(shared.ram_base);
        if shared.ram_pointer == 0
            || shared.ram_length < 0x1000
            || offset > shared.ram_length - 0x1000
        {
            0
        } else {
            shared.ram_pointer as usize + offset as usize
        }
    }
}

fn cp15_from_cpu(source: &CpuCp15, target: &mut CP15State) {
    target.sctlr = source.sctlr;
    target.ttbr0 = source.ttbr0;
    target.ttbr1 = source.ttbr1;
    target.ttbcr = source.ttbcr;
    target.dacr = source.dacr;
    target.context_id = source.context_id;
    target.user_ttbr0 = source.user_ttbr0;
    target.user_ttbcr = source.user_ttbcr;
    target.thread_ids = source.thread_ids;
    target.faults = source.faults;
}

fn cp15_to_cpu(source: &CP15State, target: &mut CpuCp15) {
    target.sctlr = source.sctlr;
    target.ttbr0 = source.ttbr0;
    target.ttbr1 = source.ttbr1;
    target.ttbcr = source.ttbcr;
    target.dacr = source.dacr;
    target.context_id = source.context_id;
    target.user_ttbr0 = source.user_ttbr0;
    target.user_ttbcr = source.user_ttbcr;
    target.thread_ids = source.thread_ids;
    target.faults = source.faults;
}

fn cp15_public_eq(a: &CP15State, b: &CP15State) -> bool {
    a.sctlr == b.sctlr
        && a.ttbr0 == b.ttbr0
        && a.ttbr1 == b.ttbr1
        && a.ttbcr == b.ttbcr
        && a.dacr == b.dacr
        && a.context_id == b.context_id
        && a.user_ttbr0 == b.user_ttbr0
        && a.user_ttbcr == b.user_ttbcr
        && a.thread_ids == b.thread_ids
        && a.faults == b.faults
}

fn copy_cp15_public(source: &CP15State, target: &mut CP15State) {
    target.sctlr = source.sctlr;
    target.ttbr0 = source.ttbr0;
    target.ttbr1 = source.ttbr1;
    target.ttbcr = source.ttbcr;
    target.dacr = source.dacr;
    target.context_id = source.context_id;
    target.user_ttbr0 = source.user_ttbr0;
    target.user_ttbcr = source.user_ttbcr;
    target.thread_ids = source.thread_ids;
    target.faults = source.faults;
}

impl DbtCpu for SessionDbtCpu {
    fn ram_range(&self) -> Option<(u32, u32)> {
        let shared = self.shared.borrow();
        if shared.ram_pointer == 0 {
            return None;
        }
        Some((shared.ram_base, shared.ram_length))
    }

    fn page_bytes(&self, physical_page: u32) -> Option<Vec<u8>> {
        let shared = self.shared.borrow();
        if shared.ram_pointer == 0 || shared.ram_length < 4096 {
            return None;
        }
        let offset = physical_page.wrapping_sub(shared.ram_base);
        if offset > shared.ram_length - 4096 {
            return None;
        }
        let pointer = (shared.ram_pointer as usize + offset as usize) as *const u8;
        let bytes = unsafe { std::slice::from_raw_parts(pointer, 4096) };
        Some(bytes.to_vec())
    }

    fn translated_address(&self, virtual_address: u32, access: MemoryAccess) -> Option<u32> {
        if self.cp15.sctlr & 1 == 0 {
            return Some(virtual_address);
        }
        // The adapter's extended TLB mirrors the CPU's banks and was just used
        // by translated code, so probe it before paying for a CPU borrow/copy.
        let kind: u32 = match access {
            MemoryAccess::Read => 0,
            MemoryAccess::Write => 2,
            MemoryAccess::Execute => 4,
        };
        let user = self.cpsr & Cpu::MODE_BITS_MASK == Cpu::USER_MODE_BITS;
        let asid = self.cp15.context_id & 0xFF;
        let asid_mix = asid.wrapping_mul(0x9E37_79B1) >> 20;
        let page_index =
            ((virtual_address >> 12) ^ asid_mix) & (TLB_ENTRIES as u32 - 1);
        let slot = (((kind + u32::from(user)) as usize) * TLB_ENTRIES)
            + page_index as usize;
        let tag = (virtual_address & 0xFFFF_F000)
            | ((self.cp15.ttbcr & 7) << 9)
            | (asid << 1)
            | 1;
        if self.tlb_tags[slot] == tag {
            return Some(self.tlb_pages[slot] | (virtual_address & 0xFFF));
        }
        let access = match access {
            MemoryAccess::Read => CpuAccess::Read,
            MemoryAccess::Write => CpuAccess::Write,
            MemoryAccess::Execute => CpuAccess::Execute,
        };
        self.flush_pending_cpu_tlb();
        let mut cpu = self.cpu.borrow_mut();
        // the CPU's own walk only reads the public CP15 fields
        cp15_to_cpu(&self.cp15, &mut cpu.cp15);
        cpu.translated_address(virtual_address, access).ok()
    }

    fn registers(&self) -> &[u32; 16] {
        unsafe { &*(self.raw.bytes.as_ptr() as *const [u32; 16]) }
    }

    fn registers_mut(&mut self) -> &mut [u32; 16] {
        unsafe { &mut *(self.raw.bytes.as_mut_ptr() as *mut [u32; 16]) }
    }

    fn registers_address(&self) -> u64 {
        self.raw.bytes.as_ptr() as u64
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
        if value {
            self.cpsr |= 0x20;
        } else {
            self.cpsr &= !0x20;
        }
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
        self.idle_instructions_skipped
    }

    fn next_device_event_at(&self) -> u64 {
        self.next_device_event_at
    }

    fn last_error_present(&self) -> bool {
        self.last_error_present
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
        self.raw.read_u32(324)
    }

    fn fpscr(&self) -> u32 {
        self.raw.read_u32(320)
    }

    fn exclusive_monitor_address(&self) -> Option<u32> {
        self.monitor
    }

    fn set_exclusive_monitor_address(&mut self, value: Option<u32>) {
        self.monitor = value;
    }

    fn exception_vector_base_address(&self) -> u32 {
        if self.cp15.sctlr & (1 << 13) != 0 {
            0xFFFF_0000
        } else {
            0
        }
    }

    fn tlb_tag_context(&self) -> u32 {
        ((self.cp15.ttbcr & 7) << 9) | ((self.cp15.context_id & 0xFF) << 1) | 1
    }

    fn mark_asid_used(&mut self) {
        let asid = (self.cp15.context_id & 0xFF) as usize;
        self.used_asids[asid >> 6] |= 1u64 << (asid & 63);
    }

    fn flush_tlb(&mut self) {
        self.pending_cpu_tlb_flush.set(false);
        self.clear_local_tlb();
        self.shared.borrow_mut().clear_all();
        self.tlb_generation = self.tlb_generation.wrapping_add(1);
        self.tlb_flushes = self.tlb_flushes.wrapping_add(1);
        let cpu = self.cpu.clone();
        let mut cpu = cpu.borrow_mut();
        cpu.flush_tlb();
        self.seen_cpu_tlb_generation.set(cpu.tlb_generation);
    }

    fn note_tlb_invalidated(&mut self) {
        // The in-place interpreter already cleared the affected page(s) from
        // the shared banks. The CPU's separate software TLB is only needed
        // when code runs through cpu.step()/run_for() or walks page tables,
        // so defer that full flush until one of those paths is taken.
        self.tlb_generation = self.tlb_generation.wrapping_add(1);
        self.pending_cpu_tlb_flush.set(true);
    }

    fn flush_pending_tlb(&mut self) {
        self.flush_pending_cpu_tlb();
    }

    fn withhold_write_hosts(&mut self, physical_page: u32) {
        self.shared
            .borrow_mut()
            .set_code_page(physical_page, true);
        let start = 2 * TLB_ENTRIES;
        let end = 4 * TLB_ENTRIES;
        for slot in start..end {
            if self.tlb_pages[slot] == physical_page {
                self.tlb_hosts[slot] = 0;
            }
        }
    }

    fn restore_write_hosts(&mut self, physical_page: u32) {
        self.shared
            .borrow_mut()
            .set_code_page(physical_page, false);
        let host = self.host_pointer(physical_page);
        let start = 2 * TLB_ENTRIES;
        let end = 4 * TLB_ENTRIES;
        for slot in start..end {
            if self.tlb_pages[slot] == physical_page {
                self.tlb_hosts[slot] = host;
            }
        }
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
        unsafe { self.tlb_tags.as_ptr().add(bank * TLB_ENTRIES) as u64 }
    }

    fn tlb_hosts_address(&self, bank: usize) -> u64 {
        unsafe { self.tlb_hosts.as_ptr().add(bank * TLB_ENTRIES) as u64 }
    }

    fn tlb_pages_address(&self, bank: usize) -> u64 {
        unsafe { self.tlb_pages.as_ptr().add(bank * TLB_ENTRIES) as u64 }
    }

    fn ram_host(&self) -> Option<(u64, u32, u32)> {
        let shared = self.shared.borrow();
        if shared.ram_pointer == 0 {
            return None;
        }
        Some((shared.ram_pointer, shared.ram_base, shared.ram_length))
    }

    fn code_page_bitmap_address(&self) -> u64 {
        self.shared.borrow().code_pages.as_ptr() as u64
    }

    fn used_asids_address(&self) -> u64 {
        self.used_asids.as_ptr() as u64
    }

    fn take_written_code_pages(&mut self) -> Vec<u32> {
        self.shared.borrow_mut().take_dirty()
    }

    fn prepare_run(&mut self) {
        self.refresh_from_cpu();
    }

    fn finish_run(&mut self) {
        self.apply_into_cpu();
    }

    fn step(&mut self) {
        self.flush_pending_cpu_tlb();
        self.apply_into_cpu();
        let source = self.cpu.clone();
        let mut cpu = source.borrow_mut();
        let generation = cpu.tlb_generation;
        cpu.step();
        let flushed = cpu.tlb_generation != generation;
        self.seen_cpu_tlb_generation.set(cpu.tlb_generation);
        self.read_from_cpu(&cpu);
        if flushed {
            // a fallback instruction did TLB maintenance on the CPU's own
            // software TLB: drop the translated code's cached entries too
            self.clear_local_tlb();
            self.tlb_generation = self.tlb_generation.wrapping_add(1);
        }
    }

    fn read_device_word(&mut self, physical_address: u32, width: u32) -> Option<u64> {
        let source = self.cpu.clone();
        let mut cpu = source.borrow_mut();
        let value = match width {
            1 => cpu.read_physical8(physical_address).ok().map(u64::from),
            2 => cpu.read_physical16(physical_address).ok().map(u64::from),
            4 => cpu.read_physical32(physical_address).ok().map(u64::from),
            8 => {
                let low = cpu.read_physical32(physical_address).ok()?;
                let high = cpu.read_physical32(physical_address.wrapping_add(4)).ok()?;
                Some(u64::from(low) | (u64::from(high) << 32))
            }
            _ => None,
        };
        self.bus_accesses = cpu.bus_accesses;
        self.page_walks = cpu.page_walks;
        self.split_accesses = cpu.split_accesses;
        self.last_error_present = cpu.last_error.is_some();
        value
    }

    fn write_device_word(&mut self, physical_address: u32, width: u32, value: u64) -> bool {
        let source = self.cpu.clone();
        let mut cpu = source.borrow_mut();
        let ok = match width {
            1 => cpu.write_physical8(value as u8, physical_address).is_ok(),
            2 => cpu.write_physical16(value as u16, physical_address).is_ok(),
            4 => cpu.write_physical32(value as u32, physical_address).is_ok(),
            8 => {
                cpu.write_physical32(value as u32, physical_address).is_ok()
                    && cpu
                        .write_physical32((value >> 32) as u32, physical_address.wrapping_add(4))
                        .is_ok()
            }
            _ => false,
        };
        self.bus_accesses = cpu.bus_accesses;
        self.page_walks = cpu.page_walks;
        self.split_accesses = cpu.split_accesses;
        self.last_error_present = cpu.last_error.is_some();
        ok
    }

    fn as_any_mut(&mut self) -> Option<&mut dyn std::any::Any> {
        Some(self)
    }
}

/// Whether the session should try to attach the executable DBT backend.
pub fn dbt_requested() -> bool {
    let platform_supported = cfg!(all(
        target_arch = "x86_64",
        any(target_os = "windows", target_os = "linux", target_os = "macos")
    )) || cfg!(all(
        target_arch = "aarch64",
        any(target_os = "android", target_os = "linux", target_os = "macos")
    ));
    if !platform_supported {
        return false;
    }
    if std::env::var_os("BRIGHTON_NO_DBT").is_some() {
        return false;
    }
    if std::env::var("BRIGHTON_DBT").map_or(false, |value| value == "0" || value == "off") {
        return false;
    }
    true
}

/// Owns the attached `DBTEngine` for one session.
pub struct DbtSession {
    engine: DBTEngine,
    cpu: Rc<RefCell<Cpu>>,
    shared: Rc<RefCell<DbtShared>>,
    stop_addresses: HashSet<u32>,
}

impl DbtSession {
    pub fn new(
        cpu: Rc<RefCell<Cpu>>,
        shared: Rc<RefCell<DbtShared>>,
        cache_bytes: Option<usize>,
    ) -> Option<Self> {
        if !dbt_requested() {
            return None;
        }
        #[cfg(all(target_arch = "x86_64", any(target_os = "windows", target_os = "linux", target_os = "macos")))]
        {
            let region = ExecutableJit::default_region()?;
            let host = X64Host::new();
            let options = EngineOptions {
                async_translation: std::env::var("BRIGHTON_ASYNC_TRANSLATION").is_ok(),
                rust_block_translation: true,
                rust_interpreter: std::env::var("BRIGHTON_SWIFT_INTERPRETER").is_err(),
                rust_tlb_refill: true,
                record_blocks: std::env::var("BRIGHTON_DBT_RECORD_BLOCKS").is_ok(),
                measure_translation: std::env::var("BRIGHTON_DBT_MEASURE").is_ok(),
                time_interpreted: std::env::var("BRIGHTON_DBT_TIME_INTERPRETED").is_ok(),
                profile_interpreted: std::env::var("BRIGHTON_DBT_PROFILE_INTERPRETED").is_ok(),
                translation_limit: usize::MAX,
            };
            let adapter = SessionDbtCpu::new(cpu.clone(), shared.clone());
            let factory: brighton_cpu_dbt::dbt_engine::CompilerFactory = Box::new(|collect| {
                RustBlockTranslator::with_backend(
                    collect,
                    Some(Box::new(X64Compiler::default())),
                )
            });
            let engine = DBTEngine::new_with_compiler(
                Box::new(adapter),
                Box::new(region),
                Box::new(host),
                cache_bytes,
                options,
                Some(factory),
            )?;
            let mut session = Self {
                engine,
                cpu,
                shared,
                stop_addresses: HashSet::new(),
            };
            session.refresh_stop_addresses();
            Some(session)
        }
        #[cfg(all(target_arch = "aarch64", any(target_os = "android", target_os = "linux", target_os = "macos")))]
        {
            let region = ExecutableJit::default_region()?;
            let host = A64Host::new();
            let options = EngineOptions {
                async_translation: std::env::var("BRIGHTON_ASYNC_TRANSLATION").is_ok(),
                rust_block_translation: true,
                rust_interpreter: std::env::var("BRIGHTON_SWIFT_INTERPRETER").is_err(),
                rust_tlb_refill: true,
                record_blocks: std::env::var("BRIGHTON_DBT_RECORD_BLOCKS").is_ok(),
                measure_translation: std::env::var("BRIGHTON_DBT_MEASURE").is_ok(),
                time_interpreted: std::env::var("BRIGHTON_DBT_TIME_INTERPRETED").is_ok(),
                profile_interpreted: std::env::var("BRIGHTON_DBT_PROFILE_INTERPRETED").is_ok(),
                translation_limit: usize::MAX,
            };
            let adapter = SessionDbtCpu::new(cpu.clone(), shared.clone());
            let factory: brighton_cpu_dbt::dbt_engine::CompilerFactory = Box::new(|collect| {
                RustBlockTranslator::with_backend(collect, Some(Box::new(A64Compiler)))
            });
            let engine = DBTEngine::new_with_compiler(
                Box::new(adapter),
                Box::new(region),
                Box::new(host),
                cache_bytes,
                options,
                Some(factory),
            )?;
            let mut session = Self {
                engine,
                cpu,
                shared,
                stop_addresses: HashSet::new(),
            };
            session.refresh_stop_addresses();
            Some(session)
        }
        #[cfg(not(any(
            all(target_arch = "x86_64", any(target_os = "windows", target_os = "linux", target_os = "macos")),
            all(target_arch = "aarch64", any(target_os = "android", target_os = "linux", target_os = "macos"))
        )))]
        {
            let _ = (cpu, shared, cache_bytes);
            None
        }
    }

    pub fn jit_available(&self) -> bool {
        true
    }

    pub fn statistics(&self) -> &Statistics {
        &self.engine.statistics
    }

    pub fn refresh_stop_addresses(&mut self) {
        let mut stops = HashSet::new();
        {
            let cpu = self.cpu.borrow();
            stops.extend(cpu.breakpoints.iter().copied());
            stops.extend(cpu.native_functions.keys().copied());
        }
        if stops != self.stop_addresses {
            self.engine.set_stop_addresses(stops.clone());
            self.stop_addresses = stops;
        }
    }

    pub fn run(&mut self, budget: u64) -> RunResult {
        let dirty = self.shared.borrow_mut().take_dirty();
        for page in dirty {
            self.engine.code_was_written(page);
        }
        self.engine.run(budget)
    }

    pub fn finish_translations(&mut self) {
        self.engine.finish_translations();
    }

    pub fn code_was_written(&mut self, physical_page: u32) {
        self.engine.code_was_written(physical_page);
    }

    pub fn flush(&mut self) {
        self.engine.flush();
    }

    pub fn sync_cpu_tlb(&mut self) {
        self.engine.sync_cpu_tlb();
    }

    pub fn region_contents(&self) -> (usize, Vec<u8>) {
        self.engine.region_contents()
    }
}

