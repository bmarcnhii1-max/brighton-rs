//! Cydia 1.1.27 background lifecycle hook, ported from
//! `BrightonCydiaLifecycle.swift`.

use crate::context::HookContext;

const METHOD: u32 = 0x0004_F948;
const BRANCH: u32 = 0x0004_F96C;
const BACKGROUND: u32 = 0x0004_F994;

/// Cydia 1.1.27's non-PIE `applicationDidEnterBackground:` method and its
/// literal pool.
const SIGNATURE: [u32; 54] = [
    0xE92D40B0, 0xE1A04000, 0xE59F00A8, 0xED9F0B27, 0xE28D7008, 0xE79F0000,
    0xED902B00, 0xEEB42BC0, 0xEEF1FA10, 0x5A000008, 0xE59F008C, 0xE79F1000,
    0xE1A00004, 0xEB0053FF, 0xE31000FF, 0x0A000002, 0xE59F0078, 0xE79F1000,
    0xEA000015, 0xE59F0070, 0xE59F2070, 0xE79F1000, 0xE79F0002, 0xEB0053F5,
    0xE59F1064, 0xE08F1001, 0xE5915070, 0xE1550000, 0x0A000009, 0xE59F1054,
    0xE3500000, 0xE08F1001, 0xE5810070, 0x0A000000, 0xEB00510B, 0xE3550000,
    0x0A000001, 0xE1A00005, 0xEB005104, 0xE59F0030, 0xE79F1000, 0xE1A00004,
    0xEB0053E2, 0xE8BD80B0, 0x00000000, 0x408F4000, 0x000246D0, 0x0002C670,
    0x0002C284, 0x0002B83C, 0x0002C794, 0x0003079C, 0x00030784, 0x0002C220,
];

pub struct BrightonCydiaLifecycle;

impl BrightonCydiaLifecycle {
    pub const METHOD: u32 = METHOD;
    pub const BRANCH: u32 = BRANCH;
    pub const BACKGROUND: u32 = BACKGROUND;
    pub const SIGNATURE: [u32; 54] = SIGNATURE;

    pub fn install<F>(ctx: &mut HookContext, mut report: F)
    where
        F: FnMut(&str) + 'static,
    {
        ctx.install_native(BRANCH, move |ctx| {
            if !(ctx.cpsr.raw() & 0x3F == 0x10 && ctx.cpsr.negative()) {
                return false;
            }
            ctx.memory_begin();
            for (index, &word) in SIGNATURE.iter().enumerate() {
                let address = METHOD.wrapping_add((index * 4) as u32);
                if ctx.read32(address) != Some(word) {
                    return false;
                }
            }
            // iOS 6 otherwise calls terminateWithSuccess; keep Cydia's date,
            // saveState and foreground path.
            ctx.registers.pc = BACKGROUND;
            report("Cydia: preserving state on background entry");
            false
        });
    }
}
