mod common;

use brighton_host::error::{ErrorDomain, HostError};
use brighton_host::memory::{self, HostMemory};

#[test]
fn page_size_is_a_power_of_two_system_page() {
    let size = memory::page_size();
    assert!(size >= 4096, "page size {size} is unexpectedly small");
    assert!(size.is_power_of_two(), "page size {size} is not a power of two");
    assert_eq!(size % 4096, 0);
}

#[test]
fn memory_allocation_is_zeroed_writable_and_has_stable_pointer() {
    let page = memory::page_size();
    let length = page * 2 + 123;
    let memory = HostMemory::allocate(length).expect("allocate host memory");
    assert_eq!(memory.len(), length);
    assert!(!memory.is_empty());

    // Fresh anonymous memory must be zero-initialized.
    assert!(memory.as_slice().iter().all(|&b| b == 0));

    // The base pointer must remain stable even when the handle moves.
    let original = memory.as_ptr() as usize;
    let mut moved = Box::new(memory);
    assert_eq!(moved.as_ptr() as usize, original);

    moved.as_mut_slice()[0] = 0xA5;
    moved.as_mut_slice()[length / 2] = 0x5A;
    moved.as_mut_slice()[length - 1] = 0xFF;
    assert_eq!(moved.as_slice()[0], 0xA5);
    assert_eq!(moved.as_slice()[length / 2], 0x5A);
    assert_eq!(moved.as_slice()[length - 1], 0xFF);

    // Fill the whole region to exercise every page and read it back.
    for (index, byte) in moved.as_mut_slice().iter_mut().enumerate() {
        *byte = (index as u8).wrapping_mul(31).wrapping_add(7);
    }
    for (index, &byte) in moved.as_slice().iter().enumerate() {
        assert_eq!(byte, (index as u8).wrapping_mul(31).wrapping_add(7));
    }
}

#[test]
fn memory_rejects_zero_length_with_os_error_code() {
    let error = HostMemory::allocate(0).expect_err("zero-length allocation must fail");
    assert_ne!(error.code(), 0);
    let mapped = error.to_io_error();
    assert_eq!(mapped.raw_os_error(), Some(error.code() as i32));
}

#[test]
fn raw_memory_allocate_is_zeroed_and_releases() {
    let page = memory::page_size();
    let ptr = unsafe { memory::allocate_raw(page) }.expect("raw allocate");
    assert!(!ptr.is_null());

    let bytes = unsafe { std::slice::from_raw_parts_mut(ptr, page) };
    assert!(bytes.iter().all(|&b| b == 0));
    bytes[0] = 0x12;
    bytes[page - 1] = 0x34;
    assert_eq!(bytes[0], 0x12);
    assert_eq!(bytes[page - 1], 0x34);

    unsafe { memory::release_raw(ptr, page) };
}

#[test]
fn host_error_preserves_os_code_and_domain() {
    let error = HostError::new(87);
    assert_eq!(error.code(), 87);
    assert_eq!(
        error.domain(),
        if cfg!(windows) {
            ErrorDomain::Win32
        } else {
            ErrorDomain::Posix
        }
    );
    assert_eq!(error.to_io_error().raw_os_error(), Some(87));
    assert_eq!(std::io::Error::from(error).raw_os_error(), Some(87));

    let io_error = std::io::Error::from_raw_os_error(13);
    assert_eq!(HostError::from_io_error(&io_error).code(), 13);

    assert!(!format!("{error}").is_empty());
    assert_eq!(format!("{error:?}"), "HostError(87)");
}
