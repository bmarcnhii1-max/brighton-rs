//! Host error codes shared with the C host layer.
//!
//! The C functions report failures through a `uint32_t *error` out-parameter
//! holding a Win32 error code on Windows or an `errno` value on Unix. Swift's
//! `brightonHostError(_:)` wraps that code in NSError's `NSWin32ErrorDomain`
//! or `NSPOSIXErrorDomain`; the Rust equivalent keeps the raw code and can
//! convert it to an [`std::io::Error`] with the same raw OS error.

use std::fmt;
use std::io;

/// Which platform error namespace a [`HostError`] code belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ErrorDomain {
    /// Win32 error code (`GetLastError`).
    Win32,
    /// POSIX `errno`.
    Posix,
}

/// A raw host error code from the C host layer.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct HostError(u32);

/// Convenience alias matching the C layer's `int` return plus error out-param.
pub type HostResult<T> = Result<T, HostError>;

impl HostError {
    /// Wraps a raw platform error code.
    pub const fn new(code: u32) -> Self {
        Self(code)
    }

    /// Returns the raw platform error code.
    pub const fn code(self) -> u32 {
        self.0
    }

    /// Returns the platform error namespace for this code on the current OS.
    pub const fn domain(self) -> ErrorDomain {
        if cfg!(windows) {
            ErrorDomain::Win32
        } else {
            ErrorDomain::Posix
        }
    }

    /// Builds a `HostError` from an [`io::Error`]'s raw OS error, if any.
    ///
    /// Non-OS errors produced by `std` have no raw code and map to zero.
    pub fn from_io_error(error: &io::Error) -> Self {
        Self(error.raw_os_error().unwrap_or(0) as u32)
    }

    /// Reads the calling thread's last OS error (`GetLastError` / `errno`).
    pub fn last_os_error() -> Self {
        Self::from_io_error(&io::Error::last_os_error())
    }

    /// Converts to [`io::Error`] preserving the raw OS error code.
    ///
    /// This is the Rust counterpart of Swift's `brightonHostError(_:)`.
    pub fn to_io_error(self) -> io::Error {
        io::Error::from_raw_os_error(self.0 as i32)
    }
}

impl fmt::Debug for HostError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("HostError").field(&self.0).finish()
    }
}

impl fmt::Display for HostError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.to_io_error())
    }
}

impl std::error::Error for HostError {}

impl From<HostError> for io::Error {
    fn from(error: HostError) -> io::Error {
        error.to_io_error()
    }
}
