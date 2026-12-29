//! Minimal platform bindings needed by the host adapters.
//!
//! Kept private to this crate: every entry point is wrapped by a safe-ish
//! module (`memory`, `disk`, `file`) that documents its invariants.

#![allow(dead_code, non_snake_case)]

/// Out-of-memory code used when a Rust convenience helper cannot reserve.
#[cfg(windows)]
pub(crate) const ERROR_NOT_ENOUGH_MEMORY: u32 = windows::ERROR_NOT_ENOUGH_MEMORY;
/// Out-of-memory code used when a Rust convenience helper cannot reserve.
#[cfg(unix)]
pub(crate) const ERROR_NOT_ENOUGH_MEMORY: u32 = unix::ERROR_NOT_ENOUGH_MEMORY;

#[cfg(windows)]
pub(crate) mod windows {
    use std::ffi::c_void;

    pub(crate) type Handle = *mut c_void;

    pub(crate) const INVALID_HANDLE_VALUE: Handle = -1isize as Handle;
    pub(crate) const ERROR_NOT_ENOUGH_MEMORY: u32 = 8;
    pub(crate) const ERROR_HANDLE_EOF: u32 = 38;
    pub(crate) const ERROR_INVALID_FUNCTION: u32 = 1;
    pub(crate) const ERROR_NOT_SUPPORTED: u32 = 50;
    pub(crate) const ERROR_INVALID_PARAMETER: u32 = 87;
    pub(crate) const ERROR_FILENAME_EXCED_RANGE: u32 = 206;
    pub(crate) const ERROR_IO_PENDING: u32 = 997;
    pub(crate) const ERROR_NO_UNICODE_TRANSLATION: u32 = 1113;

    // memory
    pub(crate) const MEM_COMMIT: u32 = 0x0000_1000;
    pub(crate) const MEM_RESERVE: u32 = 0x0000_2000;
    pub(crate) const MEM_RELEASE: u32 = 0x0000_8000;
    pub(crate) const PAGE_READWRITE: u32 = 0x04;
    pub(crate) const PAGE_WRITECOPY: u32 = 0x08;

    // files and disks
    pub(crate) const GENERIC_READ: u32 = 0x8000_0000;
    pub(crate) const GENERIC_WRITE: u32 = 0x4000_0000;
    pub(crate) const DELETE: u32 = 0x0001_0000;
    pub(crate) const FILE_WRITE_DATA: u32 = 0x0002;
    pub(crate) const FILE_SHARE_READ: u32 = 1;
    pub(crate) const FILE_SHARE_WRITE: u32 = 2;
    pub(crate) const FILE_SHARE_DELETE: u32 = 4;
    pub(crate) const OPEN_EXISTING: u32 = 3;
    pub(crate) const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
    pub(crate) const FILE_FLAG_OVERLAPPED: u32 = 0x4000_0000;
    pub(crate) const FILE_ATTRIBUTE_DIRECTORY: u32 = 0x10;
    pub(crate) const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
    pub(crate) const FILE_TYPE_DISK: u32 = 1;

    // mapping
    pub(crate) const FILE_MAP_COPY: u32 = 0x0001;
    pub(crate) const FILE_MAP_WRITE: u32 = 0x0002;

    // rename / sparse
    pub(crate) const FILE_RENAME_FLAG_REPLACE_IF_EXISTS: u32 = 0x1;
    pub(crate) const FILE_RENAME_FLAG_POSIX_SEMANTICS: u32 = 0x2;
    pub(crate) const FILE_RENAME_INFO_EX: u32 = 22;
    pub(crate) const FSCTL_SET_SPARSE: u32 = 0x0009_00C4;

    #[repr(C)]
    pub(crate) struct SystemInfo {
        pub(crate) processor_architecture: u16,
        pub(crate) reserved: u16,
        pub(crate) page_size: u32,
        pub(crate) minimum_application_address: *mut c_void,
        pub(crate) maximum_application_address: *mut c_void,
        pub(crate) active_processor_mask: usize,
        pub(crate) number_of_processors: u32,
        pub(crate) processor_type: u32,
        pub(crate) allocation_granularity: u32,
        pub(crate) processor_level: u16,
        pub(crate) processor_revision: u16,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    pub(crate) struct FileTime {
        pub(crate) low: u32,
        pub(crate) high: u32,
    }

