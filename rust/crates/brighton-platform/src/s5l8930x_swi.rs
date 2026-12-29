//! Ported from `engine/platform/S5L8930XSWI.swift`.

use brighton_memory::MMIODevice;

pub struct S5L8930XSWI {

    registers: Vec<u32>,
}

impl S5L8930XSWI {
    pub const WINDOW_LENGTH: u32 = 0x1000;
    pub const CONTROL_REGISTER: u32 = 0x14;
    const BUSY: u32 = 1 << 0;
}

impl Default for S5L8930XSWI {
    fn default() -> Self {
        Self::new()
    }
}

impl S5L8930XSWI {
    pub fn new() -> Self {
        Self {
            registers: vec![0; (Self::WINDOW_LENGTH / 4) as usize],
        }
    }

    pub fn read_register(&mut self, offset: u32) -> u32 {
        self.registers[(offset / 4) as usize]
    }

    pub fn write_register(&mut self, value: u32, offset: u32) {
        self.registers[(offset / 4) as usize] = if offset == Self::CONTROL_REGISTER {
            value & !Self::BUSY
        } else {
            value
        };
    }
}

impl MMIODevice for S5L8930XSWI {
    fn read_register(&mut self, offset: u32) -> u32 {
        S5L8930XSWI::read_register(self, offset)
    }

    fn write_register(&mut self, value: u32, offset: u32) {
        S5L8930XSWI::write_register(self, value, offset);
    }
}
