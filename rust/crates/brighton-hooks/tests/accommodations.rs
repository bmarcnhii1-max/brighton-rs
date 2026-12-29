mod common;

use brighton_hooks::{Cpsr, HookContext, IOSAccommodations};
use common::TestMemory;

#[test]
fn fcntl_set_protection_class_succeeds_as_noop() {
    let memory = TestMemory::zero(0x1000);
    let mut ctx = HookContext::with_memory(memory);
    ctx.cpsr = Cpsr::from_raw(0x30);
    ctx.registers[12] = IOSAccommodations::FCNTL_SYSCALL;
    ctx.registers[1] = IOSAccommodations::SET_PROTECTION_CLASS;
    IOSAccommodations::install(&mut ctx);
    assert_eq!(ctx.run_supervisor_call_filter(), Some(0));

    ctx.registers[1] = 65;
    assert_eq!(ctx.run_supervisor_call_filter(), None);
    ctx.registers[1] = IOSAccommodations::SET_PROTECTION_CLASS;
    ctx.registers[12] = 91;
    assert_eq!(ctx.run_supervisor_call_filter(), None);
}
