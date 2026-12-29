//! Desktop uplink ifnet allocation hook, ported from
//! `BrightonDesktopLink.swift`.
//!
//! 10B500's point-to-point packet callbacks also serve the desktop uplink.
//! The reserved control unit gets its own en0 at allocation, leaving the
//! regular utun interface namespace to guest VPN clients.

use crate::context::{Access, HookContext};

const ALLOCATOR: u32 = 0x800E_D2B8;
const EN_PREFIX: u32 = 0x802A_EFE0;
const DESKTOP_CONTROL_UNIT: u32 = 64;
const ENTRY: [u8; 12] = [
    0xF0, 0xB5, 0x03, 0xAF, 0x4D, 0xF8, 0x04, 0x8D, 0xC1, 0xB0, 0x88, 0x46,
];

pub struct BrightonDesktopLink;

impl BrightonDesktopLink {
    pub const ALLOCATOR: u32 = ALLOCATOR;
    pub const EN_PREFIX: u32 = EN_PREFIX;
    pub const DESKTOP_CONTROL_UNIT: u32 = DESKTOP_CONTROL_UNIT;
    pub const ENTRY: [u8; 12] = ENTRY;

    /// Check the link profile before the disk switches to the desktop daemon.
    /// `symbol` supplies `_ifnet_allocate_extended` from the kernel image (the
    /// Swift version reads it via `KernelEntries.symbols`).
    pub fn supports<F>(kernel: &[u8], symbol: F) -> bool
    where
        F: FnOnce(&str) -> Option<u32>,
    {
        if symbol("_ifnet_allocate_extended") != Some(ALLOCATOR) {
            return false;
        }
        let entry_ok = kernel
            .get(0x000E_C2B8..0x000E_C2B8 + ENTRY.len())
            .is_some_and(|bytes| bytes == ENTRY);
        let prefix_ok = kernel
            .get(0x002A_DFE0..0x002A_DFE0 + 3)
            .is_some_and(|bytes| bytes == [0x65, 0x6E, 0]);
        entry_ok && prefix_ok
    }

    pub fn install<F>(ctx: &mut HookContext, mut report: F)
    where
        F: FnMut(&str) + 'static,
    {
        ctx.install_native(ALLOCATOR, move |ctx| {
            if !ctx.cpsr.thumb_state()
                || ctx.cpsr.mode_bits() == crate::context::Cpsr::USER_MODE_BITS
            {
                return false;
            }
            ctx.memory_begin();
            let args = ctx.registers[0];
            // 10B500 uses the version 2 extended ifnet parameters on this path.
            if args > u32::MAX - 28 {
                return false;
            }
            if ctx.read32(args) != Some(2) || ctx.read32(args + 4) != Some(256) {
                return false;
            }
            let Some(name) = ctx.read32(args + 20) else {
                return false;
            };
            if ctx.read32(args + 24) != Some(DESKTOP_CONTROL_UNIT - 1) {
                return false;
            }
            if ctx.bytes(name, 5).as_deref() != Some(&[0x75, 0x74, 0x75, 0x6E, 0][..]) {
                return false;
            }
            if ctx
                .bytes_access(ALLOCATOR, ENTRY.len(), Access::Execute)
                .as_deref()
                != Some(&ENTRY[..])
                || ctx.bytes(EN_PREFIX, 3).as_deref() != Some(&[0x65, 0x6E, 0][..])
            {
                return false;
            }
            let Some(pair) = ctx.span(args + 20, 8, Access::Write) else {
                report("desktop network: the 10B500 ifnet allocator did not match");
                return false;
            };
            let mut bytes = [0u8; 8];
            bytes[..4].copy_from_slice(&EN_PREFIX.to_le_bytes());
            if !ctx.write_physical(pair, &bytes) {
                return false;
            }
            false
        });
    }
}
