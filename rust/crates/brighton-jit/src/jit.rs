//! Executable JIT memory allocation, cache invalidation and release,
//! ported from `core/jit/brighton_jit.c`.
//!
//! Windows and Linux return two aliases of the same pages: executable memory
//! that runs the code and a writable alias used to patch it. macOS/other Unix
//! returns one RWX mapping where both aliases are the same address.

use std::cell::Cell;
use std::io;
use std::ptr;
use std::sync::atomic::{AtomicI32, Ordering};

/// `errno` value used for invalid arguments (matches `EINVAL` on all hosts).
pub const EINVAL: i32 = 22;
/// `errno` value used for mapping failures (matches `EIO` on all hosts).
pub const EIO: i32 = 5;

thread_local! {
    /// Rust-side counterpart of the C `errno` that the raw entry points set.
    static LAST_ERROR: Cell<i32> = const { Cell::new(0) };
}

/// Last error code recorded by the current thread's raw JIT calls.
///
/// Mirrors the `errno` the C implementation leaves behind. A value of `0`
/// means the last call did not record an error.
pub fn last_error() -> i32 {
    LAST_ERROR.with(Cell::get)
}

/// Clears the current thread's recorded JIT error.
pub fn clear_last_error() {
    LAST_ERROR.with(|cell| cell.set(0));
}

fn set_last_error(code: i32) {
    LAST_ERROR.with(|cell| cell.set(code));
}

/// How [`brighton_jit_allocate`] obtained its memory, for logging.
#[repr(i32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum JitMode {
    /// No memory was allocated.
    None = 0,
    /// One read-write-execute mapping (macOS `MAP_JIT` without dual mapping).
    Rwx = 1,
    /// Separate RW and RX aliases of the same pages.
    DualMapped = 2,
}

impl Default for JitMode {
    fn default() -> Self {
        Self::None
    }
}

/// Whether a debugger is attached (the iOS `CS_DEBUGGED` check).
///
/// Only meaningful on Apple platforms; everywhere else there is no debugger
/// check so this returns `false`.
pub fn debugger_attached() -> bool {
    #[cfg(any(target_os = "macos", target_os = "ios"))]
    {
        platform::debugger_attached()
    }
    #[cfg(not(any(target_os = "macos", target_os = "ios")))]
    {
        false
    }
}

/// C ABI wrapper for [`debugger_attached`] (`brighton_jit.h`).
#[no_mangle]
pub extern "C" fn brighton_jit_debugger_attached() -> bool {
    debugger_attached()
}

/// Allocates `size` bytes of executable memory.
///
/// On success returns the execute address and stores the write alias in
/// `writable` and the allocation mode in `mode`. On failure returns null,
/// clears the outputs and records [`EINVAL`] (bad arguments) or [`EIO`] /
/// the OS error in [`last_error`].
///
/// # Safety
/// `writable` and `mode`, when non-null, must be valid pointers to writable
/// memory. When non-null the returned pointers must eventually be passed to
/// [`brighton_jit_release`] with the same `size`.
#[no_mangle]
pub unsafe extern "C" fn brighton_jit_allocate(
    size: usize,
    writable: *mut *mut u8,
    mode: *mut JitMode,
) -> *mut u8 {
    // SAFETY: checked for null before writing; callers promise the pointers are valid.
    if !writable.is_null() {
        unsafe { *writable = ptr::null_mut() };
    }
    // SAFETY: as above.
    if !mode.is_null() {
        unsafe { *mode = JitMode::None };
    }
    if writable.is_null()
        || mode.is_null()
        || size == 0
        || size > isize::MAX as usize
    {
        set_last_error(EINVAL);
        return ptr::null_mut();
    }

    // SAFETY: platform allocator only receives a validated non-zero size.
    match unsafe { platform::allocate(size) } {
        Ok((executable, write_alias)) => {
            // SAFETY: validated non-null pointers above.
            unsafe {
                *writable = write_alias;
                *mode = JitMode::DualMapped;
            }
            executable
        }
        Err(code) => {
            set_last_error(code);
            ptr::null_mut()
        }
    }
}

