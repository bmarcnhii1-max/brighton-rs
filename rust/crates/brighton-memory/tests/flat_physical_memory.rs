use brighton_memory::{FlatPhysicalMemory, MemoryAccessError, MemoryBus};

#[test]
fn failed_reservation_returns_an_error() {
    let error = FlatPhysicalMemory::try_new(usize::MAX, 0).unwrap_err();
    assert_eq!(error.bytes, usize::MAX);
    assert_ne!(error.code, 0);
}

#[test]
fn write_then_read_byte() {
    let mut memory = FlatPhysicalMemory::new(16, 0);
    memory.write_byte(0x42, 4).unwrap();
    assert_eq!(memory.read_byte(4).unwrap(), 0x42);
}

#[test]
fn word16_round_trip_is_little_endian() {
    let mut memory = FlatPhysicalMemory::new(16, 0);
    memory.write_word16(0xABCD, 0).unwrap();
    assert_eq!(memory.read_byte(0).unwrap(), 0xCD);
    assert_eq!(memory.read_byte(1).unwrap(), 0xAB);
    assert_eq!(memory.read_word16(0).unwrap(), 0xABCD);
}

#[test]
fn word32_round_trip_is_little_endian() {
    let mut memory = FlatPhysicalMemory::new(16, 0);
    memory.write_word32(0x1122_3344, 8).unwrap();
    assert_eq!(memory.read_byte(8).unwrap(), 0x44);
    assert_eq!(memory.read_byte(9).unwrap(), 0x33);
    assert_eq!(memory.read_byte(10).unwrap(), 0x22);
    assert_eq!(memory.read_byte(11).unwrap(), 0x11);
    assert_eq!(memory.read_word32(8).unwrap(), 0x1122_3344);
}

#[test]
fn read_past_end_is_unmapped() {
    let mut memory = FlatPhysicalMemory::new(16, 0);
    assert_eq!(
        memory.read_byte(16).unwrap_err(),
        MemoryAccessError::UnmappedAddress(16)
    );
}

#[test]
fn word32_straddling_end_is_out_of_bounds() {
    let mut memory = FlatPhysicalMemory::new(16, 0);
    assert_eq!(
        memory.read_word32(14).unwrap_err(),
        MemoryAccessError::OutOfBounds {
            address: 14,
            length: 4
        }
    );
}

#[test]
fn address_below_base_is_unmapped() {
    let mut memory = FlatPhysicalMemory::new(16, 0x1000);
    assert_eq!(
        memory.read_byte(0x0FFF).unwrap_err(),
        MemoryAccessError::UnmappedAddress(0x0FFF)
    );
}

#[test]
fn non_zero_base_address_translates_correctly() {
    let mut memory = FlatPhysicalMemory::new(16, 0x1000);
    memory.write_byte(0x7, 0x1000).unwrap();
    assert_eq!(memory.read_byte(0x1000).unwrap(), 0x7);
}

#[test]
fn address_near_u32_max_does_not_overflow() {
    let mut memory = FlatPhysicalMemory::new(16, 0xFFFF_FFF0);
    assert_eq!(
        memory.read_word32(0xFFFF_FFFE).unwrap_err(),
        MemoryAccessError::OutOfBounds {
            address: 0xFFFF_FFFE,
            length: 4
        }
    );
}

#[test]
fn bulk_bytes_round_trip() {
    let mut memory = FlatPhysicalMemory::new(64, 0x2000);
    memory.write_bytes(&[1, 2, 3, 4, 5], 0x2010).unwrap();
    assert_eq!(memory.read_bytes(5, 0x2010).unwrap(), vec![1, 2, 3, 4, 5]);
    assert_eq!(
        memory.read_bytes(2, 0x2013).unwrap(),
        vec![4, 5]
    );
}

#[test]
fn fast_path_region_points_at_backing_storage() {
    let mut memory = FlatPhysicalMemory::new(16, 0x3000);
    memory.write_byte(0x99, 0x3005).unwrap();
    let region = memory.fast_path_region(0x3008).unwrap();
    assert_eq!(region.region_base_address, 0x3000);
    assert_eq!(region.region_length, 16);
    assert_eq!(unsafe { *region.pointer.add(5) }, 0x99);
    assert!(memory.fast_path_region(0x2FFF).is_none());
    assert!(memory.fast_path_region(0x3010).is_none());
}
