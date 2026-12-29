//! Lazy symbol resolver hooks for iOS 7/8 apps on 10B500, ported from
//! `BrightonIOSSymbols.swift`.
//!
//! Apps built for iOS 7 and 8 bind a few libSystem functions that 10B500
//! lacks, and dyld 212 halts the process on the first lazy call ("Symbol not
//! found: ___sincosf_stret"). libdyld's stub entry hands the image and the
//! offset of the call in its lazy binding stream to dyld's
//! `fastBindLazySymbol`. This hook reads the symbol name from that stream,
//! and for a name in the table below it jumps to a native function that
//! returns the address of the host's version instead of to dyld.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use crate::context::{Access, HookContext};
use crate::ios_call::BrightonIOSCall;

/// the `bx r2` that ends libdyld's `_dyld_fast_stub_entry`, r0 is the image's
/// cache slot (its `__dyld_private`), r1 the offset in the lazy binding stream
/// and r2 dyld's `fastBindLazySymbol`.
pub const STUB_ENTRY_ADDRESS: u32 = 0x391E_0A86;
pub const STUB_ENTRY_SIGNATURE: [u8; 6] = [0xBD, 0xE8, 0xF0, 0x40, 0x10, 0x47];
/// Unmapped iOS page below the iOS GL slots and call return; only the native
/// function table sees these.
pub const FUNCTION_BASE: u32 = 0x2100;
/// The native functions that stand in for `fastBindLazySymbol` and answer
/// with the address of a function above.
pub const RESOLVER_BASE: u32 = 0x2180;
const STREAM_LIMIT: usize = 160;
const HEADER_PAGES: usize = 4096;

struct SymbolFunction {
    name: &'static str,
    /// bytes the function writes through r0; a page the iOS has not written
    /// yet is mapped for it first.
    output: u32,
}

const FUNCTIONS: [SymbolFunction; 4] = [
    SymbolFunction {
        name: "___sincosf_stret",
        output: 8,
    },
    SymbolFunction {
        name: "___sincos_stret",
        output: 16,
    },
    SymbolFunction {
        name: "___exp10f",
        output: 0,
    },
    SymbolFunction {
        name: "_CVMetalTextureGetTexture",
        output: 0,
    },
];

struct SymbolsState {
    reported: bool,
    provided: u32,
    misses: u32,
    /// address space and data page of an image's cache slot to its mach header.
    headers: HashMap<u64, u32>,
}

type Report = Rc<RefCell<Box<dyn FnMut(&str)>>>;

#[derive(Clone)]
struct Symbols {
    state: Rc<RefCell<SymbolsState>>,
    report: Report,
    ios_call: BrightonIOSCall,
    memset: u32,
}

fn store(ctx: &mut HookContext, words: &[u32], address: u32) -> bool {
    for (index, &word) in words.iter().enumerate() {
        if !ctx.write_data(address.wrapping_add((index * 4) as u32), 4, word) {
            return false;
        }
    }
    true
}

fn eval_function(index: usize, ctx: &mut HookContext) -> bool {
    match index {
        0 => {
            let angle = f32::from_bits(ctx.registers[1]);
            store(
                ctx,
                &[angle.sin().to_bits(), angle.cos().to_bits()],
                ctx.registers[0],
            )
        }
        1 => {
            let bits = u64::from(ctx.registers[1]) | (u64::from(ctx.registers[2]) << 32);
            let angle = f64::from_bits(bits);
            let sine = angle.sin().to_bits();
            let cosine = angle.cos().to_bits();
            store(
                ctx,
                &[
                    sine as u32,
                    (sine >> 32) as u32,
                    cosine as u32,
                    (cosine >> 32) as u32,
                ],
                ctx.registers[0],
            )
        }
        2 => {
            let input = f32::from_bits(ctx.registers[0]);
            let value = 10.0_f64.powf(f64::from(input)) as f32;
            ctx.registers[0] = value.to_bits();
            true
        }
        // Metal does not exist on iOS 6; a caller that reaches this has no
        // texture to use.
        3 => {
            ctx.registers[0] = 0;
            true
        }
        _ => false,
    }
}

impl Symbols {
    fn say(&self, message: &str) {
        (self.report.borrow_mut())(message);
    }

    fn trace_miss(&self, cache: u32, offset: u32, why: &str) -> Option<usize> {
        let should_report = {
            let mut state = self.state.borrow_mut();
            if state.misses < 12 {
                state.misses += 1;
                true
            } else {
                false
            }
        };
        if should_report {
            self.say(&format!(
                "ios symbols: trace no stream, {why} (cache {cache:08x} offset {offset})"
            ));
        }
        None
    }