/// Makes newly written code visible to the instruction stream.
///
/// `length` may be zero; that is a no-op for cache flushing. On Windows and
/// non-coherent Unix targets this flushes/invalidates the instruction cache.
///
/// # Safety
/// `executable` and `writable` must point to mappings returned by
/// [`brighton_jit_allocate`], with at least `length` bytes accessible from
/// the passed offsets.
#[no_mangle]
pub unsafe extern "C" fn brighton_jit_invalidate(
    executable: *mut u8,
    writable: *mut u8,
    length: usize,
) {
    // SAFETY: caller guarantees the pointers/size describe valid mappings.
    unsafe { platform::invalidate(executable, writable, length) };
}

/// Releases memory returned by [`brighton_jit_allocate`].
///
/// Returns `0` on success and `-1` (with [`last_error`] set to `EIO`) when an
/// OS unmap fails. Null pointers are treated as already released.
///
/// # Safety
/// `executable`, `writable` and `size` must be exactly the values returned
/// by [`brighton_jit_allocate`], and the region must not be used afterwards.
#[no_mangle]
pub unsafe extern "C" fn brighton_jit_release(
    executable: *mut u8,
    writable: *mut u8,
    size: usize,
) -> i32 {
    // SAFETY: caller guarantees the pointers came from brighton_jit_allocate.
    match unsafe { platform::release(executable, writable, size) } {
        Ok(()) => 0,
        Err(code) => {
            set_last_error(code);
            -1
        }
    }
}

/// Acquire-load of a C flag word (`__atomic_load_n(..., ACQUIRE)`).
pub fn flag_load(flag: &AtomicI32) -> i32 {
    flag.load(Ordering::Acquire)
}

/// Release-store of a C flag word (`__atomic_store_n(..., RELEASE)`).
pub fn flag_store(flag: &AtomicI32, value: i32) {
    flag.store(value, Ordering::Release);
}

#[cfg(all(target_os = "macos"))]
extern "C" {
    fn pthread_jit_write_protect_np(enabled: i32);
}

/// Raw C-compatible acquire load of an `int32_t` flag.
///
/// # Safety
/// `flag` must be non-null, properly aligned and point to storage that is
/// valid for atomic access on all participating threads (e.g. an
/// `AtomicI32` or the Rust static backing the C flag).
#[no_mangle]
pub unsafe extern "C" fn brighton_flag_load(flag: *const i32) -> i32 {
    // SAFETY: AtomicI32 has the same layout/alignment as i32; caller
    // guarantees the pointer is valid for atomic access.
    let atomic = unsafe { &*(flag as *const AtomicI32) };
    atomic.load(Ordering::Acquire)
}

/// Raw C-compatible release store of an `int32_t` flag.
///
/// # Safety
/// Same requirements as [`brighton_flag_load`]; `flag` must point to mutable
/// storage valid for atomic access.
#[no_mangle]
pub unsafe extern "C" fn brighton_flag_store(flag: *mut i32, value: i32) {
    // SAFETY: AtomicI32 has the same layout/alignment as i32; caller
    // guarantees the pointer is valid for atomic access.
    let atomic = unsafe { &*(flag as *const AtomicI32) };
    atomic.store(value, Ordering::Release);
}

/// A safely owned executable JIT region returned by [`JitRegion::allocate`].
///
/// The region keeps both aliases alive and automatically releases them when
/// dropped. Code is written through [`write_bytes`](Self::write_bytes) and
/// executed through [`executable`](Self::executable).
#[derive(Debug)]
pub struct JitRegion {
    executable: *mut u8,
    writable: *mut u8,
    size: usize,
    mode: JitMode,
}

