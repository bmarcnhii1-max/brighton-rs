use std::cell::RefCell;
use std::rc::Rc;

use brighton_cpu::armv7::Cpu;
use brighton_display::device::BrightonDevice;
use brighton_display::gl::{
    Access, BrightonGLBackend, GLCPU, GLMemoryTransfer, IOSCall, CALLBACK_BASE, IO3_STUB_BASE,
    IOS3_SLOT_BASE, SLOT_BASE,
};
use brighton_hooks::{Access as HookAccess, GuestMemory, HookContext};
use brighton_memory::{FlatPhysicalMemory, MemoryBus};
use brighton_session::gl_session::{install_gl_hooks, SessionGlCall, SessionGlCpu};

struct DummyMemory;

impl GuestMemory for DummyMemory {
    fn translate(&mut self, _address: u32, _access: HookAccess) -> Option<u32> {
        None
    }
    fn is_code_page(&self, _physical_address: u32) -> bool {
        false
    }
    fn read_physical(&mut self, _physical_address: u32, _buffer: &mut [u8]) -> bool {
        false
    }
    fn write_physical(&mut self, _physical_address: u32, _bytes: &[u8]) -> bool {
        false
    }
}

struct StubBackend {
    presents: u32,
}

impl BrightonGLBackend for StubBackend {
    fn create(&mut self, _share: u32, id: &mut u32) -> i32 {
        *id = 7;
        0
    }
    fn destroy(&mut self, _context: u32) -> i32 {
        0
    }
    fn error(&mut self, _context: u32, _error: u32) -> i32 {
        0
    }
    fn arity(&mut self, _slot: u32) -> i32 {
        0
    }
    fn string(&mut self, _context: u32, _name: u32, buffer: &mut [u8], length: &mut u32) -> i32 {
        let text = b"OpenGL ES 2.0 Stub";
        if text.len() + 1 > buffer.len() {
            return -1;
        }
        buffer[..text.len()].copy_from_slice(text);
        buffer[text.len()] = 0;
        *length = text.len() as u32;
        0
    }
    fn execute(
        &mut self,
        _context: u32,
        _slot: u32,
        _arguments: &[u32],
        _transfer: &mut dyn GLMemoryTransfer,
        result: &mut u32,
    ) -> i32 {
        *result = 0;
        0
    }
    fn image_bind(
        &mut self,
        _context: u32,
        _surface_id: u32,
        _width: u32,
        _height: u32,
        image: &mut u32,
    ) -> i32 {
        *image = 1;
        0
    }
    fn image_upload(
        &mut self,
        _context: u32,
        _surface_id: u32,
        _pixels: &[u8],
        _row_bytes: u32,
        _width: u32,
        _height: u32,
        _format: i32,
    ) -> i32 {
        0
    }
    fn image_present(&mut self, _context: u32, _surface_id: u32) -> i32 {
        self.presents += 1;
        0
    }
    fn drawable(
        &mut self,
        _context: u32,
        _operation: u32,
        _key: u32,
        _width: u32,
        _height: u32,
    ) -> i32 {
        0
    }
    fn image_read(
        &mut self,
        _context: u32,
        _surface_id: u32,
        pixels: &mut [u8],
        _row_bytes: u32,
        _width: u32,
        _height: u32,
        _format: i32,
    ) -> i32 {
        pixels.fill(0);
        0
    }
}

fn make_cpu(size: usize) -> Rc<RefCell<Cpu>> {
    let memory = FlatPhysicalMemory::new(size, 0);
    let cpu = Rc::new(RefCell::new(Cpu::new(Box::new(memory))));
    cpu.borrow_mut().reset();
    cpu
}

#[test]
fn session_ios_call_runs_arm_and_thumb_programs_and_restores_cpu() {
    let memory = FlatPhysicalMemory::new(0x4000, 0);
    // ARM: add r0, r0, r1; bx lr
    let mut memory = memory;
    memory.write_word32(0xE080_0001, 0x100).unwrap();
    memory.write_word32(0xE12F_FF1E, 0x104).unwrap();
    // Thumb: adds r0, #5; bx lr (0x3005, 0x4770)
    memory.write_word16(0x3005, 0x200).unwrap();
    memory.write_word16(0x4770, 0x202).unwrap();
    let cpu = Rc::new(RefCell::new(Cpu::new(Box::new(memory))));
    cpu.borrow_mut().reset();
    {
        let mut cpu = cpu.borrow_mut();
        cpu.registers[0] = 0xAAAA;
        cpu.registers[5] = 0x5555;
        cpu.cpsr.set_thumb_state(false);
    }
    let mut gl_cpu = SessionGlCpu::new(cpu.clone());
    let mut call = SessionGlCall::new(None, 0);
    assert_eq!(call.call(&mut gl_cpu, 0x100, &[40, 2]), Some(42));
    assert_eq!(call.call(&mut gl_cpu, 0x201, &[10]), Some(15));
    assert!(cpu.borrow().last_error.is_none());
    // Every caller register is restored around the nested call.
    let cpu = cpu.borrow();
    assert_eq!(cpu.registers[0], 0xAAAA);
    assert_eq!(cpu.registers[5], 0x5555);
    assert_eq!(cpu.registers.lr(), 0);
    assert!(!cpu.cpsr.thumb_state());
    assert!(!cpu.breakpoints.contains(&0x2000));
}

