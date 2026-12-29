//! Executable x86-64 host backend for `brighton-cpu-dbt`.
//!
//! The original Swift engine links `core/rust` as a static library and calls
//! its C ABI (`brighton_x64_runtime`, `brighton_x64_compile_block`,
//! `brighton_tlb_refill`, `brighton_interpret_in_place`). This crate compiles
//! the same pure-Rust sources (`core/rust/src/{mmu,cpu,compiler,interpreter,x64}.rs`)
//! directly into the workspace and wires them to the `brighton-cpu-dbt` trait
//! boundaries. No C compiler or FFI shim is required.

#![allow(dead_code, unused_imports, non_snake_case)]

use core::ptr;

#[path = "../../../../core/rust/src/mmu.rs"]
mod mmu;
#[path = "../../../../core/rust/src/cpu.rs"]
mod cpu;

#[path = "../../../../core/rust/src/compiler.rs"]
pub mod compiler;
#[path = "../../../../core/rust/src/interpreter.rs"]
pub mod interpreter;
#[path = "../../../../core/rust/src/x64.rs"]
pub mod x64;

pub mod backend;

pub use backend::{ExecutableJit, X64Compiler, X64Host};

/// Mirror of `struct brighton_tlb` in `core/rust/include/brighton_rust.h` and
/// `core/rust/src/lib.rs`.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct Tlb {
    pub ttbr0: u32,
    pub ttbr1: u32,
    pub ttbcr: u32,
    pub dacr: u32,
    pub asid_mix: u32,
    pub asid_tag: u32,
    pub entries: u32,
    pub privileged: u32,
    pub ram_base: u32,
    pub ram_length: u32,
    pub ram: *mut u8,
    pub code_pages: *const u64,
    pub tags: [*mut u32; 3],
    pub pages: [*mut u32; 3],
    pub hosts: [*mut *mut u8; 3],
    pub refilled: u64,
    pub declined: u64,
    pub all_tags: *mut u32,
    pub used_asids: *mut u64,
    pub faults: [u32; 4],
    pub invalidated: u32,
    pub vectors: u32,
}

impl Default for Tlb {
    fn default() -> Self {
        Self {
            ttbr0: 0,
            ttbr1: 0,
            ttbcr: 0,
            dacr: 0,
            asid_mix: 0,
            asid_tag: 0,
            entries: 0,
            privileged: 0,
            ram_base: 0,
            ram_length: 0,
            ram: ptr::null_mut(),
            code_pages: ptr::null(),
            tags: [ptr::null_mut(); 3],
            pages: [ptr::null_mut(); 3],
            hosts: [ptr::null_mut(); 3],
            refilled: 0,
            declined: 0,
            all_tags: ptr::null_mut(),
            used_asids: ptr::null_mut(),
            faults: [0; 4],
            invalidated: 0,
            vectors: 0,
        }
    }
}

/// Whether physical `physical` lies in a page holding translated code.
pub(crate) fn is_code_page(tlb: &Tlb, physical: u32) -> bool {
    if tlb.code_pages.is_null() || physical.wrapping_sub(tlb.ram_base) >= tlb.ram_length {
        return false;
    }
    let page = (physical.wrapping_sub(tlb.ram_base) >> 12) as usize;
    unsafe { *tlb.code_pages.add(page >> 6) & (1u64 << (page & 63)) != 0 }
}

/// Walks the guest page tables and fills one extended TLB entry, the same
/// contract as `core/rust/src/lib.rs::brighton_tlb_refill`.
///
/// # Safety
/// `tlb` must point to a live block whose arrays hold `entries` words each.
#[no_mangle]
pub unsafe extern "C" fn brighton_tlb_refill(tlb: *mut Tlb, address: u32, access: u32) -> u32 {
    let tlb = &mut *tlb;
    if access > mmu::EXECUTE || tlb.entries == 0 || tlb.entries & (tlb.entries - 1) != 0 {
        return 0;
    }
    let physical = match mmu::translate(tlb, address, access) {
        Some(physical) => physical,
        None => {
            tlb.declined += 1;
            return 0;
        }
    };
    let page = physical & 0xFFFF_F000;
    let in_ram = !tlb.ram.is_null()
        && tlb.ram_length >= 0x1000
        && page.wrapping_sub(tlb.ram_base) <= tlb.ram_length - 0x1000;
    let host: *mut u8 = if in_ram && !(access == mmu::WRITE && is_code_page(tlb, physical)) {
        tlb.ram.add(page.wrapping_sub(tlb.ram_base) as usize)
    } else {
        ptr::null_mut()
    };
    let slot = (((address >> 12) ^ tlb.asid_mix) & (tlb.entries - 1)) as usize;
    let kind = access as usize;
    *tlb.tags[kind].add(slot) = (address & 0xFFFF_F000) | tlb.asid_tag;
    *tlb.pages[kind].add(slot) = page;
    *tlb.hosts[kind].add(slot) = host;
    if access == mmu::EXECUTE || !host.is_null() {
        tlb.refilled += 1;
        1
    } else {
        tlb.declined += 1;
        0
    }
}

/// Layout contract check mirroring `brighton_tlb_layout`.
pub fn tlb_layout() -> [u32; 9] {
    [
        core::mem::size_of::<Tlb>() as u32,
        0,
        core::mem::offset_of!(Tlb, entries) as u32,
        core::mem::offset_of!(Tlb, ram) as u32,
        core::mem::offset_of!(Tlb, code_pages) as u32,
        core::mem::offset_of!(Tlb, tags) as u32,
        core::mem::offset_of!(Tlb, pages) as u32,
        core::mem::offset_of!(Tlb, hosts) as u32,
        core::mem::offset_of!(Tlb, refilled) as u32,
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tlb_layout_matches_the_c_header() {
        assert_eq!(tlb_layout(), [184, 0, 24, 40, 48, 56, 80, 104, 128]);
    }
}
