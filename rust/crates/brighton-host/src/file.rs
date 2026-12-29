//! Read-only host files and atomic replacement.
//!
//! Port of `core/host/brighton_host_file.c`, plus small Rust-only helpers for
//! reading files as vectors or UTF-8 text.

use std::fmt;
use std::fmt::Write as _;
use std::io;
use std::path::Path;
use std::str::Utf8Error;

use crate::error::HostError;

/// A read-only host file handle opened for positional reads.
///
/// On Windows the handle is opened with `FILE_FLAG_OVERLAPPED` and full
/// read/write/delete sharing (`brighton_host_file_open`); reads use positional
/// `ReadFile` calls and report `ERROR_HANDLE_EOF` when the requested range is
/// not fully available. On Unix this wraps an `O_RDONLY` descriptor and uses
/// `pread`, reporting `EIO` on short reads.
pub struct HostFile {
    #[cfg(windows)]
    handle: crate::sys::windows::Handle,
    #[cfg(unix)]
    file: std::fs::File,
    len: u64,
}

// Positional reads take &self and do not touch a shared file offset.
unsafe impl Send for HostFile {}
unsafe impl Sync for HostFile {}

impl HostFile {
    /// Opens a file for reading and records its 64-bit length.
    pub fn open<P: AsRef<Path>>(path: P) -> Result<Self, HostError> {
        let path = path.as_ref();
        #[cfg(windows)]
        {
            Self::open_windows(path)
        }
        #[cfg(unix)]
        {
            Self::open_unix(path)
        }
    }

    /// File length in bytes.
    pub fn len(&self) -> u64 {
        self.len
    }

    /// File length in bytes (alias for [`len`](Self::len)).
    pub fn size(&self) -> u64 {
        self.len
    }

    /// Whether the file is zero bytes long.
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Closes the file. Equivalent to dropping the handle.
    pub fn close(self) {
        drop(self);
    }