#[test]
fn session_gl_cpu_reads_writes_and_spans_guest_memory() {
    let cpu = make_cpu(0x4000);
    let mut gl_cpu = SessionGlCpu::new(cpu.clone());
    assert!(gl_cpu.write(0x1000, &[1, 2, 3, 4, 5, 6, 7, 8]));
    let mut bytes = [0u8; 8];
    assert!(gl_cpu.read(0x1000, &mut bytes));
    assert_eq!(bytes, [1, 2, 3, 4, 5, 6, 7, 8]);
    assert_eq!(gl_cpu.read32(0x1000), Some(0x0403_0201));
    assert!(gl_cpu.span(0x1FFE, 2, Access::Read));
    assert!(!gl_cpu.span(0x1FFE, 4, Access::Read));
    gl_cpu.set_register(0, 0x1234);
    assert_eq!(gl_cpu.register(0), 0x1234);
}

#[test]
fn gl_hooks_are_installed_for_ios5_6_and_return_callback_values() {
    let cpu = make_cpu(0x1000);
    let mut ctx = HookContext::with_memory(DummyMemory);
    let presented = Rc::new(std::cell::Cell::new(false));
    let (driver, addresses) = install_gl_hooks(
        &mut ctx,
        cpu.clone(),
        BrightonDevice::IPOD_TOUCH_4,
        0x2000,
        Box::new(StubBackend { presents: 0 }),
        |_| {},
        presented.clone(),
        None,
        0,
    );
    let firmware = brighton_display::gl::BrightonIOSGLFirmware::IOS6;
    let engine = firmware.engine.unwrap();
    for function in [
        engine.create_context,
        engine.destroy_context,
        engine.set_integer,
        engine.bind_view_es,
        engine.present_view_es,
        engine.copy_attributes,
        engine.get_integer,
        engine.attach_drawable,
        engine.attach_drawable_with_options,
        engine.tex_image_iosurface,
        engine.swap_set_layer,
        engine.surface_lock,
        engine.swap_notification,
    ] {
        let address = function.unslid_address.wrapping_add(0x2000);
        assert!(ctx.has_native(address), "hook missing at {address:08x}");
    }
    assert_eq!(addresses.len(), 13 + 3 + firmware.slot_count);
    assert!(ctx.has_native(SLOT_BASE));
    assert!(ctx.has_native(SLOT_BASE + (firmware.slot_count as u32 - 1) * 4));
    assert!(!ctx.has_native(IOS3_SLOT_BASE));
    assert!(ctx.has_native(CALLBACK_BASE));
    assert_eq!(ctx.invoke_native(CALLBACK_BASE), Some(true));
    assert_eq!(ctx.registers[0], 1);
    assert_eq!(ctx.invoke_native(CALLBACK_BASE + 4), Some(true));
    assert_eq!(ctx.registers[0], 0);
    assert!(!presented.get());
    // Keep the driver alive while asserting its construction.
    assert_eq!(driver.borrow().firmware().build, "10B500");
}

#[test]
fn gl_hooks_cover_ios3_loader_stubs_and_translated_slots() {
    let cpu = make_cpu(0x1000);
    let mut ctx = HookContext::with_memory(DummyMemory);
    let presented = Rc::new(std::cell::Cell::new(false));
    let (_driver, addresses) = install_gl_hooks(
        &mut ctx,
        cpu,
        BrightonDevice::IPOD_TOUCH_3,
        0,
        Box::new(StubBackend { presents: 0 }),
        |_| {},
        presented,
        None,
        0,
    );
    let firmware = brighton_display::gl::BrightonIOSGLFirmware::IOS3;
    assert_eq!(addresses.len(), 6 + 16 + firmware.slot_count);
    assert!(ctx.has_native(IO3_STUB_BASE));
    assert!(ctx.has_native(IOS3_SLOT_BASE));
    assert!(ctx.has_native(IOS3_SLOT_BASE + (firmware.slot_count as u32 - 1) * 4));
    assert!(!ctx.has_native(SLOT_BASE));
}
