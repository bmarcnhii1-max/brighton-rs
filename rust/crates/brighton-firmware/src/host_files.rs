//! Host file helpers ported from `BrightonHostFiles.swift` (Windows-safe
//! 64-bit file sizes, sparse disk file creation, atomic replace).

use std::fs::{self, File};
use std::io;
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HostFileInfo {
    pub is_regular_file: bool,
    pub is_symbolic_link: bool,
    pub size: u64,
}

pub fn host_file_info(path: &Path) -> Result<HostFileInfo, io::Error> {
    let link_metadata = fs::symlink_metadata(path)?;
    let is_symbolic_link = link_metadata.file_type().is_symlink();
    let metadata = if is_symbolic_link {
        fs::metadata(path)?
    } else {
        link_metadata
    };
    if metadata.is_dir() {
        return Ok(HostFileInfo {
            is_regular_file: false,
            is_symbolic_link,
            size: 0,
        });
    }
    Ok(HostFileInfo {
        is_regular_file: metadata.is_file(),
        is_symbolic_link,
        size: metadata.len(),
    })
}

#[cfg(windows)]
mod windows {
    use std::ffi::c_void;
    use std::fs::File;
    use std::io;
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::io::AsRawHandle;
    use std::path::Path;

    const FSCTL_SET_SPARSE: u32 = 0x0009_00C4;
    const MOVEFILE_REPLACE_EXISTING: u32 = 0x1;

    #[link(name = "kernel32")]
    extern "system" {
        fn DeviceIoControl(
            device: *mut c_void,
            control_code: u32,
            in_buffer: *mut c_void,
            in_size: u32,
            out_buffer: *mut c_void,
            out_size: u32,
            bytes_returned: *mut u32,
            overlapped: *mut c_void,
        ) -> i32;
        fn MoveFileExW(existing: *const u16, new_name: *const u16, flags: u32) -> i32;
    }

    pub fn mark_sparse(file: &File) -> io::Result<()> {
        let mut returned: u32 = 0;
        let result = unsafe {
            DeviceIoControl(
                file.as_raw_handle(),
                FSCTL_SET_SPARSE,
                std::ptr::null_mut(),
                0,
                std::ptr::null_mut(),
                0,
                &mut returned,
                std::ptr::null_mut(),
            )
        };
        if result == 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(())
        }
    }

    pub fn replace_file(source: &Path, destination: &Path) -> io::Result<()> {
        let source_wide: Vec<u16> = source
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let destination_wide: Vec<u16> = destination
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let result = unsafe {
            MoveFileExW(
                source_wide.as_ptr(),
                destination_wide.as_ptr(),
                MOVEFILE_REPLACE_EXISTING,
            )
        };
        if result == 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(())
        }
    }
}

/// Replaces `destination` with `source` atomically where the OS allows it.
pub fn replace_host_file(source: &Path, destination: &Path) -> io::Result<()> {
    #[cfg(windows)]
    {
        windows::replace_file(source, destination)
    }
    #[cfg(not(windows))]
    {
        fs::rename(source, destination)
    }
}

/// Creates an empty host disk image file (marked sparse on Windows so large
/// volumes do not consume space up front).
pub fn create_host_disk_file(path: &Path) -> io::Result<File> {
    let file = File::create(path)?;
    #[cfg(windows)]
    {
        windows::mark_sparse(&file)?;
    }
    Ok(file)
}
