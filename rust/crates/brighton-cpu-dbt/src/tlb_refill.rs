//! Pure-Rust ARMv7 short-descriptor table walk and TLB refill, ported from
//! the contract in `core/rust/include/brighton_rust.h`,
//! `core/rust/src/{lib,mmu}.rs` and `ARMv7MMU.swift`. This is the safe
//! model used by `DBTEngine`'s refill integration and its tests.

pub const READ: u32 = 0;
pub const WRITE: u32 = 1;
pub const EXECUTE: u32 = 2;

fn field(value: u32, high: u32, low: u32) -> u32 {
    (value >> low) & ((1u32 << (high - low + 1)) - 1)
}

fn bit(value: u32, index: u32) -> bool {
    (value >> index) & 1 != 0
}

fn domain_checks_permissions(domain: u32, dacr: u32) -> Option<bool> {
    match (dacr >> (domain * 2)) & 0b11 {
        0b11 => Some(false),
        0b01 => Some(true),
        _ => None,
    }
}

fn permitted(ap: u32, access: u32, execute_never: bool, privileged: bool) -> bool {
    if ap == 0b000 || ap == 0b100 {
        return false;
    }
    if !privileged && (ap == 0b001 || ap == 0b101) {
        return false;
    }
    if access == EXECUTE && execute_never {
        return false;
    }
    let read_only = if privileged {
        ap == 0b101 || ap == 0b110 || ap == 0b111
    } else {
        ap != 0b011
    };
    !(access == WRITE && read_only)
}

#[derive(Clone, Debug, Default)]
pub struct TlbState {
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
    pub ram: Vec<u8>,
    /// one bit per ram page, set for pages that hold translated code
    pub code_pages: Vec<u64>,
    pub tags: [Vec<u32>; 3],
    pub pages: [Vec<u32>; 3],
    pub hosts: [Vec<Option<u32>>; 3],
    /// host tokens of the per-kind banks selected for the current privilege
    pub tags_address: [u64; 3],
    pub pages_address: [u64; 3],
    pub hosts_address: [u64; 3],
    pub refilled: u64,
    pub declined: u64,
    pub invalidated: u32,
    pub vectors: u32,
    pub faults: [u32; 4],
}

impl TlbState {
    pub fn new(
        entries: u32,
        ram_base: u32,
        ram_length: u32,
        ram: Vec<u8>,
        code_pages: Vec<u64>,
    ) -> Self {
        Self {
            ttbr0: 0,
            ttbr1: 0,
            ttbcr: 0,
            dacr: 0,
            asid_mix: 0,
            asid_tag: 0,
            entries,
            privileged: 1,
            ram_base,
            ram_length,
            ram,
            code_pages,
            tags: [
                vec![0; entries as usize],
                vec![0; entries as usize],
                vec![0; entries as usize],
            ],
            pages: [
                vec![0; entries as usize],
                vec![0; entries as usize],
                vec![0; entries as usize],
            ],
            hosts: [
                vec![None; entries as usize],
                vec![None; entries as usize],
                vec![None; entries as usize],
            ],
            tags_address: [0; 3],
            pages_address: [0; 3],
            hosts_address: [0; 3],
            refilled: 0,
            declined: 0,
            invalidated: 0,
            vectors: 0,
            faults: [0; 4],
        }
    }

    fn word(&self, physical: u32) -> Option<u32> {
        let offset = physical.wrapping_sub(self.ram_base) as usize;
        if self.ram.is_empty() || self.ram_length < 4 || offset > self.ram.len().saturating_sub(4) {
            return None;
        }
        if offset as u64 + 4 > self.ram_length as u64 {
            return None;
        }
        Some(u32::from_le_bytes([
            self.ram[offset],
            self.ram[offset + 1],
            self.ram[offset + 2],
            self.ram[offset + 3],
        ]))
    }