// SAFETY: the mappings are process-wide pages; raw pointer access is exposed
// only through methods that uphold the aliasing rules of the host mapping.
unsafe impl Send for JitRegion {}
unsafe impl Sync for JitRegion {}

impl JitRegion {
    /// Allocates a new executable region of `size` bytes.
    ///
    /// `size` must be non-zero and at most `isize::MAX`.
    pub fn allocate(size: usize) -> io::Result<Self> {
        let mut writable: *mut u8 = ptr::null_mut();
        let mut mode = JitMode::None;
        // SAFETY: both output pointers point to valid local storage.
        let executable = unsafe { brighton_jit_allocate(size, &mut writable, &mut mode) };
        if executable.is_null() {
            return Err(io::Error::from_raw_os_error(last_error()));
        }
        Ok(Self {
            executable,
            writable,
            size,
            mode,
        })
    }

    /// Size in bytes passed to [`allocate`](Self::allocate).
    pub fn len(&self) -> usize {
        self.size
    }

    /// Always false: zero-sized regions are rejected by `allocate`.
    pub fn is_empty(&self) -> bool {
        self.size == 0
    }

    /// Allocation mode recorded by the allocator.
    pub fn mode(&self) -> JitMode {
        self.mode
    }

    /// Raw pointer where the generated code is executed.
    pub fn executable(&self) -> *mut u8 {
        self.executable
    }

    /// Raw pointer where generated code is written.
    pub fn writable(&self) -> *mut u8 {
        self.writable
    }

    /// Returns the executable pointer at `offset`, or an error if out of bounds.
    pub fn executable_at(&self, offset: usize) -> io::Result<*mut u8> {
        if offset > self.size {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "JIT offset out of bounds",
            ));
        }
        Ok(self.executable.wrapping_add(offset))
    }

    /// Invalidates the instruction cache for `offset..offset+length`.
    pub fn invalidate(&self, offset: usize, length: usize) -> io::Result<()> {
        let end = offset.checked_add(length).ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidInput, "JIT range overflow")
        })?;
        if end > self.size {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "JIT range out of bounds",
            ));
        }
        // SAFETY: range lies within the mappings owned by this region.
        unsafe {
            brighton_jit_invalidate(
                self.executable.add(offset),
                self.writable.add(offset),
                length,
            );
        }
        Ok(())
    }

    /// Copies `bytes` to the writable alias at `offset` and flushes caches.
    pub fn write_bytes(&self, offset: usize, bytes: &[u8]) -> io::Result<()> {
        let end = offset.checked_add(bytes.len()).ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidInput, "JIT write overflow")
        })?;
        if end > self.size {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "JIT write out of bounds",
            ));
        }
        if !bytes.is_empty() {
            // macOS arm64 MAP_JIT pages are execute-only until the current
            // thread switches them writable.
            #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
            unsafe {
                pthread_jit_write_protect_np(0);
            }
            // SAFETY: bounds checked; destination is the writable alias of
            // this region and does not overlap the source slice.
            unsafe {
                ptr::copy_nonoverlapping(bytes.as_ptr(), self.writable.add(offset), bytes.len());
            }
            #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
            unsafe {
                pthread_jit_write_protect_np(1);
            }
        }
        self.invalidate(offset, bytes.len())
    }

    /// Reads `len` bytes from the writable alias at `offset`.
    pub fn read_bytes(&self, offset: usize, len: usize) -> io::Result<Vec<u8>> {
        let end = offset.checked_add(len).ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidInput, "JIT read overflow")
        })?;
        if end > self.size {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "JIT read out of bounds",
            ));
        }
        let mut out = vec![0u8; len];
        if len != 0 {
            // SAFETY: bounds checked; source is the writable alias of this region.
            unsafe {
                ptr::copy_nonoverlapping(self.writable.add(offset), out.as_mut_ptr(), len);
            }
        }
        Ok(out)
    }

    /// Explicitly releases the region, reporting any OS unmap failure.
    pub fn release(mut self) -> io::Result<()> {
        let result = self.release_inner();
        if result.is_ok() {
            self.executable = ptr::null_mut();
            self.writable = ptr::null_mut();
            self.size = 0;
        }
        result
    }

    fn release_inner(&mut self) -> io::Result<()> {
        if self.executable.is_null() && self.writable.is_null() {
            return Ok(());
        }
        // SAFETY: pointers/size are those returned by the allocator and have
        // not been released yet.
        let status = unsafe { brighton_jit_release(self.executable, self.writable, self.size) };
        self.executable = ptr::null_mut();
        self.writable = ptr::null_mut();
        self.size = 0;
        if status == 0 {
            Ok(())
        } else {
            Err(io::Error::from_raw_os_error(last_error()))
        }
    }
}