    /// Reads exactly `buf.len()` bytes starting at byte `offset`.
    ///
    /// A zero-length read still validates `offset` against the C layer's
    /// `offset <= INT64_MAX` and `count <= INT64_MAX - offset` checks.
    /// Reading past end of file fails with `ERROR_HANDLE_EOF` on Windows and
    /// `EIO` on Unix, matching the C implementation.
    pub fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), HostError> {
        #[cfg(windows)]
        {
            self.read_at_windows(offset, buf)
        }
        #[cfg(unix)]
        {
            self.read_at_unix(offset, buf)
        }
    }

    /// Reads the whole file into a newly allocated byte vector.
    pub fn read_to_vec(&self) -> Result<Vec<u8>, HostError> {
        let len = usize::try_from(self.len)
            .map_err(|_| HostError::new(crate::sys::ERROR_NOT_ENOUGH_MEMORY))?;
        let mut buf = Vec::new();
        buf.try_reserve_exact(len)
            .map_err(|_| HostError::new(crate::sys::ERROR_NOT_ENOUGH_MEMORY))?;
        buf.resize(len, 0);
        self.read_at(0, &mut buf)?;
        Ok(buf)
    }

    /// Reads `len` bytes at `offset` and decodes them as strict UTF-8.
    pub fn read_to_string_at(&self, offset: u64, len: usize) -> Result<String, TextError> {
        let mut buf = Vec::new();
        buf.try_reserve_exact(len)
            .map_err(|_| TextError::Host(HostError::new(crate::sys::ERROR_NOT_ENOUGH_MEMORY)))?;
        buf.resize(len, 0);
        self.read_at(offset, &mut buf).map_err(TextError::Host)?;
        String::from_utf8(buf).map_err(|e| TextError::InvalidUtf8(e.utf8_error()))
    }

    /// Reads the whole file and decodes it as strict UTF-8.
    pub fn read_to_string(&self) -> Result<String, TextError> {
        let len = usize::try_from(self.len).map_err(|_| {
            TextError::Host(HostError::new(crate::sys::ERROR_NOT_ENOUGH_MEMORY))
        })?;
        self.read_to_string_at(0, len)
    }

    #[cfg(windows)]
    fn open_windows(path: &Path) -> Result<Self, HostError> {
        use crate::sys::windows;
        use std::mem::MaybeUninit;

        let wide = crate::path::wide_path(path)?;
        // SAFETY: wide is NUL-terminated; null security/template handles are valid.
        let handle = unsafe {
            windows::CreateFileW(
                wide.as_ptr(),
                windows::GENERIC_READ,
                windows::FILE_SHARE_READ
                    | windows::FILE_SHARE_WRITE
                    | windows::FILE_SHARE_DELETE,
                std::ptr::null_mut(),
                windows::OPEN_EXISTING,
                windows::FILE_FLAG_OVERLAPPED,
                std::ptr::null_mut(),
            )
        };
        if handle == windows::INVALID_HANDLE_VALUE || handle.is_null() {
            return Err(windows::last_error());
        }

        let mut length = MaybeUninit::<windows::LargeInteger>::uninit();
        // SAFETY: handle is live; length is writable.
        let ok = unsafe { windows::GetFileSizeEx(handle, length.as_mut_ptr()) };
        if ok == 0 {
            let error = windows::last_error();
            // SAFETY: handle was opened above and is not owned anywhere else.
            unsafe { windows::CloseHandle(handle) };
            return Err(error);
        }
        // SAFETY: initialized by the successful call above.
        let length = unsafe { length.assume_init() }.quad_part;
        Ok(Self {
            handle,
            len: length as u64,
        })
    }

    #[cfg(windows)]
    fn read_at_windows(&self, offset: u64, buf: &mut [u8]) -> Result<(), HostError> {
        use crate::sys::windows;

        let count = buf.len();
        if offset > i64::MAX as u64 || count as u64 > (i64::MAX as u64) - offset {
            return Err(HostError::new(windows::ERROR_INVALID_PARAMETER));
        }
        if count == 0 {
            return Ok(());
        }

        // SAFETY: null attributes and name are valid for CreateEventW.
        let event = unsafe { windows::CreateEventW(std::ptr::null_mut(), 1, 0, std::ptr::null()) };
        if event.is_null() {
            return Err(windows::last_error());
        }

        let result = (|| -> Result<(), HostError> {
            let mut remaining = count;
            let mut position = offset;
            let mut output = buf.as_mut_ptr();
            while remaining > 0 {
                let request = remaining.min(i32::MAX as usize) as u32;
                let mut operation = windows::Overlapped {
                    internal: 0,
                    internal_high: 0,
                    offset: position as u32,
                    offset_high: (position >> 32) as u32,
                    h_event: event,
                };
                let mut moved: u32 = 0;
                // SAFETY: output points at `remaining` writable bytes and
                // operation is a fresh OVERLAPPED targeting `position`.
                let ok = unsafe {
                    windows::ReadFile(
                        self.handle,
                        output.cast(),
                        request,
                        &mut moved,
                        &mut operation,
                    )
                };
                if ok == 0 {
                    let failure = windows::last_error();
                    if failure.code() == windows::ERROR_IO_PENDING {
                        // SAFETY: operation was submitted to this handle and
                        // waiting for its result is valid.
                        let completed = unsafe {
                            windows::GetOverlappedResult(
                                self.handle,
                                &mut operation,
                                &mut moved,
                                1,
                            )
                        };
                        if completed == 0 {
                            return Err(windows::last_error());
                        }
                    } else {
                        return Err(failure);
                    }
                }
                if moved == 0 {
                    return Err(HostError::new(windows::ERROR_HANDLE_EOF));
                }
                let moved = moved as usize;
                remaining -= moved;
                position += moved as u64;
                // SAFETY: advanced by `moved` within the original buffer.
                output = unsafe { output.add(moved) };
            }
            Ok(())
        })();

        // SAFETY: event was created above and is closed exactly once.
        unsafe { windows::CloseHandle(event) };
        result
    }

    #[cfg(unix)]
    fn open_unix(path: &Path) -> Result<Self, HostError> {
        let file = std::fs::OpenOptions::new()
            .read(true)
            .open(path)
            .map_err(|e| HostError::from_io_error(&e))?;
        let metadata = file
            .metadata()
            .map_err(|e| HostError::from_io_error(&e))?;
        Ok(Self {
            file,
            len: metadata.len(),
        })
    }

    #[cfg(unix)]
    fn read_at_unix(&self, offset: u64, buf: &mut [u8]) -> Result<(), HostError> {
        use crate::sys::unix;
        use std::os::unix::fs::FileExt;

        let count = buf.len();
        if offset > i64::MAX as u64 || count as u64 > (i64::MAX as u64) - offset {
            return Err(HostError::new(unix::EINVAL));
        }

        let mut done = 0usize;
        let mut position = offset;
        while done < count {
            let remaining = count - done;
            let request = remaining.min(isize::MAX as usize);
            let slice = &mut buf[done..done + request];
            match self.file.read_at(slice, position) {
                Ok(0) => return Err(HostError::new(unix::EIO)),
                Ok(moved) => {
                    done += moved;
                    position += moved as u64;
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(HostError::from_io_error(&e)),
            }
        }
        Ok(())
    }
}

