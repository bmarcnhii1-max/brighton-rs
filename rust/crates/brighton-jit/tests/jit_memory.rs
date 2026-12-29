use std::ptr;
use std::sync::atomic::{AtomicI32, Ordering};

use brighton_jit::jit::{
    brighton_flag_load, brighton_flag_store, brighton_jit_allocate, brighton_jit_invalidate,
    brighton_jit_release, clear_last_error, flag_load, flag_store, last_error, JitMode, JitRegion,
    EINVAL,
};

#[test]
fn allocates_writable_and_executable_aliases_sharing_writes() {
    let region = JitRegion::allocate(4096).expect("allocate JIT region");
    assert_eq!(region.mode(), JitMode::DualMapped);
    assert_eq!(region.len(), 4096);
    assert!(!region.is_empty());

    let executable = region.executable();
    let writable = region.writable();
    assert!(!executable.is_null());
    assert!(!writable.is_null());
    assert_ne!(executable, writable);

    region
        .write_bytes(0, &0x1234_5678u32.to_le_bytes())
        .expect("write start");
    region.write_bytes(4095, &[0xAB]).expect("write tail");

    // The executable alias observes the same pages as the writable alias.
    // SAFETY: offsets are within the allocation and both pointers are valid.
    unsafe {
        assert_eq!(*(executable as *const u32), 0x1234_5678);
        assert_eq!(*executable.add(4095), 0xAB);
        assert_eq!((writable as *const u32).read_unaligned(), 0x1234_5678);
    }
    region.release().expect("release JIT region");
}

#[test]
fn allocation_is_page_aligned_for_odd_sizes() {
    for &size in &[1usize, 4097, 64 * 1024 + 3] {
        let region = JitRegion::allocate(size).expect("allocate JIT region");
        let executable = region.executable() as usize;
        let writable = region.writable() as usize;
        assert_eq!(executable % 4096, 0, "executable alias alignment");
        assert_eq!(writable % 4096, 0, "writable alias alignment");
        assert_eq!(region.len(), size);
        // The last requested byte is accessible through both aliases.
        region.write_bytes(size - 1, &[0x5A]).expect("write last byte");
        // SAFETY: byte is inside the mapping.
        unsafe { assert_eq!(*region.executable().add(size - 1), 0x5A) };
    }
}

#[test]
fn raw_allocate_rejects_invalid_arguments_and_clears_outputs() {
    for size in [0usize, isize::MAX as usize + 1] {
        let mut writable = 1usize as *mut u8;
        let mut mode = JitMode::Rwx;
        clear_last_error();
        // SAFETY: valid output pointers; invalid size must be rejected.
        let result = unsafe { brighton_jit_allocate(size, &mut writable, &mut mode) };
        assert!(result.is_null());
        assert!(writable.is_null());
        assert_eq!(mode, JitMode::None);
        assert_eq!(last_error(), EINVAL);

        let mut writable = 1usize as *mut u8;
        // Missing output pointers are rejected and still clear the present one.
        // SAFETY: null output pointers are explicitly handled by the C API.
        let result = unsafe { brighton_jit_allocate(4096, &mut writable, ptr::null_mut()) };
        assert!(result.is_null());
        assert!(writable.is_null());
        assert_eq!(last_error(), EINVAL);

        let mut mode = JitMode::Rwx;
        // SAFETY: null output pointers are explicitly handled by the C API.
        let result = unsafe { brighton_jit_allocate(4096, ptr::null_mut(), &mut mode) };
        assert!(result.is_null());
        assert_eq!(mode, JitMode::None);
        assert_eq!(last_error(), EINVAL);
    }
}

#[test]
fn raw_allocate_invalidate_and_release_round_trip() {
    let size = 4096usize;
    let mut writable: *mut u8 = ptr::null_mut();
    let mut mode = JitMode::None;
    clear_last_error();
    // SAFETY: valid output pointers and a valid size.
    let executable = unsafe { brighton_jit_allocate(size, &mut writable, &mut mode) };
    assert!(!executable.is_null());
    assert!(!writable.is_null());
    assert_ne!(executable, writable);
    assert_eq!(mode, JitMode::DualMapped);
    assert_eq!(last_error(), 0);

    // SAFETY: both pointers are valid mappings and the write is in bounds.
    unsafe {
        writable.cast::<u32>().write_unaligned(0xDEAD_BEEF);
        brighton_jit_invalidate(executable, writable, 4);
        assert_eq!(executable.cast::<u32>().read_unaligned(), 0xDEAD_BEEF);
        // A zero-length invalidation is accepted.
        brighton_jit_invalidate(executable, writable, 0);
        assert_eq!(brighton_jit_release(executable, writable, size), 0);
    }
    // SAFETY: null pointers are treated as already released.
    assert_eq!(unsafe { brighton_jit_release(ptr::null_mut(), ptr::null_mut(), 0) }, 0);
}