    #[repr(C)]
    pub(crate) struct ByHandleFileInformation {
        pub(crate) file_attributes: u32,
        pub(crate) creation_time: FileTime,
        pub(crate) last_access_time: FileTime,
        pub(crate) last_write_time: FileTime,
        pub(crate) volume_serial_number: u32,
        pub(crate) file_size_high: u32,
        pub(crate) file_size_low: u32,
        pub(crate) number_of_links: u32,
        pub(crate) file_index_high: u32,
        pub(crate) file_index_low: u32,
    }

    #[repr(C)]
    pub(crate) struct LargeInteger {
        pub(crate) quad_part: i64,
    }

    #[repr(C)]
    pub(crate) struct Overlapped {
        pub(crate) internal: usize,
        pub(crate) internal_high: usize,
        pub(crate) offset: u32,
        pub(crate) offset_high: u32,
        pub(crate) h_event: Handle,
    }

    #[repr(C)]
    pub(crate) struct FileRenameInfo {
        pub(crate) flags: u32,
        pub(crate) root_directory: Handle,
        pub(crate) file_name_length: u32,
        pub(crate) file_name: [u16; 1],
    }

    unsafe extern "system" {
        pub(crate) fn GetLastError() -> u32;
        pub(crate) fn CloseHandle(hObject: Handle) -> i32;

        pub(crate) fn GetSystemInfo(lpSystemInfo: *mut SystemInfo);
        pub(crate) fn VirtualAlloc(
            lpAddress: *mut c_void,
            dwSize: usize,
            flAllocationType: u32,
            flProtect: u32,
        ) -> *mut c_void;
        pub(crate) fn VirtualFree(lpAddress: *mut c_void, dwSize: usize, dwFreeType: u32) -> i32;

        pub(crate) fn CreateFileW(
            lpFileName: *const u16,
            dwDesiredAccess: u32,
            dwShareMode: u32,
            lpSecurityAttributes: *mut c_void,
            dwCreationDisposition: u32,
            dwFlagsAndAttributes: u32,
            hTemplateFile: Handle,
        ) -> Handle;
        pub(crate) fn GetFileInformationByHandle(
            hFile: Handle,
            lpFileInformation: *mut ByHandleFileInformation,
        ) -> i32;
        pub(crate) fn GetFileType(hFile: Handle) -> u32;
        pub(crate) fn GetFileSizeEx(hFile: Handle, lpFileSize: *mut LargeInteger) -> i32;

        pub(crate) fn CreateFileMappingW(
            hFile: Handle,
            lpFileMappingAttributes: *mut c_void,
            flProtect: u32,
            dwMaximumSizeHigh: u32,
            dwMaximumSizeLow: u32,
            lpName: *const u16,
        ) -> Handle;
        pub(crate) fn MapViewOfFile(
            hFileMappingObject: Handle,
            dwDesiredAccess: u32,
            dwFileOffsetHigh: u32,
            dwFileOffsetLow: u32,
            dwNumberOfBytesToMap: usize,
        ) -> *mut c_void;
        pub(crate) fn UnmapViewOfFile(lpBaseAddress: *const c_void) -> i32;
        pub(crate) fn FlushViewOfFile(
            lpBaseAddress: *const c_void,
            dwNumberOfBytesToFlush: usize,
        ) -> i32;
        pub(crate) fn FlushFileBuffers(hFile: Handle) -> i32;

        pub(crate) fn CreateEventW(
            lpEventAttributes: *mut c_void,
            bManualReset: i32,
            bInitialState: i32,
            lpName: *const u16,
        ) -> Handle;
        pub(crate) fn ReadFile(
            hFile: Handle,
            lpBuffer: *mut c_void,
            nNumberOfBytesToRead: u32,
            lpNumberOfBytesRead: *mut u32,
            lpOverlapped: *mut Overlapped,
        ) -> i32;
        pub(crate) fn GetOverlappedResult(
            hFile: Handle,
            lpOverlapped: *mut Overlapped,
            lpNumberOfBytesTransferred: *mut u32,
            bWait: i32,
        ) -> i32;

        pub(crate) fn SetFileInformationByHandle(
            hFile: Handle,
            fileInformationClass: u32,
            lpFileInformation: *mut c_void,
            dwBufferSize: u32,
        ) -> i32;
        pub(crate) fn DeviceIoControl(
            hDevice: Handle,
            dwIoControlCode: u32,
            lpInBuffer: *mut c_void,
            nInBufferSize: u32,
            lpOutBuffer: *mut c_void,
            nOutBufferSize: u32,
            lpBytesReturned: *mut u32,
            lpOverlapped: *mut c_void,
        ) -> i32;
    }

