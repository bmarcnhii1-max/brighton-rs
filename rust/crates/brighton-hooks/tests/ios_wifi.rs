mod common;

use std::cell::RefCell;
use std::rc::Rc;

use brighton_hooks::{BrightonIOSWiFi, HookContext};
use common::TestMemory;

const CODE: u32 = 0x1000;
const REQUEST: u32 = 0x2000;

fn make_context(signature: &[u8]) -> (HookContext, TestMemory) {
    let memory = TestMemory::zero(0x4000);
    memory.write_bytes(CODE, signature);
    let mut ctx = HookContext::with_memory(memory.clone());
    let slide = CODE.wrapping_sub(BrightonIOSWiFi::IOCTL_ADDRESS);
    BrightonIOSWiFi::install(&mut ctx, slide, |message| panic!("{message}"));
    ctx.cpsr.set_thumb_state(true);
    (ctx, memory)
}

fn ask(ctx: &mut HookContext, request_code: u32) -> bool {
    ctx.registers[0] = 5;
    ctx.registers[1] = request_code;
    ctx.registers[2] = REQUEST;
    ctx.invoke_native(CODE).unwrap()
}

#[test]
fn media_query_for_the_wifi_interface_reports_an_active_ieee80211_link() {
    let (mut ctx, memory) = make_context(&BrightonIOSWiFi::IOCTL_SIGNATURE);
    memory.write_bytes(REQUEST, b"en0\0");
    assert!(ask(&mut ctx, BrightonIOSWiFi::GET_MEDIA));
    assert_eq!(ctx.registers[0], 0);
    assert_eq!(memory.read_word32(REQUEST + 16), 0x80);
    assert_eq!(memory.read_word32(REQUEST + 20), 0);
    assert_eq!(memory.read_word32(REQUEST + 24), 3);
    assert_eq!(memory.read_word32(REQUEST + 28), 0x80);
    assert_eq!(memory.read_word32(REQUEST + 32), 0);
}

#[test]
fn other_interfaces_and_requests_go_to_the_ios() {
    let (mut ctx, memory) = make_context(&BrightonIOSWiFi::IOCTL_SIGNATURE);
    memory.write_bytes(REQUEST, b"utun0\0");
    assert!(!ask(&mut ctx, BrightonIOSWiFi::GET_MEDIA));
    assert_eq!(memory.read_word32(REQUEST + 16), 0);

    memory.write_bytes(REQUEST, b"en0\0");
    assert!(!ask(&mut ctx, 0xC020_698E));

    ctx.registers[2] = 0;
    ctx.registers[1] = BrightonIOSWiFi::GET_MEDIA;
    assert!(!ctx.invoke_native(CODE).unwrap());
}

#[test]
fn changed_ios_code_removes_the_hook() {
    let mut signature = BrightonIOSWiFi::IOCTL_SIGNATURE;
    signature[0] ^= 0xFF;
    let memory = TestMemory::zero(0x4000);
    memory.write_bytes(CODE, &signature);
    let reports = Rc::new(RefCell::new(Vec::new()));
    let reports_hook = reports.clone();
    let mut ctx = HookContext::with_memory(memory.clone());
    let slide = CODE.wrapping_sub(BrightonIOSWiFi::IOCTL_ADDRESS);
    BrightonIOSWiFi::install(&mut ctx, slide, move |message| {
        reports_hook.borrow_mut().push(message.to_string())
    });
    ctx.cpsr.set_thumb_state(true);
    memory.write_bytes(REQUEST, b"en0\0");
    ctx.registers[1] = BrightonIOSWiFi::GET_MEDIA;
    ctx.registers[2] = REQUEST;
    assert!(!ctx.invoke_native(CODE).unwrap());
    assert!(!ctx.has_native(CODE));
    assert_eq!(reports.borrow().len(), 1);
    assert_eq!(memory.read_word32(REQUEST + 16), 0);
}
