//! iOS virtual memory as a native hook reads and writes it, ported from
//! `IOSPageCache.swift`.
//!
//! Each page touched by a native call is translated once (through the guest
//! MMU with the current address space and privilege) and then accessed through
//! the backing guest RAM. A cache is valid for one native call only: the iOS
//! can remap memory between calls, so callers invoke [`IOSPageCache::begin`]
//! at the start of each native call.

use crate::context::{Access, GuestMemory};

/// Number of cached page translations per access kind.
pub const PAGE_CACHE_ENTRIES: usize = 64;
/// Guest page size / mask.
pub const PAGE_SIZE: u32 = 0x1000;
pub const PAGE_MASK: u32 = 0xFFFF_F000;

type Entry = Option<(u32, u32)>;

/// Translation cache ported from `IOSPageCache`.
#[derive(Debug, Clone)]
pub struct IOSPageCache {
    read_cache: [Entry; PAGE_CACHE_ENTRIES],
    write_cache: [Entry; PAGE_CACHE_ENTRIES],
}

impl Default for IOSPageCache {
    fn default() -> Self {
        Self::new()
    }
}

impl IOSPageCache {
    pub fn new() -> Self {
        Self {
            read_cache: [None; PAGE_CACHE_ENTRIES],
            write_cache: [None; PAGE_CACHE_ENTRIES],
        }
    }

    /// Forgets every translation; call at the start of each native call.
    pub fn begin(&mut self) {
        self.read_cache = [None; PAGE_CACHE_ENTRIES];
        self.write_cache = [None; PAGE_CACHE_ENTRIES];
    }

    fn page_in(
        cache: &mut [Entry; PAGE_CACHE_ENTRIES],
        memory: &mut dyn GuestMemory,
        address: u32,
        access: Access,
    ) -> Option<u32> {
        let base = address & PAGE_MASK;
        let slot = ((address >> 12) as usize) & (PAGE_CACHE_ENTRIES - 1);
        if let Some((tag, physical)) = cache[slot] {
            if tag == base {
                return Some(physical);
            }
        }
        let physical = memory.translate(base, access)?;
        // Never a page translated code came from: stores to those have to go
        // through the CPU, which throws the translations away.
        if access == Access::Write && memory.is_code_page(physical) {
            return None;
        }
        cache[slot] = Some((base, physical));
        Some(physical)
    }

    /// The aligned word at `address`, or `None` if the iOS couldn't read it.
    pub fn read32(&mut self, memory: &mut dyn GuestMemory, address: u32) -> Option<u32> {
        if address & 3 != 0 {
            return None;
        }
        let physical = Self::page_in(&mut self.read_cache, memory, address, Access::Read)?;
        let offset = (address & 0xFFF) as usize;
        let mut bytes = [0u8; 4];
        if !memory.read_physical(physical.wrapping_add(offset as u32), &mut bytes) {
            return None;
        }
        Some(u32::from_le_bytes(bytes))
    }

    /// Stores the aligned word at `address`; false if the iOS couldn't.
    pub fn write32(&mut self, memory: &mut dyn GuestMemory, value: u32, address: u32) -> bool {
        if address & 3 != 0 {
            return false;
        }
        let Some(physical) = Self::page_in(&mut self.write_cache, memory, address, Access::Write)
        else {
            return false;
        };
        let offset = (address & 0xFFF) as usize;
        memory.write_physical(
            physical.wrapping_add(offset as u32),
            &value.to_le_bytes(),
        )
    }

    /// Where the `count` bytes at `address` are in guest RAM, when they all lie
    /// on one page the iOS could access that way. Returns the physical address.
    pub fn span(
        &mut self,
        memory: &mut dyn GuestMemory,
        address: u32,
        count: usize,
        access: Access,
    ) -> Option<u32> {
        let offset = (address & 0xFFF) as usize;
        if count > 0x1000 - offset {
            return None;
        }
        let cache = if access == Access::Write {
            &mut self.write_cache
        } else {
            &mut self.read_cache
        };
        let physical = Self::page_in(cache, memory, address, access)?;
        physical.checked_add(offset as u32)
    }

