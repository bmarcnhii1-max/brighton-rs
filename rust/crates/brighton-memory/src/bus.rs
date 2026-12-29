use crate::MemoryAccessError;

/// A raw, stable host pointer to the backing storage of the region covering an
/// address (Swift `fastPathRegion`); used by the CPU fast path, display scanout
/// and translated code.
#[derive(Debug, Clone, Copy)]
pub struct FastPathRegion {
    pub pointer: *mut u8,
    pub region_base_address: u32,
    pub region_length: usize,
}

/// Byte-addressable memory access: the shape both physical RAM and
/// memory-mapped devices present to the CPU/MMU. Reads and writes are
/// little-endian at this layer (ARMv7 on Apple A4 runs little-endian).
pub trait MemoryBus {
    /// Total addressable length in bytes.
    fn length(&self) -> usize;

    /// The physical address window this bus answers for, when it is one window.
    fn window(&self) -> Option<(u32, u64)> {
        None
    }

    fn read_byte(&mut self, address: u32) -> Result<u8, MemoryAccessError>;
    fn read_word16(&mut self, address: u32) -> Result<u16, MemoryAccessError>;
    fn read_word32(&mut self, address: u32) -> Result<u32, MemoryAccessError>;

    fn write_byte(&mut self, value: u8, address: u32) -> Result<(), MemoryAccessError>;
    fn write_word16(&mut self, value: u16, address: u32) -> Result<(), MemoryAccessError>;
    fn write_word32(&mut self, value: u32, address: u32) -> Result<(), MemoryAccessError>;

    /// Writes a contiguous run of bytes; the default loops over `write_byte`.
    fn write_bytes(&mut self, bytes: &[u8], address: u32) -> Result<(), MemoryAccessError> {
        for (offset, byte) in bytes.iter().enumerate() {
            self.write_byte(*byte, address.wrapping_add(offset as u32))?;
        }
        Ok(())
    }

    /// Reads a contiguous run of `count` bytes; the default loops over
    /// `read_byte`.
    fn read_bytes(&mut self, count: usize, address: u32) -> Result<Vec<u8>, MemoryAccessError> {
        let mut bytes = Vec::with_capacity(count);
        for offset in 0..count {
            bytes.push(self.read_byte(address.wrapping_add(offset as u32))?);
        }
        Ok(bytes)
    }

    /// Returns the backing storage of the region covering `address`, or `None`
    /// when it cannot offer one.
    fn fast_path_region(&mut self, _address: u32) -> Option<FastPathRegion> {
        None
    }
}
