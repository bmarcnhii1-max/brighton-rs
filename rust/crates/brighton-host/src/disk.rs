//! Sector-aligned memory-mapped disk images.
//!
//! Port of `core/host/brighton_host_disk.c`.
//!
//! Persistent disks map the file read/write and shared (writes reach the file);
//! non-persistent disks map a private, writable copy of the file (writes stay
//! in host memory), matching `MAP_SHARED`/`MAP_PRIVATE` on Unix and
//! `PAGE_READWRITE`/`PAGE_WRITECOPY` with `FILE_MAP_WRITE`/`FILE_MAP_COPY` on
//! Windows.

use std::fmt;
use std::io;
use std::path::Path;
use std::ptr::NonNull;
use std::slice;

use crate::error::HostError;

#[cfg(unix)]
use std::fs::File;

/// Largest disk image the host layer will map (16 GiB).
pub const MAXIMUM_DISK_SIZE: u64 = 16 << 30;
/// Disk sizes must be a non-zero multiple of this many bytes.
pub const SECTOR_SIZE: u64 = 512;

/// Status codes returned by the C `brighton_host_disk_*` API.
pub const DISK_OK: u8 = 0;
pub const DISK_INVALID: u8 = 1;
pub const DISK_IO: u8 = 2;

/// Returns the maximum supported disk image size.
pub fn maximum_size() -> u64 {
    MAXIMUM_DISK_SIZE
}

fn valid_size(size: u64) -> bool {
    size != 0
        && size <= MAXIMUM_DISK_SIZE
        && size <= usize::MAX as u64
        && size % SECTOR_SIZE == 0
}

/// Why opening or flushing a host disk failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiskError {
    /// The file is not a regular, non-reparse, sector-aligned file of at most
    /// 16 GiB (`BRIGHTON_HOST_DISK_INVALID`; no OS error code is set).
    Invalid,
    /// An OS call failed; carries its Win32 error / errno
    /// (`BRIGHTON_HOST_DISK_IO`).
    Io(HostError),
}

impl DiskError {
    /// The C status code (`BRIGHTON_HOST_DISK_*`).
    pub fn status(self) -> u8 {
        match self {
            Self::Invalid => DISK_INVALID,
            Self::Io(_) => DISK_IO,
        }
    }

    /// The raw OS error code, or zero for [`DiskError::Invalid`].
    pub fn code(self) -> u32 {
        match self {
            Self::Invalid => 0,
            Self::Io(error) => error.code(),
        }
    }

    /// The inner host error, if this was an I/O failure.
    pub fn host_error(self) -> Option<HostError> {
        match self {
            Self::Invalid => None,
            Self::Io(error) => Some(error),
        }
    }
}

impl fmt::Display for DiskError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Invalid => {
                write!(f, "mapped disk must be a sector-aligned regular file of at most 16 GiB")
            }
            Self::Io(error) => write!(f, "{error}"),
        }
    }
}

impl std::error::Error for DiskError {}

impl From<DiskError> for io::Error {
    fn from(error: DiskError) -> io::Error {
        match error {
            DiskError::Invalid => io::Error::new(io::ErrorKind::InvalidInput, error.to_string()),
            DiskError::Io(host) => host.into(),
        }
    }
}

/// An owned memory-mapped disk image.
///
/// Dropping the disk unmaps the view and closes the underlying file handle,
/// mirroring `brighton_host_disk_close`.
pub struct HostDisk {
    ptr: NonNull<u8>,
    size: usize,
    persistent: bool,
    #[cfg(windows)]
    handle: crate::sys::windows::Handle,
    #[cfg(unix)]
    file: File,
}

// The mapping and handle can be moved or shared between threads; mutation
// requires &mut self and flushing is read-only state.
unsafe impl Send for HostDisk {}
unsafe impl Sync for HostDisk {}

impl HostDisk {
    /// Opens and maps a disk image.
    ///
    /// Returns [`DiskError::Invalid`] unless the path names a regular file with
    /// a size in `512..=16 GiB` divisible by 512 bytes. With `persistent`
    /// true, writes go to the file and must be committed with [`flush`]; with
    /// false, the mapping is a private copy.
    pub fn open<P: AsRef<Path>>(path: P, persistent: bool) -> Result<Self, DiskError> {
        let path = path.as_ref();
        #[cfg(windows)]
        {
            Self::open_windows(path, persistent)
        }
        #[cfg(unix)]
        {
            Self::open_unix(path, persistent)
        }
    }

    /// Size of the mapped disk in bytes.
    pub fn size(&self) -> usize {
        self.size
    }

