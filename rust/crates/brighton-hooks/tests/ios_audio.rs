mod common;

use std::cell::RefCell;
use std::rc::Rc;

use brighton_hooks::{AudioDevice, BrightonIOSAudio, HookContext};
use common::TestMemory;

#[test]
fn ios3_audio_clock_checks_the_64bit_rate_and_firmware_signature() {
    let address = BrightonIOSAudio::IOS3_CLOCK_ADDRESS;
    let memory = TestMemory::new(address & !0xFFF, 4096);
    memory.write_bytes(address, &BrightonIOSAudio::IOS3_SIGNATURE);
    let mut ctx = HookContext::with_memory(memory.clone());
    ctx.cpsr.set_thumb_state(true);
    let sample_rate = Rc::new(RefCell::new(0u32));
    let rate_hook = sample_rate.clone();
    let diagnostics = Rc::new(RefCell::new(Vec::new()));
    let diagnostics_hook = diagnostics.clone();
    BrightonIOSAudio::install(
        &mut ctx,
        AudioDevice::IPodTouch3,
        move |rate| *rate_hook.borrow_mut() = rate,
        move |message| diagnostics_hook.borrow_mut().push(message.to_string()),
    );
    assert!(!ctx.has_native(BrightonIOSAudio::CLOCK_ADDRESS));

    ctx.registers[2] = 44100;
    ctx.registers[3] = 1;
    assert!(!ctx.invoke_native(address).unwrap());
    assert_eq!(*sample_rate.borrow(), 0);

    ctx.registers[3] = 0;
    assert!(!ctx.invoke_native(address).unwrap());
    assert_eq!(*sample_rate.borrow(), 44100);

    memory.write_byte(0, address);
    ctx.registers[2] = 48000;
    assert!(!ctx.invoke_native(address).unwrap());
    assert!(!ctx.has_native(address));
    assert_eq!(*sample_rate.borrow(), 44100);
    assert_eq!(
        *diagnostics.borrow(),
        vec![
            "audio clock rate exceeds 32 bits".to_string(),
            "audio clock hook rejected: code differs from 7C145".to_string(),
        ]
    );
}

#[test]
fn ipad_audio_clock_signature_port_and_force_flag() {
    let address = BrightonIOSAudio::IPAD_CLOCK_ADDRESS;
    let memory = TestMemory::new(address & !0xFFF, 4096);
    memory.write_bytes(address, &BrightonIOSAudio::IPAD_SIGNATURE);
    let mut ctx = HookContext::with_memory(memory.clone());
    ctx.cpsr.set_thumb_state(true);
    let sample_rate = Rc::new(RefCell::new(0u32));
    let rate_hook = sample_rate.clone();
    let diagnostics = Rc::new(RefCell::new(Vec::new()));
    let diagnostics_hook = diagnostics.clone();
    BrightonIOSAudio::install(
        &mut ctx,
        AudioDevice::IPad1,
        move |rate| *rate_hook.borrow_mut() = rate,
        move |message| diagnostics_hook.borrow_mut().push(message.to_string()),
    );
    ctx.registers[1] = 1;
    ctx.registers[2] = 48000;
    assert!(!ctx.invoke_native(address).unwrap());
    assert_eq!(*sample_rate.borrow(), 0);

    ctx.registers[1] = 0;
    ctx.registers[3] = 1;
    assert!(!ctx.invoke_native(address).unwrap());
    assert_eq!(*sample_rate.borrow(), 48000);

    ctx.registers[2] = 0;
    assert!(!ctx.invoke_native(address).unwrap());
    assert_eq!(*sample_rate.borrow(), 48000);

    memory.write_byte(0, address);
    ctx.registers[2] = 44100;
    assert!(!ctx.invoke_native(address).unwrap());
    assert!(!ctx.has_native(address));
    assert_eq!(*sample_rate.borrow(), 48000);
    assert_eq!(
        *diagnostics.borrow(),
        vec!["audio clock hook rejected: code differs from 9B206".to_string()]
    );
}
