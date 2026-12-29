//! Host adapters ported from `core/host/*.c`.
//!
//! This crate provides safe-ish Rust equivalents of the C host layer:
//!
//! - [`memory`]: host page size and stable-pointer anonymous memory.
//! - [`disk`]: sector-aligned memory-mapped disk images (persistent or private).
//! - [`file`]: positional read-only file access, atomic replacement and sparse
//!   file marking.
//! - [`threads`]: mutex, once, thread id and spawn/join helpers.
//! - [`error`]: raw `uint32_t` host error codes and their `io::Error` mapping.

pub mod disk;
pub mod error;
pub mod file;
pub mod memory;
pub mod threads;

#[cfg(windows)]
mod path;
mod sys;

pub use disk::{DiskError, HostDisk, MAXIMUM_DISK_SIZE};
pub use error::{ErrorDomain, HostError, HostResult};
pub use file::{HostFile, TextError};
pub use memory::HostMemory;