impl Drop for JitRegion {
    fn drop(&mut self) {
        let _ = self.release_inner();
    }
}

#[cfg(windows)]
mod platform {
    use super::*;
    use std::ffi::c_void;

    type Handle = *mut c_void;

    const INVALID_HANDLE_VALUE: Handle = -1isize as Handle;
    const PAGE_EXECUTE_READWRITE: u32 = 0x40;
    const FILE_MAP_WRITE: u32 = 0x0002;
    const FILE_MAP_READ: u32 = 0x0004;
    const FILE_MAP_EXECUTE: u32 = 0x0020;

    extern "system" {
        fn CreateFileMappingW(
            h_file: Handle,
            lp_file_mapping_attributes: *mut c_void,
            fl_protect: u32,
            dw_maximum_size_high: u32,
            dw_maximum_size_low: u32,
            lp_name: *const u16,
        ) -> Handle;
        fn MapViewOfFile(
            h_file_mapping_object: Handle,
            dw_desired_access: u32,
            dw_file_offset_high: u32,
            dw_file_offset_low: u32,
            dw_number_of_bytes_to_map: usize,
        ) -> *mut c_void;
        fn UnmapViewOfFile(lp_base_address: *const c_void) -> i32;
        fn CloseHandle(h_object: Handle) -> i32;
        fn GetLastError() -> u32;
        fn SetLastError(dw_err_code: u32);
        fn FlushInstructionCache(
            h_process: Handle,
            lp_base_address: *const c_void,
            dw_size: usize,
        ) -> i32;
        fn GetCurrentProcess() -> Handle;
    }

    pub(super) unsafe fn allocate(
        size: usize,
    ) -> Result<(*mut u8, *mut u8), i32> {
        let length = size as u64;
        // SAFETY: INVALID_HANDLE_VALUE requests an anonymous pagefile-backed
        // section; arguments follow the Win32 mapping contract.
        let mapping = unsafe {
            CreateFileMappingW(
                INVALID_HANDLE_VALUE,
                ptr::null_mut(),
                PAGE_EXECUTE_READWRITE,
                (length >> 32) as u32,
                length as u32,
                ptr::null(),
            )
        };
        if mapping.is_null() {
            // SAFETY: no arguments, always safe.
            let error = unsafe { GetLastError() };
            eprintln!(
                "[brighton-jit] shared mapping failed: Windows error {}",
                error
            );
            return Err(EIO);
        }

        // SAFETY: `mapping` is a valid section handle; size was validated.
        let write_view = unsafe { MapViewOfFile(mapping, FILE_MAP_WRITE, 0, 0, size) };
        let execute_view = if write_view.is_null() {
            ptr::null_mut()
        } else {
            // SAFETY: `mapping` is still open at this point.
            unsafe {
                MapViewOfFile(
                    mapping,
                    FILE_MAP_READ | FILE_MAP_EXECUTE,
                    0,
                    0,
                    size,
                )
            }
        };
        // SAFETY: no arguments, always safe.
        let error = if execute_view.is_null() {
            unsafe { GetLastError() }
        } else {
            0
        };
        // SAFETY: `mapping` was created above and is no longer needed after
        // the views are mapped.
        unsafe { CloseHandle(mapping) };

        if !execute_view.is_null() {
            return Ok((execute_view as *mut u8, write_view as *mut u8));
        }
        if !write_view.is_null() {
            // SAFETY: `write_view` is a view returned by MapViewOfFile.
            unsafe { UnmapViewOfFile(write_view as *const c_void) };
        }
        // Preserve the mapping error like the C implementation's SetLastError.
        // SAFETY: no arguments, always safe.
        unsafe { SetLastError(error) };
        eprintln!(
            "[brighton-jit] shared mapping failed: Windows error {}",
            error
        );
        Err(EIO)
    }

