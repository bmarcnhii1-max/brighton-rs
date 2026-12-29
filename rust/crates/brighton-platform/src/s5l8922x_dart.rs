//! Ported from `engine/platform/S5L8922XDART.swift`.

use brighton_memory::{MemoryBus, MMIODevice};

pub struct S5L8922XDART {

    registers: Vec<u32>,
    segments: [u32; 16],
    pub trace_write: Option<Box<dyn FnMut(&str)>>,
}

impl S5L8922XDART {
    pub const BASE: u32 = 0x3FE0_0000;
    pub const WINDOW_LENGTH: u32 = 0x1000;
    pub const DISPLAY_BASE: u32 = 0x3C00_0000;
}

impl Default for S5L8922XDART {
    fn default() -> Self {
        Self::new()
    }
}

impl S5L8922XDART {
    pub fn new() -> Self {
        Self {
            registers: vec![0; (Self::WINDOW_LENGTH / 4) as usize],
            segments: [0; 16],
            trace_write: None,
        }
    }

    pub fn read_register(&mut self, offset: u32) -> u32 {
        self.registers[(offset / 4) as usize]
    }

    pub fn write_register(&mut self, value: u32, offset: u32) {
        if let Some(trace) = self.trace_write.as_mut() {
            trace(&format!("h2p W {offset:04x} = {value:08x}"));
        }
        self.registers[(offset / 4) as usize] = value;
        if offset == 8 {
            self.segments[((value >> 8) & 15) as usize] = value;
        }
    }

    pub fn translate_display(&self, address: u32, memory: &mut dyn MemoryBus) -> Option<u32> {
        if address < Self::DISPLAY_BASE || address >= Self::DISPLAY_BASE + 0x0400_0000 {
            return Some(address);
        }
        let offset = address - Self::DISPLAY_BASE;
        let segment = self.segments[(offset >> 22) as usize];
        if segment & 1 == 0 {
            return None;
        }
        let table_address = 0x4000_0000
            | (segment & 0x0FFF_F000)
            | (((offset >> 12) & 0x3FF) * 4);
        let page = memory.read_word32(table_address).ok()?;
        if page & 1 == 0 {
            return None;
        }
        Some(0x4000_0000 | (page & 0x0FFF_F000) | (address & 0xFFF))
    }
}

impl MMIODevice for S5L8922XDART {
    fn read_register(&mut self, offset: u32) -> u32 {
        S5L8922XDART::read_register(self, offset)
    }

    fn write_register(&mut self, value: u32, offset: u32) {
        S5L8922XDART::write_register(self, value, offset);
    }
}