    /// The table entry the lazy binding stream names at `offset` of the image
    /// that owns `cache` (its `__dyld_private` slot, in its data), `None` when
    /// it names another symbol or cannot be read.
    fn missing(&self, ctx: &mut HookContext, cache: u32, offset: u32) -> Option<usize> {
        let Some(header) = self.header(ctx, cache) else {
            return self.trace_miss(cache, offset, "no image header");
        };
        let Some((start, length)) = self.lazy_stream(ctx, header, offset) else {
            return self.trace_miss(
                cache,
                offset,
                &format!("no lazy binding info in {header:08x}"),
            );
        };
        let Some(stream) = ctx.bytes(start, STREAM_LIMIT.min(length)) else {
            return self.trace_miss(cache, offset, &format!("stream unreadable at {start:08x}"));
        };
        // opcodes of one bind: dylib ordinal, symbol (flags then the name),
        // segment and offset, then the bind.
        let mut at = 0usize;
        while at < stream.len() {
            let opcode = stream[at] & 0xF0;
            at += 1;
            match opcode {
                0x40 => {
                    let Some(relative_end) = stream[at..].iter().position(|&byte| byte == 0)
                    else {
                        return None;
                    };
                    let end = at + relative_end;
                    let name = String::from_utf8_lossy(&stream[at..end]);
                    return FUNCTIONS.iter().position(|function| function.name == name);
                }
                0x20 | 0x60 | 0x70 | 0x80 => {
                    while at < stream.len() && stream[at] & 0x80 != 0 {
                        at += 1;
                    }
                    at += 1;
                }
                0x00 | 0x90 => return None,
                _ => {}
            }
        }
        None
    }

    /// The mach header below `address`, within sixteen megabytes: the owning
    /// image of a pointer into its data. A page that is not mapped cannot hold
    /// it; the header page was read by dyld.
    fn header(&self, ctx: &mut HookContext, address: u32) -> Option<u32> {
        let key = (u64::from(ctx.context_id & 0xFF) << 32)
            | u64::from(address & 0xFFFF_F000);
        let known = self.state.borrow().headers.get(&key).copied();
        if let Some(known) = known {
            if ctx.read32(known) == Some(0xFEED_FACE) {
                return Some(known);
            }
        }
        let mut page = address & 0xFFFF_F000;
        for _ in 0..HEADER_PAGES {
            if ctx.read32(page) == Some(0xFEED_FACE) {
                let count = ctx.read32(page.wrapping_add(16));
                let size = ctx.read32(page.wrapping_add(20));
                let filetype = ctx.read32(page.wrapping_add(12));
                if let (Some(count), Some(size), Some(filetype)) = (count, size, filetype) {
                    if count > 0
                        && count < 256
                        && size < 0x10000
                        && (filetype == 2 || filetype == 6)
                    {
                        self.state.borrow_mut().headers.insert(key, page);
                        return Some(page);
                    }
                }
            }
            if page < 0x1000 {
                return None;
            }
            page -= 0x1000;
        }
        None
    }

    /// Where the lazy binding stream of the image at `header` is, and how much
    /// of it lies from `offset` on.
    fn lazy_stream(
        &self,
        ctx: &mut HookContext,
        header: u32,
        offset: u32,
    ) -> Option<(u32, usize)> {
        let commands = ctx.read32(header.wrapping_add(16))?;
        if commands >= 256 {
            return None;
        }
        let mut at = header.wrapping_add(28);
        let mut text_address: Option<u32> = None;
        let mut link_edit: Option<(u32, u32)> = None;
        let mut lazy: Option<(u32, u32)> = None;
        for _ in 0..commands {
            let command = ctx.read32(at)?;
            let size = ctx.read32(at.wrapping_add(4))?;
            if size < 8 || size >= 0x10000 {
                return None;
            }
            if command == 1 {
                let name = ctx.bytes(at.wrapping_add(8), 16);
                let address = ctx.read32(at.wrapping_add(24));
                let file_offset = ctx.read32(at.wrapping_add(32));
                if let (Some(name), Some(address), Some(file_offset)) =
                    (name, address, file_offset)
                {
                    let end = name.iter().position(|&byte| byte == 0).unwrap_or(name.len());
                    let segment = String::from_utf8_lossy(&name[..end]);
                    if segment == "__TEXT" {
                        text_address = Some(address);
                    }
                    if segment == "__LINKEDIT" {
                        link_edit = Some((address, file_offset));
                    }
                }
            } else if command == 0x22 || command == 0x8000_0022 {
                let start = ctx.read32(at.wrapping_add(32));
                let length = ctx.read32(at.wrapping_add(36));
                if let (Some(start), Some(length)) = (start, length) {
                    lazy = Some((start, length));
                }
            }
            at = at.wrapping_add(size);
        }
        let (Some(text_address), Some((link_address, link_offset)), Some((lazy_offset, lazy_size))) =
            (text_address, link_edit, lazy)
        else {
            return None;
        };
        if offset >= lazy_size {
            return None;
        }
        // The slide is where the header sits against where it was linked; the
        // link edit data follows by file offset.
        let slide = header.wrapping_sub(text_address);
        let start = slide
            .wrapping_add(link_address)
            .wrapping_add(lazy_offset.wrapping_sub(link_offset))
            .wrapping_add(offset);
        Some((start, (lazy_size - offset) as usize))
    }

    fn note(&self, index: usize) {
        let should_report = {
            let mut state = self.state.borrow_mut();
            if state.provided < 16 {
                state.provided += 1;
                true
            } else {
                false
            }
        };
        if should_report {
            self.say(&format!(
                "ios symbols: {} is provided by the host",
                FUNCTIONS[index].name
            ));
        }
    }

