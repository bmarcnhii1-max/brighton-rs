//! Ported from `engine/platform/S5L8922XCLCD.swift`.

use brighton_memory::MMIODevice;

/// m2 scanout registers, also programmed by openiBoot's plat-s5l8920/clcd.c.
pub struct S5L8922XCLCD {

    registers: Vec<u32>,
    set_interrupt_line: Box<dyn FnMut(bool)>,
    pending: bool,
    pub trace_write: Option<Box<dyn FnMut(&str)>>,
}

impl S5L8922XCLCD {
    pub const BASE: u32 = 0x0540_0000;
    pub const WINDOW_LENGTH: u32 = 0x3000;
}

impl S5L8922XCLCD {
    pub fn new(set_interrupt_line: impl FnMut(bool) + 'static) -> Self {
        Self {
            registers: vec![0; (Self::WINDOW_LENGTH / 4) as usize],
            set_interrupt_line: Box::new(set_interrupt_line),
            pending: false,
            trace_write: None,
        }
    }

    pub fn read_register(&mut self, offset: u32) -> u32 {
        let value = self.registers[(offset / 4) as usize];
        match offset {
            0 | 0x1B10 => {
                if value & 1 == 0 {
                    value | 2
                } else {
                    value & !2
                }
            }
            0xC => u32::from(self.pending),
            _ => value,
        }
    }

    pub fn write_register(&mut self, value: u32, offset: u32) {
        if let Some(trace) = self.trace_write.as_mut() {
            trace(&format!("m2 W {offset:04x} = {value:08x}"));
        }
        if offset == 0xC {
            if value & 1 != 0 {
                self.pending = false;
            }
        } else {
            self.registers[(offset / 4) as usize] = if offset == 0 { value & !0x100 } else { value };
        }
        self.update_interrupt_line();
    }

    pub fn frame_ended(&mut self) {
        if self.registers[0] & 1 == 0 {
            return;
        }
        self.pending = true;
        self.update_interrupt_line();
    }

    fn update_interrupt_line(&mut self) {
        let asserted = self.pending && self.registers[2] & 1 != 0;
        (self.set_interrupt_line)(asserted);
    }
}

impl MMIODevice for S5L8922XCLCD {
    fn read_register(&mut self, offset: u32) -> u32 {
        S5L8922XCLCD::read_register(self, offset)
    }

    fn write_register(&mut self, value: u32, offset: u32) {
        S5L8922XCLCD::write_register(self, value, offset);
    }
}
