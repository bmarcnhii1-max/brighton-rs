//! iOS 5 (9B206) MobileWiFi hooks, ported from `BrightonIOS5WiFi.swift`.
//!
//! 9B206 MobileWiFi keeps its CF objects and delegates hardware work to the
//! guest driver; these hooks route the private ioctl control protocol over
//! [`BrightonWiFiBridge`] and lazily load the guest driver's symbols.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use crate::context::{Access, HookContext};
use crate::ios_call::BrightonIOSCall;
use crate::wifi_bridge::BrightonWiFiBridge;

#[derive(Clone, Copy)]
pub struct Entry {
    pub address: u32,
    pub name: &'static str,
    pub signature: &'static [u8],
}

pub const ENTRIES: [Entry; 13] = [
    Entry {
        address: 0x37ABF298,
        name: "copy_devices",
        signature: &[0xF0, 0xB5, 0x03, 0xAF, 0x2D, 0xE9, 0x00, 0x05, 0x04, 0x46, 0x00, 0x21, 0xE0, 0x69, 0x00, 0xB3],
    },
    Entry {
        address: 0x37ABF1F4,
        name: "schedule",
        signature: &[0xF0, 0xB5, 0x03, 0xAF, 0x2D, 0xE9, 0x00, 0x05, 0x87, 0xB0, 0x14, 0x46, 0x0D, 0x46, 0x06, 0x46],
    },
    Entry {
        address: 0x37ABF1C8,
        name: "unschedule",
        signature: &[0x90, 0xB5, 0x04, 0x46, 0x01, 0xAF, 0x04, 0xF1, 0x10, 0x02, 0x07, 0xCA, 0xFD, 0xF7, 0x24, 0xF9],
    },
    Entry {
        address: 0x37ABEA04,
        name: "devices",
        signature: &[0xF0, 0xB5, 0x03, 0xAF, 0x4D, 0xF8, 0x04, 0x8D, 0x0C, 0x46, 0x05, 0x46, 0x20, 0x46, 0x04, 0xF0],
    },
    Entry {
        address: 0x37AC02AC,
        name: "scan",
        signature: &[0xF0, 0xB5, 0x03, 0xAF, 0x2D, 0xE9, 0x00, 0x0D, 0x84, 0xB0, 0x4F, 0xF2, 0xC4, 0x0C, 0x00, 0x29],
    },
    Entry {
        address: 0x37AC0224,
        name: "associate",
        signature: &[0xF0, 0xB5, 0x03, 0xAF, 0x2D, 0xE9, 0x00, 0x0D, 0x81, 0xB0, 0x04, 0x46, 0x08, 0x46, 0xC4, 0xE9],
    },
    Entry {
        address: 0x37AC021C,
        name: "cancel_scan",
        signature: &[0x40, 0x30, 0x08, 0x21, 0x02, 0xF0, 0x54, 0xBC, 0xF0, 0xB5, 0x03, 0xAF, 0x2D, 0xE9, 0x00, 0x0D],
    },
    Entry {
        address: 0x37AC0214,
        name: "cancel_association",
        signature: &[0x48, 0x30, 0x08, 0x21, 0x02, 0xF0, 0x58, 0xBC, 0x40, 0x30, 0x08, 0x21, 0x02, 0xF0, 0x54, 0xBC],
    },
    Entry {
        address: 0x37AC03C0,
        name: "current",
        signature: &[0xF0, 0xB5, 0x03, 0xAF, 0x4D, 0xF8, 0x04, 0x8D, 0x83, 0xB0, 0x00, 0x25, 0x04, 0x46, 0x02, 0x95],
    },
    Entry {
        address: 0x37AC0390,
        name: "power",
        signature: &[0xF0, 0xB5, 0x03, 0xAF, 0x81, 0xB0, 0x04, 0x46, 0x00, 0x20, 0x00, 0x90, 0x20, 0x69, 0xA5, 0x68],
    },
    Entry {
        address: 0x37ABF86C,
        name: "power",
        signature: &[0x80, 0xB5, 0x6F, 0x46, 0x81, 0xB0, 0x00, 0x21, 0x00, 0x91, 0xFF, 0xF7, 0x2D, 0xF9, 0x10, 0xB1],
    },
    Entry {
        address: 0x37ABF88C,
        name: "set_power",
        signature: &[0x90, 0xB5, 0x01, 0xAF, 0x0C, 0x46, 0xFF, 0xF7, 0x1F, 0xF9, 0x00, 0x28, 0x08, 0xBF, 0x90, 0xBD],
    },
    Entry {
        address: 0x37AC0350,
        name: "set_power",
        signature: &[0xF0, 0xB5, 0x03, 0xAF, 0x4D, 0xF8, 0x04, 0x8D, 0x05, 0x46, 0x0C, 0x46, 0x28, 0x69, 0xAE, 0x68],
    },
];

