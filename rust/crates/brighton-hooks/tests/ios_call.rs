mod common;

use std::cell::RefCell;
use std::rc::Rc;

use brighton_hooks::{BrightonIOSCall, Cpsr, HookContext, RETURN_ADDRESS};
use common::TestMemory;

const BASE: u32 = 0x2FE0_0000;

#[test]
fn calls_arm_and_thumb_functions_and_returns_to_the_hook() {
    let memory = TestMemory::new(BASE, 0x10000);
    let arm = BASE + 0x100;
    let thumb = BASE + 0x200;
    let hooked = BASE + 0x300;
    let caller = BASE + 0x400;
    let mut ctx = HookContext::with_memory(memory.clone());
    let ios_call = BrightonIOSCall::install(&mut ctx);
    let results = Rc::new(RefCell::new(Vec::new()));

    for (function, expected_thumb) in [(arm, false), (thumb | 1, true)] {
        let results_hook = results.clone();
        let call = ios_call.clone();
        ctx.registers.sp = BASE + 0x8000;
        ctx.registers[5] = 0x5555;
        ctx.registers[6] = 0x6666;
        ctx.registers.lr = caller | 1;
        ctx.registers.pc = hooked;
        ctx.cpsr = Cpsr::from_raw(0x30);

        assert!(!call.call(
            &mut ctx,
            function,
            &[40, 2],
            Box::new(move |ctx, result| {
                results_hook.borrow_mut().push(result);
                assert_eq!(ctx.cpsr.thumb_state(), true);
                assert_eq!(ctx.registers[5], 0x5555);
                assert_eq!(ctx.registers[6], 0x6666);
                ctx.registers[0] = result;
                true
            })
        ));
        assert_eq!(ctx.registers[0], 40);
        assert_eq!(ctx.registers[1], 2);
        assert_eq!(ctx.registers.lr, RETURN_ADDRESS | 1);
        assert_eq!(ctx.registers.pc, function & !1);
        assert_eq!(ctx.cpsr.thumb_state(), expected_thumb);
        assert_eq!(ctx.registers.sp, (BASE + 0x8000 - 0x80) & !7);

        // Simulate the callee executing add r0, r0, r1 and returning to
        // the unmapped trampoline return address.
        let sum = ctx.registers[0].wrapping_add(ctx.registers[1]);
        ctx.registers[0] = sum;
        ctx.registers.pc = RETURN_ADDRESS | 1;
        assert!(ctx.invoke_native(RETURN_ADDRESS).unwrap());
        assert_eq!(ctx.registers.pc, hooked);
        assert_eq!(ctx.registers.sp, BASE + 0x8000);
        assert_eq!(ctx.registers.lr, caller | 1);
        assert_eq!(ctx.registers[0], 42);
        assert_eq!(ctx.registers[5], 0x5555);
        assert_eq!(ctx.cpsr.raw(), 0x30);
    }
    assert_eq!(*results.borrow(), vec![42, 42]);

    // An arm address that is not word aligned is no function.
    assert!(!ios_call.call(&mut ctx, arm + 2, &[], Box::new(|_, _| true)));
}

#[test]
fn rejects_too_many_arguments_and_duplicate_stack_frames() {
    let memory = TestMemory::new(BASE, 0x10000);
    let mut ctx = HookContext::with_memory(memory.clone());
    let ios_call = BrightonIOSCall::install(&mut ctx);
    assert!(!ios_call.call(
        &mut ctx,
        BASE + 0x100,
        &[1, 2, 3, 4, 5],
        Box::new(|_, _| true)
    ));
    ctx.registers.sp = BASE + 0x8000;
    ctx.cpsr = Cpsr::from_raw(0x30);
    assert!(!ios_call.call(
        &mut ctx,
        BASE + 0x100,
        &[1],
        Box::new(|_, _| true)
    ));
    // Same stack pointer after the first call's stack gap collides.
    ctx.registers.sp = BASE + 0x8000;
    assert!(!ios_call.call(
        &mut ctx,
        BASE + 0x100,
        &[2],
        Box::new(|_, _| true)
    ));
    ctx.registers.sp = BASE + 0x7000;
    assert!(!ios_call.call(
        &mut ctx,
        BASE + 0x100,
        &[3],
        Box::new(|_, _| true)
    ));
}

#[test]
fn completion_false_hands_back_to_guest_code_and_context_ids_separate_frames() {
    let memory = TestMemory::new(BASE, 0x10000);
    let mut ctx = HookContext::with_memory(memory.clone());
    let ios_call = BrightonIOSCall::install(&mut ctx);
    ctx.registers.sp = BASE + 0x8000;
    ctx.registers.pc = BASE + 0x300;
    ctx.cpsr = Cpsr::from_raw(0x30);
    ctx.context_id = 1;
    assert!(!ios_call.call(
        &mut ctx,
        BASE + 0x101,
        &[],
        Box::new(|_, _| false)
    ));
    let sp = ctx.registers.sp;
    ctx.registers.pc = RETURN_ADDRESS | 1;
    assert!(!ctx.invoke_native(RETURN_ADDRESS).unwrap());
    assert_eq!(ctx.registers.pc, BASE + 0x300);

    // A frame in another address space can share the same stack address.
    ctx.registers.sp = BASE + 0x8000;
    ctx.cpsr = Cpsr::from_raw(0x30);
    ctx.context_id = 1;
    assert!(!ios_call.call(&mut ctx, BASE + 0x101, &[], Box::new(|_, _| true)));
    assert_eq!(ctx.registers.sp, sp);
    ctx.context_id = 2;
    ctx.registers.sp = BASE + 0x8000;
    assert!(!ios_call.call(&mut ctx, BASE + 0x101, &[], Box::new(|_, _| true)));
    // Returning from context 2 pops its own frame.
    ctx.registers.sp = (BASE + 0x8000 - 0x80) & !7;
    ctx.registers.pc = RETURN_ADDRESS | 1;
    assert!(ctx.invoke_native(RETURN_ADDRESS).unwrap());
    // Context 1's frame is still there.
    ctx.context_id = 1;
    ctx.registers.sp = (BASE + 0x8000 - 0x80) & !7;
    ctx.registers.pc = RETURN_ADDRESS | 1;
    assert!(ctx.invoke_native(RETURN_ADDRESS).unwrap());
}
