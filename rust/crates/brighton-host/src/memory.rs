//! Anonymous host memory with a stable base pointer.
//!
//! Port of `core/host/brighton_host_memory.c`.

use std::ptr::NonNull;
use std::slice;

use crate::error::HostError;
#[cfg(windows)]
use crate::sys::windows;
#[cfg(unix)]
use crate::sys::unix;

/// Returns the host OS page size in bytes.
pub fn page_size() -> usize {
    #[cfg(windows)]
    {
        let mut info = std::mem::MaybeUninit::<windows::SystemInfo>::uninit();
        // SAFETY: GetSystemInfo initializes the SYSTEM_INFO it is passed.
        let info = unsafe {
            windows::GetSystemInfo(info.as_mut_ptr());
            info.assume_init()
        };
        info.page_size as usize
    }
    #[cfg(unix)]
    {
        // SAFETY: getpagesize has no preconditions.
        unsafe { unix::getpagesize() as usize }
    }
    #[cfg(not(any(windows, unix)))]
    {
        compile_error!("brighton-host supports only Windows and Unix hosts")
    }
}

/// Low-level allocation matching `brighton_host_memory_allocate`.
///
/// Returns a non-null pointer to `size` zero-initialized writable bytes, or
/// the platform error code. The pointer stays valid until [`release_raw`].
///
/// # Safety
///
/// The returned pointer must eventually be passed to [`release_raw`] with the
/// same `size`; releasing it twice or accessing it afterwards is undefined.
pub unsafe fn allocate_raw(size: usize) -> Result<*mut u8, HostError> {
    #[cfg(windows)]
    {
        // SAFETY: null asks the OS to choose the address; size is passed through.
        let bytes = unsafe {
            windows::VirtualAlloc(
                std::ptr::null_mut(),
                size,
                windows::MEM_RESERVE | windows::MEM_COMMIT,
                windows::PAGE_READWRITE,
            )
        };
        if bytes.is_null() {
            Err(windows::last_error())
        } else {
            Ok(bytes.cast::<u8>())
        }
    }
    #[cfg(unix)]
    {
        // SAFETY: anonymous private mapping, no file descriptor or address hint.
        let bytes = unsafe {
            unix::mmap(
                std::ptr::null_mut(),
                size,
                unix::PROT_READ | unix::PROT_WRITE,
                unix::MAP_PRIVATE | unix::MAP_ANONYMOUS,
                -1,
                0,
            )
        };
        if bytes == unix::MAP_FAILED {
            Err(unix::last_error())
        } else {
            Ok(bytes.cast::<u8>())
        }
    }
}

/// Low-level release matching `brighton_host_memory_release`.
///
/// # Safety
///
/// `ptr` must have come from [`allocate_raw`] for the same `size`, and must
/// not be used afterwards.
pub unsafe fn release_raw(ptr: *mut u8, size: usize) {
    #[cfg(windows)]
    {
        let _ = size; // VirtualFree(MEM_RELEASE) requires a zero size.
        // SAFETY: caller guarantees `ptr` is a live VirtualAlloc allocation.
        let _ = unsafe { windows::VirtualFree(ptr.cast(), 0, windows::MEM_RELEASE) };
    }
    #[cfg(unix)]
    {
        // SAFETY: caller guarantees `ptr`/`size` describe a live mmap region.
        let _ = unsafe { unix::munmap(ptr.cast(), size) };
    }
}

/// An owned anonymous host memory reservation.
///
/// The base pointer is stable for the lifetime of the value (including moves
/// of the [`HostMemory`] handle itself), pages are zero-initialized on first
/// use, and the mapping is released on drop.
pub struct HostMemory {
    ptr: NonNull<u8>,
    len: usize,
}

// The allocation is plain OS memory; safe access goes through slices/pointers
// whose aliasing rules are enforced by Rust.
unsafe impl Send for HostMemory {}
unsafe impl Sync for HostMemory {}

impl HostMemory {
    /// Reserves `len` zero-initialized, writable, anonymous bytes.
    ///
    /// A zero length is rejected by the OS, matching the C layer.
    pub fn allocate(len: usize) -> Result<Self, HostError> {
        // SAFETY: allocation has no pointer preconditions.
        let ptr = unsafe { allocate_raw(len)? };
        // SAFETY: allocate_raw only returns Ok for a non-null mapping.
        let ptr = unsafe { NonNull::new_unchecked(ptr) };
        Ok(Self { ptr, len })
    }

    /// Length in bytes requested at allocation time.
    pub fn len(&self) -> usize {
        self.len
    }

    /// Always false for a live reservation; success requires non-zero length.
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Stable base pointer.
    pub fn as_ptr(&self) -> *const u8 {
        self.ptr.as_ptr()
    }

    /// Stable mutable base pointer.
    pub fn as_mut_ptr(&mut self) -> *mut u8 {
        self.ptr.as_ptr()
    }

    /// Views the reservation as a byte slice.
    pub fn as_slice(&self) -> &[u8] {
        // SAFETY: ptr is valid for len bytes for the lifetime of self.
        unsafe { slice::from_raw_parts(self.ptr.as_ptr(), self.len) }
    }

    /// Views the reservation as a mutable byte slice.
    pub fn as_mut_slice(&mut self) -> &mut [u8] {
        // SAFETY: ptr is valid for len writable bytes and &mut self is unique.
        unsafe { slice::from_raw_parts_mut(self.ptr.as_ptr(), self.len) }
    }
}

impl Drop for HostMemory {
    fn drop(&mut self) {
        // SAFETY: ptr/len came from allocate_raw and is released exactly once.
        unsafe { release_raw(self.ptr.as_ptr(), self.len) };
    }
}

impl std::fmt::Debug for HostMemory {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HostMemory")
            .field("ptr", &self.ptr)
            .field("len", &self.len)
            .finish()
    }
}
