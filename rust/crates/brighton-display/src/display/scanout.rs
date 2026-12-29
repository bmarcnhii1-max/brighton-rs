//! Display pipe scanout, compositing display layers through the DART into a
//! BGRA8 frame, ported from `DisplayScanout.swift`.

use brighton_memory::MemoryBus;

use crate::device::{BrightonDevice, BrightonSoC};

use super::framebuffer::{FramebufferSource, NoH2PDart};

/// Translation lookup for the display DART (S5L8930X).
pub trait DisplayDart {
    fn has_segments(&self, stream: usize) -> bool;
    fn translate(
        &mut self,
        device_address: u32,
        stream: usize,
        memory: &mut dyn MemoryBus,
    ) -> Option<u32>;
}

/// Translation lookup for the S5L8922 H2P display windows.
pub trait H2PDart {
    fn translate_display(&mut self, address: u32, memory: &mut dyn MemoryBus) -> Option<u32>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Layer {
    pub control: u32,
    pub address: u32,
    pub stride: usize,
    pub width: usize,
    pub height: usize,
}

impl Layer {
    pub fn enabled(&self) -> bool {
        self.control & 1 != 0 && self.address != 0 && self.width > 0 && self.height > 0
    }

    pub fn bytes_per_pixel(&self) -> usize {
        if (self.control >> 8) & 0xF == 4 {
            2
        } else {
            4
        }
    }

