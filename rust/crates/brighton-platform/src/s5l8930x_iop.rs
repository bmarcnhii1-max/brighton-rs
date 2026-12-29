//! Ported from `engine/platform/S5L8930XIOP.swift`.

use brighton_memory::MMIODevice;

pub struct S5L8930XIOP {

    registers: Vec<u32>,
    stopped: bool,
    pub log: Option<Box<dyn FnMut(&str)>>,
}

impl S5L8930XIOP {
    pub const WINDOW_LENGTH: u32 = 0x1000;
    pub const CONTROL_REGISTER: u32 = 0x100;
    const STOP_REQUEST: u32 = 1 << 4;
    const RUN_REQUEST: u32 = 1 << 0;
    const STOPPED_STATUS: u32 = 1 << 1;
}

impl Default for S5L8930XIOP {
    fn default() -> Self {
        Self::new()
    }
}

impl S5L8930XIOP {
    pub fn new() -> Self {
        Self {
            registers: vec![0; (Self::WINDOW_LENGTH / 4) as usize],
            stopped: true,
            log: None,
        }
    }

    pub fn read_register(&mut self, offset: u32) -> u32 {
        let value = self.registers[(offset / 4) as usize];
        if let Some(log) = self.log.as_mut() {
            log(&format!("iop| read {offset:03x} -> {value:08x}"));
        }
        if offset != Self::CONTROL_REGISTER {
            return value;
        }
        (value & !Self::STOPPED_STATUS) | if self.stopped { Self::STOPPED_STATUS } else { 0 }
    }

    pub fn write_register(&mut self, value: u32, offset: u32) {
        self.registers[(offset / 4) as usize] = value;
        if let Some(log) = self.log.as_mut() {
            log(&format!("iop| write {offset:03x} <- {value:08x}"));
        }
        if offset != Self::CONTROL_REGISTER {
            return;
        }
        if value & Self::STOP_REQUEST != 0 {
            self.stopped = true;
        } else if value & Self::RUN_REQUEST != 0 {
            self.stopped = false;
        }
    }
}

impl MMIODevice for S5L8930XIOP {
    fn read_register(&mut self, offset: u32) -> u32 {
        S5L8930XIOP::read_register(self, offset)
    }

    fn write_register(&mut self, value: u32, offset: u32) {
        S5L8930XIOP::write_register(self, value, offset);
    }
}
