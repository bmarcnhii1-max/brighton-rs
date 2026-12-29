//! The memory translated code lives in, ported from
//! `engine/cpu/dbt/JITMemory.swift`.
//!
//! The Swift implementation maps a single executable region. This crate is
//! pure Rust and must build without executing generated code on non-host
//! architectures, so allocation and execution are behind the `JitMemory`
//! trait; `MemoryJit` is a portable byte-buffer implementation used by tests
//! and the engine's non-executing host boundary.

use std::sync::RwLock;

pub trait JitMemory: Send + Sync {
    fn size(&self) -> usize;
    fn write_bytes(&self, offset: usize, bytes: &[u8]);
    fn read_bytes(&self, offset: usize, len: usize) -> Vec<u8>;

    /// Base of the executable view of the region, when it is real executable
    /// memory rather than a plain buffer.
    fn executable_base(&self) -> Option<*mut u8> {
        None
    }

    fn read_u32(&self, offset: usize) -> u32 {
        let bytes = self.read_bytes(offset, 4);
        u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])
    }
}

/// A writable/executable region held in a plain `Vec<u8>`.
pub struct MemoryJit {
    bytes: RwLock<Vec<u8>>,
}

impl MemoryJit {
    pub fn new(size: usize) -> Self {
        Self { bytes: RwLock::new(vec![0u8; size]) }
    }

    /// The default region size matching `JITMemory.regionSize`.
    pub fn default_region_size() -> usize {
        #[cfg(all(target_os = "linux", not(target_arch = "x86_64")))]
        {
            region_size_from_env(128, 16, 128)
        }
        #[cfg(all(target_os = "android", not(target_arch = "x86_64")))]
        {
            region_size_from_env(128, 16, 128)
        }
        #[cfg(target_arch = "x86_64")]
        {
            region_size_from_env(256, 16, 1024)
        }
        #[cfg(not(any(
            all(target_os = "linux", not(target_arch = "x86_64")),
            all(target_os = "android", not(target_arch = "x86_64")),
            target_arch = "x86_64"
        )))]
        {
            64 << 20
        }
    }
}

fn region_size_from_env(default_mb: usize, min_mb: usize, max_mb: usize) -> usize {
    let megabytes = std::env::var("BRIGHTON_JIT_REGION_MB")
        .ok()
        .and_then(|value| value.parse::<usize>().ok())
        .unwrap_or(default_mb);
    megabytes.clamp(min_mb, max_mb) << 20
}

impl JitMemory for MemoryJit {
    fn size(&self) -> usize {
        self.bytes.read().unwrap().len()
    }

    fn write_bytes(&self, offset: usize, bytes: &[u8]) {
        let mut storage = self.bytes.write().unwrap();
        assert!(offset <= storage.len() && bytes.len() <= storage.len() - offset);
        storage[offset..offset + bytes.len()].copy_from_slice(bytes);
    }

    fn read_bytes(&self, offset: usize, len: usize) -> Vec<u8> {
        let storage = self.bytes.read().unwrap();
        assert!(offset <= storage.len() && len <= storage.len() - offset);
        storage[offset..offset + len].to_vec()
    }
}