    /// Size of the mapped disk in bytes (alias for [`size`](Self::size)).
    pub fn len(&self) -> usize {
        self.size
    }

    /// A valid disk is never empty.
    pub fn is_empty(&self) -> bool {
        self.size == 0
    }

    /// Whether writes are shared with the backing file.
    pub fn persistent(&self) -> bool {
        self.persistent
    }

    /// Stable base pointer of the mapping.
    pub fn as_ptr(&self) -> *const u8 {
        self.ptr.as_ptr()
    }

    /// Stable mutable base pointer of the mapping.
    pub fn as_mut_ptr(&mut self) -> *mut u8 {
        self.ptr.as_ptr()
    }

    /// Views the whole mapping as bytes.
    pub fn as_slice(&self) -> &[u8] {
        // SAFETY: ptr is valid for size bytes for the lifetime of self.
        unsafe { slice::from_raw_parts(self.ptr.as_ptr(), self.size) }
    }

    /// Views the whole mapping as mutable bytes.
    pub fn as_mut_slice(&mut self) -> &mut [u8] {
        // SAFETY: ptr is valid for size writable bytes; &mut self is unique.
        unsafe { slice::from_raw_parts_mut(self.ptr.as_ptr(), self.size) }
    }

    /// Commits a persistent mapping to disk.
    ///
    /// This is a no-op returning `Ok(())` for non-persistent disks, matching
    /// the C layer. For persistent disks it flushes the mapped view and then
    /// the backing file handle.
    pub fn flush(&self) -> Result<(), DiskError> {
        #[cfg(windows)]
        {
            use crate::sys::windows::{self, Handle};
            if !self.persistent {
                return Ok(());
            }
            // SAFETY: ptr/size describe the live mapped view.
            let view_ok =
                unsafe { windows::FlushViewOfFile(self.ptr.as_ptr().cast(), self.size) };
            if view_ok == 0 {
                return Err(DiskError::Io(windows::last_error()));
            }
            // SAFETY: handle is a live file handle owned by this disk.
            let file_ok = unsafe { windows::FlushFileBuffers(self.handle as Handle) };
            if file_ok == 0 {
                return Err(DiskError::Io(windows::last_error()));
            }
            Ok(())
        }
        #[cfg(unix)]
        {
            use crate::sys::unix;
            if !self.persistent {
                return Ok(());
            }
            // SAFETY: ptr/size describe the live mapped view.
            let ok = unsafe { unix::msync(self.ptr.as_ptr().cast(), self.size, unix::MS_SYNC) };
            if ok != 0 {
                return Err(DiskError::Io(unix::last_error()));
            }
            self.file
                .sync_all()
                .map_err(|e| DiskError::Io(HostError::from_io_error(&e)))?;
            Ok(())
        }
    }

