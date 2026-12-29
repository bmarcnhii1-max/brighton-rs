mod common;

use brighton_hooks::{BrightonDesktopLink, Cpsr, HookContext};
use common::TestMemory;

#[test]
fn only_the_desktop_control_unit_gets_the_uplink() {
    let base: u32 = 0x8000_0000;
    let allocator = BrightonDesktopLink::ALLOCATOR;
    let args = base + 0x1000;
    let name = base + 0x2000;
    let en_prefix = BrightonDesktopLink::EN_PREFIX;
    let memory = TestMemory::new(base, 0x0030_0000);
    memory.write_bytes(allocator, &BrightonDesktopLink::ENTRY);
    memory.write_bytes(en_prefix, b"en\0");
    memory.write_bytes(name, b"utun\0");
    memory.write_word32(2, args);
    memory.write_word32(256, args + 4);
    memory.write_word32(name, args + 20);
    let mut ctx = HookContext::with_memory(memory.clone());
    ctx.cpsr = Cpsr::from_raw(0x33);
    ctx.registers[0] = args;
    BrightonDesktopLink::install(&mut ctx, |message| panic!("{message}"));

    memory.write_word32(0, args + 24);
    assert!(!ctx.invoke_native(allocator).unwrap());
    assert_eq!(memory.read_word32(args + 20), name);

    memory.write_word32(63, args + 24);
    ctx.cpsr = Cpsr::from_raw(0x30);
    assert!(!ctx.invoke_native(allocator).unwrap());
    assert_eq!(memory.read_word32(args + 20), name);

    ctx.cpsr = Cpsr::from_raw(0x33);
    assert!(!ctx.invoke_native(allocator).unwrap());
    assert_eq!(memory.read_word32(args + 20), en_prefix);
    assert_eq!(memory.read_word32(args + 24), 0);
}

#[test]
fn profile_check_needs_symbol_and_entry_bytes() {
    let mut kernel = vec![0u8; 0x0030_0000];
    kernel[0x000E_C2B8..0x000E_C2B8 + 12].copy_from_slice(&BrightonDesktopLink::ENTRY);
    kernel[0x002A_DFE0..0x002A_DFE3].copy_from_slice(b"en\0");
    assert!(BrightonDesktopLink::supports(&kernel, |name| {
        (name == "_ifnet_allocate_extended").then_some(BrightonDesktopLink::ALLOCATOR)
    }));
    assert!(!BrightonDesktopLink::supports(&kernel, |_| Some(0)));
    kernel[0x000E_C2B8] ^= 1;
    assert!(!BrightonDesktopLink::supports(&kernel, |_| Some(
        BrightonDesktopLink::ALLOCATOR
    )));
}
