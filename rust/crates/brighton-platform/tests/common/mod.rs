#![allow(dead_code)]

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use brighton_memory::FlatPhysicalMemory;
use brighton_platform::{
    PlatformCpu, SerialLink, SharedMemory, S5L8930XPlatform,
};

pub fn shared_ram(length: usize, base: u32) -> (Rc<RefCell<FlatPhysicalMemory>>, SharedMemory) {
    let ram = Rc::new(RefCell::new(FlatPhysicalMemory::new(length, base)));
    let shared: SharedMemory = ram.clone();
    (ram, shared)
}

pub struct BufferLink {
    pub transmitted: Vec<u8>,
    pub accepting: usize,
    pub waiting: Vec<u8>,
}

impl BufferLink {
    pub fn new() -> Self {
        Self {
            transmitted: Vec::new(),
            accepting: usize::MAX,
            waiting: Vec::new(),
        }
    }
}

impl SerialLink for BufferLink {
    fn transmit(&mut self, bytes: &[u8]) -> usize {
        let count = self.accepting.min(bytes.len());
        self.transmitted.extend_from_slice(&bytes[..count]);
        self.accepting -= count;
        count
    }

    fn receive(&mut self, buffer: &mut [u8]) -> usize {
        let count = buffer.len().min(self.waiting.len());
        buffer[..count].copy_from_slice(&self.waiting[..count]);
        self.waiting.drain(0..count);
        count
    }
}

pub struct MockCpu {
    pub virtual_time: Cell<u64>,
    pub irq_asserted: Cell<bool>,
    pub fiq_asserted: Cell<bool>,
    pub next_device_event_at: Cell<u64>,
    pub memory: SharedMemory,
}

impl MockCpu {
    pub fn new(memory: SharedMemory) -> Self {
        Self {
            virtual_time: Cell::new(0),
            irq_asserted: Cell::new(false),
            fiq_asserted: Cell::new(false),
            next_device_event_at: Cell::new(u64::MAX),
            memory,
        }
    }
}

impl PlatformCpu for MockCpu {
    fn virtual_time(&self) -> u64 {
        self.virtual_time.get()
    }

    fn irq_asserted(&self) -> bool {
        self.irq_asserted.get()
    }

    fn fiq_asserted(&self) -> bool {
        self.fiq_asserted.get()
    }

    fn next_device_event_at(&self) -> u64 {
        self.next_device_event_at.get()
    }

    fn set_irq_asserted(&self, asserted: bool) {
        self.irq_asserted.set(asserted);
    }

    fn set_fiq_asserted(&self, asserted: bool) {
        self.fiq_asserted.set(asserted);
    }

    fn set_next_device_event_at(&self, virtual_time: u64) {
        self.next_device_event_at.set(virtual_time);
    }

    fn memory(&self) -> SharedMemory {
        self.memory.clone()
    }
}

pub fn platform_for(
    device: brighton_platform::BrightonDevice,
    memory_len: usize,
    nor: Option<&[u8]>,
) -> (Rc<MockCpu>, Rc<RefCell<FlatPhysicalMemory>>, SharedMemory, S5L8930XPlatform) {
    let (ram, shared) = shared_ram(memory_len, 0);
    let cpu = Rc::new(MockCpu::new(shared.clone()));
    let platform = S5L8930XPlatform::new(cpu.clone(), device, nor);
    (cpu, ram, shared, platform)
}
