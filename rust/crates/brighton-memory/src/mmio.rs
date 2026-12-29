use crate::{MemoryAccessError, MemoryBus};

/// A memory-mapped hardware device: a window of 32-bit registers whose reads
/// and writes have real side effects.
pub trait MMIODevice {
    /// `offset` is relative to the device's window and 4-byte aligned.
    fn read_register(&mut self, offset: u32) -> u32;
    fn write_register(&mut self, value: u32, offset: u32);
}

/// Places an `MMIODevice` at one physical address window on a
/// `SegmentedMemoryBus`. Byte and halfword writes are narrowed from / merged
/// into the containing 32-bit register (a read-modify-write for stores).
pub struct MMIORegion<D: MMIODevice> {
    base_address: u32,
    length: usize,
    device: D,
}

impl<D: MMIODevice> MMIORegion<D> {
    pub fn new(device: D, base_address: u32, length: u32) -> Self {
        Self {
            base_address,
            length: length as usize,
            device,
        }
    }

    pub fn base_address(&self) -> u32 {
        self.base_address
    }

    pub fn device(&self) -> &D {
        &self.device
    }

    pub fn device_mut(&mut self) -> &mut D {
        &mut self.device
    }

    fn offset(&self, address: u32) -> Result<u32, MemoryAccessError> {
        if address < self.base_address {
            return Err(MemoryAccessError::UnmappedAddress(address));
        }
        let relative = (address - self.base_address) as u64;
        if relative >= self.length as u64 {
            return Err(MemoryAccessError::UnmappedAddress(address));
        }
        Ok(relative as u32)
    }

    fn merge(&mut self, value: u32, width: u32, offset: u32) {
        let shift = (offset & 3) * 8;
        let low_mask: u32 = if width == 32 {
            0xFFFF_FFFF
        } else {
            (1u32 << width) - 1
        };
        let mask = low_mask << shift;
        let current = self.device.read_register(offset & !3);
        self.device
            .write_register((current & !mask) | ((value << shift) & mask), offset & !3);
    }
}

impl<D: MMIODevice> MemoryBus for MMIORegion<D> {
    fn length(&self) -> usize {
        self.length
    }

    fn window(&self) -> Option<(u32, u64)> {
        Some((self.base_address, self.length as u64))
    }

    fn read_word32(&mut self, address: u32) -> Result<u32, MemoryAccessError> {
        let offset = self.offset(address)?;
        let aligned = self.device.read_register(offset & !3);
        Ok(if offset & 3 == 0 {
            aligned
        } else {
            aligned >> ((offset & 3) * 8)
        })
    }

    fn read_word16(&mut self, address: u32) -> Result<u16, MemoryAccessError> {
        let offset = self.offset(address)?;
        Ok(self
            .device
            .read_register(offset & !3)
            .wrapping_shr((offset & 3) * 8) as u16)
    }

    fn read_byte(&mut self, address: u32) -> Result<u8, MemoryAccessError> {
        let offset = self.offset(address)?;
        Ok(self
            .device
            .read_register(offset & !3)
            .wrapping_shr((offset & 3) * 8) as u8)
    }

    fn write_word32(&mut self, value: u32, address: u32) -> Result<(), MemoryAccessError> {
        let offset = self.offset(address)?;
        if offset & 3 == 0 {
            self.device.write_register(value, offset);
        } else {
            self.merge(value, 32, offset);
        }
        Ok(())
    }

    fn write_word16(&mut self, value: u16, address: u32) -> Result<(), MemoryAccessError> {
        let offset = self.offset(address)?;
        self.merge(u32::from(value), 16, offset);
        Ok(())
    }

    fn write_byte(&mut self, value: u8, address: u32) -> Result<(), MemoryAccessError> {
        let offset = self.offset(address)?;
        self.merge(u32::from(value), 8, offset);
        Ok(())
    }
}
