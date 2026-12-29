//! Ported from `engine/platform/S5L8930XPowerManager.swift`.

use brighton_memory::MMIODevice;

pub struct S5L8930XPowerManager {

    registers: Vec<u32>,
}

impl S5L8930XPowerManager {
    pub const WINDOW_LENGTH: u32 = 0x6000;
    pub const POWER_STATE_REGISTERS: std::ops::Range<u32> = 0x1010..(0x1010 + 64 * 4);
}

impl Default for S5L8930XPowerManager {
    fn default() -> Self {
        Self::new()
    }
}

impl S5L8930XPowerManager {
    pub fn new() -> Self {
        Self {
            registers: vec![0; (Self::WINDOW_LENGTH / 4) as usize],
        }
    }

    pub fn read_register(&mut self, offset: u32) -> u32 {
        self.registers[(offset / 4) as usize]
    }

    pub fn write_register(&mut self, value: u32, offset: u32) {
        let stored = if Self::POWER_STATE_REGISTERS.contains(&offset) {
            (value & !0xF0) | ((value & 0xF) << 4)
        } else {
            value
        };
        self.registers[(offset / 4) as usize] = stored;
    }
}

impl MMIODevice for S5L8930XPowerManager {
    fn read_register(&mut self, offset: u32) -> u32 {
        S5L8930XPowerManager::read_register(self, offset)
    }

    fn write_register(&mut self, value: u32, offset: u32) {
        S5L8930XPowerManager::write_register(self, value, offset);
    }
}
