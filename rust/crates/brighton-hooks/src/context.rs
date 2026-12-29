//! Explicit guest context for the hooks port.
//!
//! The Swift hooks reached into `ARMv7CPU` for registers, CPSR, CP15 state,
//! guest memory and the native function table, and into `IOSPageCache` for
//! translated memory spans. In Rust that is a small set of traits and a
//! concrete [`HookContext`] holding registers, CPSR, translation state and the
//! per-address native function table.

use std::collections::{HashMap, HashSet};

use crate::page_cache::IOSPageCache;

pub const PAGE_SIZE_U32: u32 = 0x1000;
pub const PAGE_ADDRESS_MASK: u32 = 0xFFFF_F000;

/// Access kind for guest translations.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Access {
    Read,
    Write,
    Execute,
}

/// Guest memory and MMU view used by the hooks.
///
/// `translate` returns the physical address corresponding to `virtual_address`
/// (preserving the page offset) when the guest MMU permits `access`, or `None`
/// on an unmapped / permission fault. `read_physical` / `write_physical`
/// access guest RAM by physical address.
pub trait GuestMemory {
    fn translate(&mut self, virtual_address: u32, access: Access) -> Option<u32>;
    fn is_code_page(&self, physical_address: u32) -> bool;
    fn read_physical(&mut self, physical_address: u32, buffer: &mut [u8]) -> bool;
    fn write_physical(&mut self, physical_address: u32, bytes: &[u8]) -> bool;

    /// Translation in the user address space (the launch hook's path walk
    /// happens while the kernel's own address space is loaded).
    fn translate_user(&mut self, virtual_address: u32, access: Access) -> Option<u32> {
        self.translate(virtual_address, access)
    }

    /// CPU `readData`: little-endian value of `width` (1, 2 or 4) bytes.
    fn read_data(&mut self, address: u32, width: usize) -> Option<u32> {
        if !(1..=4).contains(&width) {
            return None;
        }
        let mut value = 0u32;
        for index in 0..width {
            let physical =
                self.translate(address.wrapping_add(index as u32), Access::Read)?;
            let mut byte = [0u8; 1];
            if !self.read_physical(physical, &mut byte) {
                return None;
            }
            value |= u32::from(byte[0]) << (index * 8);
        }
        Some(value)
    }

    /// CPU `writeData`: stores the low `width` bytes of `value`, little-endian.
    fn write_data(&mut self, address: u32, width: usize, value: u32) -> bool {
        if !(1..=4).contains(&width) {
            return false;
        }
        for index in 0..width {
            let physical = match self.translate(address.wrapping_add(index as u32), Access::Write) {
                Some(physical) => physical,
                None => return false,
            };
            let byte = [((value >> (index * 8)) & 0xFF) as u8];
            if !self.write_physical(physical, &byte) {
                return false;
            }
        }
        true
    }
}

/// ARMv7 register file: r0-r12, sp, lr, pc.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Registers {
    pub r: [u32; 13],
    pub sp: u32,
    pub lr: u32,
    pub pc: u32,
}

impl std::ops::Index<usize> for Registers {
    type Output = u32;
    fn index(&self, index: usize) -> &u32 {
        match index {
            0..=12 => &self.r[index],
            13 => &self.sp,
            14 => &self.lr,
            15 => &self.pc,
            _ => panic!("register index {index} out of range"),
        }
    }
}

impl std::ops::IndexMut<usize> for Registers {
    fn index_mut(&mut self, index: usize) -> &mut u32 {
        match index {
            0..=12 => &mut self.r[index],
            13 => &mut self.sp,
            14 => &mut self.lr,
            15 => &mut self.pc,
            _ => panic!("register index {index} out of range"),
        }
    }
}

/// Program status register bits used by the hooks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Cpsr(pub u32);

impl Cpsr {
    pub const THUMB_STATE: u32 = 1 << 5;
    pub const NEGATIVE: u32 = 1 << 31;
    pub const MODE_BITS_MASK: u32 = 0x1F;
    pub const USER_MODE_BITS: u32 = 0x10;
    pub const USER_MODE_FULL_MASK: u32 = 0x3F;
    pub const USER_MODE_FULL: u32 = 0x10;

    pub fn from_raw(raw: u32) -> Self {
        Self(raw)
    }

    pub fn raw(self) -> u32 {
        self.0
    }

    pub fn thumb_state(self) -> bool {
        self.0 & Self::THUMB_STATE != 0
    }

    pub fn set_thumb_state(&mut self, thumb: bool) {
        if thumb {
            self.0 |= Self::THUMB_STATE;
        } else {
            self.0 &= !Self::THUMB_STATE;
        }
    }

    pub fn negative(self) -> bool {
        self.0 & Self::NEGATIVE != 0
    }

    pub fn set_negative(&mut self, negative: bool) {
        if negative {
            self.0 |= Self::NEGATIVE;
        } else {
            self.0 &= !Self::NEGATIVE;
        }
    }

    pub fn mode_bits(self) -> u32 {
        self.0 & Self::MODE_BITS_MASK
    }

    /// True when the low six bits indicate user mode (bit 5 clear).
    pub fn is_user_mode_full(self) -> bool {
        self.0 & Self::USER_MODE_FULL_MASK == Self::USER_MODE_FULL
    }
}

/// Signature of a hook installed in the guest native function table.
/// Returning `true` finishes the native call; `false` hands control back to
/// translated guest code at the current PC.
pub type NativeFunction = Box<dyn FnMut(&mut HookContext) -> bool>;

/// Supervisor call filter used by `IOSAccommodations`.
pub type SupervisorCallFilter = Box<dyn FnMut(&mut HookContext) -> Option<u32>>;

