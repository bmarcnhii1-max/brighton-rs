//! Ported from `engine/platform/S5L8930XUART.swift`.

use std::cell::RefCell;
use std::rc::Rc;

use brighton_memory::MMIODevice;

/// The other end of a UART's wires, used on the emulation thread only.
pub trait SerialLink {
    /// Returns how many transmitted bytes the link accepted.
    fn transmit(&mut self, bytes: &[u8]) -> usize;
    /// Returns how many bytes it put in the buffer for the receiver.
    fn receive(&mut self, buffer: &mut [u8]) -> usize;
}

pub type SharedSerialLink = Rc<RefCell<dyn SerialLink>>;

/// The S5L8930X UART (device tree `uart-1,samsung`, `uart-version` 1).
pub struct S5L8930XUART {




    registers: Vec<u32>,
    receive_fifo: Vec<u8>,
    transmit_fifo: Vec<u8>,
    incoming: [u8; Self::FIFO_DEPTH],
    pending: u32,
    set_interrupt_line: Box<dyn FnMut(bool)>,
    /// Bytes on an unconnected line go nowhere, as on hardware.
    link: Option<SharedSerialLink>,
}

impl S5L8930XUART {
    pub const WINDOW_LENGTH: u32 = 0x1000;
    pub const FIFO_DEPTH: usize = 16;
    pub const CONTROL: u32 = 0x04;
    pub const FIFO_CONTROL: u32 = 0x08;
    pub const MODEM_CONTROL: u32 = 0x0C;
    pub const STATUS: u32 = 0x10;
    pub const ERROR_STATUS: u32 = 0x14;
    pub const FIFO_STATUS: u32 = 0x18;
    pub const MODEM_STATUS: u32 = 0x1C;
    pub const TRANSMIT_HOLDING: u32 = 0x20;
    pub const RECEIVE_BUFFER: u32 = 0x24;
    pub const RECEIVE_READY: u32 = 1 << 0;
    pub const TRANSMITTER_EMPTY: u32 = 0x6;
    pub const RECEIVE_TIMEOUT_PENDING: u32 = 1 << 4;
    pub const TRANSMIT_PENDING: u32 = 1 << 5;
    pub const PENDING_BITS: u32 = 0x178;
    pub const RECEIVE_INTERRUPT_ENABLES: u32 = 0x1880;
    pub const TRANSMIT_INTERRUPT_ENABLE: u32 = 0x2000;
    pub const ERROR_INTERRUPT_ENABLES: u32 = 0x14000;
    pub const RESET_RECEIVE_FIFO: u32 = 1 << 1;
    pub const RESET_TRANSMIT_FIFO: u32 = 1 << 2;
    pub const REQUEST_TO_SEND: u32 = 1 << 0;
    pub const AUTO_FLOW_CONTROL: u32 = 1 << 4;
}

impl S5L8930XUART {
    pub fn new(set_interrupt_line: impl FnMut(bool) + 'static) -> Self {
        Self {
            registers: vec![0; (Self::WINDOW_LENGTH / 4) as usize],
            receive_fifo: Vec::new(),
            transmit_fifo: Vec::new(),
            incoming: [0; Self::FIFO_DEPTH],
            pending: Self::TRANSMIT_PENDING,
            set_interrupt_line: Box::new(set_interrupt_line),
            link: None,
        }
    }