    fn empty() -> Self {
        Self {
            control: 0,
            address: 0,
            stride: 0,
            width: 0,
            height: 0,
        }
    }
}

pub struct DisplayScanout<M: MemoryBus, D: DisplayDart, B: FramebufferSource, H: H2PDart = NoH2PDart> {
    memory: M,
    dart: D,
    h2p_dart: Option<H>,
    boot_framebuffer: B,
    m2: bool,
    boot_pixels: Option<Vec<u8>>,
    boot_finished: bool,
    pixel_width: usize,
    pixel_height: usize,
}

impl<M: MemoryBus, D: DisplayDart, B: FramebufferSource> DisplayScanout<M, D, B, NoH2PDart> {
    pub fn new(memory: M, dart: D, boot_framebuffer: B, device: BrightonDevice) -> Self {
        Self::new_with_h2p(memory, dart, boot_framebuffer, device, None)
    }
}

impl<M: MemoryBus, D: DisplayDart, B: FramebufferSource, H: H2PDart>
    DisplayScanout<M, D, B, H>
{
    pub const PIPE_BASE: u32 = 0x8900_0000;
    pub const CLCD_CONTROL: u32 = 0x8920_0050;
    pub const LAYER_OFFSETS: [u32; 2] = [0x4040, 0x5040];
    /// `mapper-clcd` is DART stream 0.
    pub const CLCD_STREAM: usize = 0;

    pub fn new_with_h2p(
        mut memory: M,
        dart: D,
        boot_framebuffer: B,
        device: BrightonDevice,
        h2p_dart: Option<H>,
    ) -> Self {
        let pixel_width = boot_framebuffer.pixel_width();
        let pixel_height = boot_framebuffer.pixel_height();
        let boot_pixels = boot_framebuffer.boot_base_address().and_then(|base| {
            memory
                .read_bytes(pixel_width * pixel_height * 4, base)
                .ok()
        });
        Self {
            memory,
            dart,
            h2p_dart,
            boot_framebuffer,
            m2: device.soc == BrightonSoC::S5L8922,
            boot_pixels,
            boot_finished: false,
            pixel_width,
            pixel_height,
        }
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

    pub fn dart_mut(&mut self) -> &mut D {
        &mut self.dart
    }

    pub fn h2p_dart_mut(&mut self) -> Option<&mut H> {
        self.h2p_dart.as_mut()
    }

    fn word_at(&mut self, address: u32) -> u32 {
        self.memory.read_word32(address).unwrap_or(0)
    }

    pub fn layer(&mut self, index: usize) -> Layer {
        if self.m2 {
            if index >= 2 {
                return Layer::empty();
            }
            let controller = 0x0540_0000u32 | 0x8000_0000;
            let enabled =
                (self.memory.read_word32(controller + 4).unwrap_or(0) & (1 << (4 + index))) != 0;
            let base = controller + 0x20 + (index as u32) * 0x20;
            let control = self.word_at(base);
            let size = self.word_at(base + 0x10);
            let bytes_per_pixel = if (control >> 8) & 0xF == 4 { 2 } else { 4 };
            return Layer {
                control: if enabled { control | 1 } else { control & !1 },
                address: self.word_at(base + 4),
                stride: (self.word_at(base + 8) as usize) * bytes_per_pixel,
                width: (size >> 16) as usize,
                height: (size & 0xFFFF) as usize,
            };
        }
        let Some(offset) = Self::LAYER_OFFSETS.get(index).copied() else {
            return Layer::empty();
        };
        let base = Self::PIPE_BASE + offset;
        let control = self.word_at(base);
        let address = self.word_at(base + 4);
        let stride = (self.word_at(base + 8) & !0x3F) as usize;
        let size = self.word_at(base + 0x20);
        Layer {
            control,
            address,
            stride,
            width: (size >> 16) as usize,
            height: (size & 0xFFFF) as usize,
        }
    }

    pub fn active_layers(&mut self) -> Vec<Layer> {
        let mut layers = Vec::new();
        for index in 0..Self::LAYER_OFFSETS.len() {
            let layer = self.layer(index);
            if layer.enabled() {
                layers.push(layer);
            }
        }
        layers
    }

    /// Whether the boot console is still what the panel is showing.
    pub fn shows_boot_screen(&mut self) -> bool {
        if self.boot_finished || !self.is_lit() {
            return false;
        }
        let Some(boot) = self.boot_framebuffer.boot_base_address() else {
            return false;
        };
        let translated = self.dart.has_segments(Self::CLCD_STREAM);
        let boot_layers = self
            .active_layers()
            .into_iter()
            .all(|layer| self.physical_address(layer.address, translated) == Some(boot));
        let unchanged = match &self.boot_pixels {
            Some(original) => self
                .memory
                .read_bytes(original.len(), boot)
                .map(|current| current == *original)
                .unwrap_or(false),
            None => false,
        };
        if !boot_layers || !unchanged {
            self.boot_finished = true;
            self.boot_pixels = None;
            return false;
        }
        true
    }

    pub fn ios_frame_presented(&mut self) {
        self.boot_finished = true;
        self.boot_pixels = None;
    }

    /// The panel is on: the CLCD is enabled.
    pub fn is_lit(&mut self) -> bool {
        let address = if self.m2 {
            0x0540_0000u32 | 0x8000_0000
        } else {
            Self::CLCD_CONTROL
        };
        (self.memory.read_word32(address).unwrap_or(1) & 1) != 0
    }

    pub fn copy_current_frame(&mut self, buffer: &mut [u8]) {
        let byte_count = self.pixel_width * self.pixel_height * 4;
        if buffer.len() < byte_count {
            return;
        }
        let pixel_count = self.pixel_width * self.pixel_height;
        if !self.is_lit() {
            for pixel in &mut buffer[..byte_count].chunks_exact_mut(4) {
                pixel.copy_from_slice(&0xFF00_0000u32.to_le_bytes());
            }
            return;
        }
        let layers = self.active_layers();
        let Some(&first) = layers.first() else {
            self.boot_framebuffer.copy_current_frame(buffer);
            return;
        };
        let mut output = vec![0u32; pixel_count];
        if first.width < self.pixel_width
            || first.height < self.pixel_height
            || first.address % (first.bytes_per_pixel() as u32) != 0
        {
            output.fill(0xFF00_0000);
        }
        for (index, layer) in layers.into_iter().enumerate() {
            self.draw(layer, &mut output, index > 0);
        }
        for (chunk, pixel) in buffer[..byte_count]
            .chunks_exact_mut(4)
            .zip(output.iter())
        {
            chunk.copy_from_slice(&pixel.to_le_bytes());
        }
    }

    fn draw(&mut self, layer: Layer, output: &mut [u32], blend: bool) {
        let width = layer.width.min(self.pixel_width);
        let height = layer.height.min(self.pixel_height);
        let bytes_per_pixel = layer.bytes_per_pixel();
        let stride = if layer.stride > 0 {
            layer.stride
        } else {
            layer.width * bytes_per_pixel
        };
        let row_bytes = width * bytes_per_pixel;
        let translated = self.dart.has_segments(Self::CLCD_STREAM);
        let row_pixels = self.pixel_width;
        for y in 0..height {
            let row_offset = (y as u64) * (stride as u64);
            if row_offset > u32::MAX as u64 - layer.address as u64 {
                if !blend {
                    let start = y * row_pixels;
                    for x in 0..width {
                        output[start + x] = 0xFF00_0000;
                    }
                }
                continue;
            }
            let row_address = layer.address.wrapping_add(row_offset as u32);
            let row_output = y * row_pixels;
            let mut filled = 0usize;
            while filled < row_bytes {
                let device_address = row_address.wrapping_add(filled as u32);
                let run = (row_bytes - filled).min(0x1000 - (device_address & 0xFFF) as usize);
                let pixels = run / bytes_per_pixel;
                let target = row_output + filled / bytes_per_pixel;
                let source = self
                    .physical_address(device_address, translated)
                    .and_then(|physical| self.memory.read_bytes(run, physical).ok());
                if let Some(source) = source {
                    if bytes_per_pixel == 2 {
                        for x in 0..pixels {
                            let value =
                                u16::from_le_bytes([source[x * 2], source[x * 2 + 1]]);
                            output[target + x] = Self::bgra_from_rgb565(value);
                        }
                    } else if blend {
                        for x in 0..pixels {
                            let value = u32::from_le_bytes([
                                source[x * 4],
                                source[x * 4 + 1],
                                source[x * 4 + 2],
                                source[x * 4 + 3],
                            ]);
                            output[target + x] = Self::over(value, output[target + x]);
                        }
                    } else {
                        for x in 0..pixels {
                            let value = u32::from_le_bytes([
                                source[x * 4],
                                source[x * 4 + 1],
                                source[x * 4 + 2],
                                source[x * 4 + 3],
                            ]);
                            output[target + x] = value | 0xFF00_0000;
                        }
                    }
                } else if !blend {
                    for x in 0..pixels {
                        output[target + x] = 0xFF00_0000;
                    }
                }
                filled += run;
            }
        }
    }

    fn physical_address(&mut self, address: u32, translated: bool) -> Option<u32> {
        if let Some(h2p) = self.h2p_dart.as_mut() {
            return h2p.translate_display(address, &mut self.memory);
        }
        if translated {
            self.dart
                .translate(address, Self::CLCD_STREAM, &mut self.memory)
        } else {
            Some(address)
        }
    }

    pub fn bgra_from_rgb565(pixel: u16) -> u32 {
        let r = u32::from(pixel >> 11) * 255 / 31;
        let g = u32::from((pixel >> 5) & 0x3F) * 255 / 63;
        let b = u32::from(pixel & 0x1F) * 255 / 31;
        0xFF00_0000 | (r << 16) | (g << 8) | b
    }

    /// Premultiplied source-over.
    pub fn over(source: u32, destination: u32) -> u32 {
        let alpha = source >> 24;
        if alpha == 0xFF {
            return source;
        }
        if alpha == 0 {
            return destination;
        }
        let mut result = 0xFF00_0000u32;
        for shift in [0u32, 8, 16] {
            let s = (source >> shift) & 0xFF;
            let d = (destination >> shift) & 0xFF;
            let value = (s + d * (255 - alpha) / 255).min(255);
            result |= value << shift;
        }
        result
    }
}

impl<M: MemoryBus, D: DisplayDart, B: FramebufferSource, H: H2PDart> FramebufferSource
    for DisplayScanout<M, D, B, H>
{
    fn pixel_width(&self) -> usize {
        self.pixel_width
    }

    fn pixel_height(&self) -> usize {
        self.pixel_height
    }

    fn copy_current_frame(&mut self, buffer: &mut [u8]) {
        DisplayScanout::copy_current_frame(self, buffer);
    }
}
