//! Ported from `engine/platform/S5L8922XScaler.swift`.

use brighton_memory::MMIODevice;

pub struct S5L8922XScaler {

    registers: Vec<u32>,
    pub trace_write: Option<Box<dyn FnMut(&str)>>,
}

impl S5L8922XScaler {
    pub const BASE: u32 = 0x0550_0000;
    pub const WINDOW_LENGTH: u32 = 0x1000;
}

impl Default for S5L8922XScaler {
    fn default() -> Self {
        Self::new()
    }
}

impl S5L8922XScaler {
    pub fn new() -> Self {
        Self {
            registers: vec![0; (Self::WINDOW_LENGTH / 4) as usize],
            trace_write: None,
        }
    }

    pub fn read_register(&mut self, offset: u32) -> u32 {
        self.registers[(offset / 4) as usize]
    }

    pub fn write_register(&mut self, value: u32, offset: u32) {
        if let Some(trace) = self.trace_write.as_mut() {
            trace(&format!("scaler W {offset:04x} = {value:08x}"));
        }
        if offset == 4 && value & 2 != 0 {
            self.registers = vec![0; (Self::WINDOW_LENGTH / 4) as usize];
        } else {
            self.registers[(offset / 4) as usize] = value;
        }
    }
}

impl MMIODevice for S5L8922XScaler {
    fn read_register(&mut self, offset: u32) -> u32 {
        S5L8922XScaler::read_register(self, offset)
    }

    fn write_register(&mut self, value: u32, offset: u32) {
        S5L8922XScaler::write_register(self, value, offset);
    }
}
