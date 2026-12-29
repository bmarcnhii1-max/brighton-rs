use std::alloc::{alloc_zeroed, dealloc, Layout};
use std::fmt;
use std::ptr;

use crate::{FastPathRegion, MemoryAccessError, MemoryBus};

/// A contiguous, bounds-checked block of iOS physical memory backed by an
/// anonymous reservation whose base pointer is stable for its lifetime (the
/// CPU fast path and translated code hold on to it).
///
/// File-backed mappings (`mapFile` / `flushSharedFileMappings` in Swift) move
/// with the disk work in Wave 3; this crate owns the RAM allocation today.
pub struct FlatPhysicalMemory {
    base_address: u32,
    length: usize,
    pointer: *mut u8,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReservationError {
    pub bytes: usize,
    pub code: u32,
}

impl fmt::Debug for FlatPhysicalMemory {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FlatPhysicalMemory")
            .field("base_address", &self.base_address)
            .field("length", &self.length)
            .finish_non_exhaustive()
    }
}

impl fmt::Display for ReservationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "couldn't reserve {} bytes of ios memory: host error {}",
            self.bytes, self.code
        )
    }
}

impl std::error::Error for ReservationError {}

impl FlatPhysicalMemory {
    /// Reserves `length` zeroed bytes; panics if the reservation fails.
    pub fn new(length: usize, base_address: u32) -> Self {
        match Self::try_new(length, base_address) {
            Ok(memory) => memory,
            Err(error) => panic!("{error}"),
        }
    }

    pub fn try_new(length: usize, base_address: u32) -> Result<Self, ReservationError> {
        assert!(length > 0, "Memory region must have a nonzero length");
        let layout = Layout::from_size_align(length, 1)
            .map_err(|_| ReservationError { bytes: length, code: 1 })?;
        // SAFETY: layout has a nonzero size (asserted above).
        let pointer = unsafe { alloc_zeroed(layout) };
        if pointer.is_null() {
            return Err(ReservationError { bytes: length, code: 1 });
        }
        Ok(Self {
            base_address,
            length,
            pointer,
        })
    }

    pub fn base_address(&self) -> u32 {
        self.base_address
    }

    pub fn length(&self) -> usize {
        self.length
    }

    /// Translates an iOS address to a byte offset, or returns an error. Uses
    /// 64-bit arithmetic so an address near `u32::MAX` cannot wrap around and
    /// defeat the bounds check.
    fn offset(&self, address: u32, width: usize) -> Result<usize, MemoryAccessError> {
        if address < self.base_address {
            return Err(MemoryAccessError::UnmappedAddress(address));
        }
        let relative = u64::from(address - self.base_address);
        if relative >= self.length as u64 {
            return Err(MemoryAccessError::UnmappedAddress(address));
        }
        if relative + width as u64 > self.length as u64 {
            return Err(MemoryAccessError::OutOfBounds {
                address,
                length: width,
            });
        }
        Ok(relative as usize)
    }
}

impl Drop for FlatPhysicalMemory {
    fn drop(&mut self) {
        let Ok(layout) = Layout::from_size_align(self.length, 1) else {
            return;
        };
        // SAFETY: the pointer came from alloc_zeroed with the same layout.
        unsafe { dealloc(self.pointer, layout) };
    }
}

impl MemoryBus for FlatPhysicalMemory {
    fn length(&self) -> usize {
        self.length
    }

    fn window(&self) -> Option<(u32, u64)> {
        Some((self.base_address, self.length as u64))
    }

    fn read_byte(&mut self, address: u32) -> Result<u8, MemoryAccessError> {
        let index = self.offset(address, 1)?;
        // SAFETY: index is inside the allocation.
        Ok(unsafe { ptr::read(self.pointer.add(index)) })
    }

    fn read_word16(&mut self, address: u32) -> Result<u16, MemoryAccessError> {
        let index = self.offset(address, 2)?;
        // SAFETY: index + 2 is inside the allocation; unaligned read is fine.
        Ok(u16::from_le(unsafe {
            ptr::read_unaligned(self.pointer.add(index).cast::<u16>())
        }))
    }

    fn read_word32(&mut self, address: u32) -> Result<u32, MemoryAccessError> {
        let index = self.offset(address, 4)?;
        // SAFETY: index + 4 is inside the allocation; unaligned read is fine.
        Ok(u32::from_le(unsafe {
            ptr::read_unaligned(self.pointer.add(index).cast::<u32>())
        }))
    }

    fn write_byte(&mut self, value: u8, address: u32) -> Result<(), MemoryAccessError> {
        let index = self.offset(address, 1)?;
        // SAFETY: index is inside the allocation.
        unsafe { ptr::write(self.pointer.add(index), value) };
        Ok(())
    }

    fn write_word16(&mut self, value: u16, address: u32) -> Result<(), MemoryAccessError> {
        let index = self.offset(address, 2)?;
        // SAFETY: index + 2 is inside the allocation; unaligned write is fine.
        unsafe {
            ptr::write_unaligned(self.pointer.add(index).cast::<u16>(), value.to_le());
        }
        Ok(())
    }

    fn write_word32(&mut self, value: u32, address: u32) -> Result<(), MemoryAccessError> {
        let index = self.offset(address, 4)?;
        // SAFETY: index + 4 is inside the allocation; unaligned write is fine.
        unsafe {
            ptr::write_unaligned(self.pointer.add(index).cast::<u32>(), value.to_le());
        }
        Ok(())
    }

    fn write_bytes(&mut self, bytes: &[u8], address: u32) -> Result<(), MemoryAccessError> {
        if bytes.is_empty() {
            return Ok(());
        }
        let index = self.offset(address, bytes.len())?;
        // SAFETY: index..index+len is inside the allocation, no overlap.
        unsafe {
            ptr::copy_nonoverlapping(bytes.as_ptr(), self.pointer.add(index), bytes.len());
        }
        Ok(())
    }

    fn read_bytes(&mut self, count: usize, address: u32) -> Result<Vec<u8>, MemoryAccessError> {
        if count == 0 {
            return Ok(Vec::new());
        }
        let index = self.offset(address, count)?;
        // SAFETY: index..index+count is inside the allocation.
        let bytes = unsafe { std::slice::from_raw_parts(self.pointer.add(index), count) };
        Ok(bytes.to_vec())
    }

    fn fast_path_region(&mut self, address: u32) -> Option<FastPathRegion> {
        if address < self.base_address
            || u64::from(address - self.base_address) >= self.length as u64
        {
            return None;
        }
        Some(FastPathRegion {
            pointer: self.pointer,
            region_base_address: self.base_address,
            region_length: self.length,
        })
    }
}
