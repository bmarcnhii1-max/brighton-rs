//! Ported from `engine/platform/S5L8930XDisplay.swift` (`S5L8930XDisplayPipe`
//! and `S5L8930XCLCD`).

use brighton_memory::MMIODevice;

/// The LCD's display pipe (device tree `clcd` `reg` index 0).
pub struct S5L8930XDisplayPipe {


    set_interrupt_line: Box<dyn FnMut(bool)>,
    registers: Vec<u32>,
    command: Option<Command>,
    pending_commands: Vec<(u32, Vec<u32>)>,
    swap_count: usize,
    pub trace_write: Option<Box<dyn FnMut(&str)>>,
}

impl S5L8930XDisplayPipe {
    pub const WINDOW_LENGTH: u32 = 0x7000;
    pub const INTERRUPT_ENABLE: u32 = 0x1028;
    pub const INTERRUPT_STATUS: u32 = 0x102C;
    pub const COMMAND_FIFO: u32 = 0x103C;
    pub const COMPLETED_COMMAND_ID: u32 = 0x1048;
    pub const VBLANK: u32 = 1 << 0;
    pub const COMMAND_DONE: u32 = 1 << 8;
    const LAYER_ADDRESS_REGISTERS: [u32; 2] = [0x4044, 0x5044];
}

struct Command {
    id: u32,
    remaining: usize,
    words: Vec<u32>,
}

impl S5L8930XDisplayPipe {
    pub fn new(set_interrupt_line: impl FnMut(bool) + 'static) -> Self {
        Self {
            set_interrupt_line: Box::new(set_interrupt_line),
            registers: vec![0; (Self::WINDOW_LENGTH / 4) as usize],
            command: None,
            pending_commands: Vec::new(),
            swap_count: 0,
            trace_write: None,
        }
    }

    pub fn swap_count(&self) -> usize {
        self.swap_count
    }

    fn store(&mut self, value: u32, offset: u32) {
        let index = (offset / 4) as usize;
        if Self::LAYER_ADDRESS_REGISTERS.contains(&offset) && self.registers[index] != value {
            self.swap_count += 1;
        }
        self.registers[index] = value;
    }

    pub fn read_register(&mut self, offset: u32) -> u32 {
        self.registers[(offset / 4) as usize]
    }

    pub fn write_register(&mut self, value: u32, offset: u32) {
        if let Some(trace) = self.trace_write.as_mut() {
            trace(&format!("W {offset:04x} = {value:08x}"));
        }
        match offset {
            Self::INTERRUPT_STATUS => {
                self.registers[(offset / 4) as usize] &= !value;
            }
            Self::COMMAND_FIFO => self.receive_command_word(value),
            _ => self.store(value, offset),
        }
        self.update_interrupt_line();
    }

    /// The end of a frame: commands written since the last one take effect.
    pub fn frame_ended(&mut self) {
        let mut status = Self::VBLANK;
        let pending: Vec<(u32, Vec<u32>)> = std::mem::take(&mut self.pending_commands);
        for (id, words) in pending {
            self.apply(&words);
            self.registers[(Self::COMPLETED_COMMAND_ID / 4) as usize] = id;
            status |= Self::COMMAND_DONE;
        }
        self.registers[(Self::INTERRUPT_STATUS / 4) as usize] |= status;
        self.update_interrupt_line();
    }

    fn receive_command_word(&mut self, word: u32) {
        if self.command.is_some() {
            let mut finished = false;
            if let Some(current) = self.command.as_mut() {
                current.words.push(word);
                current.remaining -= 1;
                finished = current.remaining == 0;
            }
            if finished {
                if let Some(current) = self.command.take() {
                    self.pending_commands.push((current.id, current.words));
                }
            }
        } else if word & 0x8000_0000 != 0 {
            let count = ((word >> 16) & 0x3FF) as usize;
            if count == 0 {
                self.pending_commands.push((word & 0xFFFF, Vec::new()));
            } else {
                self.command = Some(Command {
                    id: word & 0xFFFF,
                    remaining: count,
                    words: Vec::new(),
                });
            }
        }
    }

