//! Static boot framebuffer ported from `IOSFramebuffer.swift`.

use brighton_memory::MemoryBus;

use super::framebuffer::FramebufferSource;

/// Reads the iOS actual framebuffer out of physical memory with no conversion.
pub struct IOSFramebuffer<M: MemoryBus> {
    memory: M,
    base_address: u32,
    pixel_width: usize,
    pixel_height: usize,
}

impl<M: MemoryBus> IOSFramebuffer<M> {
    pub fn new(
        memory: M,
        base_address: u32,
        pixel_width: usize,
        pixel_height: usize,
    ) -> Self {
        Self {
            memory,
            base_address,
            pixel_width,
            pixel_height,
        }
    }

    pub fn base_address(&self) -> u32 {
        self.base_address
    }

    pub fn pixel_width(&self) -> usize {
        self.pixel_width
    }

    pub fn pixel_height(&self) -> usize {
        self.pixel_height
    }

    pub fn memory_mut(&mut self) -> &mut M {
        &mut self.memory
    }
}

impl<M: MemoryBus> FramebufferSource for IOSFramebuffer<M> {
    fn pixel_width(&self) -> usize {
        self.pixel_width
    }

    fn pixel_height(&self) -> usize {
        self.pixel_height
    }

    fn copy_current_frame(&mut self, buffer: &mut [u8]) {
        let byte_count = self.pixel_width * self.pixel_height * 4;
        if buffer.len() < byte_count {
            return;
        }
        // A memory fault leaves the buffer untouched rather than faking a frame.
        let Ok(frame) = self.memory.read_bytes(byte_count, self.base_address) else {
            return;
        };
        buffer[..byte_count].copy_from_slice(&frame);
    }

    fn boot_base_address(&self) -> Option<u32> {
        Some(self.base_address)
    }
}