pub const IOCTL_ADDRESS: u32 = 0x3558_DBEC;
pub const IOCTL_SIGNATURE: [u8; 16] = [
    0x82, 0xB0, 0x80, 0xB5, 0x6F, 0x46, 0x81, 0xB0, 0xFB, 0x60, 0xBA, 0x60, 0x07, 0xF1, 0x08, 0x02,
];

#[derive(Clone)]
struct Function {
    address: u32,
    signature: Vec<u8>,
}

struct DriverState {
    functions: HashMap<u64, HashMap<String, Function>>,
    rejected: HashSet<u64>,
    observed: HashSet<String>,
}

type Report = Rc<RefCell<Box<dyn FnMut(&str)>>>;

fn say(report: &Report, message: &str) {
    (report.borrow_mut())(message);
}

fn owner(ctx: &HookContext) -> u64 {
    (u64::from(ctx.ttbr0) << 32) | u64::from(ctx.context_id)
}

fn reject(state: &Rc<RefCell<DriverState>>, report: &Report, owner: u64, reason: &str) {
    {
        let mut state = state.borrow_mut();
        if state.rejected.len() >= 256 {
            state.rejected.clear();
        }
        state.rejected.insert(owner);
    }
    say(report, &format!("ios wifi unavailable: {reason}"));
}

pub struct BrightonIOS5WiFi;

impl BrightonIOS5WiFi {
    pub const ENTRIES: [Entry; 13] = ENTRIES;
    pub const IOCTL_ADDRESS: u32 = IOCTL_ADDRESS;
    pub const IOCTL_SIGNATURE: [u8; 16] = IOCTL_SIGNATURE;

    pub fn install<F>(
        ctx: &mut HookContext,
        slide: u32,
        ios_call: BrightonIOSCall,
        bridge: BrightonWiFiBridge,
        report: F,
    ) where
        F: FnMut(&str) + 'static,
    {
        let report: Report = Rc::new(RefCell::new(Box::new(report)));
        say(
            &report,
            &format!("ios wifi 9B206: shared cache slide {slide:08x}"),
        );
        let state = Rc::new(RefCell::new(DriverState {
            functions: HashMap::new(),
            rejected: HashSet::new(),
            observed: HashSet::new(),
        }));
        for entry in ENTRIES {
            let address = entry.address.wrapping_add(slide);
            let name = entry.name;
            let signature = entry.signature.to_vec();
            let state = state.clone();
            let report = report.clone();
            let call = ios_call.clone();
            let bridge = bridge.clone();
            ctx.install_native(address, move |ctx| {
                ctx.memory_begin();
                let first = state.borrow_mut().observed.insert(name.to_string());
                if first {
                    let code = ctx.bytes_access(address, signature.len(), Access::Execute);
                    say(
                        &report,
                        &format!(
                            "ios wifi entered: {name}, thumb={}, code={code:?}",
                            ctx.cpsr.thumb_state()
                        ),
                    );
                }
                if !ctx.cpsr.thumb_state() {
                    return false;
                }
                let Some(found) = ctx.bytes_access(address, signature.len(), Access::Execute)
                else {
                    return false;
                };
                if found != signature {
                    ctx.remove_native(address);
                    say(
                        &report,
                        &format!("ios wifi hook rejected: {name} differs from 9B206"),
                    );
                    return false;
                }
                invoke(&state, &call, &bridge, &report, name, slide, ctx)
            });
        }
        let ioctl_address = IOCTL_ADDRESS.wrapping_add(slide);
        let bridge = bridge.clone();
        ctx.install_native(ioctl_address, move |ctx| {
            control(ctx, slide, &bridge, &report)
        });
    }
}

