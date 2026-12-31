//! x86-64 host backend pieces: executable JIT memory, block compiler adapter
//! and the runtime entry host.

use std::ptr;

use brighton_cpu_dbt::constants::Context;
use brighton_cpu_dbt::dbt_engine::{DBTEngine, HostBackend, HostExecutionState, HostRuntime};
use crate::cpu::{self, Instruction, Operand};
use brighton_cpu_dbt::jit_memory::{JitMemory, MemoryJit};
use brighton_cpu_dbt::rust_block_translator::{
    BlockCompilerBackend, CompileConfig, CompileOutput,
};
use brighton_jit::JitRegion;

use crate::compiler::{
    CompileConfig as X64Config, CompileOutput as X64Output, Relocation as X64Relocation,
};
use crate::x64::{
    brighton_x64_compile_block, brighton_x64_compile_snippet_block, brighton_x64_runtime,
    X64Runtime,
};
use crate::Tlb;

const TLB_ENTRIES: u32 = brighton_cpu_dbt::constants::cpu::TLB_ENTRIES as u32;
const TABLE_SETS: u32 = brighton_cpu_dbt::dbt_engine::TABLE_SETS as u32;

// The adapter casts `CompileOutput` relocation buffers between the two
// identically shaped `#[repr(C)]` structs.
const _: () = assert!(
    std::mem::size_of::<X64Relocation>()
        == std::mem::size_of::<brighton_cpu_dbt::rust_block_translator::CompileRelocation>()
);
const _: () = assert!(
    std::mem::align_of::<X64Relocation>()
        == std::mem::align_of::<brighton_cpu_dbt::rust_block_translator::CompileRelocation>()
);

/// Writable/executable region from `brighton-jit` (dual mapped on Windows and
/// Linux so code is written through a writable alias and executed through an
/// executable alias, with instruction-cache flushing on every write).
pub struct ExecutableJit {
    region: JitRegion,
}

impl ExecutableJit {
    pub fn new(size: usize) -> Option<Self> {
        JitRegion::allocate(size).ok().map(|region| Self { region })
    }

    pub fn default_region() -> Option<Self> {
        Self::new(MemoryJit::default_region_size())
    }
}

impl JitMemory for ExecutableJit {
    fn size(&self) -> usize {
        self.region.len()
    }

    fn write_bytes(&self, offset: usize, bytes: &[u8]) {
        if let Err(error) = self.region.write_bytes(offset, bytes) {
            panic!("jit write failed at {offset}: {error}");
        }
    }

    fn read_bytes(&self, offset: usize, len: usize) -> Vec<u8> {
        self.region
            .read_bytes(offset, len)
            .unwrap_or_else(|error| panic!("jit read failed at {offset}: {error}"))
    }

    fn executable_base(&self) -> Option<*mut u8> {
        Some(self.region.executable())
    }
}

/// Adapts `brighton-cpu-dbt`'s slice-based compiler contract to the
/// `dbtr/x64.rs` C-shaped compiler.
#[derive(Default)]
pub struct X64Compiler;

impl BlockCompilerBackend for X64Compiler {
    fn compile_block(&mut self, config: &CompileConfig<'_>, output: &mut CompileOutput<'_>) -> bool {
        self.compile(config, output, None)
    }

    fn compile_snippet_block(
        &mut self,
        config: &CompileConfig<'_>,
        output: &mut CompileOutput<'_>,
        index: u32,
        exit: u32,
    ) -> bool {
        self.compile(config, output, Some((index, exit)))
    }

    fn requires_rust_blocks(&self) -> bool {
        true
    }
}

