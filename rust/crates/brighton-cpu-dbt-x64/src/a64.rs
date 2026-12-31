//! AArch64 host backend for `brighton-cpu-dbt`.
//!
//! Uses the engine's AArch64 runtime/translators and the Rust AArch64 block
//! compiler in `dbtr/compiler.rs`, mirroring the Swift engine on Apple
//! Silicon. On arm64 platforms the engine's own emitted runtime is entered
//! directly with the context pointer and block address.

use std::ptr;

use brighton_cpu_dbt::constants::Context;
use brighton_cpu_dbt::dbt_engine::{HostBackend, HostExecutionState, HostHelpers};
use brighton_cpu_dbt::rust_block_translator::{BlockCompilerBackend, CompileConfig, CompileOutput};
use crate::compiler::{
    self, CompileConfig as A64Config, CompileOutput as A64Output, Relocation as A64Relocation,
};
use crate::Tlb;

const _: () = assert!(
    std::mem::size_of::<A64Relocation>()
        == std::mem::size_of::<brighton_cpu_dbt::rust_block_translator::CompileRelocation>()
);
const _: () = assert!(
    std::mem::align_of::<A64Relocation>()
        == std::mem::align_of::<brighton_cpu_dbt::rust_block_translator::CompileRelocation>()
);

/// Adapts `brighton-cpu-dbt`'s slice-based compiler contract to the AArch64
/// block compiler in `dbtr/compiler.rs`.
#[derive(Default)]
pub struct A64Compiler;

impl BlockCompilerBackend for A64Compiler {
    fn compile_block(&mut self, config: &CompileConfig<'_>, output: &mut CompileOutput<'_>) -> bool {
        let input = A64Config {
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
        let mut a64_output = A64Output {
            words: output.words.as_mut_ptr(),
            word_capacity: output.word_capacity,
            relocations: output.relocations.as_mut_ptr() as *mut A64Relocation,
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
        let compiled = unsafe { compiler::brighton_compile_block(&input, &mut a64_output) };
        output.word_count = a64_output.word_count;
        output.relocation_count = a64_output.relocation_count;
        output.link_count = a64_output.link_count;
        output.successor_count = a64_output.successor_count;
        output.instructions = a64_output.instructions;
        compiled == 1
    }
}

/// Executes the engine's emitted AArch64 runtime and translated blocks.
pub struct A64Host {
    tlb: Box<Tlb>,
    executable_base: usize,
}

// SAFETY: the TLB state block is only used on the emulation thread that owns
// the engine; the host backend is moved with the session to its thread once.
unsafe impl Send for A64Host {}

impl Default for A64Host {
    fn default() -> Self {
        Self::new()
    }
}

impl A64Host {
    pub fn new() -> Self {
        Self {
            tlb: Box::new(Tlb::default()),
            executable_base: 0,
        }
    }
}

impl HostBackend for A64Host {
    fn executable_base(&self) -> usize {
        self.executable_base
    }

    fn set_executable_base(&mut self, base: usize) {
        self.executable_base = base;
    }

    fn helpers(&self) -> HostHelpers {
        let interpret: unsafe extern "C" fn(*mut u8, u32) -> u32 =
            crate::backend::fast_interpret_in_place;
        let refill: unsafe extern "C" fn(*mut Tlb, u32, u32) -> u32 =
            crate::brighton_tlb_refill;
        HostHelpers {
            interpret: interpret as *const () as usize as u64,
            fallback: interpret as *const () as usize as u64,
            snippet: 0,
            refill: refill as *const () as usize as u64,
        }
    }

    fn enter(&mut self, state: HostExecutionState<'_>) {
        #[cfg(target_arch = "aarch64")]
        unsafe {
            self.run_inner(state);
        }
        #[cfg(not(target_arch = "aarch64"))]
        {
            let _ = state;
        }
    }
}

#[cfg(target_arch = "aarch64")]
impl A64Host {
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
            ptr::write_unaligned(context.add(offset) as *mut u64, value);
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
