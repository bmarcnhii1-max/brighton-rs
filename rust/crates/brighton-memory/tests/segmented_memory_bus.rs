use std::cell::RefCell;
use std::rc::Rc;

use brighton_memory::{
    FastPathRegion, FlatPhysicalMemory, MemoryAccessError, MemoryBus, SegmentedMemoryBus,
    SharedSegmentedMemoryBus,
};

/// Keeps a handle to a region after it is moved into the bus, like the class
/// references the Swift test holds.
struct SharedMemory(Rc<RefCell<FlatPhysicalMemory>>);

impl MemoryBus for SharedMemory {
    fn length(&self) -> usize {
        self.0.borrow().length()
    }
    fn window(&self) -> Option<(u32, u64)> {
        let borrowed = self.0.borrow();
        Some((borrowed.base_address(), borrowed.length() as u64))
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
    fn fast_path_region(&mut self, address: u32) -> Option<FastPathRegion> {
        self.0.borrow_mut().fast_path_region(address)
    }
}

#[test]
fn routes_reads_and_writes_to_the_containing_region() {
    let ram = Rc::new(RefCell::new(FlatPhysicalMemory::new(0x1000, 0x8000_0000)));
    let arm_io = Rc::new(RefCell::new(FlatPhysicalMemory::new(0x1000, 0xBFC0_0000)));
    let mut bus = SegmentedMemoryBus::new(vec![
        Box::new(SharedMemory(ram.clone())),
        Box::new(SharedMemory(arm_io.clone())),
    ]);

    bus.write_word32(0x1111_1111, 0x8000_0010).unwrap();
    bus.write_word32(0x2222_2222, 0xBFC0_0010).unwrap();

    assert_eq!(bus.read_word32(0x8000_0010).unwrap(), 0x1111_1111);
    assert_eq!(bus.read_word32(0xBFC0_0010).unwrap(), 0x2222_2222);
    // each region's own storage is untouched by the other's write
    assert_eq!(ram.borrow_mut().read_word32(0x8000_0010).unwrap(), 0x1111_1111);
    assert_eq!(arm_io.borrow_mut().read_word32(0xBFC0_0010).unwrap(), 0x2222_2222);
}

#[test]
fn throws_unmapped_for_an_address_in_no_region() {
    let mut bus = SegmentedMemoryBus::new(vec![
        Box::new(FlatPhysicalMemory::new(0x1000, 0x8000_0000)),
        Box::new(FlatPhysicalMemory::new(0x1000, 0xBFC0_0000)),
    ]);
    assert_eq!(
        bus.read_byte(0x9000_0000).unwrap_err(),
        MemoryAccessError::UnmappedAddress(0x9000_0000)
    );
}

#[test]
fn length_is_the_sum_of_all_regions() {
    let bus = SegmentedMemoryBus::new(vec![
        Box::new(FlatPhysicalMemory::new(0x1000, 0x8000_0000)),
        Box::new(FlatPhysicalMemory::new(0x2000, 0xBFC0_0000)),
    ]);
    assert_eq!(bus.length(), 0x3000);
}

#[test]
fn earliest_added_region_wins_overlap() {
    let mut memory = FlatPhysicalMemory::new(0x1000, 0x1000);
    memory.write_word32(0xAAAA_AAAA, 0x1010).unwrap();
    let mut overlay = FlatPhysicalMemory::new(0x100, 0x1000);
    overlay.write_word32(0xBBBB_BBBB, 0x1010).unwrap();
    let mut bus = SegmentedMemoryBus::new(vec![Box::new(memory), Box::new(overlay)]);
    assert_eq!(bus.read_word32(0x1010).unwrap(), 0xAAAA_AAAA);
    // the overlay covers nothing new: the first region already owns 0x1000..0x2000
    assert_eq!(bus.read_word32(0x1000).unwrap(), 0);
}

#[test]
fn region_added_later_is_reachable() {
    let mut bus = SegmentedMemoryBus::new(vec![Box::new(FlatPhysicalMemory::new(0x1000, 0x1000))]);
    assert!(bus.read_byte(0x5000).is_err());
    bus.add_region(Box::new(FlatPhysicalMemory::new(0x1000, 0x5000)));
    bus.write_byte(0x77, 0x5001).unwrap();
    assert_eq!(bus.read_byte(0x5001).unwrap(), 0x77);
}

struct ReentrantDevice {
    bus: SharedSegmentedMemoryBus,
    observed: Rc<RefCell<u32>>,
}

impl MemoryBus for ReentrantDevice {
    fn length(&self) -> usize {
        0x1000
    }
    fn window(&self) -> Option<(u32, u64)> {
        Some((0x9000_0000, 0x1000))
    }
    fn read_byte(&mut self, _address: u32) -> Result<u8, MemoryAccessError> {
        Ok(0)
    }
    fn read_word16(&mut self, _address: u32) -> Result<u16, MemoryAccessError> {
        Ok(0)
    }
    fn read_word32(&mut self, _address: u32) -> Result<u32, MemoryAccessError> {
        Ok(0)
    }
    fn write_byte(&mut self, _value: u8, _address: u32) -> Result<(), MemoryAccessError> {
        Ok(())
    }
    fn write_word16(&mut self, _value: u16, _address: u32) -> Result<(), MemoryAccessError> {
        Ok(())
    }
    fn write_word32(&mut self, value: u32, _address: u32) -> Result<(), MemoryAccessError> {
        let ram = self.bus.read_word32_shared(0x8000_0000).unwrap();
        *self.observed.borrow_mut() = ram;
        self.bus.write_word32_shared(value ^ ram, 0x8000_0000).unwrap();
        Ok(())
    }
}

#[test]
fn shared_regions_allow_reentrant_memory_access_from_a_device_callback() {
    let mut bus = SharedSegmentedMemoryBus::new(vec![Box::new(FlatPhysicalMemory::new(
        0x1000,
        0x8000_0000,
    ))]);
    let handle = bus.clone();
    bus.write_word32_shared(0x1234_5678, 0x8000_0000).unwrap();
    let observed = Rc::new(RefCell::new(0));
    bus.add_region(Box::new(ReentrantDevice {
        bus: handle.clone(),
        observed: observed.clone(),
    }));
    // The clone made before add_region sees the new region and its callback can
    // read and write RAM while the device region is borrowed.
    handle.write_word32_shared(1, 0x9000_0000).unwrap();
    assert_eq!(*observed.borrow(), 0x1234_5678);
    assert_eq!(bus.read_word32_shared(0x8000_0000).unwrap(), 0x1234_5679);
}