    pub(super) unsafe fn invalidate(
        executable: *mut u8,
        _writable: *mut u8,
        length: usize,
    ) {
        if length == 0 {
            return;
        }
        // SAFETY: executable/size describe a mapped region owned by caller.
        let flushed = unsafe {
            FlushInstructionCache(GetCurrentProcess(), executable as *const c_void, length)
        };
        if flushed == 0 {
            // SAFETY: no arguments, always safe.
            let error = unsafe { GetLastError() };
            eprintln!(
                "[brighton-jit] instruction cache flush failed: Windows error {}",
                error
            );
        }
    }

    pub(super) unsafe fn release(
        executable: *mut u8,
        writable: *mut u8,
        _size: usize,
    ) -> Result<(), i32> {
        // SAFETY: caller guarantees views came from MapViewOfFile / the
        // null/aliased cases match the C release semantics.
        let writable_released = writable.is_null()
            || writable == executable
            || unsafe { UnmapViewOfFile(writable as *const c_void) } != 0;
        // SAFETY: as above.
        let executable_released =
            executable.is_null() || unsafe { UnmapViewOfFile(executable as *const c_void) } != 0;
        if !writable_released || !executable_released {
            Err(EIO)
        } else {
            Ok(())
        }
    }
}

#[cfg(all(unix, any(target_os = "linux", target_os = "android")))]
mod platform {
    use super::*;
    use std::ffi::{c_char, c_int, c_long, c_void};

    const PROT_READ: c_int = 1;
    const PROT_WRITE: c_int = 2;
    const PROT_EXEC: c_int = 4;
    const MAP_SHARED: c_int = 0x01;
    const MAP_FAILED: *mut c_void = !0usize as *mut c_void;
    const MFD_CLOEXEC: c_int = 0x0001;

