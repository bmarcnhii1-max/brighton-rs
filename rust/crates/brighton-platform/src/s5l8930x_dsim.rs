//! Ported from `engine/platform/S5L8930XDSIM.swift`.

use brighton_memory::MMIODevice;

pub struct S5L8930XDSIM {



    registers: Vec<u32>,
    read_response: Vec<u32>,
    /// Answers a read request packet: its data type (low 6 bits of the
    /// header) and two parameter bytes, to the response words the panel
    /// sends back.
    pub panel: Box<dyn FnMut(u8, u8, u8) -> Vec<u32>>,
    /// Diagnostic hook: one line per packet sent.
    pub trace_packet: Option<Box<dyn FnMut(&str)>>,
}

impl S5L8930XDSIM {
    pub const WINDOW_LENGTH: u32 = 0x1000;
    pub const STATUS: u32 = 0x00;
    pub const CLOCK_CONTROL: u32 = 0x08;
    pub const ESCAPE_MODE: u32 = 0x14;
    pub const INTERRUPT_SOURCE: u32 = 0x2C;
    pub const PACKET_HEADER: u32 = 0x34;
    pub const READ_FIFO: u32 = 0x3C;
    pub const FIFO_CONTROL: u32 = 0x44;
    pub const PLL_STABLE: u32 = 1 << 31;
    pub const RESET_DONE: u32 = 1 << 20;
    pub const HIGH_SPEED_CLOCK_READY: u32 = 1 << 10;
    pub const CLOCK_LANE_ULPS: u32 = 1 << 9;
    pub const CLOCK_LANE_STOP: u32 = 1 << 8;
    pub const DATA_LANES_ULPS: u32 = 0xF << 4;
    pub const DATA_LANES_STOP: u32 = 0xF;
    pub const READ_DATA_DONE: u32 = 1 << 18;
    pub const READ_FIFO_EMPTY: u32 = 1 << 24;
}

impl Default for S5L8930XDSIM {
    fn default() -> Self {
        Self::new()
    }
}

impl S5L8930XDSIM {
    pub fn new() -> Self {
        Self {
            registers: vec![0; (Self::WINDOW_LENGTH / 4) as usize],
            read_response: Vec::new(),
            panel: Box::new(Self::silent_panel),
            trace_packet: None,
        }
    }

    pub fn read_register(&mut self, offset: u32) -> u32 {
        match offset {
            Self::STATUS => self.computed_status(),
            Self::READ_FIFO => {
                if self.read_response.is_empty() {
                    0
                } else {
                    self.read_response.remove(0)
                }
            }
            Self::FIFO_CONTROL => {
                self.registers[(offset / 4) as usize]
                    | if self.read_response.is_empty() {
                        Self::READ_FIFO_EMPTY
                    } else {
                        0
                    }
            }
            _ => self.registers[(offset / 4) as usize],
        }
    }

    pub fn write_register(&mut self, value: u32, offset: u32) {
        match offset {
            Self::INTERRUPT_SOURCE => {
                self.registers[(offset / 4) as usize] &= !value;
            }
            Self::PACKET_HEADER => {
                self.registers[(offset / 4) as usize] = value;
                self.send(value);
            }
            _ => {
                self.registers[(offset / 4) as usize] = value;
            }
        }
    }

    fn computed_status(&self) -> u32 {
        let escape = self.registers[(Self::ESCAPE_MODE / 4) as usize];
        let clock_ulps = escape & 0b0011 == 0b0010;
        let data_ulps = escape & 0b1100 == 0b1000;
        let mut status = Self::PLL_STABLE | Self::RESET_DONE;
        if self.registers[(Self::CLOCK_CONTROL / 4) as usize] & 0x8000_0000 != 0 {
            status |= Self::HIGH_SPEED_CLOCK_READY;
        }
        status |= if clock_ulps {
            Self::CLOCK_LANE_ULPS
        } else {
            Self::CLOCK_LANE_STOP
        };
        status |= if data_ulps {
            Self::DATA_LANES_ULPS
        } else {
            Self::DATA_LANES_STOP
        };
        status
    }

    fn send(&mut self, header: u32) {
        let data_type = (header & 0x3F) as u8;
        let data0 = ((header >> 8) & 0xFF) as u8;
        let data1 = ((header >> 16) & 0xFF) as u8;
        if let Some(trace) = self.trace_packet.as_mut() {
            trace(&format!(
                "DSI packet type {data_type:02x} data {data0:02x} {data1:02x}"
            ));
        }
        if !Self::is_read_request(data_type) {
            return;
        }
        self.read_response = (self.panel)(data_type, data0, data1);
        self.registers[(Self::INTERRUPT_SOURCE / 4) as usize] |= Self::READ_DATA_DONE;
    }

    /// Generic reads with 0, 1 or 2 parameters, and the DCS read.
    pub fn is_read_request(data_type: u8) -> bool {
        matches!(data_type, 0x04 | 0x14 | 0x24 | 0x06)
    }

    /// A panel that answers every read with a one-byte zero: a DCS short
    /// read response (`0x21`) to a DCS read, a generic one (`0x11`)
    /// otherwise.
    pub fn silent_panel(data_type: u8, _data0: u8, _data1: u8) -> Vec<u32> {
        vec![if data_type == 0x06 { 0x21 } else { 0x11 }]
    }
}

impl MMIODevice for S5L8930XDSIM {
    fn read_register(&mut self, offset: u32) -> u32 {
        S5L8930XDSIM::read_register(self, offset)
    }

    fn write_register(&mut self, value: u32, offset: u32) {
        S5L8930XDSIM::write_register(self, value, offset);
    }
}