impl X64Compiler {
    fn compile(
        &mut self,
        config: &CompileConfig<'_>,
        output: &mut CompileOutput<'_>,
        snippet: Option<(u32, u32)>,
    ) -> bool {
        if !cfg!(target_arch = "x86_64") {
            return false;
        }
        let input = X64Config {
            page: config.page.as_ptr(),
            page_length: config.page_length,
            virtual_address: config.virtual_address,
            thumb: config.thumb,
            dispatch: config.dispatch,
            dispatch_link: config.dispatch_link,
            exit: config.exit,
            interpret: config.interpret,
            stops: if config.stops.is_empty() {
                ptr::null()
            } else {
                config.stops.as_ptr()
            },
            stop_count: config.stops.len() as u32,
            refills: if config.refills.is_empty() {
                ptr::null()
            } else {
                config.refills.as_ptr()
            },
            refill_count: config.refills.len() as u32,
        };
        let mut x64_output = X64Output {
            words: output.words.as_mut_ptr(),
            word_capacity: output.word_capacity,
            relocations: output.relocations.as_mut_ptr() as *mut X64Relocation,
            relocation_capacity: output.relocation_capacity,
            links: output.links.as_mut_ptr(),
            link_capacity: output.link_capacity,
            successors: output.successors.as_mut_ptr(),
            successor_capacity: output.successor_capacity,
            word_count: 0,
            relocation_count: 0,
            link_count: 0,
            successor_count: 0,
            instructions: 0,
        };
        let compiled = unsafe {
            match snippet {
                Some((index, exit)) => {
                    brighton_x64_compile_snippet_block(&input, &mut x64_output, index, exit)
                }
                None => brighton_x64_compile_block(&input, &mut x64_output),
            }
        };
        output.word_count = x64_output.word_count;
        output.relocation_count = x64_output.relocation_count;
        output.link_count = x64_output.link_count;
        output.successor_count = x64_output.successor_count;
        output.instructions = x64_output.instructions;
        compiled == 1
    }
}

/// Executes translated blocks through the `dbtr` x86-64 runtime.
pub struct X64Host {
    layout: X64Runtime,
    tlb: Box<Tlb>,
    executable_base: usize,
}

// SAFETY: the TLB state block is only used on the emulation thread that owns
// the engine; the host backend is moved with the session to its thread once.
unsafe impl Send for X64Host {}

impl Default for X64Host {
    fn default() -> Self {
        Self::new()
    }
}

impl X64Host {
    pub fn new() -> Self {
        Self {
            layout: X64Runtime::default(),
            tlb: Box::new(Tlb::default()),
            executable_base: 0,
        }
    }

    pub fn layout(&self) -> X64Runtime {
        self.layout
    }
}

impl HostBackend for X64Host {
    fn runtime(&mut self, region: &dyn JitMemory) -> Option<HostRuntime> {
        if !cfg!(target_arch = "x86_64") {
            return None;
        }
        let mut bytes = vec![0u8; 1 << 16];
        let mut layout = X64Runtime::default();
        let length = unsafe {
            brighton_x64_runtime(
                bytes.as_mut_ptr(),
                bytes.len() as u32,
                TLB_ENTRIES,
                TABLE_SETS,
                &mut layout,
            )
        } as usize;
        if length == 0 || length > bytes.len() {
            return None;
        }
        region.write_bytes(0, &bytes[..length]);
        self.executable_base = region
            .executable_base()
            .map(|pointer| pointer as usize)
            .unwrap_or(0);
        self.layout = layout;
        Some(HostRuntime {
            entry: layout.entry as usize,
            dispatch: layout.dispatch as usize,
            dispatch_link: layout.dispatch_link as usize,
            exit: layout.exit as usize,
            interpret: layout.interpret as usize,
            refill_thunks: vec![
                layout.refill_read as usize,
                layout.refill_write as usize,
                layout.refill_execute as usize,
            ],
            length,
        })
    }

    fn executable_base(&self) -> usize {
        self.executable_base
    }

    fn helpers(&self) -> brighton_cpu_dbt::dbt_engine::HostHelpers {
        let refill: unsafe extern "C" fn(*mut Tlb, u32, u32) -> u32 = crate::brighton_tlb_refill;
        let interpret: unsafe extern "C" fn(*mut u8, u32) -> u32 = fast_interpret_in_place;
        let fallback: unsafe extern "C" fn(*mut u8, u32) -> u32 = fallback_interpret;
        let snippet: unsafe extern "C" fn(*mut u8, u32) -> u32 = snippet_helper;
        brighton_cpu_dbt::dbt_engine::HostHelpers {
            interpret: interpret as *const () as usize as u64,
            fallback: fallback as *const () as usize as u64,
            snippet: snippet as *const () as usize as u64,
            refill: refill as *const () as usize as u64,
        }
    }

    fn enter(&mut self, state: HostExecutionState<'_>) {
        #[cfg(target_arch = "x86_64")]
        unsafe {
            self.run_inner(state);
        }
        #[cfg(not(target_arch = "x86_64"))]
        {
            let _ = state;
        }
    }
}