    #[cfg(target_arch = "x86_64")]
    const SYS_MEMFD_CREATE: c_long = 319;
    #[cfg(target_arch = "x86")]
    const SYS_MEMFD_CREATE: c_long = 356;
    #[cfg(target_arch = "aarch64")]
    const SYS_MEMFD_CREATE: c_long = 279;
    #[cfg(target_arch = "arm")]
    const SYS_MEMFD_CREATE: c_long = 385;
    #[cfg(target_arch = "riscv64")]
    const SYS_MEMFD_CREATE: c_long = 279;
    #[cfg(target_arch = "loongarch64")]
    const SYS_MEMFD_CREATE: c_long = 279;
    #[cfg(not(any(
        target_arch = "x86_64",
        target_arch = "x86",
        target_arch = "aarch64",
        target_arch = "arm",
        target_arch = "riscv64",
        target_arch = "loongarch64"
    )))]
    const SYS_MEMFD_CREATE: c_long = 279;

    extern "C" {
        fn syscall(number: c_long, ...) -> c_long;
        fn mmap(
            addr: *mut c_void,
            length: usize,
            prot: c_int,
            flags: c_int,
            fd: c_int,
            offset: isize,
        ) -> *mut c_void;
        fn munmap(addr: *mut c_void, length: usize) -> c_int;
        fn ftruncate(fd: c_int, length: isize) -> c_int;
        fn close(fd: c_int) -> c_int;
    }

    fn os_errno() -> i32 {
        io::Error::last_os_error().raw_os_error().unwrap_or(0)
    }

    pub(super) unsafe fn allocate(size: usize) -> Result<(*mut u8, *mut u8), i32> {
        let name = b"brighton-jit\0";
        // SAFETY: name is a valid NUL-terminated C string; variadic argument
        // types follow the SYS_memfd_create syscall ABI.
        let fd = unsafe {
            syscall(
                SYS_MEMFD_CREATE,
                name.as_ptr() as *const c_char,
                MFD_CLOEXEC,
            ) as c_int
        };
        if fd < 0 {
            let error = os_errno();
            eprintln!("[brighton-jit] memfd_create failed: {}", error);
            return Err(error);
        }

        let mut write_mapping = MAP_FAILED;
        let mut execute_mapping = MAP_FAILED;
        let ok = {
            // SAFETY: fd is a fresh memfd and size fits isize.
            if unsafe { ftruncate(fd, size as isize) } == 0 {
                // SAFETY: private shared memfd mapping with explicit flags.
                write_mapping = unsafe {
                    mmap(
                        ptr::null_mut(),
                        size,
                        PROT_READ | PROT_WRITE,
                        MAP_SHARED,
                        fd,
                        0,
                    )
                };
                if write_mapping != MAP_FAILED {
                    // SAFETY: mapping the same fd a second time as RX.
                    execute_mapping = unsafe {
                        mmap(ptr::null_mut(), size, PROT_READ | PROT_EXEC, MAP_SHARED, fd, 0)
                    };
                    execute_mapping != MAP_FAILED
                } else {
                    false
                }
            } else {
                false
            }
        };

        if ok {
            // SAFETY: fd is no longer needed once both mappings exist.
            unsafe { close(fd) };
            return Ok((execute_mapping as *mut u8, write_mapping as *mut u8));
        }

        let saved_errno = os_errno();
        if write_mapping != MAP_FAILED {
            // SAFETY: mapping was returned by mmap above.
            unsafe { munmap(write_mapping, size) };
        }
        // SAFETY: fd is still open on the failure path.
        unsafe { close(fd) };
        eprintln!("[brighton-jit] shared mapping failed: {}", saved_errno);
        Err(saved_errno)
    }

    /// Cleans data and invalidates instruction caches for both aliases. The
    /// Android linker does not export `__clear_cache`, so issue the aarch64
    /// cache maintenance instructions directly (same as `brighton_jit.c`).
    #[cfg(target_arch = "aarch64")]
    unsafe fn clear_cache(executable: *mut u8, writable: *mut u8, length: usize) {
        use std::sync::atomic::AtomicU64;
        static CACHED_CTR: AtomicU64 = AtomicU64::new(0);
        let mut ctr = CACHED_CTR.load(Ordering::Relaxed);
        if ctr == 0 {
            // SAFETY: CTR_EL0 is readable from EL0 on Linux/Android aarch64.
            unsafe {
                core::arch::asm!("mrs {ctr}, ctr_el0", ctr = out(reg) ctr, options(nomem, nostack));
            }
            CACHED_CTR.store(ctr, Ordering::Relaxed);
        }
        let data_line = 4usize << ((ctr >> 16) & 0xF) as usize;
        let code_line = 4usize << (ctr & 0xF) as usize;
        if ctr & (1 << 28) == 0 {
            let end = writable as usize + length;
            let mut line = writable as usize & !(data_line - 1);
            while line < end {
                // SAFETY: dc cvau cleans the data cache line at `line`.
                unsafe {
                    core::arch::asm!("dc cvau, {line}", line = in(reg) line, options(nostack));
                }
                line += data_line;
            }
        }
        // SAFETY: barriers order the cache maintenance operations.
        unsafe {
            core::arch::asm!("dsb ish", options(nostack));
        }
        if ctr & (1 << 29) == 0 {
            let end = executable as usize + length;
            let mut line = executable as usize & !(code_line - 1);
            while line < end {
                // SAFETY: ic ivau invalidates the instruction cache line at `line`.
                unsafe {
                    core::arch::asm!("ic ivau, {line}", line = in(reg) line, options(nostack));
                }
                line += code_line;
            }
            // SAFETY: barrier before the instruction sync.
            unsafe {
                core::arch::asm!("dsb ish", options(nostack));
            }
        }
        // SAFETY: isb flushes the pipeline after cache invalidation.
        unsafe {
            core::arch::asm!("isb", options(nostack));
        }
    }

    pub(super) unsafe fn invalidate(
        executable: *mut u8,
        writable: *mut u8,
        length: usize,
    ) {
        if length == 0 {
            return;
        }
        #[cfg(target_arch = "aarch64")]
        {
            // SAFETY: both ranges belong to the caller's mapped region.
            unsafe { clear_cache(executable, writable, length) };
        }
        #[cfg(target_arch = "arm")]
        {
            extern "C" {
                fn __clear_cache(start: *mut c_char, end: *mut c_char);
            }
            // SAFETY: both ranges belong to the caller's mapped region; the
            // helper cleans/invalidates the data and instruction caches.
            unsafe {
                __clear_cache(
                    writable as *mut c_char,
                    writable.add(length) as *mut c_char,
                );
                if executable != writable {
                    __clear_cache(
                        executable as *mut c_char,
                        executable.add(length) as *mut c_char,
                    );
                }
            }
        }
        #[cfg(not(any(target_arch = "aarch64", target_arch = "arm")))]
        {
            // x86/x86_64 have coherent instruction caches; a compiler/atomic
            // fence is enough to order the stores before execution.
            let _ = (executable, writable);
            std::sync::atomic::fence(Ordering::SeqCst);
        }
    }

    pub(super) unsafe fn release(
        executable: *mut u8,
        writable: *mut u8,
        size: usize,
    ) -> Result<(), i32> {
        let mut saved_errno = 0;
        if !writable.is_null() && writable != executable {
            // SAFETY: writable is a mapping owned by caller.
            if unsafe { munmap(writable as *mut c_void, size) } != 0 {
                saved_errno = os_errno();
            }
        }
        if !executable.is_null() {
            // SAFETY: executable is a mapping owned by caller.
            if unsafe { munmap(executable as *mut c_void, size) } != 0 && saved_errno == 0 {
                saved_errno = os_errno();
            }
        }
        if saved_errno != 0 {
            Err(saved_errno)
        } else {
            Ok(())
        }
    }
}

