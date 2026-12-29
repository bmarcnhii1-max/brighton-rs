//! Shared-handle wrappers that let several components hold the same device
//! while it is also placed on the memory bus, mirroring Swift's reference
//! semantics.

use std::cell::RefCell;
use std::rc::Rc;

use brighton_memory::{FastPathRegion, MemoryAccessError, MemoryBus, MMIODevice};

/// Shared handle to a memory bus (the CPU's memory in the platform glue).
pub type SharedMemory = Rc<RefCell<dyn MemoryBus>>;

/// Presents a shared memory handle as a `MemoryBus` region.
pub struct SharedMemoryBus(pub SharedMemory);

impl MemoryBus for SharedMemoryBus {
    fn length(&self) -> usize {
        self.0.borrow().length()
    }

    fn window(&self) -> Option<(u32, u64)> {
        self.0.borrow().window()
    }

    fn read_byte(&mut self, address: u32) -> Result<u8, MemoryAccessError> {
        self.0.borrow_mut().read_byte(address)
    }

    fn read_word16(&mut self, address: u32) -> Result<u16, MemoryAccessError> {
        self.0.borrow_mut().read_word16(address)
    }

    fn read_word32(&mut self, address: u32) -> Result<u32, MemoryAccessError> {
        self.0.borrow_mut().read_word32(address)
    }

    fn write_byte(&mut self, value: u8, address: u32) -> Result<(), MemoryAccessError> {
        self.0.borrow_mut().write_byte(value, address)
    }

    fn write_word16(&mut self, value: u16, address: u32) -> Result<(), MemoryAccessError> {
        self.0.borrow_mut().write_word16(value, address)
    }

    fn write_word32(&mut self, value: u32, address: u32) -> Result<(), MemoryAccessError> {
        self.0.borrow_mut().write_word32(value, address)
    }

    fn write_bytes(&mut self, bytes: &[u8], address: u32) -> Result<(), MemoryAccessError> {
        self.0.borrow_mut().write_bytes(bytes, address)
    }

    fn read_bytes(&mut self, count: usize, address: u32) -> Result<Vec<u8>, MemoryAccessError> {
        self.0.borrow_mut().read_bytes(count, address)
    }

    fn fast_path_region(&mut self, address: u32) -> Option<FastPathRegion> {
        self.0.borrow_mut().fast_path_region(address)
    }
}

/// An MMIO device whose registers are safe to access through `&self` (its
/// state lives behind interior mutability so re-entrant callbacks can run).
pub trait SharedMMIODevice {
    fn read_register_shared(&self, offset: u32) -> u32;
    fn write_register_shared(&self, value: u32, offset: u32);
}

/// Owns one strong handle to an interior-mutable device and presents it as an
/// `MMIODevice` for use in an `MMIORegion`.
pub struct SharedMMIO<D: SharedMMIODevice>(pub Rc<D>);

impl<D: SharedMMIODevice> SharedMMIO<D> {
    pub fn new(device: Rc<D>) -> Self {
        Self(device)
    }
}

impl<D: SharedMMIODevice> MMIODevice for SharedMMIO<D> {
    fn read_register(&mut self, offset: u32) -> u32 {
        self.0.read_register_shared(offset)
    }

    fn write_register(&mut self, value: u32, offset: u32) {
        self.0.write_register_shared(value, offset);
    }
}

/// Owns a shared `Rc<RefCell<D>>` and presents it as an `MMIODevice`.
pub struct RefCellMMIO<D: MMIODevice>(pub Rc<RefCell<D>>);

impl<D: MMIODevice> RefCellMMIO<D> {
    pub fn new(device: Rc<RefCell<D>>) -> Self {
        Self(device)
    }
}

impl<D: MMIODevice> MMIODevice for RefCellMMIO<D> {
    fn read_register(&mut self, offset: u32) -> u32 {
        self.0.borrow_mut().read_register(offset)
    }

    fn write_register(&mut self, value: u32, offset: u32) {
        self.0.borrow_mut().write_register(value, offset);
    }
}