    /// A result page that is mapped but not yet writable is made writable by
    /// the iOS own memset; the native function cannot take that fault. The
    /// call returns to the app either way, a missing result is reported once
    /// and leaves the caller with whatever was in its buffer.
    fn run(&self, index: usize, ctx: &mut HookContext, touched: bool) -> bool {
        ctx.memory_begin();
        if eval_function(index, ctx) {
            return true;
        }
        let function = &FUNCTIONS[index];
        if touched || function.output == 0 {
            let already_reported = {
                let mut state = self.state.borrow_mut();
                if state.reported {
                    true
                } else {
                    state.reported = true;
                    false
                }
            };
            if !already_reported {
                let page = ctx.registers[0] & 0xFFFF_F000;
                let physical = ctx.translate(page, Access::Write);
                let code_page = match physical {
                    Some(address) => {
                        if ctx.is_code_page(address) {
                            1
                        } else {
                            0
                        }
                    }
                    None => -1,
                };
                let translated = physical
                    .map(|address| format!("{address:08x}"))
                    .unwrap_or_else(|| "no".to_string());
                self.say(&format!(
                    "ios symbols: {} could not write its result at {:08x} (translated {}, code page {}, touched {})",
                    function.name,
                    ctx.registers[0],
                    translated,
                    code_page,
                    if touched { 1 } else { 0 }
                ));
            }
            return true;
        }
        let symbols = self.clone();
        let call = self.ios_call.clone();
        let memset = self.memset;
        let output_address = ctx.registers[0];
        call.call(
            ctx,
            memset,
            &[output_address, 0, function.output],
            Box::new(move |ctx, _| symbols.run(index, ctx, true)),
        )
    }
}

pub struct BrightonIOSSymbols;

impl BrightonIOSSymbols {
    pub const STUB_ENTRY_ADDRESS: u32 = STUB_ENTRY_ADDRESS;
    pub const STUB_ENTRY_SIGNATURE: [u8; 6] = STUB_ENTRY_SIGNATURE;
    pub const FUNCTION_BASE: u32 = FUNCTION_BASE;
    pub const RESOLVER_BASE: u32 = RESOLVER_BASE;
    pub const FUNCTIONS: [&'static str; 4] = [
        "___sincosf_stret",
        "___sincos_stret",
        "___exp10f",
        "_CVMetalTextureGetTexture",
    ];

    /// `ios_call` must be the one the other hooks use, it owns the iOS return
    /// address. `memset` is the address of the shared cache's libSystem
    /// `memset` export (provided by the GL routine table in Swift).
    pub fn install<F>(
        ctx: &mut HookContext,
        slide: u32,
        ios_call: BrightonIOSCall,
        memset: u32,
        report: F,
    ) where
        F: FnMut(&str) + 'static,
    {
        let report: Report = Rc::new(RefCell::new(Box::new(report)));
        let symbols = Symbols {
            state: Rc::new(RefCell::new(SymbolsState {
                reported: false,
                provided: 0,
                misses: 0,
                headers: HashMap::new(),
            })),
            report: report.clone(),
            ios_call,
            memset,
        };
        for (index, function) in FUNCTIONS.iter().enumerate() {
            let function_base = FUNCTION_BASE + (index as u32) * 4;
            let resolver_base = RESOLVER_BASE + (index as u32) * 4;
            let symbols_for_runner = symbols.clone();
            let function_name = function.name;
            let _ = function_name;
            ctx.install_native(function_base, move |ctx| {
                symbols_for_runner.run(index, ctx, false)
            });
            ctx.install_native(resolver_base, move |ctx| {
                ctx.registers[0] = function_base;
                true
            });
        }
        let address = STUB_ENTRY_ADDRESS.wrapping_add(slide);
        let symbols_for_stub = symbols.clone();
        let report_for_stub = report;
        let mut verified = false;
        // The table owns the hook, it has no other owner.
        ctx.install_native(address, move |ctx| {
            if !ctx.cpsr.thumb_state() {
                return false;
            }
            ctx.memory_begin();
            if !verified {
                let start = address.wrapping_sub((STUB_ENTRY_SIGNATURE.len() - 2) as u32);
                // A page that is not resident yet is checked on a later call.
                let Some(found) = ctx.bytes_access(
                    start,
                    STUB_ENTRY_SIGNATURE.len(),
                    Access::Execute,
                ) else {
                    return false;
                };
                if found != STUB_ENTRY_SIGNATURE {
                    ctx.remove_native(address);
                    (report_for_stub.borrow_mut())(&format!(
                        "ios symbol hook rejected at {address:08x}: code differs from 10B500"
                    ));
                    return false;
                }
                verified = true;
            }
            let cache = ctx.registers[0];
            let offset = ctx.registers[1];
            if let Some(index) = symbols_for_stub.missing(ctx, cache, offset) {
                symbols_for_stub.note(index);
                ctx.registers[2] = RESOLVER_BASE + (index as u32) * 4;
            }
            false
        });
    }
}
