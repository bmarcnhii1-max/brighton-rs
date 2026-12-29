//! Ported from `engine/platform/S5L8930XDART.swift`.

use brighton_memory::{MemoryBus, MMIODevice};

pub struct S5L8930XDART {

    registers: Vec<u32>,
    segment_table: Vec<u32>,
}

impl S5L8930XDART {
    pub const WINDOW_LENGTH: u32 = 0x2000;
    pub const STREAM_COUNT: usize = 4;
    pub const SEGMENT_COUNT: usize = 64;
}

impl Default for S5L8930XDART {
    fn default() -> Self {
        Self::new()
    }
}

impl S5L8930XDART {
    pub fn new() -> Self {
        Self {
            registers: vec![0; (Self::WINDOW_LENGTH / 4) as usize],
            segment_table: vec![0; Self::STREAM_COUNT * Self::SEGMENT_COUNT],
        }
    }

    pub fn segment_table(&self) -> &[u32] {
        &self.segment_table
    }

    pub fn read_register(&mut self, offset: u32) -> u32 {
        self.registers[(offset / 4) as usize]
    }

    pub fn write_register(&mut self, value: u32, offset: u32) {
        self.registers[(offset / 4) as usize] = value;
        if offset != 0 {
            return;
        }
        let stream = ((value >> 8) & 3) as usize;
        let segment = ((value >> 22) & 0x3F) as usize;
        match value & 7 {
            4 => {
                self.registers[2] =
                    self.segment_table[stream * Self::SEGMENT_COUNT + segment];
            }
            5 => {
                self.segment_table[stream * Self::SEGMENT_COUNT + segment] =
                    self.registers[2];
            }
            _ => {}
        }
    }

    /// Whether the kernel has set up any segment for `stream` yet.
    pub fn has_segments(&self, stream: usize) -> bool {
        let start = stream * Self::SEGMENT_COUNT;
        self.segment_table[start..start + Self::SEGMENT_COUNT]
            .iter()
            .any(|entry| entry & 1 != 0)
    }

    /// The physical address `device_address` maps to for `stream`, or `None`
    /// when the segment or page isn't valid.
    pub fn translate(
        &self,
        device_address: u32,
        stream: usize,
        memory: &mut dyn MemoryBus,
    ) -> Option<u32> {
        let entry =
            self.segment_table[stream * Self::SEGMENT_COUNT + ((device_address >> 22) & 0x3F) as usize];
        if entry & 1 == 0 {
            return None;
        }
        let page_address =
            (entry & !0xFFF) + (((device_address >> 12) & 0x3FF) * 4);
        let page = memory.read_word32(page_address).ok()?;
        if page & 1 == 0 {
            return None;
        }
        Some((page & !0xFFF) | (device_address & 0xFFF))
    }
}

impl MMIODevice for S5L8930XDART {
    fn read_register(&mut self, offset: u32) -> u32 {
        S5L8930XDART::read_register(self, offset)
    }

    fn write_register(&mut self, value: u32, offset: u32) {
        S5L8930XDART::write_register(self, value, offset);
    }
}