#[cfg(target_arch = "x86_64")]
impl X64Host {
    unsafe fn run_inner(&mut self, state: HostExecutionState<'_>) {
        let cpu = &*state.cpu;
        let registers = cpu.registers_address();
        if registers == 0 {
            return;
        }
        let region_base = match state.region.executable_base() {
            Some(base) if !base.is_null() => base,
            _ => return,
        };
        let context = state.context.bytes_mut().as_mut_ptr();
        let tlb = &mut *self.tlb;
        tlb.ttbr0 = state.tlb_state.ttbr0;
        tlb.ttbr1 = state.tlb_state.ttbr1;
        tlb.ttbcr = state.tlb_state.ttbcr;
        tlb.dacr = state.tlb_state.dacr;
        tlb.asid_mix = state.tlb_state.asid_mix;
        tlb.asid_tag = state.tlb_state.asid_tag;
        tlb.entries = state.tlb_state.entries;
        tlb.privileged = state.tlb_state.privileged;
        if let Some((ram, base, length)) = cpu.ram_host() {
            tlb.ram = ram as *mut u8;
            tlb.ram_base = base;
            tlb.ram_length = length;
        }
        tlb.code_pages = cpu.code_page_bitmap_address() as *const u64;
        tlb.all_tags = cpu.tlb_tags_address(0) as *mut u32;
        tlb.used_asids = cpu.used_asids_address() as *mut u64;
        for kind in 0..3 {
            tlb.tags[kind] = state.tlb_state.tags_address[kind] as *mut u32;
            tlb.pages[kind] = state.tlb_state.pages_address[kind] as *mut u32;
            tlb.hosts[kind] = state.tlb_state.hosts_address[kind] as *mut *mut u8;
        }
        tlb.faults = state.tlb_state.faults;
        tlb.vectors = state.tlb_state.vectors;
        tlb.invalidated = state.tlb_state.invalidated;

        let store_u64 = |context: *mut u8, offset: usize, value: u64| {
            ptr::write(context.add(offset) as *mut u64, value);
        };
        store_u64(context, Context::REGISTERS, registers);
        store_u64(context, Context::TLB, tlb as *mut Tlb as u64);
        let refill_helper: unsafe extern "C" fn(*mut Tlb, u32, u32) -> u32 =
            crate::brighton_tlb_refill;
        store_u64(
            context,
            Context::REFILL_HELPER,
            refill_helper as *const () as usize as u64,
        );
        store_u64(context, Context::ENGINE, state.engine as usize as u64);

        let entry_ptr = region_base.add(state.entry_offset);
        let code_ptr = region_base.add(state.code_offset);
        let entry: extern "C" fn(*mut u8, *const u8) = std::mem::transmute(entry_ptr);
        entry(context, code_ptr);

        state.tlb_state.refilled = tlb.refilled;
        state.tlb_state.declined = tlb.declined;
        state.tlb_state.faults = tlb.faults;
        state.tlb_state.vectors = tlb.vectors;
        if tlb.invalidated != 0 {
            state.tlb_state.invalidated = 1;
        }
    }
}

pub(crate) unsafe fn engine_from_context(context: *mut u8) -> *mut DBTEngine {
    if context.is_null() {
        return ptr::null_mut();
    }
    ptr::read_unaligned(context.add(Context::ENGINE) as *const *mut DBTEngine)
}

unsafe extern "C" fn fallback_interpret(context: *mut u8, expected_next: u32) -> u32 {
    let engine = engine_from_context(context);
    if engine.is_null() {
        return 1;
    }
    (&mut *engine).interpret_in_place(expected_next)
}

unsafe extern "C" fn snippet_helper(context: *mut u8, index: u32) -> u32 {
    let engine = engine_from_context(context);
    if engine.is_null() {
        return 0;
    }
    (&mut *engine).run_snippet(index as usize)
}

pub(crate) unsafe extern "C" fn fast_interpret_in_place(
    context: *mut u8,
    expected_next: u32,
) -> u32 {
    let result = crate::interpreter::brighton_interpret_try(context, expected_next);
    if result != 2 {
        return result;
    }
    if let Some(result) = fast_device_memory(context, expected_next) {
        return result;
    }
    let engine = engine_from_context(context);
    if engine.is_null() {
        return 1;
    }
    (&mut *engine).interpret_in_place(expected_next)
}

#[inline]
unsafe fn ctx_u32(context: *mut u8, offset: usize) -> u32 {
    ptr::read(context.add(offset) as *const u32)
}

#[inline]
unsafe fn set_ctx_u32(context: *mut u8, offset: usize, value: u32) {
    ptr::write(context.add(offset) as *mut u32, value);
}

