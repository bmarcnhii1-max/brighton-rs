//! `DBTEngine`, ported from `engine/cpu/dbt/DBTEngine.swift`.
//!
//! Host execution of the generated A64 code is behind the `HostBackend`
//! trait boundary. On non-host architectures the pure Rust engine still
//! emits the A64 runtime and blocks, translates/caches/evicts/invalidates
//! them, and runs all bookkeeping; a real arm64 host supplies a backend
//! that actually enters the emitted code.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Instant;

use crate::a64_assembler::{A64Assembler, Shift};
use crate::arm_translator;
use crate::block_emitter::BlockEmitter;
use crate::constants::{cpu as cpu_consts, Context, Host};
use crate::cp15::CP15State;
use crate::jit_memory::JitMemory;
use crate::rust_block_translator::RustBlockTranslator;
use crate::thumb_decoder::ThumbDecoder;
use crate::thumb_translator;
use crate::tlb_refill::TlbState;
use crate::translated_block::{TranslatedBlock, TranslationSettings};
use crate::translation_queue::{
    TranslationQueue, TranslationRequest, TranslationResult,
};

pub const TABLE_SETS: usize = 1 << 17;
const HOT_ENTRIES: usize = 1 << 11;
const QUEUE_LIMIT: usize = 256;
const MAX_COUNTED_BLOCKS: usize = 1 << 21;
const TALLY_LIMIT: usize = 400_000;
const CONTROL_BITS: u32 = 0x0FFF_FFDF;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MemoryAccess {
    Read,
    Write,
    Execute,
}

/// minimal CPU interface the engine needs; the real CPU crate implements it
pub trait DbtCpu {
    fn ram_range(&self) -> Option<(u32, u32)>;
    fn page_bytes(&self, physical_page: u32) -> Option<Vec<u8>>;
    fn translated_address(&self, virtual_address: u32, access: MemoryAccess) -> Option<u32>;
    fn registers(&self) -> &[u32; 16];
    fn registers_mut(&mut self) -> &mut [u32; 16];
    fn registers_address(&self) -> u64 {
        0
    }
    fn cp15(&self) -> &CP15State;
    fn cp15_mut(&mut self) -> &mut CP15State;
    fn cpsr_raw(&self) -> u32;
    fn set_cpsr_raw(&mut self, value: u32);
    fn thumb(&self) -> bool;
    fn set_thumb(&mut self, value: bool);
    fn irq_disabled(&self) -> bool;
    fn fiq_disabled(&self) -> bool;
    fn it_state(&self) -> u8;
    fn set_it_state(&mut self, value: u8);
    fn retired_instruction_count(&self) -> u64;
    fn set_retired_instruction_count(&mut self, value: u64);
    fn idle_blocked(&self) -> bool;
    fn idle_instructions_skipped(&self) -> u64;
    /// `u64::MAX` means no device event is due
    fn next_device_event_at(&self) -> u64;
    fn last_error_present(&self) -> bool;
    fn mmu_enabled(&self) -> bool;
    fn irq_asserted(&self) -> bool;
    fn fiq_asserted(&self) -> bool;
    fn fpexc(&self) -> u32;
    fn fpscr(&self) -> u32;
    fn exclusive_monitor_address(&self) -> Option<u32>;
    fn set_exclusive_monitor_address(&mut self, value: Option<u32>);
    fn exception_vector_base_address(&self) -> u32;
    fn tlb_tag_context(&self) -> u32;
    fn mark_asid_used(&mut self);
    fn flush_tlb(&mut self);
    fn note_tlb_invalidated(&mut self);
    /// Flush any CPU-side TLB state deferred while translated code ran.
    fn flush_pending_tlb(&mut self) {}
    fn withhold_write_hosts(&mut self, physical_page: u32);
    fn restore_write_hosts(&mut self, physical_page: u32);
    fn tlb_generation(&self) -> u64;
    fn tlb_flushes(&self) -> u64;
    fn bus_accesses(&self) -> u64;
    fn page_walks(&self) -> u64;
    fn split_accesses(&self) -> u64;
    fn tlb_tags_address(&self, bank: usize) -> u64 {
        bank as u64
    }
    fn tlb_hosts_address(&self, bank: usize) -> u64 {
        bank as u64
    }
    fn tlb_pages_address(&self, bank: usize) -> u64 {
        bank as u64
    }
    /// host pointer, physical base and length of guest RAM, for the x64 TLB
    fn ram_host(&self) -> Option<(u64, u32, u32)> {
        None
    }
    fn code_page_bitmap_address(&self) -> u64 {
        0
    }
    fn used_asids_address(&self) -> u64 {
        0
    }
    /// code pages written by the last interpreted step; the engine discards
    /// the translations made from them
    fn take_written_code_pages(&mut self) -> Vec<u32> {
        Vec::new()
    }
    /// Fast physical access for device/MMIO pages handled by the in-place
    /// interpreter without synchronizing the whole CPU state.
    fn read_device_word(&mut self, _physical_address: u32, _width: u32) -> Option<u64> {
        None
    }
    fn write_device_word(&mut self, _physical_address: u32, _width: u32, _value: u64) -> bool {
        false
    }
    /// called around a native entry so a host CPU wrapper can sync state
    fn prepare_run(&mut self) {}
    fn finish_run(&mut self) {}
    fn step(&mut self) {}
    /// test hook so integration tests can downcast to their CPU model
    fn as_any_mut(&mut self) -> Option<&mut dyn std::any::Any> {
        None
    }
}

/// byte-addressed engine context block matching `DBTEngine.Context`
#[derive(Clone)]
pub struct EngineContext {
    bytes: [u8; Context::SIZE],
}

impl EngineContext {
    pub fn new() -> Self {
        Self { bytes: [0u8; Context::SIZE] }
    }

    pub fn store_u32(&mut self, offset: usize, value: u32) {
        self.bytes[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
    }

    pub fn store_u64(&mut self, offset: usize, value: u64) {
        self.bytes[offset..offset + 8].copy_from_slice(&value.to_le_bytes());
    }

    pub fn load_u32(&self, offset: usize) -> u32 {
        u32::from_le_bytes([
            self.bytes[offset],
            self.bytes[offset + 1],
            self.bytes[offset + 2],
            self.bytes[offset + 3],
        ])
    }

    pub fn load_u64(&self, offset: usize) -> u64 {
        let mut array = [0u8; 8];
        array.copy_from_slice(&self.bytes[offset..offset + 8]);
        u64::from_le_bytes(array)
    }

    pub fn bytes(&self) -> &[u8; Context::SIZE] {
        &self.bytes
    }

    pub fn bytes_mut(&mut self) -> &mut [u8; Context::SIZE] {
        &mut self.bytes
    }
}

impl Default for EngineContext {
    fn default() -> Self {
        Self::new()
    }
}

pub struct HostExecutionState<'a> {
    pub entry_offset: usize,
    pub code_offset: usize,
    pub context: &'a mut EngineContext,
    pub tlb_state: &'a mut TlbState,
    pub cpu: &'a mut dyn DbtCpu,
    pub region: &'a dyn JitMemory,
    /// the owning `DBTEngine`, for translated code calling back into
    /// `interpret_in_place` and `run_snippet`
    pub engine: *mut DBTEngine,
}

/// Where a host backend placed the shared runtime in the code region.
#[derive(Clone, Debug, Default)]
pub struct HostRuntime {
    pub entry: usize,
    pub dispatch: usize,
    pub dispatch_link: usize,
    pub exit: usize,
    pub interpret: usize,
    pub refill_thunks: Vec<usize>,
    pub length: usize,
}

/// Host function pointers the context exposes to translated code.
#[derive(Clone, Copy, Debug, Default)]
pub struct HostHelpers {
    pub interpret: u64,
    pub fallback: u64,
    pub snippet: u64,
    pub refill: u64,
}