    /// Reads the calling thread's last Win32 error immediately.
    pub(crate) fn last_error() -> crate::HostError {
        // SAFETY: GetLastError has no preconditions.
        crate::HostError::new(unsafe { GetLastError() })
    }
}

#[cfg(unix)]
pub(crate) mod unix {
    use std::ffi::c_int;
    use std::ffi::c_void;

    pub(crate) const ERROR_NOT_ENOUGH_MEMORY: u32 = 12; // ENOMEM
    pub(crate) const EINVAL: u32 = 22;
    pub(crate) const EIO: u32 = 5;

    pub(crate) const PROT_READ: c_int = 1;
    pub(crate) const PROT_WRITE: c_int = 2;
    pub(crate) const MAP_SHARED: c_int = 1;
    pub(crate) const MAP_PRIVATE: c_int = 2;

    // MAP_ANON/MS_SYNC/O_NOFOLLOW differ between the BSD/darwin and Linux families.
    #[cfg(any(
        target_os = "macos",
        target_os = "ios",
        target_os = "freebsd",
        target_os = "netbsd",
        target_os = "openbsd",
        target_os = "dragonfly"
    ))]
    mod constants {
        pub(crate) const MAP_ANONYMOUS: i32 = 0x1000;
        pub(crate) const MS_SYNC: i32 = 0x0010;
        pub(crate) const O_NOFOLLOW: i32 = 0x0100;
    }

    #[cfg(not(any(
        target_os = "macos",
        target_os = "ios",
        target_os = "freebsd",
        target_os = "netbsd",
        target_os = "openbsd",
        target_os = "dragonfly"
    )))]
    mod constants {
        // Linux and Android generic ABI values.
        pub(crate) const MAP_ANONYMOUS: i32 = 0x20;
        pub(crate) const MS_SYNC: i32 = 4;
        pub(crate) const O_NOFOLLOW: i32 = 0o400000;
    }

    pub(crate) use constants::{MAP_ANONYMOUS, MS_SYNC, O_NOFOLLOW};

    #[cfg(any(target_arch = "x86", target_arch = "x86_64", target_arch = "arm", target_arch = "aarch64", target_arch = "riscv64"))]
    pub(crate) const MAP_FAILED: *mut c_void = usize::MAX as *mut c_void;

    unsafe extern "C" {
        pub(crate) fn getpagesize() -> c_int;
        pub(crate) fn mmap(
            addr: *mut c_void,
            len: usize,
            prot: c_int,
            flags: c_int,
            fd: c_int,
            offset: i64,
        ) -> *mut c_void;
        pub(crate) fn munmap(addr: *mut c_void, len: usize) -> c_int;
        pub(crate) fn msync(addr: *mut c_void, len: usize, flags: c_int) -> c_int;
    }

    /// Reads the calling thread's last errno immediately.
    pub(crate) fn last_error() -> crate::HostError {
        // std reads the platform errno TLS slot without touching the OS otherwise.
        crate::HostError::from_io_error(&std::io::Error::last_os_error())
    }
}