#[test]
fn repeated_allocations_and_releases_do_not_leak() {
    for _ in 0..32 {
        let region = JitRegion::allocate(4096).expect("allocate JIT region");
        region.write_bytes(0, b"brighton").expect("write");
        region.release().expect("release");
    }
}

#[test]
fn region_bounds_are_checked_without_touching_memory() {
    let region = JitRegion::allocate(64).expect("allocate JIT region");
    assert!(region.write_bytes(65, &[0]).is_err());
    assert!(region.write_bytes(63, &[0, 1]).is_err());
    assert!(region.invalidate(60, 8).is_err());
    assert!(region.read_bytes(60, 8).is_err());
    assert!(region.executable_at(65).is_err());
    assert!(region.executable_at(64).is_ok());
    assert!(region.write_bytes(64, &[]).is_ok());
    assert_eq!(region.read_bytes(60, 4).unwrap(), vec![0, 0, 0, 0]);
}

#[test]
fn flag_helpers_use_atomic_acquire_release_semantics() {
    let atomic = AtomicI32::new(0);
    assert_eq!(flag_load(&atomic), 0);
    flag_store(&atomic, 1);
    assert_eq!(flag_load(&atomic), 1);
    // Raw pointer compatibility helpers operate on the same word.
    // SAFETY: atomic lives on this thread's stack for the whole call.
    unsafe {
        assert_eq!(brighton_flag_load(atomic.as_ptr()), 1);
        brighton_flag_store(atomic.as_ptr(), 7);
    }
    assert_eq!(flag_load(&atomic), 7);

    let shared = std::sync::Arc::new(AtomicI32::new(0));
    let worker_shared = std::sync::Arc::clone(&shared);
    let worker = std::thread::spawn(move || {
        while flag_load(&worker_shared) == 0 {
            std::thread::yield_now();
        }
        assert_eq!(flag_load(&worker_shared), 42);
        // SAFETY: `worker_shared` keeps the atomic alive until after the store.
        unsafe { brighton_flag_store(worker_shared.as_ptr(), 99) };
    });
    std::thread::sleep(std::time::Duration::from_millis(1));
    flag_store(&shared, 42);
    worker.join().unwrap();
    assert_eq!(shared.load(Ordering::Acquire), 99);
}

#[cfg(any(target_arch = "x86_64", target_arch = "x86"))]
#[test]
fn generated_x86_code_executes_from_jit_region() {
    assert_eq!(std::mem::size_of::<usize>(), std::mem::size_of::<*mut u8>());
    let region = JitRegion::allocate(4096).expect("allocate JIT region");
    // mov eax, 42; ret
    let code: [u8; 6] = [0xB8, 42, 0, 0, 0, 0xC3];
    region.write_bytes(0, &code).expect("write code");
    // SAFETY: bytes are the valid x86-64/x86 function above and the mapping
    // is executable; the signature matches the generated return.
    let function: extern "C" fn() -> u32 =
        unsafe { std::mem::transmute(region.executable()) };
    assert_eq!(function(), 42);
}

#[cfg(target_arch = "aarch64")]
#[test]
fn generated_aarch64_code_executes_from_jit_region() {
    let region = JitRegion::allocate(4096).expect("allocate JIT region");
    // movz w0, #42; ret
    let mut code = [0u8; 8];
    code[..4].copy_from_slice(&0x5280_0540u32.to_le_bytes());
    code[4..].copy_from_slice(&0xD65F_03C0u32.to_le_bytes());
    region.write_bytes(0, &code).expect("write code");
    // SAFETY: bytes are a valid aarch64 function returning 42 and the mapping
    // is executable.
    let function: extern "C" fn() -> u32 =
        unsafe { std::mem::transmute(region.executable()) };
    assert_eq!(function(), 42);
}