/// Guest state passed to every native hook.
pub struct HookContext {
    pub registers: Registers,
    pub cpsr: Cpsr,
    /// CP15 context ID (`cp15.contextID`).
    pub context_id: u32,
    /// CP15 TTBR0 (`cp15.ttbr0`).
    pub ttbr0: u32,
    memory: Box<dyn GuestMemory>,
    cache: IOSPageCache,
    native_functions: HashMap<u32, NativeFunction>,
    invoking: Vec<u32>,
    removed_during_invoke: HashSet<u32>,
    supervisor_call_filter: Option<SupervisorCallFilter>,
}

impl HookContext {
    pub fn new(memory: Box<dyn GuestMemory>) -> Self {
        Self {
            registers: Registers::default(),
            cpsr: Cpsr::default(),
            context_id: 0,
            ttbr0: 0,
            memory,
            cache: IOSPageCache::new(),
            native_functions: HashMap::new(),
            invoking: Vec::new(),
            removed_during_invoke: HashSet::new(),
            supervisor_call_filter: None,
        }
    }

    pub fn with_memory<M: GuestMemory + 'static>(memory: M) -> Self {
        Self::new(Box::new(memory))
    }

    // ---- page cache / guest memory -------------------------------------------------

    /// Forgets every cached translation; call at the start of each native call.
    pub fn memory_begin(&mut self) {
        self.cache.begin();
    }

    pub fn read32(&mut self, address: u32) -> Option<u32> {
        self.cache.read32(&mut *self.memory, address)
    }

    pub fn write32(&mut self, value: u32, address: u32) -> bool {
        self.cache.write32(&mut *self.memory, value, address)
    }

    pub fn span(&mut self, address: u32, count: usize, access: Access) -> Option<u32> {
        self.cache.span(&mut *self.memory, address, count, access)
    }

    pub fn contiguous_span(
        &mut self,
        address: u32,
        count: usize,
        access: Access,
    ) -> Option<u32> {
        self.cache
            .contiguous_span(&mut *self.memory, address, count, access)
    }

    pub fn copy(&mut self, address: u32, count: usize, destination: &mut [u8]) -> bool {
        self.cache
            .copy(&mut *self.memory, address, count, destination)
    }

    pub fn for_each_run(
        &mut self,
        address: u32,
        count: usize,
        body: &mut dyn FnMut(&mut [u8]),
    ) -> bool {
        self.cache
            .for_each_run(&mut *self.memory, address, count, body)
    }

    pub fn bytes(&mut self, address: u32, count: usize) -> Option<Vec<u8>> {
        self.bytes_access(address, count, Access::Read)
    }

    pub fn bytes_access(
        &mut self,
        address: u32,
        count: usize,
        access: Access,
    ) -> Option<Vec<u8>> {
        self.cache
            .bytes(&mut *self.memory, address, count, access)
    }

    pub fn read_physical(&mut self, address: u32, buffer: &mut [u8]) -> bool {
        self.memory.read_physical(address, buffer)
    }

    pub fn write_physical(&mut self, address: u32, bytes: &[u8]) -> bool {
        self.memory.write_physical(address, bytes)
    }

    pub fn translate(&mut self, address: u32, access: Access) -> Option<u32> {
        self.memory.translate(address, access)
    }

    pub fn translate_user(&mut self, address: u32, access: Access) -> Option<u32> {
        self.memory.translate_user(address, access)
    }

    pub fn is_code_page(&self, physical_address: u32) -> bool {
        self.memory.is_code_page(physical_address)
    }

    pub fn read_data(&mut self, address: u32, width: usize) -> Option<u32> {
        self.memory.read_data(address, width)
    }

    pub fn write_data(&mut self, address: u32, width: usize, value: u32) -> bool {
        self.memory.write_data(address, width, value)
    }

    pub fn words_left_on_page(address: u32) -> usize {
        IOSPageCache::words_left_on_page(address)
    }

    // ---- native function table -----------------------------------------------------

    pub fn install_native<F>(&mut self, address: u32, function: F)
    where
        F: FnMut(&mut HookContext) -> bool + 'static,
    {
        self.removed_during_invoke.remove(&address);
        self.native_functions.insert(address, Box::new(function));
    }

    /// Removes a native function, including one that removes itself while it
    /// is running (the Swift hooks do this on a code-signature mismatch).
    pub fn remove_native(&mut self, address: u32) {
        if self.invoking.iter().any(|&active| active == address) {
            self.removed_during_invoke.insert(address);
        } else {
            self.native_functions.remove(&address);
        }
    }

    pub fn has_native(&self, address: u32) -> bool {
        self.native_functions.contains_key(&address)
    }

    /// Runs the native function at `address` if one is installed.
    pub fn invoke_native(&mut self, address: u32) -> Option<bool> {
        let mut function = self.native_functions.remove(&address)?;
        self.invoking.push(address);
        let result = function(self);
        self.invoking.pop();
        let removed = self.removed_during_invoke.contains(&address);
        if !removed && !self.native_functions.contains_key(&address) {
            self.native_functions.insert(address, function);
        }
        if !self.invoking.iter().any(|&active| active == address) {
            self.removed_during_invoke.remove(&address);
        }
        Some(result)
    }

    // ---- supervisor call filter ----------------------------------------------------

    pub fn install_supervisor_call_filter<F>(&mut self, filter: F)
    where
        F: FnMut(&mut HookContext) -> Option<u32> + 'static,
    {
        self.supervisor_call_filter = Some(Box::new(filter));
    }

    /// Runs the installed user supervisor call filter, if any.
    pub fn run_supervisor_call_filter(&mut self) -> Option<u32> {
        let mut filter = self.supervisor_call_filter.take()?;
        let result = filter(self);
        if self.supervisor_call_filter.is_none() {
            self.supervisor_call_filter = Some(filter);
        }
        result
    }
}
