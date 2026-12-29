//! Ported from `engine/platform/S5L8930XSPI.swift`.
//!
//! The controller's state is behind `RefCell` and its methods take `&self`
//! because a DMA request callback can re-enter the peripheral while it is
//! still in the middle of an access.

use std::cell::RefCell;
use std::rc::Rc;

use brighton_memory::MMIODevice;

use crate::dma::DMAEndpoint;
use crate::shared::SharedMMIODevice;

/// A device on an SPI bus: full duplex, one byte in for one byte out, framed
/// by its chip select.
pub trait SPISlave {
    fn chip_select_changed(&mut self, selected: bool);
    fn exchange(&mut self, byte: u8) -> u8;
}

pub type SharedSPISlave = Rc<RefCell<dyn SPISlave>>;

struct SpiState {
    registers: Vec<u32>,
    transmit_fifo: Vec<u8>,
    receive_fifo: Vec<u8>,
    remaining: usize,
}

pub struct S5L8930XSPI {



    state: RefCell<SpiState>,
    set_interrupt_line: RefCell<Option<Box<dyn FnMut(bool)>>>,
    slave: RefCell<Option<SharedSPISlave>>,
    /// Diagnostic hook: every byte exchanged, as (sent, received).
    trace_exchange: RefCell<Option<Box<dyn FnMut(u8, u8)>>>,
    /// Diagnostic hook: register writes other than the data FIFO.
    trace_write: RefCell<Option<Box<dyn FnMut(&str)>>>,
    /// Called when the FIFOs change, so DMA channels feeding or draining
    /// them can move more bytes.
    dma_request: RefCell<Option<Box<dyn FnMut()>>>,
}

impl S5L8930XSPI {
    pub const WINDOW_LENGTH: u32 = 0x1000;
    pub const FIFO_DEPTH: usize = 16;
    pub const CONTROL: u32 = 0x00;
    pub const CONFIG: u32 = 0x04;
    pub const STATUS: u32 = 0x08;
    pub const TRANSMIT_DATA: u32 = 0x10;
    pub const RECEIVE_DATA: u32 = 0x20;
    pub const RECEIVE_COUNT: u32 = 0x34;
    pub const TRANSMIT_COUNT: u32 = 0x4C;
    pub const CONFIG_INTERRUPT: u32 = 1 << 5;
    pub const CONFIG_DMA: u32 = 1 << 6;
    pub const CONFIG_RECEIVE: u32 = 1 << 7;
    pub const CONFIG_TRANSMIT: u32 = 1 << 8;
    pub const CONFIG_COUNTED: u32 = 1 << 21;
}

impl S5L8930XSPI {
    pub fn new(set_interrupt_line: impl FnMut(bool) + 'static) -> Self {
        Self {
            state: RefCell::new(SpiState {
                registers: vec![0; (Self::WINDOW_LENGTH / 4) as usize],
                transmit_fifo: Vec::new(),
                receive_fifo: Vec::new(),
                remaining: 0,
            }),
            set_interrupt_line: RefCell::new(Some(Box::new(set_interrupt_line))),
            slave: RefCell::new(None),
            trace_exchange: RefCell::new(None),
            trace_write: RefCell::new(None),
            dma_request: RefCell::new(None),
        }
    }

