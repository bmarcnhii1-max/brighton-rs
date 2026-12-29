//! Ported from `engine/platform/S5L8922XSHA1.swift`.
//!
//! 7C145 codesign hashes use CDMA channel 4 and the SHA1 FIFO, not the A4
//! AES engine.

use std::cell::RefCell;

use brighton_memory::MMIODevice;

use crate::dma::DMAEndpoint;
use crate::shared::SharedMMIODevice;

struct Sha1State {
    hash: [u32; 5],
    registers: Vec<u32>,
    block: [u8; 64],
    count: usize,
}

pub struct S5L8922XSHA1 {
    state: RefCell<Sha1State>,
}

impl S5L8922XSHA1 {
    pub const BASE: u32 = 0x0010_0000;
    pub const WINDOW_LENGTH: u32 = 0x1000;
    pub const FIFO: u32 = 0xA0;
    const INITIAL: [u32; 5] = [
        0x6745_2301,
        0xEFCD_AB89,
        0x98BA_DCFE,
        0x1032_5476,
        0xC3D2_E1F0,
    ];
}

impl Default for S5L8922XSHA1 {
    fn default() -> Self {
        Self::new()
    }
}

impl S5L8922XSHA1 {
    pub fn new() -> Self {
        Self {
            state: RefCell::new(Sha1State {
                hash: Self::INITIAL,
                registers: vec![0; (Self::WINDOW_LENGTH / 4) as usize],
                block: [0; 64],
                count: 0,
            }),
        }
    }

    pub fn read_register(&self, offset: u32) -> u32 {
        let state = self.state.borrow();
        if (0x20..0x34).contains(&offset) {
            return state.hash[((offset - 0x20) / 4) as usize];
        }
        state.registers[(offset / 4) as usize]
    }

    pub fn write_register(&self, value: u32, offset: u32) {
        if offset == 4 && value & 1 != 0 {
            let mut state = self.state.borrow_mut();
            state.hash = Self::INITIAL;
            state.count = 0;
        } else if (0x20..0x34).contains(&offset) {
            self.state.borrow_mut().hash[((offset - 0x20) / 4) as usize] = value;
        } else if offset == Self::FIFO {
            for shift in (0..32).step_by(8) {
                self.dma_push((value >> shift) as u8);
            }
        }
        self.state.borrow_mut().registers[(offset / 4) as usize] = value;
    }
}

impl DMAEndpoint for S5L8922XSHA1 {
    fn dma_space(&self) -> usize {
        64 - self.state.borrow().count
    }

    fn dma_available(&self) -> usize {
        0
    }

    fn dma_pop(&self) -> u8 {
        panic!("SHA1 FIFO only accepts input")
    }

    fn dma_push(&self, byte: u8) {
        let mut guard = self.state.borrow_mut();
        let state = &mut *guard;
        state.block[state.count] = byte;
        state.count += 1;
        if state.count == 64 {
            let result = brighton_crypto::sha1_block(&mut state.hash, &state.block);
            assert!(result.is_ok(), "SHA1 block has fixed state and block sizes");
            state.count = 0;
        }
    }
}

impl SharedMMIODevice for S5L8922XSHA1 {
    fn read_register_shared(&self, offset: u32) -> u32 {
        self.read_register(offset)
    }

    fn write_register_shared(&self, value: u32, offset: u32) {
        self.write_register(value, offset);
    }
}

impl MMIODevice for S5L8922XSHA1 {
    fn read_register(&mut self, offset: u32) -> u32 {
        S5L8922XSHA1::read_register(self, offset)
    }

    fn write_register(&mut self, value: u32, offset: u32) {
        S5L8922XSHA1::write_register(self, value, offset);
    }
}