    #[cfg(windows)]
    fn open_windows(path: &Path, persistent: bool) -> Result<Self, DiskError> {
        use crate::sys::windows;
        use crate::sys::windows::Handle;
        use std::mem::MaybeUninit;

        let wide = crate::path::wide_path(path).map_err(DiskError::Io)?;

        let access = windows::GENERIC_READ
            | if persistent {
                windows::GENERIC_WRITE
            } else {
                0
            };
        let share = windows::FILE_SHARE_READ
            | if persistent {
                0
            } else {
                windows::FILE_SHARE_WRITE
            };

        // SAFETY: wide is NUL-terminated for the call; null security/template
        // attributes are allowed by CreateFileW.
        let file = unsafe {
            windows::CreateFileW(
                wide.as_ptr(),
                access,
                share,
                std::ptr::null_mut(),
                windows::OPEN_EXISTING,
                windows::FILE_FLAG_OPEN_REPARSE_POINT,
                std::ptr::null_mut(),
            )
        };
        if file == windows::INVALID_HANDLE_VALUE || file.is_null() {
            return Err(DiskError::Io(windows::last_error()));
        }
        drop(wide);

        let result = (|| -> Result<HostDisk, DiskError> {
            let mut raw_info = MaybeUninit::<windows::ByHandleFileInformation>::uninit();
            // SAFETY: file is a live handle; raw_info is writable.
            let ok =
                unsafe { windows::GetFileInformationByHandle(file, raw_info.as_mut_ptr()) };
            if ok == 0 {
                return Err(DiskError::Io(windows::last_error()));
            }
            // SAFETY: initialized by the successful call above.
            let info = unsafe { raw_info.assume_init() };
            let size = ((info.file_size_high as u64) << 32) | info.file_size_low as u64;

            // SAFETY: file is a live handle; GetFileType has no other preconditions.
            let file_type = unsafe { windows::GetFileType(file) };
            if file_type != windows::FILE_TYPE_DISK
                || info.file_attributes
                    & (windows::FILE_ATTRIBUTE_DIRECTORY | windows::FILE_ATTRIBUTE_REPARSE_POINT)
                    != 0
                || !valid_size(size)
            {
                return Err(DiskError::Invalid);
            }

            let protect = if persistent {
                windows::PAGE_READWRITE
            } else {
                windows::PAGE_WRITECOPY
            };
            // SAFETY: file is valid; null attributes/name make an anonymous mapping.
            let mapping = unsafe {
                windows::CreateFileMappingW(
                    file,
                    std::ptr::null_mut(),
                    protect,
                    0,
                    0,
                    std::ptr::null(),
                )
            };
            if mapping.is_null() {
                return Err(DiskError::Io(windows::last_error()));
            }

            let map_access = if persistent {
                windows::FILE_MAP_WRITE
            } else {
                windows::FILE_MAP_COPY
            };
            // SAFETY: mapping is live and size is validated <= SIZE_MAX.
            let bytes = unsafe {
                windows::MapViewOfFile(mapping, map_access, 0, 0, size as usize)
            };
            if bytes.is_null() {
                let error = windows::last_error();
                // SAFETY: mapping handle is still owned here.
                unsafe { windows::CloseHandle(mapping) };
                return Err(DiskError::Io(error));
            }
            // SAFETY: the view keeps its own reference to the section object.
            unsafe { windows::CloseHandle(mapping) };

            // SAFETY: MapViewOfFile succeeded, so bytes is non-null.
            let ptr = unsafe { NonNull::new_unchecked(bytes.cast::<u8>()) };
            Ok(HostDisk {
                ptr,
                size: size as usize,
                persistent,
                handle: file as Handle,
            })
        })();

        if result.is_err() {
            // SAFETY: file was opened above and is not owned by a HostDisk.
            unsafe { windows::CloseHandle(file) };
        }
        result
    }

    #[cfg(unix)]
    fn open_unix(path: &Path, persistent: bool) -> Result<Self, DiskError> {
        use crate::sys::unix;
        use std::fs::OpenOptions;
        use std::os::unix::fs::OpenOptionsExt;
        use std::os::unix::io::AsRawFd;

        let mut options = OpenOptions::new();
        options.read(true).write(persistent).custom_flags(unix::O_NOFOLLOW);
        let file = options
            .open(path)
            .map_err(|e| DiskError::Io(HostError::from_io_error(&e)))?;

        let metadata = file
            .metadata()
            .map_err(|e| DiskError::Io(HostError::from_io_error(&e)))?;
        if !metadata.is_file() {
            return Err(DiskError::Invalid);
        }
        let size = metadata.len();
        if !valid_size(size) {
            return Err(DiskError::Invalid);
        }

        let flags = if persistent {
            unix::MAP_SHARED
        } else {
            unix::MAP_PRIVATE
        };
        // SAFETY: fd is open and size is non-zero and <= SIZE_MAX; the mapping
        // is private/shared as requested.
        let bytes = unsafe {
            unix::mmap(
                std::ptr::null_mut(),
                size as usize,
                unix::PROT_READ | unix::PROT_WRITE,
                flags,
                file.as_raw_fd(),
                0,
            )
        };
        if bytes == unix::MAP_FAILED {
            return Err(DiskError::Io(unix::last_error()));
        }
        // SAFETY: mmap succeeded, so bytes is non-null and not MAP_FAILED.
        let ptr = unsafe { NonNull::new_unchecked(bytes.cast::<u8>()) };
        Ok(HostDisk {
            ptr,
            size: size as usize,
            persistent,
            file,
        })
    }
}

impl Drop for HostDisk {
    fn drop(&mut self) {
        #[cfg(windows)]
        {
            // SAFETY: ptr is the live mapped view and handle is owned by self.
            unsafe {
                crate::sys::windows::UnmapViewOfFile(self.ptr.as_ptr().cast());
                crate::sys::windows::CloseHandle(self.handle);
            }
        }
        #[cfg(unix)]
        {
            // SAFETY: ptr/size describe the live mapping owned by self.
            unsafe {
                crate::sys::unix::munmap(self.ptr.as_ptr().cast(), self.size);
            }
            // self.file is dropped after this body, closing the descriptor.
        }
    }
}

impl fmt::Debug for HostDisk {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HostDisk")
            .field("ptr", &self.ptr)
            .field("size", &self.size)
            .field("persistent", &self.persistent)
            .finish()
    }
}
