mod common;

use std::cell::RefCell;
use std::rc::Rc;

use brighton_hooks::{
    BrightonIOS5WiFi, BrightonIOSCall, BrightonWiFiBridge, HookContext,
};
use common::TestMemory;

#[test]
fn private_control_works_across_pages_and_leaves_real_ioctl_alone() {
    let memory = TestMemory::zero(0x6000);
    let code: u32 = 0x1000;
    let pointer: u32 = 0x2F80;
    memory.write_bytes(code, &BrightonIOS5WiFi::IOCTL_SIGNATURE);
    let mut ctx = HookContext::with_memory(memory.clone());
    let bridge = BrightonWiFiBridge::new(false);
    let call = BrightonIOSCall::install(&mut ctx);
    let reports = Rc::new(RefCell::new(Vec::new()));
    let reports_hook = reports.clone();
    let slide = code.wrapping_sub(BrightonIOS5WiFi::IOCTL_ADDRESS);
    BrightonIOS5WiFi::install(
        &mut ctx,
        slide,
        call,
        bridge.clone(),
        move |message| reports_hook.borrow_mut().push(message.to_string()),
    );
    assert!(reports
        .borrow()
        .iter()
        .all(|message| message.contains("shared cache slide")));

    let mut bytes = vec![0u8; BrightonWiFiBridge::SIZE];
    BrightonWiFiBridge::put(1, &mut bytes, 0);
    BrightonWiFiBridge::put(2, &mut bytes, 4);
    memory.write_bytes(pointer, &bytes);
    ctx.cpsr.set_thumb_state(true);
    ctx.registers[0] = u32::MAX;
    ctx.registers[1] = BrightonWiFiBridge::CONTROL;
    ctx.registers[2] = pointer;
    assert!(ctx.invoke_native(code).unwrap());
    assert_eq!(memory.read_word32(pointer + 12), 1);
    assert!(bridge.next().is_some());

    ctx.registers[0] = 4;
    assert!(!ctx.invoke_native(code).unwrap());
    ctx.registers[0] = u32::MAX;
    ctx.registers[1] = 0xC028_6938;
    assert!(!ctx.invoke_native(code).unwrap());
}

#[test]
fn media_path_reports_ieee80211_link_and_rejects_bad_requests() {
    let memory = TestMemory::zero(0x8000);
    let code: u32 = 0x1000;
    let pointer: u32 = 0x3000;
    memory.write_bytes(code, &BrightonIOS5WiFi::IOCTL_SIGNATURE);
    memory.write_bytes(pointer, b"en0\0");
    let mut ctx = HookContext::with_memory(memory.clone());
    let bridge = BrightonWiFiBridge::new(false);
    let call = BrightonIOSCall::install(&mut ctx);
    let slide = code.wrapping_sub(BrightonIOS5WiFi::IOCTL_ADDRESS);
    BrightonIOS5WiFi::install(&mut ctx, slide, call, bridge, |_| {});
    ctx.cpsr.set_thumb_state(true);
    ctx.registers[0] = 0;
    ctx.registers[1] = 0xC028_6938;
    ctx.registers[2] = pointer;
    assert!(ctx.invoke_native(code).unwrap());
    assert_eq!(ctx.registers[0], 0);
    // Bridge default state is not connected: IEEE 802.11 active status is 1.
    assert_eq!(memory.read_word32(pointer + 16), 0x80);
    assert_eq!(memory.read_word32(pointer + 24), 1);
    assert_eq!(memory.read_word32(pointer + 28), 0x80);

    ctx.registers[2] = 0;
    assert!(!ctx.invoke_native(code).unwrap());
}

#[test]
fn changed_code_signature_removes_entry_hook() {
    let entry = BrightonIOS5WiFi::ENTRIES[0];
    let memory = TestMemory::new(entry.address & !0xFFFF, 0x10000);
    let slide: u32 = 0;
    memory.write_bytes(entry.address, entry.signature);
    let mut ctx = HookContext::with_memory(memory.clone());
    let bridge = BrightonWiFiBridge::new(false);
    let call = BrightonIOSCall::install(&mut ctx);
    let reports = Rc::new(RefCell::new(Vec::new()));
    let reports_hook = reports.clone();
    BrightonIOS5WiFi::install(&mut ctx, slide, call, bridge, move |message| {
        reports_hook.borrow_mut().push(message.to_string())
    });
    ctx.cpsr.set_thumb_state(true);
    // First call enters and reports, then lazily loads a driver symbol. With no
    // guest code to return through, the trampoline leaves it pending; the
    // observed report was emitted before any of that.
    assert!(!ctx.invoke_native(entry.address).unwrap());
    assert!(reports
        .borrow()
        .iter()
        .any(|message| message.contains("ios wifi entered: copy_devices")));

    memory.write_byte(0, entry.address);
    let reports2 = Rc::new(RefCell::new(Vec::new()));
    let hook2 = reports2.clone();
    let mut ctx2 = HookContext::with_memory(memory.clone());
    ctx2.cpsr.set_thumb_state(true);
    let call2 = BrightonIOSCall::install(&mut ctx2);
    let bridge2 = BrightonWiFiBridge::new(false);
    BrightonIOS5WiFi::install(&mut ctx2, slide, call2, bridge2, move |message| {
        hook2.borrow_mut().push(message.to_string())
    });
    assert!(!ctx2.invoke_native(entry.address).unwrap());
    assert!(!ctx2.has_native(entry.address));
    assert!(reports2
        .borrow()
        .iter()
        .any(|message| message.contains("differs from 9B206")));
    let _ = reports;
}
