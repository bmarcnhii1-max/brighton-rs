//! Display scanout ported from `engine/display/*.swift` and the small DART
//! register models the scanout depends on (from `engine/platform`).

use std::cell::RefCell;
use std::rc::Rc;

use brighton_memory::{
    FastPathRegion, MemoryAccessError, MemoryBus, MMIODevice, SegmentedMemoryBus,
};

mod dart;
mod framebuffer;
mod ios_framebuffer;
mod scanout;

pub use dart::{S5L8922XDart, S5L8930XDart};
pub use framebuffer::{FramebufferSource, NoH2PDart};
pub use ios_framebuffer::IOSFramebuffer;
pub use scanout::{DisplayScanout, DisplayDart, H2PDart, Layer};

/// A cloneable, shared `MemoryBus` handle backed by `Rc<RefCell<T>>`.
///
/// Swift display tests hold the same memory objects as both standalone devices
/// and regions of a segmented bus; this wrapper gives Rust the same sharing
/// without unsafe pointers.
pub struct SharedMemory<T> {
    inner: Rc<RefCell<T>>,
}

impl<T> Clone for SharedMemory<T> {
    fn clone(&self) -> Self {
        Self {
            inner: Rc::clone(&self.inner),
        }
    }
}

impl<T> SharedMemory<T> {
    pub fn new(inner: T) -> Self {
        Self {
            inner: Rc::new(RefCell::new(inner)),
        }
    }

    pub fn from_rc(inner: Rc<RefCell<T>>) -> Self {
        Self { inner }
    }

    pub fn borrow(&self) -> std::cell::Ref<'_, T> {
        self.inner.borrow()
    }

    pub fn borrow_mut(&self) -> std::cell::RefMut<'_, T> {
        self.inner.borrow_mut()
    }

    pub fn rc(&self) -> Rc<RefCell<T>> {
        Rc::clone(&self.inner)
    }
}

impl<T: MemoryBus> MemoryBus for SharedMemory<T> {
    fn length(&self) -> usize {
        self.inner.borrow().length()
    }

    fn window(&self) -> Option<(u32, u64)> {
        self.inner.borrow().window()
    }

    fn read_byte(&mut self, address: u32) -> Result<u8, MemoryAccessError> {
        self.inner.borrow_mut().read_byte(address)
    }

    fn read_word16(&mut self, address: u32) -> Result<u16, MemoryAccessError> {
        self.inner.borrow_mut().read_word16(address)
    }

    fn read_word32(&mut self, address: u32) -> Result<u32, MemoryAccessError> {
        self.inner.borrow_mut().read_word32(address)
    }

    fn write_byte(&mut self, value: u8, address: u32) -> Result<(), MemoryAccessError> {
        self.inner.borrow_mut().write_byte(value, address)
    }

    fn write_word16(&mut self, value: u16, address: u32) -> Result<(), MemoryAccessError> {
        self.inner.borrow_mut().write_word16(value, address)
    }

    fn write_word32(&mut self, value: u32, address: u32) -> Result<(), MemoryAccessError> {
        self.inner.borrow_mut().write_word32(value, address)
    }

    fn write_bytes(&mut self, bytes: &[u8], address: u32) -> Result<(), MemoryAccessError> {
        self.inner.borrow_mut().write_bytes(bytes, address)
    }

    fn read_bytes(&mut self, count: usize, address: u32) -> Result<Vec<u8>, MemoryAccessError> {
        self.inner.borrow_mut().read_bytes(count, address)
    }

    fn fast_path_region(&mut self, address: u32) -> Option<FastPathRegion> {
        self.inner.borrow_mut().fast_path_region(address)
    }
}

/// Convenience helper: a segmented bus whose regions are the given shared
/// memory objects in order.
pub fn segmented_bus(regions: Vec<Box<dyn MemoryBus>>) -> SharedMemory<SegmentedMemoryBus> {
    SharedMemory::new(SegmentedMemoryBus::new(regions))
}

/// The two DART register models are simple `MMIODevice`s; re-export the trait
/// method names to keep tests concise.
impl S5L8930XDart {
    pub fn write_register_at(&mut self, value: u32, offset: u32) {
        MMIODevice::write_register(self, value, offset);
    }

    pub fn read_register_at(&mut self, offset: u32) -> u32 {
        MMIODevice::read_register(self, offset)
    }
}

impl S5L8922XDart {
    pub fn write_register_at(&mut self, value: u32, offset: u32) {
        MMIODevice::write_register(self, value, offset);
    }

    pub fn read_register_at(&mut self, offset: u32) -> u32 {
        MMIODevice::read_register(self, offset)
    }
}