impl Drop for HostFile {
    fn drop(&mut self) {
        #[cfg(windows)]
        {
            // SAFETY: handle was opened by HostFile and is closed once here.
            unsafe { crate::sys::windows::CloseHandle(self.handle) };
        }
        // On Unix `self.file` closes the descriptor when dropped after this body.
    }
}

impl fmt::Debug for HostFile {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut debug = f.debug_struct("HostFile");
        #[cfg(windows)]
        let _ = debug.field("handle", &self.handle);
        debug.field("len", &self.len).finish()
    }
}

/// Atomically replaces `destination` with `source`.
///
/// On Windows this uses `SetFileInformationByHandle(FileRenameInfoEx)` with
/// replace-if-exists and POSIX semantics so existing readers of the old file
/// keep working; on Unix it uses `rename(2)`.
pub fn replace<P: AsRef<Path>, Q: AsRef<Path>>(source: P, destination: Q) -> Result<(), HostError> {
    #[cfg(windows)]
    {
        replace_windows(source.as_ref(), destination.as_ref())
    }
    #[cfg(unix)]
    {
        std::fs::rename(source.as_ref(), destination.as_ref())
            .map_err(|e| HostError::from_io_error(&e))
    }
}

#[cfg(windows)]
fn replace_windows(source: &Path, destination: &Path) -> Result<(), HostError> {
    use crate::sys::windows;

    let from = crate::path::wide_path(source)?;
    let to = crate::path::wide_path(destination)?;

    // SAFETY: from is NUL-terminated; null security/template handles are valid.
    let handle = unsafe {
        windows::CreateFileW(
            from.as_ptr(),
            windows::DELETE,
            windows::FILE_SHARE_READ | windows::FILE_SHARE_WRITE | windows::FILE_SHARE_DELETE,
            std::ptr::null_mut(),
            windows::OPEN_EXISTING,
            windows::FILE_FLAG_OPEN_REPARSE_POINT,
            std::ptr::null_mut(),
        )
    };
    if handle == windows::INVALID_HANDLE_VALUE || handle.is_null() {
        return Err(windows::last_error());
    }

    let result = replace_windows_handle(handle, &to);
    // SAFETY: handle is owned by this function and closed once after the call.
    unsafe { windows::CloseHandle(handle) };
    result
}

#[cfg(windows)]
fn replace_windows_handle(
    handle: crate::sys::windows::Handle,
    to: &[u16],
) -> Result<(), HostError> {
    use crate::sys::windows;

    // `to` includes the trailing NUL; the rename info stores UTF-16 units only.
    let name = &to[..to.len().saturating_sub(1)];
    let length = name
        .len()
        .checked_mul(2)
        .ok_or(HostError::new(windows::ERROR_FILENAME_EXCED_RANGE))?;
    let overhead = std::mem::size_of::<windows::FileRenameInfo>();
    let bytes = overhead
        .checked_add(length)
        .ok_or(HostError::new(windows::ERROR_FILENAME_EXCED_RANGE))?;
    if bytes > u32::MAX as usize {
        return Err(HostError::new(windows::ERROR_FILENAME_EXCED_RANGE));
    }

    // Use 8-byte words so the buffer is aligned for FILE_RENAME_INFO, like calloc.
    let words = (bytes + 7) / 8;
    let mut storage: Vec<u64> = Vec::new();
    storage
        .try_reserve_exact(words)
        .map_err(|_| HostError::new(windows::ERROR_NOT_ENOUGH_MEMORY))?;
    storage.resize(words, 0);

    // SAFETY: storage is 8-byte aligned and has at least `bytes` zeroed bytes;
    // FileRenameInfo is repr(C) and its flexible FileName tail starts within
    // the `overhead` bytes reserved by size_of.
    unsafe {
        let info = storage.as_mut_ptr().cast::<windows::FileRenameInfo>();
        (*info).flags =
            windows::FILE_RENAME_FLAG_REPLACE_IF_EXISTS | windows::FILE_RENAME_FLAG_POSIX_SEMANTICS;
        (*info).root_directory = std::ptr::null_mut();
        (*info).file_name_length = length as u32;
        if !name.is_empty() {
            let destination = std::ptr::addr_of_mut!((*info).file_name).cast::<u16>();
            std::ptr::copy_nonoverlapping(name.as_ptr(), destination, name.len());
        }

        // SAFETY: buffer is valid and aligned, and handle is a live DELETE handle.
        let ok = windows::SetFileInformationByHandle(
            handle,
            windows::FILE_RENAME_INFO_EX,
            info.cast(),
            bytes as u32,
        );
        if ok == 0 {
            return Err(windows::last_error());
        }
    }
    Ok(())
}