#[cfg(all(unix, not(any(target_os = "linux", target_os = "android"))))]
mod platform {
    use super::*;
    use std::ffi::{c_char, c_int, c_void};

    const PROT_READ: c_int = 1;
    const PROT_WRITE: c_int = 2;
    const PROT_EXEC: c_int = 4;
    const MAP_PRIVATE: c_int = 0x0002;
    const MAP_ANON: c_int = if cfg!(any(target_os = "macos", target_os = "ios")) {
        0x1000
    } else {
        0x1000
    };
    const MAP_JIT: c_int = 0x0800;
    const MAP_FAILED: *mut c_void = !0usize as *mut c_void;

    extern "C" {
        fn mmap(
            addr: *mut c_void,
            length: usize,
            prot: c_int,
            flags: c_int,
            fd: c_int,
            offset: isize,
        ) -> *mut c_void;
        fn munmap(addr: *mut c_void, length: usize) -> c_int;
    }

    #[cfg(any(target_os = "macos", target_os = "ios"))]
    extern "C" {
        fn sys_icache_invalidate(start: *mut c_void, len: usize);
    }

    #[cfg(any(target_os = "macos", target_os = "ios"))]
    extern "C" {
        fn csops(pid: c_int, ops: u32, useraddr: *mut c_void, usersize: usize) -> c_int;
        fn getpid() -> c_int;
    }

