//! DART translation helpers used by display scanout, ported from
//! `S5L8930XDART.swift` and `S5L8922XDART.swift`.

use brighton_memory::{MemoryBus, MMIODevice};

use super::scanout::{DisplayDart, H2PDart};

/// S5L8930X display IOMMU (`dart2`), with four streams and 64 segment table
/// entries per stream. Device addresses of streams without a valid segment are
/// treated as physical by the caller (`has_segments`).
pub struct S5L8930XDart {
    registers: Vec<u32>,
    segment_table: Vec<u32>,
}

impl S5L8930XDart {
    pub const WINDOW_LENGTH: u32 = 0x2000;
    pub const STREAM_COUNT: usize = 4;
    pub const SEGMENT_COUNT: usize = 64;

    pub fn new() -> Self {
        Self {
            registers: vec![0; (Self::WINDOW_LENGTH / 4) as usize],
            segment_table: vec![0; Self::STREAM_COUNT * Self::SEGMENT_COUNT],
        }
    }

    pub fn segment_table(&self) -> &[u32] {
        &self.segment_table
    }
}

impl Default for S5L8930XDart {
    fn default() -> Self {
        Self::new()
    }
}

impl MMIODevice for S5L8930XDart {
    fn read_register(&mut self, offset: u32) -> u32 {
        self.registers[(offset / 4) as usize]
    }

    fn write_register(&mut self, value: u32, offset: u32) {
        self.registers[(offset / 4) as usize] = value;
        if offset != 0 {
            return;
        }
        let stream = ((value >> 8) & 3) as usize;
        let segment = ((value >> 22) & 0x3F) as usize;
        match value & 7 {
            4 => self.registers[2] = self.segment_table[stream * Self::SEGMENT_COUNT + segment],
            5 => self.segment_table[stream * Self::SEGMENT_COUNT + segment] = self.registers[2],
            _ => {}
        }
    }
}

impl DisplayDart for S5L8930XDart {
    fn has_segments(&self, stream: usize) -> bool {
        let start = stream * Self::SEGMENT_COUNT;
        self.segment_table[start..start + Self::SEGMENT_COUNT]
            .iter()
            .any(|entry| entry & 1 != 0)
    }

    fn translate(
        &mut self,
        device_address: u32,
        stream: usize,
        memory: &mut dyn MemoryBus,
    ) -> Option<u32> {
        let entry = self.segment_table
            [stream * Self::SEGMENT_COUNT + ((device_address >> 22) & 0x3F) as usize];
        if entry & 1 == 0 {
            return None;
        }
        let page = memory
            .read_word32((entry & !0xFFF) + ((device_address >> 12) & 0x3FF) * 4)
            .ok()?;
        if page & 1 == 0 {
            return None;
        }
        Some((page & !0xFFF) | (device_address & 0xFFF))
    }
}

/// S5L8922 H2P display translation windows.
pub struct S5L8922XDart {
    registers: Vec<u32>,
    segments: [u32; 16],
}

impl S5L8922XDart {
    pub const BASE: u32 = 0x3FE0_0000;
    pub const WINDOW_LENGTH: u32 = 0x1000;
    pub const DISPLAY_BASE: u32 = 0x3C00_0000;

    pub fn new() -> Self {
        Self {
            registers: vec![0; (Self::WINDOW_LENGTH / 4) as usize],
            segments: [0; 16],
        }
    }
}

impl Default for S5L8922XDart {
    fn default() -> Self {
        Self::new()
    }
}

impl MMIODevice for S5L8922XDart {
    fn read_register(&mut self, offset: u32) -> u32 {
        self.registers[(offset / 4) as usize]
    }

    fn write_register(&mut self, value: u32, offset: u32) {
        self.registers[(offset / 4) as usize] = value;
        if offset == 8 {
            self.segments[((value >> 8) & 15) as usize] = value;
        }
    }
}

impl H2PDart for S5L8922XDart {
    fn translate_display(&mut self, address: u32, memory: &mut dyn MemoryBus) -> Option<u32> {
        if !(Self::DISPLAY_BASE..Self::DISPLAY_BASE + 0x0400_0000).contains(&address) {
            return Some(address);
        }
        let offset = address - Self::DISPLAY_BASE;
        let segment = self.segments[(offset >> 22) as usize];
        if segment & 1 == 0 {
            return None;
        }
        let page = memory
            .read_word32(
                0x4000_0000 | (segment & 0x0FFF_F000) | (((offset >> 12) & 0x3FF) * 4),
            )
            .ok()?;
        if page & 1 == 0 {
            return None;
        }
        Some(0x4000_0000 | (page & 0x0FFF_F000) | (address & 0xFFF))
    }
}