    pub fn set_link<L: SerialLink + 'static>(&mut self, link: Rc<RefCell<L>>) {
        let shared: SharedSerialLink = link;
        self.link = Some(shared);
    }

    pub fn set_link_shared(&mut self, link: Option<SharedSerialLink>) {
        self.link = link;
    }

    pub fn clear_link(&mut self) {
        self.link = None;
    }

    fn register(&self, offset: u32) -> u32 {
        self.registers[(offset / 4) as usize]
    }

    /// The receiver takes bytes once the driver set interrupt or polling
    /// mode and asks for them through rts or automatic flow control.
    fn receiving(&self) -> bool {
        self.register(Self::CONTROL) & 0x3 == 1
            && self.register(Self::MODEM_CONTROL) & (Self::REQUEST_TO_SEND | Self::AUTO_FLOW_CONTROL)
                != 0
    }

    pub fn read_register(&mut self, offset: u32) -> u32 {
        match offset {
            Self::STATUS => {
                let mut value = self.pending;
                if !self.receive_fifo.is_empty() {
                    value |= Self::RECEIVE_READY;
                }
                if self.transmit_fifo.is_empty() {
                    value |= Self::TRANSMITTER_EMPTY;
                }
                value
            }
            Self::ERROR_STATUS => 0,
            Self::FIFO_STATUS => {
                Self::count(self.receive_fifo.len(), 0, 8)
                    | Self::count(self.transmit_fifo.len(), 4, 9)
            }
            Self::MODEM_STATUS => 1,
            Self::RECEIVE_BUFFER => {
                if self.receive_fifo.is_empty() {
                    return 0;
                }
                let byte = self.receive_fifo.remove(0);
                if self.receive_fifo.is_empty() {
                    self.service();
                }
                u32::from(byte)
            }
            _ => self.register(offset),
        }
    }

    fn count(count: usize, shift: u32, full: u32) -> u32 {
        if count >= Self::FIFO_DEPTH {
            1 << full
        } else {
            (count as u32) << shift
        }
    }

    pub fn write_register(&mut self, value: u32, offset: u32) {
        match offset {
            Self::STATUS => {
                self.pending &= !(value & Self::PENDING_BITS);
            }
            Self::FIFO_CONTROL => {
                if value & Self::RESET_RECEIVE_FIFO != 0 {
                    self.receive_fifo.clear();
                }
                if value & Self::RESET_TRANSMIT_FIFO != 0 {
                    self.transmit_fifo.clear();
                    self.pending |= Self::TRANSMIT_PENDING;
                }
                self.registers[(offset / 4) as usize] =
                    value & !(Self::RESET_RECEIVE_FIFO | Self::RESET_TRANSMIT_FIFO);
            }
            Self::TRANSMIT_HOLDING => {
                if self.transmit_fifo.len() < Self::FIFO_DEPTH {
                    self.transmit_fifo.push(value as u8);
                }
            }
            Self::ERROR_STATUS | Self::FIFO_STATUS | Self::MODEM_STATUS | Self::RECEIVE_BUFFER => {}
            _ => {
                self.registers[(offset / 4) as usize] = value;
            }
        }
        self.service();
    }

    /// Moves bytes between the fifos and the link and updates the interrupt
    /// line.
    pub fn service(&mut self) {
        if !self.transmit_fifo.is_empty() {
            let sent = match self.link.clone() {
                Some(link) => link.borrow_mut().transmit(&self.transmit_fifo),
                None => self.transmit_fifo.len(),
            };
            let remove = sent.min(self.transmit_fifo.len());
            self.transmit_fifo.drain(0..remove);
            if self.transmit_fifo.is_empty() {
                self.pending |= Self::TRANSMIT_PENDING;
            }
        }
        if self.receiving() && self.receive_fifo.len() < Self::FIFO_DEPTH {
            let link = self.link.clone();
            if let Some(link) = link {
                let room = Self::FIFO_DEPTH - self.receive_fifo.len();
                let received = link.borrow_mut().receive(&mut self.incoming[..room]);
                if received > 0 {
                    let count = received.min(room);
                    self.receive_fifo
                        .extend_from_slice(&self.incoming[..count]);
                    self.pending |= Self::RECEIVE_TIMEOUT_PENDING;
                }
            }
        }
        let mut enabled = 0u32;
        let control = self.register(Self::CONTROL);
        if control & Self::RECEIVE_INTERRUPT_ENABLES != 0 {
            enabled |= 0x18;
        }
        if control & Self::TRANSMIT_INTERRUPT_ENABLE != 0 {
            enabled |= Self::TRANSMIT_PENDING;
        }
        if control & Self::ERROR_INTERRUPT_ENABLES != 0 {
            enabled |= 0x140;
        }
        (self.set_interrupt_line)(self.pending & enabled != 0);
    }
}

impl MMIODevice for S5L8930XUART {
    fn read_register(&mut self, offset: u32) -> u32 {
        S5L8930XUART::read_register(self, offset)
    }

    fn write_register(&mut self, value: u32, offset: u32) {
        S5L8930XUART::write_register(self, value, offset);
    }
}