#[inline]
unsafe fn ctx_u64(context: *mut u8, offset: usize) -> u64 {
    ptr::read(context.add(offset) as *const u64)
}

#[inline]
unsafe fn set_ctx_u64(context: *mut u8, offset: usize, value: u64) {
    ptr::write(context.add(offset) as *mut u64, value);
}

/// Fetch guest memory through the extended TLB for the interpreter fast path.
unsafe fn lookup_host(
    tlb: &mut Tlb,
    address: u32,
    access: usize,
    mmu: bool,
    width: u32,
) -> Option<*mut u8> {
    if width == 0 || (address & 4095) + width > 4096 {
        return None;
    }
    if !mmu {
        if tlb.ram.is_null()
            || tlb.ram_length < width
            || address.wrapping_sub(tlb.ram_base) > tlb.ram_length - width
        {
            return None;
        }
        return Some(tlb.ram.add(address.wrapping_sub(tlb.ram_base) as usize));
    }
    if tlb.entries == 0
        || tlb.entries & (tlb.entries - 1) != 0
        || tlb.tags[access].is_null()
        || tlb.hosts[access].is_null()
    {
        return None;
    }
    let slot = (((address >> 12) ^ tlb.asid_mix) & (tlb.entries - 1)) as usize;
    let tag = (address & 0xFFFF_F000) | tlb.asid_tag;
    if *tlb.tags[access].add(slot) != tag
        && crate::brighton_tlb_refill(tlb as *mut Tlb, address, access as u32) == 0
    {
        return None;
    }
    let page = *tlb.hosts[access].add(slot);
    if page.is_null() {
        None
    } else {
        Some(page.add((address & 4095) as usize))
    }
}

/// Physical address of a valid device page entry, or None when the access
/// should stay on the full CPU step path (RAM, faults, page crossing).
unsafe fn device_physical(
    tlb: &mut Tlb,
    address: u32,
    access: usize,
    mmu: bool,
    width: u32,
) -> Option<u32> {
    if width == 0 || (address & 4095) + width > 4096 {
        return None;
    }
    if !mmu {
        let in_ram = !tlb.ram.is_null()
            && tlb.ram_length >= 0x1000
            && address.wrapping_sub(tlb.ram_base) < tlb.ram_length;
        if in_ram || address < 0x0010_0000 {
            return None;
        }
        return Some(address);
    }
    if tlb.entries == 0
        || tlb.entries & (tlb.entries - 1) != 0
        || tlb.tags[access].is_null()
        || tlb.pages[access].is_null()
        || tlb.hosts[access].is_null()
    {
        return None;
    }
    let slot = (((address >> 12) ^ tlb.asid_mix) & (tlb.entries - 1)) as usize;
    let tag = (address & 0xFFFF_F000) | tlb.asid_tag;
    if *tlb.tags[access].add(slot) != tag
        && crate::brighton_tlb_refill(tlb as *mut Tlb, address, access as u32) == 0
        && *tlb.tags[access].add(slot) != tag
    {
        return None;
    }
    if *tlb.tags[access].add(slot) != tag {
        return None;
    }
    if !(*tlb.hosts[access].add(slot)).is_null() {
        return None;
    }
    let page = *tlb.pages[access].add(slot);
    let in_ram = !tlb.ram.is_null()
        && tlb.ram_length >= 0x1000
        && page.wrapping_sub(tlb.ram_base) <= tlb.ram_length - 0x1000;
    if in_ram || page < 0x0010_0000 {
        return None;
    }
    Some(page | (address & 0xFFF))
}

unsafe fn finish_fast(
    context: *mut u8,
    registers: *mut u32,
    next: u32,
    leave: bool,
    expected_next: u32,
    system: u32,
) -> u32 {
    *registers.add(15) = next;
    set_ctx_u32(
        context,
        Context::RUST_INTERPRETED,
        ctx_u32(context, Context::RUST_INTERPRETED).wrapping_add(1),
    );
    let control = ctx_u32(context, Context::CPSR_CONTROL);
    if system & 2 != 0 && control & 0x80 == 0
        || system & 4 != 0 && control & 0x40 == 0
    {
        set_ctx_u64(context, Context::LIMIT, 0);
    }
    set_ctx_u32(context, Context::EXIT_IT_STATE, 0);
    set_ctx_u32(context, Context::EXIT_DEOPT, 0);
    u32::from(leave || next != expected_next)
}