    pub fn is_code_page(&self, physical: u32) -> bool {
        if physical.wrapping_sub(self.ram_base) >= self.ram_length {
            return false;
        }
        let page = ((physical.wrapping_sub(self.ram_base)) >> 12) as usize;
        let word = page >> 6;
        word < self.code_pages.len() && self.code_pages[word] & (1u64 << (page & 63)) != 0
    }

    /// the walk itself, taking just the registers it reads
    pub fn translate(&self, address: u32, access: u32) -> Option<u32> {
        let n = field(self.ttbcr, 2, 0);
        let use_ttbr1 = n > 0 && (address >> (32 - n)) != 0;
        let ttbr = if use_ttbr1 { self.ttbr1 } else { self.ttbr0 };
        let effective = if use_ttbr1 { 0 } else { n };
        let index_bits = 12 - effective;
        let base = ttbr & !((1u32 << (14 - effective)) - 1);
        let first_address =
            base.wrapping_add(((address >> 20) & ((1u32 << index_bits) - 1)) << 2);
        let first = self.word(first_address)?;
        let privileged = self.privileged != 0;
        match first & 0b11 {
            0b01 => {
                let second_address =
                    (first & 0xFFFF_FC00).wrapping_add(field(address, 19, 12) << 2);
                let second = self.word(second_address)?;
                if second & 0b11 == 0 {
                    return None;
                }
                let large = second & 0b11 == 0b01;
                if domain_checks_permissions(field(first, 8, 5), self.dacr)? {
                    let ap = (field(second, 9, 9) << 2) | field(second, 5, 4);
                    let execute_never = if large { bit(second, 15) } else { bit(second, 0) };
                    if !permitted(ap, access, execute_never, privileged) {
                        return None;
                    }
                }
                Some(if large {
                    (second & 0xFFFF_0000) | (address & 0x0000_FFFF)
                } else {
                    (second & 0xFFFF_F000) | (address & 0x0000_0FFF)
                })
            }
            0b10 => {
                if domain_checks_permissions(field(first, 8, 5), self.dacr)? {
                    let ap = (field(first, 15, 15) << 2) | field(first, 11, 10);
                    if !permitted(ap, access, bit(first, 4), privileged) {
                        return None;
                    }
                }
                Some(if bit(first, 18) {
                    (first & 0xFF00_0000) | (address & 0x00FF_FFFF)
                } else {
                    (first & 0xFFF0_0000) | (address & 0x000F_FFFF)
                })
            }
            _ => None,
        }
    }

    /// walks the page tables for `address` and `access`, writes the entry
    /// and returns 1 when translated code can use it, 0 otherwise
    pub fn refill(&mut self, address: u32, access: u32) -> u32 {
        if access > EXECUTE || self.entries == 0 || self.entries & (self.entries - 1) != 0 {
            return 0;
        }
        let physical = match self.translate(address, access) {
            Some(physical) => physical,
            None => {
                self.declined += 1;
                return 0;
            }
        };
        let page = physical & 0xFFFF_F000;
        let in_ram = !self.ram.is_empty()
            && self.ram_length >= 0x1000
            && page.wrapping_sub(self.ram_base) <= self.ram_length - 0x1000;
        let is_code = in_ram && self.is_code_page(physical);
        let usable = in_ram && !(access == WRITE && is_code);
        let host = if in_ram && !(access == WRITE && is_code) {
            Some(page.wrapping_sub(self.ram_base))
        } else {
            None
        };
        let slot = (((address >> 12) ^ self.asid_mix) & (self.entries - 1)) as usize;
        let kind = access as usize;
        if slot >= self.tags[kind].len() {
            return 0;
        }
        self.tags[kind][slot] = (address & 0xFFFF_F000) | self.asid_tag;
        self.pages[kind][slot] = page;
        self.hosts[kind][slot] = host;
        if access == EXECUTE || usable {
            self.refilled += 1;
            1
        } else {
            self.declined += 1;
            0
        }
    }
}
