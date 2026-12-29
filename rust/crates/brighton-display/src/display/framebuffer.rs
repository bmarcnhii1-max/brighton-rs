//! `FramebufferSource` protocol ported from `FramebufferSource.swift`.

use brighton_memory::MemoryBus;

use super::scanout::H2PDart;

/// Produces the iOS display contents for the renderer to draw.
pub trait FramebufferSource {
    fn pixel_width(&self) -> usize;
    fn pixel_height(&self) -> usize;

    /// Copies the current frame as tightly-packed BGRA8 (or, for the raw boot
    /// framebuffer, the bytes exactly as the guest wrote them) into `buffer`.
    /// `buffer` must be at least `pixel_width * pixel_height * 4` bytes.
    fn copy_current_frame(&mut self, buffer: &mut [u8]);

    /// Base address of the static boot framebuffer, when this source is an
    /// `IOSFramebuffer`. `DisplayScanout` uses this to watch for reuse of the
    /// boot console memory.
    fn boot_base_address(&self) -> Option<u32> {
        None
    }
}

/// Marker type for scanout instances without an H2P DART.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoH2PDart;

impl H2PDart for NoH2PDart {
    fn translate_display(&mut self, address: u32, _memory: &mut dyn MemoryBus) -> Option<u32> {
        Some(address)
    }
}