/// Marks a file sparse on Windows (`FSCTL_SET_SPARSE`).
///
/// Filesystems that do not support sparse files (`ERROR_INVALID_FUNCTION`,
/// `ERROR_NOT_SUPPORTED`) are treated as success, matching the C layer. On
/// non-Windows hosts this is a no-op returning `Ok(())`.
pub fn sparse<P: AsRef<Path>>(path: P) -> Result<(), HostError> {
    #[cfg(windows)]
    {
        sparse_windows(path.as_ref())
    }
    #[cfg(not(windows))]
    {
        let _: &Path = path.as_ref();
        Ok(())
    }
}

#[cfg(windows)]
fn sparse_windows(path: &Path) -> Result<(), HostError> {
    use crate::sys::windows;

    let wide = crate::path::wide_path(path)?;
    // SAFETY: wide is NUL-terminated; share mode 0 and null attributes are valid.
    let handle = unsafe {
        windows::CreateFileW(
            wide.as_ptr(),
            windows::FILE_WRITE_DATA,
            0,
            std::ptr::null_mut(),
            windows::OPEN_EXISTING,
            windows::FILE_FLAG_OPEN_REPARSE_POINT,
            std::ptr::null_mut(),
        )
    };
    if handle == windows::INVALID_HANDLE_VALUE || handle.is_null() {
        return Err(windows::last_error());
    }

    let mut transferred: u32 = 0;
    // SAFETY: handle is live; FSCTL_SET_SPARSE takes no in/out buffers.
    let ok = unsafe {
        windows::DeviceIoControl(
            handle,
            windows::FSCTL_SET_SPARSE,
            std::ptr::null_mut(),
            0,
            std::ptr::null_mut(),
            0,
            &mut transferred,
            std::ptr::null_mut(),
        )
    };
    let result = if ok != 0 {
        Ok(())
    } else {
        let failure = windows::last_error();
        if failure.code() == windows::ERROR_INVALID_FUNCTION
            || failure.code() == windows::ERROR_NOT_SUPPORTED
        {
            Ok(())
        } else {
            Err(failure)
        }
    };
    // SAFETY: handle is owned here and closed once.
    unsafe { windows::CloseHandle(handle) };
    result
}

/// Error from the UTF-8 text read helpers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TextError {
    /// The underlying positional read failed.
    Host(HostError),
    /// The requested bytes were not valid UTF-8.
    InvalidUtf8(Utf8Error),
}

impl fmt::Display for TextError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Host(error) => write!(f, "{error}"),
            Self::InvalidUtf8(error) => write!(f, "{error}"),
        }
    }
}

impl std::error::Error for TextError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Host(error) => Some(error),
            Self::InvalidUtf8(error) => Some(error),
        }
    }
}

impl From<HostError> for TextError {
    fn from(error: HostError) -> Self {
        Self::Host(error)
    }
}

impl From<Utf8Error> for TextError {
    fn from(error: Utf8Error) -> Self {
        Self::InvalidUtf8(error)
    }
}

impl From<TextError> for io::Error {
    fn from(error: TextError) -> Self {
        match error {
            TextError::Host(host) => host.into(),
            TextError::InvalidUtf8(error) => {
                let mut message = String::new();
                let _ = write!(&mut message, "invalid UTF-8: {error}");
                io::Error::new(io::ErrorKind::InvalidData, message)
            }
        }
    }
}
