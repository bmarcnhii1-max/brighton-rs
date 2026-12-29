//! Kernel snippet acceleration ported from `KernelAcceleration.swift`.
//!
//! Stretches of the 10B500 kernel that translated code runs natively (see
//! `DBTEngine.registerSnippet`). Each is compared with the code it's meant to
//! replace the first time it runs, and a mismatch leaves the kernel's own
//! code to the interpreter.

use crate::context::{Access, HookContext};

const READ_LOOPS: [u32; 2] = [0x8008_9608, 0xC006_8260];
const EXPECTED: [u32; 5] = [
    0xE59C_1004, 0xE59C_0000, 0xE59C_2004, 0xE151_0002, 0x1AFF_FFFA,
];

/// Destination for translated-code snippets (`DBTEngine.registerSnippet`).
pub trait SnippetRegistry {
    fn register_snippet(
        &mut self,
        at: u32,
        thumb: bool,
        exit: u32,
        snippet: Box<dyn FnMut(&mut HookContext) -> bool>,
    );
}

pub struct KernelAcceleration;

impl KernelAcceleration {
    pub const READ_LOOPS: [u32; 2] = READ_LOOPS;
    pub const EXPECTED: [u32; 5] = EXPECTED;

    pub fn install(snippets: &mut dyn SnippetRegistry) {
        // BRIGHTON_NO_SNIPPETS leaves the kernel's own code, for comparisons.
        if std::env::var_os("BRIGHTON_NO_SNIPPETS").is_some() {
            return;
        }
        // `mach_absolute_time`'s read of the timebase: high word, low word,
        // high word again until the two highs agree. Called tens of thousands
        // of times a second while the UI animates.
        for read_loop in READ_LOOPS {
            let mut verified: Option<bool> = None;
            let exit = read_loop.wrapping_add((EXPECTED.len() * 4) as u32);
            snippets.register_snippet(
                read_loop,
                false,
                exit,
                Box::new(move |ctx| {
                    if verified.is_none() {
                        let verified_now = match ctx.bytes_access(
                            read_loop,
                            EXPECTED.len() * 4,
                            Access::Execute,
                        ) {
                            Some(bytes) => {
                                let words = bytes
                                    .chunks_exact(4)
                                    .map(|chunk| {
                                        u32::from_le_bytes([
                                            chunk[0], chunk[1], chunk[2], chunk[3],
                                        ])
                                    })
                                    .collect::<Vec<_>>();
                                words == EXPECTED
                            }
                            None => return false,
                        };
                        verified = Some(verified_now);
                    }
                    if verified != Some(true) {
                        return false;
                    }
                    Self::read_timebase(ctx)
                }),
            );
        }
    }

    /// r12 points at the timer: r1 = high, r0 = low, r2 = high again, and
    /// the flags of `cmp r1, r2` once they agree. No time passes during a
    /// snippet, so they do on the first try.
    pub fn read_timebase(ctx: &mut HookContext) -> bool {
        let timer = ctx.registers[12];
        let Some(high) = ctx.read_data(timer.wrapping_add(4), 4) else {
            return false;
        };
        let Some(low) = ctx.read_data(timer, 4) else {
            return false;
        };
        let Some(again) = ctx.read_data(timer.wrapping_add(4), 4) else {
            return false;
        };
        if again != high {
            return false;
        }
        ctx.registers[1] = high;
        ctx.registers[0] = low;
        ctx.registers[2] = again;
        let raw = ctx.cpsr.raw();
        ctx.cpsr = crate::context::Cpsr::from_raw((raw & 0x0FFF_FFFF) | 0x6000_0000);
        true
    }
}