fn control(
    ctx: &mut HookContext,
    slide: u32,
    bridge: &BrightonWiFiBridge,
    report: &Report,
) -> bool {
    if ctx.registers[1] == 0xC028_6938 {
        return media(ctx, slide, bridge);
    }
    if ctx.registers[0] != u32::MAX || ctx.registers[1] != BrightonWiFiBridge::CONTROL {
        return false;
    }
    ctx.memory_begin();
    let address = IOCTL_ADDRESS.wrapping_add(slide);
    let pointer = ctx.registers[2];
    if !ctx.cpsr.thumb_state() {
        return false;
    }
    if ctx
        .bytes_access(address, IOCTL_SIGNATURE.len(), Access::Execute)
        .as_deref()
        != Some(&IOCTL_SIGNATURE[..])
    {
        return false;
    }
    if pointer == 0
        || u64::from(pointer) + BrightonWiFiBridge::SIZE as u64 > u64::from(u32::MAX)
    {
        return false;
    }
    let Some(bytes) = ctx.bytes(pointer, BrightonWiFiBridge::SIZE) else {
        return false;
    };
    let mut spans = Vec::new();
    let mut offset = 0usize;
    while offset < BrightonWiFiBridge::SIZE {
        let cursor = pointer.wrapping_add(offset as u32);
        let count = ((BrightonWiFiBridge::SIZE - offset) as u32)
            .min(4096 - (cursor & 4095)) as usize;
        let Some(span) = ctx.span(cursor, count, Access::Write) else {
            return false;
        };
        spans.push((span, count));
        offset += count;
    }
    match bridge.exchange(&bytes, owner(ctx)) {
        None => {
            say(
                report,
                "ios wifi rejected malformed or stale control request",
            );
            ctx.registers[0] = u32::MAX;
            true
        }
        Some(result) => {
            let mut offset = 0usize;
            for (physical, count) in spans {
                if offset + count > result.len() {
                    return false;
                }
                if !ctx.write_physical(physical, &result[offset..offset + count]) {
                    return false;
                }
                offset += count;
            }
            ctx.registers[0] = 0;
            true
        }
    }
}

fn media(
    ctx: &mut HookContext,
    slide: u32,
    bridge: &BrightonWiFiBridge,
) -> bool {
    ctx.memory_begin();
    let pointer = ctx.registers[2];
    if !ctx.cpsr.thumb_state() {
        return false;
    }
    let address = IOCTL_ADDRESS.wrapping_add(slide);
    if ctx
        .bytes_access(address, IOCTL_SIGNATURE.len(), Access::Execute)
        .as_deref()
        != Some(&IOCTL_SIGNATURE[..])
    {
        return false;
    }
    if pointer == 0 || pointer > u32::MAX - 40 {
        return false;
    }
    if ctx.bytes(pointer, 4).as_deref() != Some(&[101, 110, 48, 0][..]) {
        return false;
    }
    let Some(physical) = ctx.contiguous_span(pointer, 40, Access::Write) else {
        return false;
    };
    let mut request = vec![0u8; BrightonWiFiBridge::SIZE];
    BrightonWiFiBridge::put(1, &mut request, 0);
    BrightonWiFiBridge::put(1, &mut request, 4);
    let Some(state) = bridge.exchange(&request, owner(ctx)) else {
        return false;
    };
    let active = if BrightonWiFiBridge::word(&state, 16) & 2 != 0 {
        3u32
    } else {
        1u32
    };
    let values = [0x80u32, 0, active, 0x80, 0, 0];
    for (index, value) in values.iter().enumerate() {
        if !ctx.write_physical(
            physical.wrapping_add(16 + (index * 4) as u32),
            &value.to_le_bytes(),
        ) {
            return false;
        }
    }
    ctx.registers[0] = 0;
    true
}