    pub(super) fn debugger_attached() -> bool {
        #[cfg(any(target_os = "macos", target_os = "ios"))]
        {
            const CS_DEBUGGED: u32 = 0x1000_0000;
            let mut flags: u32 = 0;
            // SAFETY: flags is a valid out buffer of the given size.
            let status = unsafe {
                csops(
                    getpid(),
                    0,
                    &mut flags as *mut u32 as *mut c_void,
                    std::mem::size_of::<u32>(),
                )
            };
            status == 0 && (flags & CS_DEBUGGED) != 0
        }
        #[cfg(not(any(target_os = "macos", target_os = "ios")))]
        {
            false
        }
    }

    fn os_errno() -> i32 {
        io::Error::last_os_error().raw_os_error().unwrap_or(0)
    }

    pub(super) unsafe fn allocate(size: usize) -> Result<(*mut u8, *mut u8), i32> {
        let mut flags = MAP_PRIVATE | MAP_ANON;
        #[cfg(any(target_os = "macos", target_os = "ios"))]
        {
            flags |= MAP_JIT;
        }
        // SAFETY: anonymous private mapping with RWX permissions.
        let rwx = unsafe {
            mmap(
                ptr::null_mut(),
                size,
                PROT_READ | PROT_WRITE | PROT_EXEC,
                flags,
                -1,
                0,
            )
        };
        if rwx == MAP_FAILED {
            let error = os_errno();
            eprintln!("[brighton-jit] RWX MAP_JIT refused (errno {})", error);
            return Err(error);
        }
        eprintln!(
            "[brighton-jit] RWX MAP_JIT region at {:p}, {} bytes",
            rwx, size
        );
        Ok((rwx as *mut u8, rwx as *mut u8))
    }

    pub(super) unsafe fn invalidate(
        executable: *mut u8,
        writable: *mut u8,
        length: usize,
    ) {
        #[cfg(any(target_os = "macos", target_os = "ios"))]
        {
            let _ = writable;
            // SAFETY: range lies in caller's mapped region; length 0 allowed.
            unsafe { sys_icache_invalidate(executable as *mut c_void, length) };
        }
        #[cfg(not(any(target_os = "macos", target_os = "ios")))]
        {
            #[cfg(any(target_arch = "aarch64", target_arch = "arm"))]
            {
                if length == 0 {
                    return;
                }
                extern "C" {
                    fn __clear_cache(start: *mut c_char, end: *mut c_char);
                }
                // SAFETY: caller owns the mapped range.
                unsafe {
                    __clear_cache(
                        writable as *mut c_char,
                        writable.add(length) as *mut c_char,
                    );
                    if executable != writable {
                        __clear_cache(
                            executable as *mut c_char,
                            executable.add(length) as *mut c_char,
                        );
                    }
                }
            }
            #[cfg(not(any(target_arch = "aarch64", target_arch = "arm")))]
            {
                let _ = (executable, writable, length);
                std::sync::atomic::fence(Ordering::SeqCst);
            }
        }
    }

    pub(super) unsafe fn release(
        executable: *mut u8,
        writable: *mut u8,
        size: usize,
    ) -> Result<(), i32> {
        let mut saved_errno = 0;
        if !writable.is_null() && writable != executable {
            // SAFETY: writable is a mapping owned by caller.
            if unsafe { munmap(writable as *mut c_void, size) } != 0 {
                saved_errno = os_errno();
            }
        }
        if !executable.is_null() {
            // SAFETY: executable is a mapping owned by caller.
            if unsafe { munmap(executable as *mut c_void, size) } != 0 && saved_errno == 0 {
                saved_errno = os_errno();
            }
        }
        if saved_errno != 0 {
            Err(saved_errno)
        } else {
            Ok(())
        }
    }
}

#[cfg(not(any(windows, unix)))]
compile_error!("brighton-jit supports only Windows and Unix hosts");
