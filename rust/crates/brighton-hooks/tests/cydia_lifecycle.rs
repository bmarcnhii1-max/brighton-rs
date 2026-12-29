mod common;

use std::cell::RefCell;
use std::rc::Rc;

use brighton_hooks::{BrightonCydiaLifecycle, Cpsr, HookContext};
use common::TestMemory;

const METHOD: u32 = 0x4F948;
const BRANCH: u32 = 0x4F96C;
const BACKGROUND: u32 = 0x4F994;

fn fixture() -> Vec<u8> {
    let path = format!(
        "{}/../../../tests/fixtures/cydia-1.1.27-background.hex",
        env!("CARGO_MANIFEST_DIR")
    );
    let text = std::fs::read_to_string(path).unwrap();
    let mut bytes = Vec::new();
    for token in text.split_whitespace() {
        let word = u32::from_str_radix(token, 16).unwrap();
        for shift in 0..4 {
            bytes.push((word >> (shift * 8)) as u8);
        }
    }
    bytes
}

fn make_context(bytes: &[u8]) -> (HookContext, TestMemory) {
    let memory = TestMemory::new(0, 0x60000);
    memory.write_bytes(METHOD, bytes);
    let mut ctx = HookContext::with_memory(memory.clone());
    ctx.registers.pc = BRANCH;
    ctx.registers[0] = 0x12345678;
    ctx.registers[4] = 0x4321;
    ctx.registers.sp = 0x5F000;
    ctx.registers.lr = 0x1000;
    ctx.cpsr = Cpsr::from_raw(0xA000_0010);
    (ctx, memory)
}

#[test]
fn ios6_takes_existing_save_state_path_instead_of_termination() {
    let bytes = fixture();
    let (mut ctx, _) = make_context(&bytes);
    let reports = Rc::new(RefCell::new(Vec::new()));
    let report_hook = reports.clone();
    BrightonCydiaLifecycle::install(&mut ctx, move |message| {
        report_hook.borrow_mut().push(message.to_string())
    });
    let flags = ctx.cpsr.raw();
    assert!(!ctx.invoke_native(BRANCH).unwrap());
    assert_eq!(ctx.registers.pc, BACKGROUND);
    assert_eq!(ctx.registers[0], 0x12345678);
    assert_eq!(ctx.registers[4], 0x4321);
    assert_eq!(ctx.registers.sp, 0x5F000);
    assert_eq!(ctx.registers.lr, 0x1000);
    assert_eq!(ctx.cpsr.raw(), flags);
    assert_eq!(reports.borrow().len(), 1);
    assert!(reports.borrow()[0].contains("preserving state"));
}

#[test]
fn other_executable_and_supervisor_keep_original_branch() {
    let mut bytes = fixture();
    bytes[0] ^= 1;
    for (bytes, flags) in [
        (bytes, Cpsr::from_raw(0xA000_0010)),
        (fixture(), Cpsr::from_raw(0xA000_0013)),
    ] {
        let (mut ctx, _) = make_context(&bytes);
        ctx.cpsr = flags;
        let reports = Rc::new(RefCell::new(Vec::new()));
        let report_hook = reports.clone();
        BrightonCydiaLifecycle::install(&mut ctx, move |message| {
            report_hook.borrow_mut().push(message.to_string())
        });
        assert!(!ctx.invoke_native(BRANCH).unwrap());
        assert_eq!(ctx.registers.pc, BRANCH);
        assert!(reports.borrow().is_empty());
    }
}

#[test]
fn existing_newer_os_branch_needs_no_override() {
    let bytes = fixture();
    let (mut ctx, _) = make_context(&bytes);
    ctx.cpsr.set_negative(false);
    let reports = Rc::new(RefCell::new(Vec::new()));
    let report_hook = reports.clone();
    BrightonCydiaLifecycle::install(&mut ctx, move |message| {
        report_hook.borrow_mut().push(message.to_string())
    });
    assert!(!ctx.invoke_native(BRANCH).unwrap());
    assert_eq!(ctx.registers.pc, BRANCH);
    assert!(reports.borrow().is_empty());
}

#[test]
fn unmapped_method_and_thumb_call_do_not_redirect() {
    let memory = TestMemory::new(0, 0x1000);
    let mut unmapped = HookContext::with_memory(memory.clone());
    unmapped.cpsr = Cpsr::from_raw(0x10);
    unmapped.registers.pc = BRANCH;
    unmapped.cpsr.set_negative(true);

    let bytes = fixture();
    let (mut thumb, _) = make_context(&bytes);
    thumb.cpsr.set_thumb_state(true);
    thumb.registers.pc = BRANCH;
    thumb.cpsr.set_negative(true);

    for ctx in [unmapped, thumb] {
        let mut ctx = ctx;
        BrightonCydiaLifecycle::install(&mut ctx, |message| {
            panic!("unrelated call reported as Cydia: {message}")
        });
        assert!(!ctx.invoke_native(BRANCH).unwrap());
        assert_eq!(ctx.registers.pc, BRANCH);
    }
}