fn invoke(
    state: &Rc<RefCell<DriverState>>,
    call: &BrightonIOSCall,
    _bridge: &BrightonWiFiBridge,
    report: &Report,
    name: &'static str,
    slide: u32,
    ctx: &mut HookContext,
) -> bool {
    let owner = owner(ctx);
    let arguments = [
        ctx.registers[0],
        ctx.registers[1],
        ctx.registers[2],
        ctx.registers[3],
    ];
    let cached = state
        .borrow()
        .functions
        .get(&owner)
        .and_then(|functions| functions.get(name))
        .map(|function| (function.address, function.signature.clone()));
    if let Some((address, signature)) = cached {
        if ctx
            .bytes_access(address & !1, 16, Access::Execute)
            .as_deref()
            == Some(&signature[..])
        {
            return call.call(
                ctx,
                address,
                &arguments,
                Box::new(|ctx, result| {
                    ctx.registers[0] = result;
                    true
                }),
            );
        }
        let mut state = state.borrow_mut();
        state.functions.remove(&owner);
        state.rejected.remove(&owner);
    }
    if state.borrow().rejected.contains(&owner) {
        return false;
    }
    let path = b"/usr/lib/libbrighton_wifi.dylib\0";
    let symbol = format!("brighton_wifi_{name}\0");
    let mut bytes = path.to_vec();
    bytes.extend_from_slice(symbol.as_bytes());
    let bytes = Rc::new(bytes);
    let bytes_len = bytes.len() as u32;
    let path_len = path.len() as u32;
    let state = state.clone();
    let call = call.clone();
    let report = report.clone();

    call.clone().call(
        ctx,
        0x3473_DBB5u32.wrapping_add(slide),
        &[bytes_len],
        Box::new(move |ctx, pointer| {
            if pointer == 0 {
                say(&report, "ios wifi driver allocation failed");
                return false;
            }
            let call_inner = call.clone();
            let state_inner = state.clone();
            let report_inner = report.clone();
            let bytes_inner = bytes.clone();
            call_inner.clone().call(
                ctx,
                0x347A_B909u32.wrapping_add(slide),
                &[pointer, 0, bytes_len],
                Box::new(move |ctx, _| {
                    ctx.memory_begin();
                    let Some(physical) =
                        ctx.contiguous_span(pointer, bytes_len as usize, Access::Write)
                    else {
                        say(&report_inner, "ios wifi driver buffer is not writable");
                        return call_inner.clone().call(
                            ctx,
                            0x3473_8205u32.wrapping_add(slide),
                            &[pointer],
                            Box::new(|_, _| false),
                        );
                    };
                    if !ctx.write_physical(physical, &bytes_inner) {
                        return false;
                    }
                    let call_load = call_inner.clone();
                    let state_load = state_inner.clone();
                    let report_load = report_inner.clone();
                    call_load.clone().call(
                        ctx,
                        0x363A_D579u32.wrapping_add(slide),
                        &[pointer, 2],
                        Box::new(move |ctx, handle| {
                            if handle == 0 {
                                reject(
                                    &state_load,
                                    &report_load,
                                    owner,
                                    "guest driver could not load",
                                );
                                return call_load.clone().call(
                                    ctx,
                                    0x3473_8205u32.wrapping_add(slide),
                                    &[pointer],
                                    Box::new(|_, _| false),
                                );
                            }
                            let call_symbol = call_load.clone();
                            let state_symbol = state_load.clone();
                            let report_symbol = report_load.clone();
                            call_symbol.clone().call(
                                ctx,
                                0x363A_D6EDu32.wrapping_add(slide),
                                &[handle, pointer.wrapping_add(path_len)],
                                Box::new(move |ctx, function| {
                                    let call_free = call_symbol.clone();
                                    let state_function = state_symbol.clone();
                                    let report_function = report_symbol.clone();
                                    call_free.clone().call(
                                        ctx,
                                        0x3473_8205u32.wrapping_add(slide),
                                        &[pointer],
                                        Box::new(move |ctx, _| {
                                            if function == 0 {
                                                reject(
                                                    &state_function,
                                                    &report_function,
                                                    owner,
                                                    &format!(
                                                        "guest driver symbol {name} is unavailable"
                                                    ),
                                                );
                                                return false;
                                            }
                                            let call_function = call_free.clone();
                                            let state_result = state_function.clone();
                                            call_function.call(
                                                ctx,
                                                function,
                                                &arguments,
                                                Box::new(move |ctx, result| {
                                                    ctx.memory_begin();
                                                    if let Some(signature) = ctx.bytes_access(
                                                        function & !1,
                                                        16,
                                                        Access::Execute,
                                                    ) {
                                                        let mut state =
                                                            state_result.borrow_mut();
                                                        if state.functions.len() >= 256 {
                                                            state.functions.clear();
                                                        }
                                                        state
                                                            .functions
                                                            .entry(owner)
                                                            .or_default()
                                                            .insert(
                                                                name.to_string(),
                                                                Function {
                                                                    address: function,
                                                                    signature,
                                                                },
                                                            );
                                                    }
                                                    ctx.registers[0] = result;
                                                    true
                                                }),
                                            )
                                        }),
                                    )
                                }),
                            )
                        }),
                    )
                }),
            )
        }),
    )
}