/// Executes ARM/Thumb loads and stores whose page is a device/MMIO mapping
/// without round-tripping the whole CPU state through `cpu.step()`.
unsafe fn fast_device_memory(context: *mut u8, expected_next: u32) -> Option<u32> {
    let registers = ptr::read(context as *const *mut u32);
    let tlb_ptr = ptr::read(context.add(Context::TLB) as *const *mut Tlb);
    if registers.is_null() || tlb_ptr.is_null() || ctx_u32(context, Context::EXIT_IT_STATE) != 0 {
        return None;
    }
    let thumb = ctx_u32(context, Context::THUMB) != 0;
    let pc = *registers.add(15);
    let system = ctx_u32(context, Context::SYSTEM_FLAGS);
    let mmu = system & 1 != 0;
    let tlb = &mut *tlb_ptr;
    let instruction_size = if thumb { 2 } else { 4 };
    let instruction_host = lookup_host(tlb, pc, 2, mmu, instruction_size)?;
    let (instruction, condition, size) = if thumb {
        let first = u16::from_le(ptr::read_unaligned(instruction_host as *const u16));
        if first >> 11 >= 0x1d {
            let second_host = lookup_host(tlb, pc.wrapping_add(2), 2, mmu, 2)?;
            let second = u16::from_le(ptr::read_unaligned(second_host as *const u16));
            let (instruction, condition) = cpu::decode_thumb32(first, second, pc)?;
            (instruction, condition, 4)
        } else {
            let (instruction, condition) = cpu::decode_thumb(first, pc)?;
            (instruction, condition, 2)
        }
    } else {
        let word = u32::from_le(ptr::read_unaligned(instruction_host as *const u32));
        let (instruction, condition) = cpu::decode_arm(word, pc)?;
        (instruction, condition, 4)
    };
    let Instruction::Memory {
        load,
        width,
        signed,
        rn,
        rt,
        rt2,
        offset,
        add,
        pre,
        writeback,
    } = instruction
    else {
        return None;
    };
    let mut next = pc.wrapping_add(size);
    let flags = ctx_u32(context, Context::NZCV);
    if !cpu::condition(condition, flags) {
        return Some(finish_fast(
            context,
            registers,
            next,
            false,
            expected_next,
            system,
        ));
    }
    let operand_pc = pc.wrapping_add(if thumb { 4 } else { 8 });
    let base = if rn == 15 {
        operand_pc & !3
    } else {
        *registers.add(rn as usize)
    };
    let offset = match offset {
        Operand::Immediate(value, _) => value,
        Operand::Register(rm, kind, amount) => {
            cpu::shifted(*registers.add(rm as usize), kind, amount, false).0
        }
    };
    let changed = if add {
        base.wrapping_add(offset)
    } else {
        base.wrapping_sub(offset)
    };
    let address = if pre { changed } else { base };
    let access = usize::from(!load);
    let physical = device_physical(tlb, address, access, mmu, width)?;
    let engine = engine_from_context(context);
    if engine.is_null() {
        return None;
    }
    let mut leave = false;
    if load {
        let raw = (&mut *engine).read_device_word(physical, width)?;
        if width == 8 {
            let low = raw as u32;
            let high = (raw >> 32) as u32;
            *registers.add(rt2 as usize) = high;
            if rt == 15 {
                set_ctx_u32(context, Context::THUMB, low & 1);
                next = low & !1;
                leave = low & 1 != u32::from(thumb);
            } else {
                *registers.add(rt as usize) = low;
            }
        } else {
            let value = match width {
                1 if signed => (raw as u8 as i8 as i32) as u32,
                1 => raw as u8 as u32,
                2 if signed => (raw as u16 as i16 as i32) as u32,
                2 => raw as u16 as u32,
                4 => raw as u32,
                _ => return None,
            };
            if rt == 15 {
                set_ctx_u32(context, Context::THUMB, value & 1);
                next = value & !1;
                leave = value & 1 != u32::from(thumb);
            } else {
                *registers.add(rt as usize) = value;
            }
        }
    } else {
        let value = if width == 8 {
            u64::from(*registers.add(rt as usize))
                | (u64::from(*registers.add(rt2 as usize)) << 32)
        } else {
            u64::from(*registers.add(rt as usize))
        };
        if !(&mut *engine).write_device_word(physical, width, value) {
            return None;
        }
    }
    if writeback {
        *registers.add(rn as usize) = changed;
    }
    Some(finish_fast(
        context,
        registers,
        next,
        leave,
        expected_next,
        system,
    ))
}