    pub fn set_slave<S: SPISlave + 'static>(&self, slave: Rc<RefCell<S>>) {
        let shared: SharedSPISlave = slave;
        *self.slave.borrow_mut() = Some(shared);
    }

    pub fn set_slave_shared(&self, slave: SharedSPISlave) {
        *self.slave.borrow_mut() = Some(slave);
    }

    pub fn clear_slave(&self) {
        *self.slave.borrow_mut() = None;
    }

    pub fn set_trace_exchange(&self, callback: impl FnMut(u8, u8) + 'static) {
        *self.trace_exchange.borrow_mut() = Some(Box::new(callback));
    }

    pub fn set_trace_write(&self, callback: impl FnMut(&str) + 'static) {
        *self.trace_write.borrow_mut() = Some(Box::new(callback));
    }

    pub fn set_dma_request(&self, callback: impl FnMut() + 'static) {
        *self.dma_request.borrow_mut() = Some(Box::new(callback));
    }

    fn invoke_dma_request(&self) {
        let callback = self.dma_request.borrow_mut().take();
        if let Some(mut callback) = callback {
            callback();
            let mut slot = self.dma_request.borrow_mut();
            if slot.is_none() {
                *slot = Some(callback);
            }
        }
    }

    fn invoke_interrupt(&self, asserted: bool) {
        let callback = self.set_interrupt_line.borrow_mut().take();
        if let Some(mut callback) = callback {
            callback(asserted);
            let mut slot = self.set_interrupt_line.borrow_mut();
            if slot.is_none() {
                *slot = Some(callback);
            }
        }
    }

    fn transferring(state: &SpiState) -> bool {
        let enabled = state.registers[(Self::CONTROL / 4) as usize] & 1 != 0;
        let config = state.registers[(Self::CONFIG / 4) as usize];
        enabled && config & (Self::CONFIG_TRANSMIT | Self::CONFIG_DMA) != 0
    }

    pub fn read_register(&self, offset: u32) -> u32 {
        match offset {
            Self::STATUS => {
                let state = self.state.borrow();
                (state.registers[(offset / 4) as usize] & !0xFFC0)
                    | ((state.transmit_fifo.len() as u32) << 6)
                    | ((state.receive_fifo.len() as u32) << 11)
            }
            Self::RECEIVE_DATA => {
                let byte = {
                    let mut state = self.state.borrow_mut();
                    if state.receive_fifo.is_empty() {
                        0
                    } else {
                        state.receive_fifo.remove(0)
                    }
                };
                self.run();
                u32::from(byte)
            }
            _ => self.state.borrow().registers[(offset / 4) as usize],
        }
    }

    pub fn write_register(&self, value: u32, offset: u32) {
        if offset != Self::TRANSMIT_DATA {
            let line = {
                let state = self.state.borrow();
                format!(
                    "W {offset:02x} = {value:08x} (tx {} rx {} remaining {})",
                    state.transmit_fifo.len(),
                    state.receive_fifo.len(),
                    state.remaining
                )
            };
            let callback = self.trace_write.borrow_mut().take();
            if let Some(mut callback) = callback {
                callback(&line);
                let mut slot = self.trace_write.borrow_mut();
                if slot.is_none() {
                    *slot = Some(callback);
                }
            }
        }
        {
            let mut state = self.state.borrow_mut();
            match offset {
                Self::CONTROL => {
                    if value & (1 << 2) != 0 {
                        state.transmit_fifo.clear();
                    }
                    if value & (1 << 3) != 0 {
                        state.receive_fifo.clear();
                    }
                    state.registers[(offset / 4) as usize] = value & !0xC;
                }
                Self::TRANSMIT_DATA => {
                    if state.transmit_fifo.len() < Self::FIFO_DEPTH {
                        state.transmit_fifo.push(value as u8);
                    }
                }
                Self::TRANSMIT_COUNT => {
                    state.registers[(offset / 4) as usize] = value;
                    state.remaining = value as usize;
                }
                Self::STATUS => {}
                _ => {
                    state.registers[(offset / 4) as usize] = value;
                }
            }
        }
        self.run();
    }

    /// Clocks bytes while there's something to send, room to receive it, and
    /// count left.
    fn run(&self) {
        loop {
            let next = {
                let mut state = self.state.borrow_mut();
                let config = state.registers[(Self::CONFIG / 4) as usize];
                let counted = config & Self::CONFIG_COUNTED != 0;
                if !(Self::transferring(&state)
                    && (!counted || state.remaining > 0)
                    && !state.transmit_fifo.is_empty()
                    && state.receive_fifo.len() < Self::FIFO_DEPTH)
                {
                    break;
                }
                (
                    state.transmit_fifo.remove(0),
                    config & Self::CONFIG_RECEIVE != 0,
                    counted,
                )
            };
            let (sent, receive, counted) = next;
            let received = {
                let slave = self.slave.borrow().clone();
                match slave {
                    Some(slave) => slave.borrow_mut().exchange(sent),
                    None => 0xFF,
                }
            };
            let trace = self.trace_exchange.borrow_mut().take();
            if let Some(mut trace) = trace {
                trace(sent, received);
                let mut slot = self.trace_exchange.borrow_mut();
                if slot.is_none() {
                    *slot = Some(trace);
                }
            }
            {
                let mut state = self.state.borrow_mut();
                if receive {
                    state.receive_fifo.push(received);
                }
                if counted {
                    state.remaining -= 1;
                }
            }
        }
        self.update_interrupt_line();
        self.invoke_dma_request();
    }

    fn update_interrupt_line(&self) {
        let asserted = {
            let state = self.state.borrow();
            let config = state.registers[(Self::CONFIG / 4) as usize];
            let enabled = state.registers[(Self::CONTROL / 4) as usize] & 1 != 0;
            let wants_service = !state.receive_fifo.is_empty()
                || (Self::transferring(&state)
                    && config & Self::CONFIG_COUNTED != 0
                    && state.remaining > 0
                    && state.transmit_fifo.len() < Self::FIFO_DEPTH);
            config & Self::CONFIG_INTERRUPT != 0 && enabled && wants_service
        };
        self.invoke_interrupt(asserted);
    }
}

impl DMAEndpoint for S5L8930XSPI {
    fn dma_space(&self) -> usize {
        Self::FIFO_DEPTH - self.state.borrow().transmit_fifo.len()
    }

    fn dma_push(&self, byte: u8) {
        self.state.borrow_mut().transmit_fifo.push(byte);
        self.run();
    }

    fn dma_available(&self) -> usize {
        self.state.borrow().receive_fifo.len()
    }

    fn dma_pop(&self) -> u8 {
        let byte = self.state.borrow_mut().receive_fifo.remove(0);
        self.run();
        byte
    }
}

impl SharedMMIODevice for S5L8930XSPI {
    fn read_register_shared(&self, offset: u32) -> u32 {
        self.read_register(offset)
    }

    fn write_register_shared(&self, value: u32, offset: u32) {
        self.write_register(value, offset);
    }
}

impl MMIODevice for S5L8930XSPI {
    fn read_register(&mut self, offset: u32) -> u32 {
        S5L8930XSPI::read_register(self, offset)
    }

    fn write_register(&mut self, value: u32, offset: u32) {
        S5L8930XSPI::write_register(self, value, offset);
    }
}