pub trait HostBackend: Send {
    fn enter(&mut self, state: HostExecutionState<'_>);

    fn helpers(&self) -> HostHelpers {
        HostHelpers::default()
    }

    /// Emits the host runtime into the code region and returns its layout.
    /// `None` asks the engine to emit the AArch64 runtime instead.
    fn runtime(&mut self, _region: &dyn JitMemory) -> Option<HostRuntime> {
        None
    }

    /// Address translated code runs at, when it differs from the region's
    /// write offset (dual-mapped executable alias).
    fn executable_base(&self) -> usize {
        0
    }

    /// Tells the host where the engine's emitted runtime and blocks live in
    /// executable memory. The default emitter leaves this to the backend.
    fn set_executable_base(&mut self, _base: usize) {}
}

pub struct NullHost;

impl HostBackend for NullHost {
    fn enter(&mut self, _state: HostExecutionState<'_>) {}
}

#[derive(Clone, Debug)]
pub struct EngineOptions {
    pub async_translation: bool,
    pub rust_block_translation: bool,
    pub rust_interpreter: bool,
    pub rust_tlb_refill: bool,
    pub record_blocks: bool,
    pub measure_translation: bool,
    pub time_interpreted: bool,
    pub profile_interpreted: bool,
    pub translation_limit: usize,
}

impl Default for EngineOptions {
    fn default() -> Self {
        Self {
            async_translation: std::env::var("BRIGHTON_ASYNC_TRANSLATION").is_ok(),
            rust_block_translation: std::env::var("BRIGHTON_SWIFT_BLOCK_COMPILER").is_err(),
            rust_interpreter: std::env::var("BRIGHTON_SWIFT_INTERPRETER").is_err(),
            rust_tlb_refill: std::env::var("BRIGHTON_NO_RUST_TLB").is_err(),
            record_blocks: false,
            measure_translation: false,
            time_interpreted: false,
            profile_interpreted: false,
            translation_limit: usize::MAX,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Statistics {
    pub blocks_translated: u64,
    pub rust_blocks_translated: u64,
    pub rust_translate_nanoseconds: u64,
    pub rust_interpreted_in_place: u64,
    pub ios_instructions_translated: u64,
    pub retranslated: u64,
    pub retranslated_bytes: u64,
    pub code_bytes: u64,
    pub translate_nanoseconds: u64,
    pub entries: u64,
    pub flushes: u64,
    pub cache_evictions: u64,
    pub pages_invalidated: u64,
    pub evicted_blocks: u64,
    pub invalidated_blocks: u64,
    pub not_translated_arm: u64,
    pub not_translated_thumb: u64,
    pub deopts: u64,
    pub interpreted_in_place: u64,
    pub interpreted_nanoseconds: u64,
    pub interpreted_exit_nanoseconds: u64,
    pub interpreted_exits: u64,
    pub interpreted_device: u64,
    pub interpreted_walks: u64,
    pub interpreted_splits: u64,
    pub tlb_refilled: u64,
    pub tlb_declined: u64,
    pub async_requests: u64,
    pub async_installed: u64,
    pub async_dropped: u64,
    pub async_queue_peak: u64,
    pub exit_reasons: [u64; 5],
    pub links: u64,
    pub unlinks: u64,
    pub snippets_run: u64,
    pub interpreted_at: HashMap<u64, i64>,
    pub interpreted_at_dropped: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RunResult {
    NotTranslated,
    Ran,
    Deopted,
}

#[derive(Clone, Debug)]
pub struct BlockRecord {
    pub offset: usize,
    pub length: usize,
    pub ios: u32,
    pub instructions: usize,
}

struct Snippet {
    #[allow(dead_code)]
    exit: u32,
    body: Box<dyn FnMut(&mut dyn DbtCpu) -> bool>,
}

fn key_of(virtual_address: u32, thumb: bool, page: u32) -> u64 {
    u64::from(virtual_address | u32::from(thumb)) | (u64::from(page | 1) << 32)
}

fn table_index(virtual_key: u32) -> usize {
    ((virtual_key ^ (virtual_key >> 15)) & (TABLE_SETS as u32 - 1)) as usize
}

fn hot_index(key: u64) -> usize {
    let mixed = (key as u32) ^ ((key >> 32) as u32);
    ((mixed.wrapping_mul(0x9E37_79B1)) >> 21) as usize & (HOT_ENTRIES - 1)
}

fn prepared_index(key: u64) -> usize {
    (((key >> 2) ^ (key >> 8) ^ (key >> 44)) & 63) as usize
}

pub struct DBTEngine {
    cpu: Box<dyn DbtCpu>,
    region: Box<dyn JitMemory>,
    host: Box<dyn HostBackend>,
    pub context: EngineContext,
    /// flat dispatch table the generated runtime reads (4 u64 words per set)
    table_memory: Vec<u64>,
    /// small direct-mapped cache of recently looked-up translations
    hot_cache: Vec<(u64, usize)>,
    entry_stub: usize,
    read_fpcr_offset: Option<usize>,
    write_fpcr_offset: Option<usize>,
    user_banks: Option<bool>,
    pub tlb_state: TlbState,
    pub refill_thunks: Vec<usize>,
    translation_queue: Option<TranslationQueue>,
    compiler: RustBlockTranslator,
    pub settings: Arc<TranslationSettings>,
    pending: HashSet<u64>,
    prepared: [Option<TranslationResult>; 64],
    generation: i64,
    page_epoch: Vec<u32>,
    pub dispatch_word: usize,
    pub dispatch_link_word: usize,
    pub exit_word: usize,
    pub interpret_word: usize,
    runtime_end: usize,
    cursor: usize,
    cache_limit: usize,
    chunk_bytes: usize,
    current_chunk: usize,
    high_water: usize,
    chunk_keys: Vec<Vec<u64>>,
    chunk_for_key: HashMap<u64, usize>,
    slots_by_key: HashMap<u64, Vec<usize>>,
    slot_targets: HashMap<usize, u64>,
    translations: HashMap<u64, Option<usize>>,
    keys_by_page: HashMap<u32, Vec<u64>>,
    keys_by_virtual_page: HashMap<u32, Vec<u64>>,
    slot_owners: HashMap<usize, u64>,
    /// link slots of x86-64 blocks (byte offsets, jmp rel32 patching)
    slot_native_x64: HashSet<usize>,
    links_into: HashMap<u64, Vec<usize>>,
    ever_translated: HashSet<u64>,
    code_page_bitmap: Vec<u64>,
    ram_base: u32,
    ram_pages: usize,
    pub statistics: Statistics,
    pub stop_addresses: HashSet<u32>,
    pub options: EngineOptions,
    pub block_records: Vec<BlockRecord>,
    block_counters: Vec<u64>,
    retired_by_block: HashMap<u32, u64>,
    pub entry_buckets: [u64; 5],
    snippets: Vec<Snippet>,
    snippet_table: HashMap<u32, (usize, u32)>,
}

/// Makes a fresh block compiler; the flag asks for successor collection.
pub type CompilerFactory =
    Box<dyn Fn(bool) -> RustBlockTranslator + Send + Sync>;

impl DBTEngine {
    pub fn new(
        cpu: Box<dyn DbtCpu>,
        region: Box<dyn JitMemory>,
        host: Box<dyn HostBackend>,
        cache_bytes: Option<usize>,
        options: EngineOptions,
    ) -> Option<Self> {
        Self::new_with_compiler(cpu, region, host, cache_bytes, options, None)
    }

    pub fn new_with_compiler(
        cpu: Box<dyn DbtCpu>,
        region: Box<dyn JitMemory>,
        host: Box<dyn HostBackend>,
        cache_bytes: Option<usize>,
        options: EngineOptions,
        compiler_factory: Option<CompilerFactory>,
    ) -> Option<Self> {
        let (ram_base, ram_length) = cpu.ram_range()?;
        let factory = compiler_factory.map(Arc::new);
        let ram_pages = (ram_length >> 12) as usize;
        let cache_limit = cache_bytes
            .unwrap_or(region.size())
            .max(1 << 20)
            .min(region.size())
            & !15usize;
        if cache_limit == 0 {
            return None;
        }
        let mut engine = Self {
            cpu,
            region,
            host,
            context: EngineContext::new(),
            table_memory: vec![0u64; TABLE_SETS * 4],
            hot_cache: vec![(0, 0); HOT_ENTRIES],
            entry_stub: 0,
            read_fpcr_offset: None,
            write_fpcr_offset: None,
            user_banks: None,
            tlb_state: TlbState::new(
                cpu_consts::TLB_ENTRIES as u32,
                ram_base,
                ram_length,
                Vec::new(),
                Vec::new(),
            ),
            refill_thunks: Vec::new(),
            translation_queue: None,
            compiler: match &factory {
                Some(make) => make(false),
                None => RustBlockTranslator::new(false),
            },
            settings: Arc::new(TranslationSettings::new(
                HashSet::new(),
                HashMap::new(),
                0,
                0,
                0,
                0,
                Vec::new(),
            )),
            pending: HashSet::new(),
            prepared: std::array::from_fn(|_| None),
            generation: 0,
            page_epoch: vec![0; ram_pages],
            dispatch_word: 0,
            dispatch_link_word: 0,
            exit_word: 0,
            interpret_word: 0,
            runtime_end: 0,
            cursor: 0,
            cache_limit,
            chunk_bytes: 0,
            current_chunk: 0,
            high_water: 0,
            chunk_keys: vec![Vec::new(); 8],
            chunk_for_key: HashMap::new(),
            slots_by_key: HashMap::new(),
            slot_targets: HashMap::new(),
            translations: HashMap::new(),
            keys_by_page: HashMap::new(),
            keys_by_virtual_page: HashMap::new(),
            slot_owners: HashMap::new(),
            slot_native_x64: HashSet::new(),
            links_into: HashMap::new(),
            ever_translated: HashSet::new(),
            code_page_bitmap: vec![0; (ram_pages + 63) / 64],
            ram_base,
            ram_pages,
            statistics: Statistics::default(),
            stop_addresses: HashSet::new(),
            options,
            block_records: Vec::new(),
            block_counters: Vec::new(),
            retired_by_block: HashMap::new(),
            entry_buckets: [0; 5],
            snippets: Vec::new(),
            snippet_table: HashMap::new(),
        };
        engine.tlb_state.ram_base = ram_base;
        engine.tlb_state.ram_length = ram_length;
        engine.tlb_state.entries = cpu_consts::TLB_ENTRIES as u32;
        engine.emit_runtime();
        if engine.cache_limit <= engine.runtime_end {
            return None;
        }
        engine.chunk_bytes = ((engine.cache_limit - engine.runtime_end) / engine.chunk_keys.len()) & !15;
        engine.high_water = engine.runtime_end;
        engine.rebuild_settings();
        if engine.options.async_translation {
            let mut worker = match &factory {
                Some(make) => make(true),
                None => RustBlockTranslator::new(true),
            };
            let queue = TranslationQueue::new(Box::new(move |request: TranslationRequest| {
                Self::make_block(
                    request.virtual_address,
                    request.thumb,
                    &request.page,
                    &request.settings,
                    Some(&mut worker),
                    None,
                )
            }));
            engine.translation_queue = Some(queue);
        }
        let registers_address = engine.cpu.registers_address();
        let table_address = engine.table_memory.as_mut_ptr() as u64;
        engine.context.store_u64(Context::REGISTERS, registers_address);
        engine.context.store_u64(Context::TABLE, table_address);
        engine.context.store_u64(Context::TLB, 0);
        engine.context.store_u64(Context::REFILL_HELPER, 0);
        engine.context.store_u64(Context::ENGINE, 0);
        engine.context.store_u64(Context::INTERPRET_HELPER, 0);
        engine.context.store_u64(Context::SWIFT_INTERPRET_HELPER, 0);
        engine.context.store_u64(Context::SNIPPET_HELPER, 0);
        Some(engine)
    }

    pub fn cpu(&self) -> &dyn DbtCpu {
        self.cpu.as_ref()
    }

    pub fn cpu_mut(&mut self) -> &mut dyn DbtCpu {
        self.cpu.as_mut()
    }

    pub fn region(&self) -> &dyn JitMemory {
        self.region.as_ref()
    }

    pub fn refill_counts(&self) -> (u64, u64) {
        (self.tlb_state.refilled, self.tlb_state.declined)
    }

    /// bookkeeping inspection used by the cache tests (mirrors the Swift
    /// tests' Mirror reflection over `keysByVirtualPage`)
    pub fn keys_by_virtual_page_entry_count(&self) -> usize {
        self.keys_by_virtual_page.values().map(|list| list.len()).sum()
    }

    pub fn keys_by_page_entry_count(&self) -> usize {
        self.keys_by_page.values().map(|list| list.len()).sum()
    }

    // ---- runtime emission -------------------------------------------------

    fn emit_runtime(&mut self) {
        if let Some(layout) = self.host.runtime(self.region.as_ref()) {
            self.entry_stub = layout.entry;
            self.dispatch_word = layout.dispatch;
            self.dispatch_link_word = layout.dispatch_link;
            self.exit_word = layout.exit;
            self.interpret_word = layout.interpret;
            self.refill_thunks = layout.refill_thunks;
            self.runtime_end = (layout.length + 63) & !63;
            self.cursor = self.runtime_end;
            let base = self
                .region
                .executable_base()
                .map_or(0, |pointer| pointer as usize);
            self.host.set_executable_base(base);
            return;
        }
        self.emit_a64_runtime();
        let base = self
            .region
            .executable_base()
            .map_or(0, |pointer| pointer as usize);
        self.host.set_executable_base(base);
    }

    fn emit_a64_runtime(&mut self) {
        let mut a = A64Assembler::new();
        type C = Context;
        type H = Host;
        a.stp_pre_index_x(29, 30, -96);
        a.stp_x(19, 20, 31, 16);
        a.stp_x(21, 22, 31, 32);
        a.stp_x(23, 24, 31, 48);
        a.stp_x(25, 26, 31, 64);
        a.stp_x(27, 28, 31, 80);
        a.add_x_imm(29, 31, 0);
        a.mov_x_reg(H::CONTEXT, 0);
        a.ldr_x_imm(H::REGISTERS, H::CONTEXT, C::REGISTERS);
        a.ldr_x_imm(H::READ_TAGS, H::CONTEXT, C::READ_TAGS);
        a.ldr_x_imm(H::READ_HOSTS, H::CONTEXT, C::READ_HOSTS);
        a.ldr_x_imm(H::WRITE_TAGS, H::CONTEXT, C::WRITE_TAGS);
        a.ldr_x_imm(H::WRITE_HOSTS, H::CONTEXT, C::WRITE_HOSTS);
        a.ldr_x_imm(H::RETIRED, H::CONTEXT, C::RETIRED);
        a.ldr_x_imm(H::LIMIT, H::CONTEXT, C::LIMIT);
        a.ldr_w_imm(H::ASID_MIX, H::CONTEXT, C::ASID_MIX);
        a.ldr_w_imm(H::ASID_TAG, H::CONTEXT, C::ASID_TAG);
        a.ldr_w_imm(9, H::CONTEXT, C::NZCV);
        a.msr_nzcv(9);
        let modes_set = a.new_label();
        a.mrs_fpcr(9);
        a.movz_x(
            10,
            (cpu_consts::STANDARD_FPCR >> 16) as u16,
            16,
        );
        a.eor_x(11, 9, 10);
        a.cbz_x(11, modes_set);
        a.msr_fpcr(10);
        a.bind(modes_set);
        a.br(1);

        let exit = a.new_label();
        let exit_limit = a.new_label();
        let exit_tlb = a.new_label();
        let exit_table = a.new_label();
        let exit_link = a.new_label();
        let refill = self.options.rust_tlb_refill;
        let execute_thunk = a.new_label();
        for linking in [false, true] {
            if linking {
                self.dispatch_link_word = a.position();
                a.str_w_imm(2, H::CONTEXT, C::LINK_SLOT);
            } else {
                self.dispatch_word = a.position();
            }
            a.str_w_imm(0, H::REGISTERS, 15 * 4);
            a.str_w_imm(1, H::CONTEXT, C::THUMB);
            let retry = a.new_label();
            let miss = if refill { a.new_label() } else { exit_tlb };
            a.bind(retry);
            a.sub_x(9, H::LIMIT, H::RETIRED);
            a.cbz_x(9, exit_limit);
            a.tbnz(9, 63, exit_limit);
            a.lsr_w(9, 0, 12);
            a.eor_w(9, 9, H::ASID_MIX);
            a.and_w_imm(9, 9, (cpu_consts::TLB_ENTRIES - 1) as u32, 15);
            a.ldr_x_imm(10, H::CONTEXT, C::EXECUTE_TAGS);
            a.ldr_w_shifted_index(11, 10, 9);
            a.and_w_imm(12, 0, 0xFFFF_F000, 15);
            a.orr_w(12, 12, H::ASID_TAG);
            a.eor_w(11, 11, 12);
            a.cbnz_w(11, miss);
            a.ldr_x_imm(10, H::CONTEXT, C::EXECUTE_PAGES);
            a.ldr_w_shifted_index(11, 10, 9);
            a.orr_w_imm(11, 11, 1, 15);
            a.orr_w(12, 0, 1);
            a.eor_w_shift(13, 12, 12, Shift::Lsr, 15);
            a.and_w_imm(13, 13, (TABLE_SETS - 1) as u32, 15);
            a.ldr_x_imm(10, H::CONTEXT, C::TABLE);
            a.add_x_lsl(10, 10, 13, 5);
            let hit = a.new_label();
            a.ldp_x(13, 14, 10, 0);
            a.orr_x_lsl(12, 12, 11, 32);
            a.eor_x(13, 13, 12);
            a.cbz_x(13, hit);
            a.ldp_x(13, 14, 10, 16);
            a.eor_x(13, 13, 12);
            a.cbnz_x(13, exit_table);
            a.bind(hit);
            if linking {
                a.str_x_imm(14, H::CONTEXT, C::LINK_TARGET);
                a.str_x_imm(12, H::CONTEXT, C::LINK_KEY);
                a.b(exit_link);
            } else {
                a.br(14);
            }
            if refill {
                a.bind(miss);
                a.bl(execute_thunk);
                a.b(retry);
                a.b(exit_tlb);
            }
        }
        for (label, reason) in [
            (exit_limit, 1u32),
            (exit_tlb, 2),
            (exit_table, 3),
            (exit_link, 4),
        ] {
            a.bind(label);
            a.mov_w_imm(9, reason);
            a.str_w_imm(9, H::CONTEXT, C::EXIT_REASON);
            a.b(exit);
        }

        a.bind(exit);
        self.exit_word = a.position();
        a.mrs_nzcv(9);
        a.str_w_imm(9, H::CONTEXT, C::NZCV);
        a.str_x_imm(H::RETIRED, H::CONTEXT, C::RETIRED);
        a.ldp_x(27, 28, 31, 80);
        a.ldp_x(25, 26, 31, 64);
        a.ldp_x(23, 24, 31, 48);
        a.ldp_x(21, 22, 31, 32);
        a.ldp_x(19, 20, 31, 16);
        a.ldp_post_index_x(29, 30, 96);
        a.ret();

        let interpret_leave = a.new_label();
        self.interpret_word = a.position();
        a.str_w_imm(9, H::REGISTERS, 15 * 4);
        a.mrs_nzcv(9);
        a.str_w_imm(9, H::CONTEXT, C::NZCV);
        a.add_x(9, H::RETIRED, 15);
        a.str_x_imm(9, H::CONTEXT, C::RETIRED);
        a.stp_pre_index_x(15, 30, -16);
        a.mov_x_reg(0, H::CONTEXT);
        a.ldr_x_imm(16, H::CONTEXT, C::INTERPRET_HELPER);
        a.blr(16);
        a.ldp_post_index_x(15, 30, 16);
        a.ldr_w_imm(9, H::CONTEXT, C::NZCV);
        a.msr_nzcv(9);
        a.ldr_x_imm(H::LIMIT, H::CONTEXT, C::LIMIT);
        a.cbnz_w(0, interpret_leave);
        a.ret();
        a.bind(interpret_leave);
        a.add_x(H::RETIRED, H::RETIRED, 15);
        a.add_x_imm(H::RETIRED, H::RETIRED, 1);
        a.b(exit);

        let read_fpcr_word = a.position();
        a.mrs_fpcr(0);
        a.ret();
        let write_fpcr_word = a.position();
        a.msr_fpcr(0);
        a.ret();
        self.read_fpcr_offset = Some(read_fpcr_word);
        self.write_fpcr_offset = Some(write_fpcr_word);

        if refill {
            self.refill_thunks = vec![0; 3 * cpu_consts::REFILL_REGISTERS];
            for kind in 0..3 {
                for register in 0..cpu_consts::REFILL_REGISTERS {
                    if kind == 2 && register == 0 {
                        a.bind(execute_thunk);
                    }
                    self.refill_thunks[kind * cpu_consts::REFILL_REGISTERS + register] = a.position();
                    Self::emit_refill_thunk(&mut a, register, kind);
                }
            }
        }

        let words = a.finalized_words();
        let mut bytes = Vec::with_capacity(words.len() * 4);
        for word in &words {
            bytes.extend_from_slice(&word.to_le_bytes());
        }
        self.region.write_bytes(0, &bytes);
        self.entry_stub = 0;
        self.runtime_end = (words.len() * 4 + 63) & !63;
        self.cursor = self.runtime_end;
    }

    fn emit_refill_thunk(a: &mut A64Assembler, address: usize, kind: usize) {
        type C = Context;
        type H = Host;
        let frame: usize = 176;
        a.sub_x_imm(31, 31, frame as u32);
        for pair in 0..9 {
            a.stp_x(pair * 2, pair * 2 + 1, 31, (pair * 16) as isize);
        }
        a.stp_x(29, 30, 31, 160);
        a.mrs_nzcv(16);
        a.str_x_imm(16, 31, 144);
        a.mov_w_reg(1, address);
        a.ldr_x_imm(0, H::CONTEXT, C::TLB);
        a.mov_w_imm(2, kind as u32);
        a.ldr_x_imm(16, H::CONTEXT, C::REFILL_HELPER);
        a.blr(16);
        let usable = a.new_label();
        a.cbnz_w(0, usable);
        a.ldr_x_imm(16, 31, 168);
        a.add_x_imm(16, 16, 4);
        a.str_x_imm(16, 31, 168);
        a.bind(usable);
        a.ldr_x_imm(16, 31, 144);
        a.msr_nzcv(16);
        a.ldp_x(29, 30, 31, 160);
        for pair in 0..9 {
            a.ldp_x(pair * 2, pair * 2 + 1, 31, (pair * 16) as isize);
        }
        a.add_x_imm(31, 31, frame as u32);
        a.ret();
    }

    // ---- dispatch table ---------------------------------------------------

    fn install(&mut self, key: u64, code: usize) {
        let index = table_index(key as u32);
        let base = index * 4;
        if self.table_memory[base] != 0 {
            let previous_key = self.table_memory[base];
            let previous_code = self.table_memory[base + 1];
            self.table_memory[base + 2] = previous_key;
            self.table_memory[base + 3] = previous_code;
        }
        self.table_memory[base] = key;
        self.table_memory[base + 1] = (self.host.executable_base() + code) as u64;
        let hot = hot_index(key);
        self.hot_cache[hot] = (key, code);
    }

    fn uninstall(&mut self, key: u64) {
        let hot = hot_index(key);
        if self.hot_cache[hot].0 == key {
            self.hot_cache[hot] = (0, 0);
        }
        let index = table_index(key as u32);
        let base = index * 4;
        if self.table_memory[base] == key {
            self.table_memory[base] = 0;
            self.table_memory[base + 1] = 0;
        } else if self.table_memory[base + 2] == key {
            self.table_memory[base + 2] = 0;
            self.table_memory[base + 3] = 0;
        }
    }

    fn lookup_table(&mut self, key: u64) -> Option<usize> {
        let hot = hot_index(key);
        let (hot_key, hot_code) = self.hot_cache[hot];
        if hot_key == key {
            return Some(hot_code);
        }
        let index = table_index(key as u32);
        let base = index * 4;
        let executable = self.host.executable_base() as u64;
        let code = if self.table_memory[base] == key {
            Some(self.table_memory[base + 1].wrapping_sub(executable) as usize)
        } else if self.table_memory[base + 2] == key {
            Some(self.table_memory[base + 3].wrapping_sub(executable) as usize)
        } else {
            None
        };
        if let Some(code) = code {
            self.hot_cache[hot] = (key, code);
        }
        code
    }

    // ---- banks and context syncing ---------------------------------------

    fn select_banks(&mut self, user: bool) {
        let privilege = if user { 1 } else { 0 };
        let read_tags = self.cpu.tlb_tags_address(privilege);
        let read_hosts = self.cpu.tlb_hosts_address(privilege);
        let write_tags = self.cpu.tlb_tags_address(2 + privilege);
        let write_hosts = self.cpu.tlb_hosts_address(2 + privilege);
        let execute_tags = self.cpu.tlb_tags_address(4 + privilege);
        let execute_pages = self.cpu.tlb_pages_address(4 + privilege);
        self.context.store_u64(Context::READ_TAGS, read_tags);
        self.context.store_u64(Context::READ_HOSTS, read_hosts);
        self.context.store_u64(Context::WRITE_TAGS, write_tags);
        self.context.store_u64(Context::WRITE_HOSTS, write_hosts);
        self.context.store_u64(Context::EXECUTE_TAGS, execute_tags);
        self.context.store_u64(Context::EXECUTE_PAGES, execute_pages);
        self.user_banks = Some(user);
        if self.refill_thunks.is_empty() {
            return;
        }
        self.tlb_state.privileged = if user { 0 } else { 1 };
        for kind in 0..3 {
            // each access kind has two banks (privileged then user): 0/1 read, 2/3 write, 4/5 execute
            let bank = kind * 2 + privilege;
            self.tlb_state.tags_address[kind] = self.cpu.tlb_tags_address(bank);
            self.tlb_state.pages_address[kind] = self.cpu.tlb_pages_address(bank);
            self.tlb_state.hosts_address[kind] = self.cpu.tlb_hosts_address(bank);
        }
    }

    pub fn run(&mut self, budget: u64) -> RunResult {
        self.cpu.prepare_run();
        let has_results = self.translation_queue.as_ref().map_or(false, |queue| queue.has_results());
        if has_results {
            self.collect_finished();
        }
        let pc = self.cpu.registers()[15];
        let thumb = self.cpu.thumb();
        let code = if self.stop_addresses.contains(&pc) {
            None
        } else {
            self.code_at(pc, thumb)
        };
        let code = match code {
            Some(code) => code,
            None => {
                if thumb {
                    self.statistics.not_translated_thumb += 1;
                } else {
                    self.statistics.not_translated_arm += 1;
                }
                if self.options.profile_interpreted || self.options.time_interpreted {
                    self.note_interpreted(pc, thumb, 0);
                }
                self.cpu.finish_run();
                return RunResult::NotTranslated;
            }
        };

        let cpsr = self.cpu.cpsr_raw();
        let user = cpsr & cpu_consts::MODE_BITS_MASK == cpu_consts::USER_MODE_BITS;
        if self.user_banks != Some(user) {
            self.select_banks(user);
        }
        let mix = ((self.cpu.cp15().context_id & 0xFF).wrapping_mul(0x9E37_79B1)) >> 20;
        let next_device = self.cpu.next_device_event_at();
        let device_limit = if next_device == u64::MAX {
            u64::MAX
        } else {
            next_device.wrapping_sub(self.cpu.idle_instructions_skipped())
        };
        let reserved = self.cpu.retired_instruction_count();
        let limit = device_limit.min(reserved.wrapping_add(budget));
        self.context.store_u32(Context::NZCV, cpsr & 0xF000_0000);
        self.context.store_u32(Context::THUMB, u32::from(thumb));
        self.context.store_u64(Context::RETIRED, reserved);
        self.context.store_u64(Context::LIMIT, limit);
        self.context.store_u32(Context::ASID_MIX, mix);
        let asid_tag = self.cpu.tlb_tag_context();
        self.context.store_u32(Context::ASID_TAG, asid_tag);
        self.cpu.mark_asid_used();
        if !self.refill_thunks.is_empty() {
            let cp15 = self.cpu.cp15();
            let (ttbr0, ttbr1, ttbcr, dacr) = (cp15.ttbr0, cp15.ttbr1, cp15.ttbcr, cp15.dacr);
            self.tlb_state.ttbr0 = ttbr0;
            self.tlb_state.ttbr1 = ttbr1;
            self.tlb_state.ttbcr = ttbcr;
            self.tlb_state.dacr = dacr;
            self.tlb_state.asid_mix = mix;
            self.tlb_state.asid_tag = asid_tag;
        }
        self.sync_in();
        self.context.store_u32(Context::EXIT_IT_STATE, 0);
        self.context.store_u32(Context::EXIT_DEOPT, 0);
        self.context.store_u32(Context::EXIT_REASON, 0);
        self.context.store_u32(Context::RUST_INTERPRETED, 0);

        let entry_offset = self.entry_stub;
        let engine_ptr: *mut DBTEngine = self;
        let state = HostExecutionState {
            entry_offset,
            code_offset: code,
            context: &mut self.context,
            tlb_state: &mut self.tlb_state,
            cpu: self.cpu.as_mut(),
            region: self.region.as_ref(),
            engine: engine_ptr,
        };
        self.host.enter(state);
        self.statistics.entries += 1;
        self.take_tlb_invalidation();
        let rust_interpreted = self.context.load_u32(Context::RUST_INTERPRETED);
        self.statistics.rust_interpreted_in_place += u64::from(rust_interpreted);
        self.statistics.interpreted_in_place += u64::from(rust_interpreted);
        self.statistics.tlb_refilled = self.tlb_state.refilled;
        self.statistics.tlb_declined = self.tlb_state.declined;
        let reason = self.context.load_u32(Context::EXIT_REASON) as usize;
        self.statistics.exit_reasons[reason.min(4)] += 1;
        if reason == 4 {
            let slot = self.context.load_u32(Context::LINK_SLOT) as usize;
            let target = (self.context.load_u64(Context::LINK_TARGET) as usize)
                .wrapping_sub(self.host.executable_base());
            let key = self.context.load_u64(Context::LINK_KEY);
            self.link(slot, target, key);
        }
        self.sync_out();
        self.take_masks();
        let nzcv = self.context.load_u32(Context::NZCV);
        let cpsr = self.cpu.cpsr_raw();
        self.cpu.set_cpsr_raw((cpsr & 0x0FFF_FFFF) | (nzcv & 0xF000_0000));
        let thumb_now = self.context.load_u32(Context::THUMB) != 0;
        self.cpu.set_thumb(thumb_now);
        let it_state = self.context.load_u32(Context::EXIT_IT_STATE) as u8;
        self.cpu.set_it_state(it_state);
        let retired = self.context.load_u64(Context::RETIRED);
        self.cpu.set_retired_instruction_count(retired);
        if self.context.load_u32(Context::EXIT_DEOPT) != 0 {
            self.statistics.deopts += 1;
            if self.options.profile_interpreted || self.options.time_interpreted {
                let pc = self.cpu.registers()[15];
                let thumb = self.cpu.thumb();
                self.note_interpreted(pc, thumb, 1);
            }
            self.cpu.finish_run();
            return RunResult::Deopted;
        }
        self.cpu.finish_run();
        RunResult::Ran
    }

    fn sync_in(&mut self) {
        let use_rust = self.options.rust_interpreter
            && !self.options.time_interpreted
            && !self.options.profile_interpreted;
        let helpers = self.host.helpers();
        if helpers.interpret != 0 || helpers.fallback != 0 {
            let interpret = if use_rust { helpers.interpret } else { helpers.fallback };
            self.context.store_u64(Context::INTERPRET_HELPER, interpret);
            self.context
                .store_u64(Context::SWIFT_INTERPRET_HELPER, helpers.fallback);
            self.context
                .store_u64(Context::SNIPPET_HELPER, helpers.snippet);
        } else {
            let helper: u64 = if use_rust { 1 } else { 0 };
            self.context.store_u64(Context::INTERPRET_HELPER, helper);
        }
        let system: u32 = u32::from(self.cpu.mmu_enabled())
            | (u32::from(self.cpu.irq_asserted()) << 1)
            | (u32::from(self.cpu.fiq_asserted()) << 2);
        self.context.store_u32(Context::SYSTEM_FLAGS, system);
        let monitor = self.cpu.exclusive_monitor_address();
        self.context.store_u32(Context::MONITOR_VALID, u32::from(monitor.is_some()));
        self.context.store_u32(Context::MONITOR_ADDRESS, monitor.unwrap_or(0));
        let vector_ready = self.cpu.fpexc() & cpu_consts::FPEXC_ENABLE_BIT != 0
            && self.cpu.fpscr() & cpu_consts::FPSCR_MODE_MASK
                == cpu_consts::STANDARD_FPCR as u32;
        self.context.store_u32(Context::VECTOR_READY, u32::from(vector_ready));
        self.context.store_u32(Context::CPSR_CONTROL, self.cpu.cpsr_raw() & CONTROL_BITS);
        let cp15 = self.cpu.cp15();
        let thread_ids = cp15.thread_ids;
        self.context.store_u32(Context::THREAD_ID, thread_ids.0);
        self.context.store_u32(Context::THREAD_ID + 4, thread_ids.1);
        self.context.store_u32(Context::THREAD_ID + 8, thread_ids.2);
        self.context.store_u32(Context::TTBR0, cp15.ttbr0);
        self.context.store_u32(Context::TTBR1, cp15.ttbr1);
        self.context.store_u32(Context::TTBCR, cp15.ttbcr);
        self.context.store_u32(Context::CONTEXT_ID, cp15.context_id);
        let faults = cp15.faults;
        self.tlb_state.faults = [faults.0, faults.1, faults.2, faults.3];
        self.tlb_state.vectors = self.cpu.exception_vector_base_address();
        self.context.store_u32(Context::USER_TTBR0, cp15.user_ttbr0);
        self.context.store_u32(Context::USER_TTBCR, cp15.user_ttbcr);
        self.context.store_u32(Context::CP15_DIRTY, 0);
    }

    fn take_tlb_invalidation(&mut self) {
        if self.tlb_state.invalidated != 0 {
            self.tlb_state.invalidated = 0;
            self.cpu.note_tlb_invalidated();
        }
    }

    fn take_masks(&mut self) {
        let mirrored = self.context.load_u32(Context::CPSR_CONTROL);
        let cpsr = self.cpu.cpsr_raw();
        self.cpu.set_cpsr_raw((cpsr & !CONTROL_BITS) | (mirrored & CONTROL_BITS));
    }

    fn sync_out(&mut self) {
        let monitor_valid = self.context.load_u32(Context::MONITOR_VALID) != 0;
        let address = self.context.load_u32(Context::MONITOR_ADDRESS);
        self.cpu.set_exclusive_monitor_address(if monitor_valid { Some(address) } else { None });
        if self.context.load_u32(Context::CP15_DIRTY) != 0 {
            let ttbr0 = self.context.load_u32(Context::TTBR0);
            let ttbcr = self.context.load_u32(Context::TTBCR);
            let context_id = self.context.load_u32(Context::CONTEXT_ID);
            let user_ttbr0 = self.context.load_u32(Context::USER_TTBR0);
            let user_ttbcr = self.context.load_u32(Context::USER_TTBCR);
            let thread_ids = (
                self.context.load_u32(Context::THREAD_ID),
                self.context.load_u32(Context::THREAD_ID + 4),
                self.context.load_u32(Context::THREAD_ID + 8),
            );
            self.cpu.cp15_mut().take_translated(
                ttbr0, ttbcr, context_id, user_ttbr0, user_ttbcr, thread_ids,
            );
            self.context.store_u32(Context::CP15_DIRTY, 0);
        }
    }

    // ---- interpreted in place --------------------------------------------

    pub fn read_device_word(&mut self, physical_address: u32, width: u32) -> Option<u64> {
        self.cpu.read_device_word(physical_address, width)
    }

    pub fn write_device_word(&mut self, physical_address: u32, width: u32, value: u64) -> bool {
        self.cpu.write_device_word(physical_address, width, value)
    }

    pub fn sync_cpu_tlb(&mut self) {
        self.cpu.flush_pending_tlb();
    }

    pub fn interpret_in_place(&mut self, expected_next: u32) -> u32 {
        if !self.options.time_interpreted {
            return self.interpret_in_place_untimed(expected_next);
        }
        let started = Instant::now();
        let result = self.interpret_in_place_untimed(expected_next);
        let spent = started.elapsed().as_nanos() as u64;
        self.statistics.interpreted_nanoseconds += spent;
        if result != 0 {
            self.statistics.interpreted_exit_nanoseconds += spent;
            self.statistics.interpreted_exits += 1;
        }
        result
    }

    fn interpret_in_place_untimed(&mut self, expected_next: u32) -> u32 {
        if self.options.profile_interpreted || self.options.time_interpreted {
            let registers = self.cpu.registers();
            let pc = registers[15];
            let thumb = self.context.load_u32(Context::THUMB) != 0;
            let _ = pc;
            let _ = thumb;
        }
        let cpsr = self.cpu.cpsr_raw();
        let nzcv = self.context.load_u32(Context::NZCV);
        self.cpu.set_cpsr_raw((cpsr & 0x0FFF_FFFF) | (nzcv & 0xF000_0000));
        let thumb = self.context.load_u32(Context::THUMB) != 0;
        self.cpu.set_thumb(thumb);
        let retired = self.context.load_u64(Context::RETIRED);
        self.cpu.set_retired_instruction_count(retired);
        self.take_masks();
        self.sync_out();
        let state_before = self.cpu.cpsr_raw() & 0x3F;
        let cp15 = self.cpu.cp15();
        let translation_before = (
            cp15.sctlr,
            cp15.ttbr0,
            cp15.ttbr1,
            cp15.ttbcr,
            cp15.dacr,
            cp15.context_id,
        );
        let tlb_generation = self.cpu.tlb_generation();
        let vector_ready_before = self.context.load_u32(Context::VECTOR_READY);
        let pages_before = self.statistics.pages_invalidated;
        let bus_before = self.cpu.bus_accesses();
        let walks_before = self.cpu.page_walks();
        let splits_before = self.cpu.split_accesses();
        self.cpu.step();
        let written = self.cpu.take_written_code_pages();
        for page in written {
            self.code_was_written(page);
        }
        if self.options.time_interpreted {
            if self.cpu.bus_accesses() != bus_before {
                self.statistics.interpreted_device += 1;
            }
            if self.cpu.page_walks() != walks_before {
                self.statistics.interpreted_walks += 1;
            }
            if self.cpu.split_accesses() != splits_before {
                self.statistics.interpreted_splits += 1;
            }
        }
        self.sync_in();
        self.statistics.interpreted_in_place += 1;
        self.context
            .store_u32(Context::NZCV, self.cpu.cpsr_raw() & 0xF000_0000);
        self.context
            .store_u32(Context::THUMB, u32::from(self.cpu.thumb()));
        self.context.store_u32(Context::EXIT_IT_STATE, self.cpu.it_state() as u32);
        self.context.store_u32(Context::EXIT_DEOPT, 0);
        let mut limit = self.context.load_u64(Context::LIMIT);
        let next_device = self.cpu.next_device_event_at();
        if next_device != u64::MAX {
            limit = limit.min(next_device.wrapping_sub(self.cpu.idle_instructions_skipped()));
        }
        if (self.cpu.irq_asserted() && !self.cpu.irq_disabled())
            || (self.cpu.fiq_asserted() && !self.cpu.fiq_disabled())
            || self.cpu.idle_blocked()
        {
            limit = 0;
        }
        self.context.store_u64(Context::LIMIT, limit);
        let cp15 = self.cpu.cp15();
        let translation_after = (
            cp15.sctlr,
            cp15.ttbr0,
            cp15.ttbr1,
            cp15.ttbcr,
            cp15.dacr,
            cp15.context_id,
        );
        let carry_on = !self.cpu.last_error_present()
            && self.cpu.it_state() == 0
            && self.cpu.cpsr_raw() & 0x3F == state_before
            && self.cpu.registers()[15] == expected_next
            && translation_before == translation_after
            && self.cpu.tlb_generation() == tlb_generation
            && !self.cpu.idle_blocked()
            && self.statistics.pages_invalidated == pages_before
            && self.context.load_u32(Context::VECTOR_READY) == vector_ready_before;
        u32::from(!carry_on)
    }

    // ---- inspection and block creation -----------------------------------

    pub fn inspect_translation(
        &mut self,
        virtual_address: u32,
        thumb: bool,
    ) -> Option<(Vec<u32>, usize)> {
        let physical = self.cpu.translated_address(virtual_address, MemoryAccess::Execute)?;
        let page = physical & 0xFFFF_F000;
        let page_bytes = self.cpu.page_bytes(page)?;
        let settings = TranslationSettings::new(
            HashSet::new(),
            self.snippet_table.clone(),
            self.dispatch_word,
            self.dispatch_link_word,
            self.exit_word,
            self.interpret_word,
            self.refill_thunks.clone(),
        );
        let block = Self::make_block(virtual_address, thumb, &page_bytes, &settings, None, None)?;
        Some((block.placed(self.runtime_end / 4), block.instructions))
    }

    /// the block at `virtual` with no place in the code region yet; reads
    /// nothing of the engine, so it runs on any thread
    pub fn make_block(
        virtual_address: u32,
        thumb: bool,
        page: &[u8],
        settings: &TranslationSettings,
        compiler: Option<&mut RustBlockTranslator>,
        counter_address: Option<u64>,
    ) -> Option<TranslatedBlock> {
        if page.len() < 4096 {
            return None;
        }
        if let Some(compiler) = compiler {
            let rust_only = compiler.requires_rust_blocks();
            if rust_only || counter_address.is_none() {
                if let Some(block) = compiler.translate(virtual_address, thumb, page, settings) {
                    return Some(block);
                }
                if rust_only {
                    return None;
                }
            }
        }
        let mut emitter = BlockEmitter::new(
            settings.dispatch_word,
            settings.dispatch_link_word,
            settings.exit_word,
            settings.interpret_word,
            thumb,
            virtual_address & 0xFFFF_F000,
            counter_address,
            settings.refill_thunks.clone(),
        );
        emitter.snippets = settings.snippets.clone();
        let translated = if thumb {
            thumb_translator::translate(&mut emitter, virtual_address, page, &settings.stop_addresses)
        } else {
            arm_translator::translate(&mut emitter, virtual_address, page, &settings.stop_addresses)
        };
        if translated == 0 {
            return None;
        }
        let words = emitter.finish();
        Some(TranslatedBlock {
            rust: false,
            native_x64: false,
            words,
            relocations: emitter.relocations.clone(),
            link_slots: emitter.link_slots.clone(),
            instructions: translated,
            successors: emitter.successors.clone(),
        })
    }

    // ---- translation and placement ---------------------------------------

    fn translate(
        &mut self,
        virtual_address: u32,
        physical: u32,
        thumb: bool,
        page: &[u8],
    ) -> Option<(usize, Vec<usize>, Vec<u32>)> {
        if self.statistics.blocks_translated >= self.options.translation_limit as u64 {
            return None;
        }
        if self.options.record_blocks && self.cursor + (1 << 20) > self.cache_limit {
            self.flush();
        }
        let measuring = self.options.measure_translation || self.options.profile_interpreted;
        let translate_started = if measuring { Some(Instant::now()) } else { None };
        let physical_page = physical & 0xFFFF_F000;
        let key = key_of(virtual_address, thumb, physical_page);
        let requested = self.translation_queue.is_some() && self.pending.contains(&key);
        let mut ready = if self.translation_queue.is_some() && !self.options.record_blocks {
            self.take_prepared(key, page)
        } else {
            None
        };
        if ready.is_none() && requested && !self.options.record_blocks {
            let has_results = self
                .translation_queue
                .as_ref()
                .map_or(false, |queue| queue.has_results());
            if has_results {
                let index = ((physical_page.wrapping_sub(self.ram_base)) >> 12) as usize;
                let epoch = if index < self.page_epoch.len() {
                    self.page_epoch[index]
                } else {
                    0
                };
                let request = TranslationRequest {
                    key,
                    virtual_address,
                    thumb,
                    page: page[..4096].to_vec(),
                    epoch,
                    generation: self.generation,
                    settings: Arc::clone(&self.settings),
                };
                let done = self
                    .translation_queue
                    .as_ref()
                    .and_then(|queue| queue.take_ready(&request));
                if let Some(done) = done {
                    self.pending.remove(&key);
                    if measuring {
                        self.statistics.translate_nanoseconds += done.nanoseconds;
                    }
                    ready = Some(done);
                }
            }
        }
        let made: Option<TranslatedBlock>;
        if let Some(ready) = ready {
            self.statistics.async_installed += 1;
            made = ready.block;
        } else {
            if requested {
                let cancelled = self
                    .translation_queue
                    .as_ref()
                    .map_or(0, |queue| queue.cancel_queued(key));
                if cancelled > 0 {
                    self.pending.remove(&key);
                    self.statistics.async_dropped += cancelled as u64;
                }
            }
            let made_started = if measuring { Some(Instant::now()) } else { None };
            made = Self::make_block(
                virtual_address,
                thumb,
                page,
                &self.settings,
                if self.options.rust_block_translation {
                    Some(&mut self.compiler)
                } else {
                    None
                },
                None,
            );
            if let (Some(started), Some(block)) = (made_started, made.as_ref()) {
                if block.rust {
                    self.statistics.rust_translate_nanoseconds +=
                        started.elapsed().as_nanos() as u64;
                }
            }
        }
        if let Some(started) = translate_started {
            self.statistics.translate_nanoseconds += started.elapsed().as_nanos() as u64;
        }
        let block = made?;
        Some(self.place(block, virtual_address, physical, thumb))
    }

    fn place(
        &mut self,
        block: TranslatedBlock,
        virtual_address: u32,
        physical: u32,
        thumb: bool,
    ) -> (usize, Vec<usize>, Vec<u32>) {
        let length = (block.words.len() * 4 + 15) & !15;
        if self.options.record_blocks {
            if self.cursor + length > self.cache_limit {
                self.flush();
            }
        } else {
            assert!(length <= self.chunk_bytes, "translation exceeds a cache chunk");
            if self.cursor + length > self.runtime_end + (self.current_chunk + 1) * self.chunk_bytes {
                self.current_chunk = (self.current_chunk + 1) % self.chunk_keys.len();
                let chunk = self.current_chunk;
                self.evict_chunk(chunk);
                self.cursor = self.runtime_end + self.current_chunk * self.chunk_bytes;
            }
        }
        self.mark_code_page(physical & 0xFFFF_F000);
        let measuring = self.options.measure_translation || self.options.profile_interpreted;
        if measuring {
            self.statistics.code_bytes += (block.words.len() * 4) as u64;
            let key = key_of(virtual_address, thumb, physical & 0xFFFF_F000);
            if !self.ever_translated.insert(key) {
                self.statistics.retranslated += 1;
                self.statistics.retranslated_bytes += (block.words.len() * 4) as u64;
            }
        }
        let start = self.cursor / 4;
        let native_x64 = block.native_x64;
        let placed = block.placed(start);
        let bytes = unsafe {
            std::slice::from_raw_parts(placed.as_ptr() as *const u8, placed.len() * 4)
        };
        self.region.write_bytes(self.cursor, bytes);
        let code = self.cursor;
        self.cursor = (self.cursor + block.words.len() * 4 + 15) & !15;
        self.high_water = self.high_water.max(self.cursor);
        let key = key_of(virtual_address, thumb, physical & 0xFFFF_F000);
        self.chunk_keys[self.current_chunk].push(key);
        self.chunk_for_key.insert(key, self.current_chunk);
        self.statistics.blocks_translated += 1;
        if block.rust {
            self.statistics.rust_blocks_translated += 1;
        }
        self.statistics.ios_instructions_translated += block.instructions as u64;
        if self.options.record_blocks {
            self.block_records.push(BlockRecord {
                offset: code,
                length: block.words.len() * 4,
                ios: virtual_address | u32::from(thumb),
                instructions: block.instructions,
            });
        }
        let link_slots: Vec<usize> = block
            .link_slots
            .iter()
            .map(|slot| {
                if native_x64 {
                    slot + start * 4
                } else {
                    slot + start
                }
            })
            .collect();
        if native_x64 {
            for &slot in &link_slots {
                self.slot_native_x64.insert(slot);
            }
        }
        (code, link_slots, block.successors)
    }

    fn evict_chunk(&mut self, chunk: usize) {
        let entries = std::mem::take(&mut self.chunk_keys[chunk]);
        let keys: HashSet<u64> = entries
            .iter()
            .filter(|key| self.chunk_for_key.get(key) == Some(&chunk))
            .copied()
            .collect();
        if entries.is_empty() {
            return;
        }
        for key in &keys {
            self.discard(*key, Some(&keys));
        }
        self.compact_page_indexes(&entries);
        self.statistics.evicted_blocks += keys.len() as u64;
        self.statistics.cache_evictions += 1;
    }

    fn compact_page_indexes(&mut self, entries: &[u64]) {
        let physical_pages: HashSet<u32> = entries
            .iter()
            .map(|key| ((*key >> 32) as u32) & 0xFFFF_F000)
            .collect();
        let virtual_pages: HashSet<u32> = entries
            .iter()
            .map(|key| (*key as u32) & 0xFFFF_F000)
            .collect();
        let known: HashSet<u64> = self.translations.keys().copied().collect();
        for page in physical_pages {
            if let Some(list) = self.keys_by_page.get_mut(&page) {
                let mut seen = HashSet::new();
                list.retain(|key| known.contains(key) && seen.insert(*key));
            }
            if self.keys_by_page.get(&page).map_or(false, |list| list.is_empty()) {
                self.keys_by_page.remove(&page);
            }
        }
        for page in virtual_pages {
            if let Some(list) = self.keys_by_virtual_page.get_mut(&page) {
                let mut seen = HashSet::new();
                list.retain(|key| known.contains(key) && seen.insert(*key));
            }
            if self
                .keys_by_virtual_page
                .get(&page)
                .map_or(false, |list| list.is_empty())
            {
                self.keys_by_virtual_page.remove(&page);
            }
        }
    }

    fn discard_indexed(&mut self, keys: &[u64]) -> usize {
        if keys.is_empty() {
            return 0;
        }
        let before = self.translations.len();
        for key in keys {
            self.discard(*key, None);
        }
        self.compact_page_indexes(keys);
        before - self.translations.len()
    }

    fn current_snapshot(&mut self, request: &TranslationRequest, page: Option<&[u8]>) -> bool {
        let physical = ((request.key >> 32) as u32) & 0xFFFF_F000;
        let index = ((physical.wrapping_sub(self.ram_base)) >> 12) as usize;
        if request.generation != self.generation
            || !Arc::ptr_eq(&request.settings, &self.settings)
            || index >= self.ram_pages
            || self.page_epoch[index] != request.epoch
        {
            return false;
        }
        let live: Vec<u8> = match page {
            Some(bytes) => bytes.to_vec(),
            None => match self.cpu.page_bytes(physical) {
                Some(bytes) => bytes,
                None => return false,
            },
        };
        if request.page.len() < 4096 || live.len() < 4096 {
            return false;
        }
        request.page[..4096] == live[..4096]
    }

    fn take_prepared(&mut self, key: u64, page: &[u8]) -> Option<TranslationResult> {
        let slot = prepared_index(key);
        let matches = self.prepared[slot]
            .as_ref()
            .map_or(false, |result| result.request.key == key);
        if !matches {
            return None;
        }
        let result = self.prepared[slot].take()?;
        if !self.current_snapshot(&result.request, Some(page)) {
            self.statistics.async_dropped += 1;
            return None;
        }
        Some(result)
    }

    fn has_prepared(&mut self, key: u64, page: &[u8]) -> bool {
        let slot = prepared_index(key);
        let matches = self.prepared[slot]
            .as_ref()
            .map_or(false, |result| result.request.key == key);
        if !matches {
            return false;
        }
        let request = self.prepared[slot].as_ref().map(|result| result.request.clone());
        if let Some(request) = request {
            if !self.current_snapshot(&request, Some(page)) {
                self.prepared[slot] = None;
                self.statistics.async_dropped += 1;
                return false;
            }
        }
        true
    }

    fn discard_prepared<F: Fn(&TranslationRequest) -> bool>(&mut self, matches: F) {
        if self.translation_queue.is_none() {
            return;
        }
        for slot in 0..self.prepared.len() {
            let matched = self.prepared[slot]
                .as_ref()
                .map_or(false, |result| matches(&result.request));
            if matched {
                self.prepared[slot] = None;
                self.statistics.async_dropped += 1;
            }
        }
    }

    fn speculate(&mut self, successors: &[u32], thumb: bool, page: u32, host: &[u8]) {
        if self.translation_queue.is_none() || self.options.record_blocks {
            return;
        }
        let index = ((page.wrapping_sub(self.ram_base)) >> 12) as usize;
        if index >= self.ram_pages {
            return;
        }
        for &target in successors {
            if self.stop_addresses.contains(&target) {
                continue;
            }
            let key = key_of(target, thumb, page);
            if self.translations.get(&key).is_some()
                || self.pending.contains(&key)
                || self
                    .translation_queue
                    .as_ref()
                    .map_or(true, |queue| queue.pending() >= QUEUE_LIMIT)
                || self
                    .statistics
                    .blocks_translated
                    >= self.options.translation_limit as u64
            {
                continue;
            }
            if self.has_prepared(key, host) {
                continue;
            }
            let request = TranslationRequest {
                key,
                virtual_address: target,
                thumb,
                page: host[..4096].to_vec(),
                epoch: self.page_epoch[index],
                generation: self.generation,
                settings: Arc::clone(&self.settings),
            };
            if let Some(queue) = &self.translation_queue {
                queue.submit(request);
            }
            self.pending.insert(key);
            self.statistics.async_requests += 1;
            let peak = self.pending.len() as u64;
            self.statistics.async_queue_peak = self.statistics.async_queue_peak.max(peak);
        }
    }

    fn collect_finished(&mut self) {
        let results = match &self.translation_queue {
            Some(queue) => queue.take_results(),
            None => return,
        };
        for result in results {
            let request = result.request.clone();
            self.pending.remove(&request.key);
            self.statistics.translate_nanoseconds += result.nanoseconds;
            if self.translations.get(&request.key).is_some()
                || !self.current_snapshot(&request, None)
            {
                self.statistics.async_dropped += 1;
                continue;
            }
            let slot = prepared_index(request.key);
            if self.prepared[slot].is_some() {
                self.statistics.async_dropped += 1;
            }
            self.prepared[slot] = Some(result);
        }
    }

    pub fn finish_translations(&mut self) {
        if self.translation_queue.is_none() {
            return;
        }
        loop {
            let pending = self
                .translation_queue
                .as_ref()
                .map_or(0, |queue| queue.pending());
            if pending == 0 {
                break;
            }
            if let Some(queue) = &self.translation_queue {
                queue.wait_until_idle();
            }
            self.collect_finished();
        }
    }

    fn link(&mut self, slot: usize, code: usize, key: u64) {
        let owner = match self.slot_owners.get(&slot).copied() {
            Some(owner) => owner,
            None => return,
        };
        if !self.translations.contains_key(&owner) {
            return;
        }
        let known = match self.translations.get(&key) {
            Some(value) => *value,
            None => return,
        };
        if known != Some(code) {
            return;
        }
        if self.slot_native_x64.contains(&slot) {
            // jmp rel32 at the slot's byte offset
            let rel = (code as u32).wrapping_sub((slot + 5) as u32);
            self.region
                .write_bytes(slot, &[0xE9, rel as u8, (rel >> 8) as u8, (rel >> 16) as u8, (rel >> 24) as u8]);
        } else {
            let delta = (code / 4) as i64 - slot as i64;
            let word = 0x1400_0000 | ((delta as u32) & 0x03FF_FFFF);
            self.region.write_bytes(slot * 4, &word.to_le_bytes());
        }
        if let Some(old) = self.slot_targets.insert(slot, key) {
            if let Some(list) = self.links_into.get_mut(&old) {
                list.retain(|&value| value != slot);
                if list.is_empty() {
                    self.links_into.remove(&old);
                }
            }
        }
        self.links_into.entry(key).or_default().push(slot);
        self.statistics.links += 1;
    }

    fn discard(&mut self, key: u64, evicting: Option<&HashSet<u64>>) {
        self.uninstall(key);
        self.translations.remove(&key);
        let linked: Vec<usize> = self.links_into.remove(&key).unwrap_or_default();
        for slot in linked {
            self.slot_targets.remove(&slot);
            let owner = match self.slot_owners.get(&slot).copied() {
                Some(owner) => owner,
                None => continue,
            };
            if let Some(reclaimed) = evicting {
                if reclaimed.contains(&owner) {
                    continue;
                }
            }
            if self.slot_native_x64.contains(&slot) {
                self.region.write_bytes(slot, &[0xE9, 0, 0, 0, 0]);
            } else {
                self.region.write_bytes(slot * 4, &0x1400_0001u32.to_le_bytes());
            }
            self.statistics.unlinks += 1;
        }
        let owned: Vec<usize> = self.slots_by_key.remove(&key).unwrap_or_default();
        for slot in owned {
            self.slot_owners.remove(&slot);
            self.slot_native_x64.remove(&slot);
            if let Some(target) = self.slot_targets.remove(&slot) {
                if let Some(list) = self.links_into.get_mut(&target) {
                    list.retain(|&value| value != slot);
                    if list.is_empty() {
                        self.links_into.remove(&target);
                    }
                }
            }
        }
        self.chunk_for_key.remove(&key);
    }

    fn mark_code_page(&mut self, page: u32) {
        let index = ((page.wrapping_sub(self.ram_base)) >> 12) as usize;
        if index >= self.ram_pages {
            return;
        }
        let bit = 1u64 << (index & 63);
        let word = index >> 6;
        if word >= self.code_page_bitmap.len() || self.code_page_bitmap[word] & bit != 0 {
            return;
        }
        self.code_page_bitmap[word] |= bit;
        self.cpu.withhold_write_hosts(page);
    }

    /// a store changed a page code was translated from: forget it all
    pub fn code_was_written(&mut self, physical_page: u32) {
        let index = ((physical_page.wrapping_sub(self.ram_base)) >> 12) as usize;
        if index >= self.ram_pages {
            return;
        }
        let bit = 1u64 << (index & 63);
        let word = index >> 6;
        if word < self.code_page_bitmap.len() {
            self.code_page_bitmap[word] &= !bit;
        }
        // a block being made from this page is made from what it was
        self.page_epoch[index] = self.page_epoch[index].wrapping_add(1);
        self.discard_prepared(|request| {
            ((request.key >> 32) as u32 & 0xFFFF_F000) == physical_page
        });
        let written = self.keys_by_page.remove(&physical_page).unwrap_or_default();
        let invalidated = self.discard_indexed(&written);
        self.statistics.invalidated_blocks += invalidated as u64;
        self.cpu.restore_write_hosts(physical_page);
        self.statistics.pages_invalidated += 1;
    }

    /// discards every translation for an explicit reset or detailed block profiling
    pub fn flush(&mut self) {
        for word in &mut self.table_memory {
            *word = 0;
        }
        for entry in &mut self.hot_cache {
            *entry = (0, 0);
        }
        self.translations.clear();
        self.keys_by_page.clear();
        self.keys_by_virtual_page.clear();
        self.slot_owners.clear();
        self.slot_native_x64.clear();
        self.links_into.clear();
        self.slots_by_key.clear();
        self.slot_targets.clear();
        self.chunk_for_key.clear();
        for chunk in &mut self.chunk_keys {
            chunk.clear();
        }
        self.current_chunk = 0;
        if self.options.record_blocks {
            self.fold_block_counts();
        }
        self.block_records.clear();
        for word in &mut self.code_page_bitmap {
            *word = 0;
        }
        self.cpu.flush_tlb();
        self.cursor = self.runtime_end;
        self.high_water = self.runtime_end;
        self.statistics.flushes += 1;
        self.generation += 1;
        self.discard_prepared(|_| true);
    }

    pub fn set_stop_addresses(&mut self, addresses: HashSet<u32>) {
        if addresses == self.stop_addresses {
            return;
        }
        let added: HashSet<u32> = addresses
            .difference(&self.stop_addresses)
            .copied()
            .collect();
        self.stop_addresses = addresses;
        self.rebuild_settings();
        let pages: HashSet<u32> = added.iter().map(|address| address & 0xFFFF_F000).collect();
        for page in pages {
            let keys = self
                .keys_by_virtual_page
                .remove(&page)
                .unwrap_or_default();
            self.discard_indexed(&keys);
        }
    }

    fn rebuild_settings(&mut self) {
        self.discard_prepared(|_| true);
        self.settings = Arc::new(TranslationSettings::new(
            self.stop_addresses.clone(),
            self.snippet_table.clone(),
            self.dispatch_word,
            self.dispatch_link_word,
            self.exit_word,
            self.interpret_word,
            self.refill_thunks.clone(),
        ));
    }

    pub fn translation_key(virtual_address: u32, thumb: bool, page: u32) -> u64 {
        key_of(virtual_address, thumb, page)
    }

    pub fn block_link_slots(&self, key: u64) -> Vec<usize> {
        self.slots_by_key.get(&key).cloned().unwrap_or_default()
    }

    /// a link request: patch the block slot at region word slot to jump to code
    pub fn link_slot(&mut self, slot: usize, code: usize, key: u64) {
        self.link(slot, code, key);
    }

    pub fn link_slot_target(&self, slot: usize) -> Option<u64> {
        self.slot_targets.get(&slot).copied()
    }
    pub fn code_at(&mut self, pc: u32, thumb: bool) -> Option<usize> {
        let physical = self.cpu.translated_address(pc, MemoryAccess::Execute)?;
        let page = physical & 0xFFFF_F000;
        let key = key_of(pc, thumb, page);
        if let Some(code) = self.lookup_table(key) {
            return Some(code);
        }
        self.code_at_slow(pc, thumb, physical, page, key)
    }

    fn code_at_slow(
        &mut self,
        pc: u32,
        thumb: bool,
        physical: u32,
        page: u32,
        key: u64,
    ) -> Option<usize> {
        if let Some(known) = self.translations.get(&key).copied() {
            if let Some(code) = known {
                self.install(key, code);
            }
            return known;
        }
        let page_bytes = match self.cpu.page_bytes(page) {
            Some(bytes) => bytes,
            None => {
                self.translations.insert(key, None);
                return None;
            }
        };
        self.mark_code_page(page);
        let translation = self.translate(pc, physical, thumb, &page_bytes);
        let code = translation.as_ref().map(|value| value.0);
        self.translations.insert(key, code);
        if let Some(ref value) = translation {
            let successors = value.2.clone();
            self.speculate(&successors, thumb, page, &page_bytes);
        }
        self.keys_by_page.entry(page).or_default().push(key);
        self.keys_by_virtual_page
            .entry(pc & 0xFFFF_F000)
            .or_default()
            .push(key);
        if let Some(ref value) = translation {
            for &slot in &value.1 {
                self.slot_owners.insert(slot, key);
            }
            self.slots_by_key.insert(key, value.1.clone());
        }
        if let Some(code) = code {
            self.install(key, code);
        }
        code
    }

    // ---- snippets ---------------------------------------------------------

    pub fn register_snippet(
        &mut self,
        virtual_address: u32,
        thumb: bool,
        exit: u32,
        body: Box<dyn FnMut(&mut dyn DbtCpu) -> bool>,
    ) {
        let key = virtual_address | u32::from(thumb);
        self.snippet_table.insert(key, (self.snippets.len(), exit));
        self.snippets.push(Snippet { exit, body });
        self.rebuild_settings();
        let keys = self
            .keys_by_virtual_page
            .remove(&(virtual_address & 0xFFFF_F000))
            .unwrap_or_default();
        self.discard_indexed(&keys);
    }

    pub fn run_snippet(&mut self, index: usize) -> u32 {
        let flags = self.context.load_u32(Context::NZCV) & 0xF000_0000;
        let cpsr = self.cpu.cpsr_raw();
        self.cpu.set_cpsr_raw((cpsr & 0x0FFF_FFFF) | flags);
        let retired = self.context.load_u64(Context::RETIRED);
        self.cpu.set_retired_instruction_count(retired);
        self.take_masks();
        self.sync_out();
        if index >= self.snippets.len() {
            return 0;
        }
        let ok = {
            let snippet = &mut self.snippets[index];
            (snippet.body)(self.cpu.as_mut())
        };
        if !ok {
            return 0;
        }
        self.statistics.snippets_run += 1;
        let nzcv = self.cpu.cpsr_raw() & 0xF000_0000;
        self.context.store_u32(Context::NZCV, nzcv);
        1
    }

    // ---- profiling --------------------------------------------------------

    fn note_interpreted(&mut self, pc: u32, thumb: bool, reason: u64) {
        let physical = match self.cpu.translated_address(pc, MemoryAccess::Execute) {
            Some(physical) => physical,
            None => return,
        };
        let key = u64::from(physical) | (u64::from(thumb) << 32) | (reason << 33);
        if !self.statistics.interpreted_at.contains_key(&key)
            && self.statistics.interpreted_at.len() >= TALLY_LIMIT
        {
            self.statistics.interpreted_at_dropped += 1;
            return;
        }
        *self.statistics.interpreted_at.entry(key).or_insert(0) += 1;
    }

    fn fold_block_counts(&mut self) {
        for (index, record) in self.block_records.iter().enumerate() {
            if index >= MAX_COUNTED_BLOCKS {
                break;
            }
            let entries = self.block_counters.get(index).copied().unwrap_or(0);
            let bucket = if entries == 0 {
                0
            } else if entries == 1 {
                1
            } else if entries < 4 {
                2
            } else if entries < 16 {
                3
            } else {
                4
            };
            self.entry_buckets[bucket] += 1;
            if entries == 0 {
                continue;
            }
            *self.retired_by_block.entry(record.ios).or_insert(0) += entries * record.instructions as u64;
            if index < self.block_counters.len() {
                self.block_counters[index] = 0;
            }
        }
    }

    pub fn ios_profile(&mut self) -> HashMap<u32, u64> {
        self.fold_block_counts();
        std::mem::take(&mut self.retired_by_block)
    }

    pub fn region_contents(&self) -> (usize, Vec<u8>) {
        (0, self.region.read_bytes(0, self.high_water))
    }

    pub fn interpreted_kinds(&self, counts: &HashMap<u64, i64>) -> HashMap<String, i64> {
        let mut kinds: HashMap<String, i64> = HashMap::new();
        let reasons = ["", "deopt ", "in place "];
        for (key, count) in counts {
            let physical = *key as u32;
            let thumb = (*key >> 32) & 1 != 0;
            let page = physical & 0xFFFF_F000;
            let page_bytes = match self.cpu.page_bytes(page) {
                Some(bytes) => bytes,
                None => continue,
            };
            let offset = (physical & 0xFFF) as usize;
            let name: String;
            if thumb {
                if offset > 0xFFE || page_bytes.len() < 4096 {
                    continue;
                }
                let hw0 = u16::from_le_bytes([page_bytes[offset], page_bytes[offset + 1]]);
                let hw1 = if offset <= 0xFFC {
                    u16::from_le_bytes([page_bytes[offset + 2], page_bytes[offset + 3]])
                } else {
                    0
                };
                let text = format!("{:?}", ThumbDecoder::decode(hw0, hw1));
                name = format!("T {}", text.split('(').next().unwrap_or(&text));
            } else {
                let word = u32::from_le_bytes([
                    page_bytes[offset & !3],
                    page_bytes[(offset & !3) + 1],
                    page_bytes[(offset & !3) + 2],
                    page_bytes[(offset & !3) + 3],
                ]);
                let text = format!("{:?}", crate::arm_decoder::ARMDecoder::decode(word));
                name = format!("A {}", text.split('(').next().unwrap_or(&text));
            }
            let reason = reasons[((( *key >> 33) & 3) as usize).min(2)];
            *kinds.entry(format!("{reason}{name}")).or_insert(0) += count;
        }
        kinds
    }

    pub fn interpreted_table(&self, addresses: usize, lines: usize) -> Vec<String> {
        if self.statistics.interpreted_at.is_empty() {
            return Vec::new();
        }
        let mut hottest: Vec<(u64, i64)> = self
            .statistics
            .interpreted_at
            .iter()
            .map(|(&key, &value)| (key, value))
            .collect();
        hottest.sort_by(|a, b| b.1.cmp(&a.1));
        hottest.truncate(addresses);
        let counts: HashMap<u64, i64> = hottest.iter().copied().collect();
        let kinds = self.interpreted_kinds(&counts);
        let total: i64 = self.statistics.interpreted_at.values().sum();
        let shown: i64 = kinds.values().sum();
        let mut sorted: Vec<(String, i64)> = kinds.into_iter().collect();
        sorted.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
        let mut table: Vec<String> = sorted
            .into_iter()
            .take(lines)
            .map(|(name, count)| format!("{count}\t{name}"))
            .collect();
        if total > shown {
            table.push(format!(
                "{}\tother addresses ({} of them)",
                total - shown,
                self.statistics.interpreted_at.len() - hottest.len()
            ));
        }
        if self.statistics.interpreted_at_dropped > 0 {
            table.push(format!(
                "{}\taddresses over the tally limit",
                self.statistics.interpreted_at_dropped
            ));
        }
        table
    }
}