    fn apply(&mut self, words: &[u32]) {
        let mut index = 0usize;
        while index < words.len() {
            let count = ((words[index] >> 16) & 0xFF) as usize;
            let start = words[index] & 0xFFFF;
            for n in 0..count {
                if index + 1 + n < words.len() {
                    let offset = start.wrapping_add((n * 4) as u32);
                    if offset < Self::WINDOW_LENGTH {
                        self.store(words[index + 1 + n], offset);
                    }
                }
            }
            index += 1 + count;
        }
    }

    fn update_interrupt_line(&mut self) {
        let asserted = self.registers[(Self::INTERRUPT_STATUS / 4) as usize]
            & self.registers[(Self::INTERRUPT_ENABLE / 4) as usize]
            != 0;
        (self.set_interrupt_line)(asserted);
    }
}

impl MMIODevice for S5L8930XDisplayPipe {
    fn read_register(&mut self, offset: u32) -> u32 {
        S5L8930XDisplayPipe::read_register(self, offset)
    }

    fn write_register(&mut self, value: u32, offset: u32) {
        S5L8930XDisplayPipe::write_register(self, value, offset);
    }
}

/// The CLCD block itself (device tree `clcd` `reg` index 1).
pub struct S5L8930XCLCD {

    set_interrupt_line: Box<dyn FnMut(bool)>,
    registers: Vec<u32>,
}

impl S5L8930XCLCD {
    pub const WINDOW_LENGTH: u32 = 0x1000;
    pub const INTERRUPT_STATUS: u32 = 0x68;
    pub const VSYNC: u32 = 1 << 2;
    pub const RESET: u32 = 0x00;
    pub const SOFT_RESET: u32 = 1 << 8;
    pub const CONTROL: u32 = 0x50;
    pub const ENABLED: u32 = 1 << 0;
    pub const STOPPED: u32 = 1 << 1;
}

impl S5L8930XCLCD {
    pub fn new(set_interrupt_line: impl FnMut(bool) + 'static) -> Self {
        Self {
            set_interrupt_line: Box::new(set_interrupt_line),
            registers: vec![0; (Self::WINDOW_LENGTH / 4) as usize],
        }
    }

    pub fn read_register(&mut self, offset: u32) -> u32 {
        let value = self.registers[(offset / 4) as usize];
        if offset != Self::CONTROL {
            return value;
        }
        if value & Self::ENABLED != 0 {
            value & !Self::STOPPED
        } else {
            value | Self::STOPPED
        }
    }

    pub fn write_register(&mut self, value: u32, offset: u32) {
        if offset == Self::INTERRUPT_STATUS {
            self.registers[(offset / 4) as usize] &= !value;
            self.update_interrupt_line();
        } else if offset == Self::RESET {
            self.registers[(offset / 4) as usize] = value & !Self::SOFT_RESET;
        } else {
            self.registers[(offset / 4) as usize] = value;
        }
    }

    /// The end of a frame.
    pub fn frame_ended(&mut self) {
        self.registers[(Self::INTERRUPT_STATUS / 4) as usize] |= Self::VSYNC;
        self.update_interrupt_line();
    }

    fn update_interrupt_line(&mut self) {
        let asserted = self.registers[(Self::INTERRUPT_STATUS / 4) as usize] & 0xF != 0;
        (self.set_interrupt_line)(asserted);
    }
}

impl MMIODevice for S5L8930XCLCD {
    fn read_register(&mut self, offset: u32) -> u32 {
        S5L8930XCLCD::read_register(self, offset)
    }

    fn write_register(&mut self, value: u32, offset: u32) {
        S5L8930XCLCD::write_register(self, value, offset);
    }
}