    /// Every page must translate to adjacent guest RAM before a vector kernel
    /// can span it.
    pub fn contiguous_span(
        &mut self,
        memory: &mut dyn GuestMemory,
        address: u32,
        count: usize,
        access: Access,
    ) -> Option<u32> {
        if count == 0
            || count > 8 << 20
            || u64::from(address) + count as u64 > 0x1_0000_0000
        {
            return None;
        }
        let first_count = count.min(0x1000 - (address & 0xFFF) as usize);
        let first = self.span(memory, address, first_count, access)?;
        let mut checked = first_count;
        while checked < count {
            let cursor = address.wrapping_add(checked as u32);
            let length = (count - checked).min(0x1000);
            let next = self.span(memory, cursor, length, access)?;
            if next != first.wrapping_add(checked as u32) {
                return None;
            }
            checked += length;
        }
        Some(first)
    }

    /// Words from `address` (aligned) to the end of its page.
    pub fn words_left_on_page(address: u32) -> usize {
        ((0x1000 - (address & 0xFFF)) >> 2) as usize
    }

    /// Copies `count` bytes at `address` into `destination`; false if a page is
    /// not mapped.
    pub fn copy(
        &mut self,
        memory: &mut dyn GuestMemory,
        address: u32,
        count: usize,
        destination: &mut [u8],
    ) -> bool {
        if destination.len() < count {
            return false;
        }
        let mut copied = 0usize;
        let mut cursor = address;
        while copied < count {
            let Some(page) = memory.translate(cursor & PAGE_MASK, Access::Read) else {
                return false;
            };
            let offset = (cursor & 0xFFF) as usize;
            let run = (count - copied).min(0x1000 - offset);
            if !memory.read_physical(
                page.wrapping_add(offset as u32),
                &mut destination[copied..copied + run],
            ) {
                return false;
            }
            copied += run;
            cursor = cursor.wrapping_add(run as u32);
        }
        true
    }

    /// Hands the `count` bytes at `address` to `body` one page run at a time,
    /// in place, false if a page is not mapped. `body` has already seen the
    /// runs before the unmapped page by then.
    pub fn for_each_run(
        &mut self,
        memory: &mut dyn GuestMemory,
        address: u32,
        count: usize,
        body: &mut dyn FnMut(&mut [u8]),
    ) -> bool {
        let mut done = 0usize;
        let mut cursor = address;
        while done < count {
            let Some(page) = memory.translate(cursor & PAGE_MASK, Access::Read) else {
                return false;
            };
            let offset = (cursor & 0xFFF) as usize;
            let run = (count - done).min(0x1000 - offset);
            let mut buffer = vec![0u8; run];
            let physical = page.wrapping_add(offset as u32);
            if !memory.read_physical(physical, &mut buffer) {
                return false;
            }
            body(&mut buffer);
            if !memory.write_physical(physical, &buffer) {
                return false;
            }
            done += run;
            cursor = cursor.wrapping_add(run as u32);
        }
        true
    }

    /// `count` bytes at `address`, if the iOS could read them all.
    pub fn bytes(
        &mut self,
        memory: &mut dyn GuestMemory,
        address: u32,
        count: usize,
        access: Access,
    ) -> Option<Vec<u8>> {
        let mut result = Vec::with_capacity(count);
        let mut cursor = address;
        while result.len() < count {
            let page = memory.translate(cursor & PAGE_MASK, access)?;
            let offset = (cursor & 0xFFF) as usize;
            let run = (count - result.len()).min(0x1000 - offset);
            let mut buffer = vec![0u8; run];
            if !memory.read_physical(page.wrapping_add(offset as u32), &mut buffer) {
                return None;
            }
            result.extend_from_slice(&buffer);
            cursor = cursor.wrapping_add(run as u32);
        }
        Some(result)
    }
}
