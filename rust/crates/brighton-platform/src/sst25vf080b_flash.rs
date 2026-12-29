//! Ported from `engine/platform/SST25VF080BFlash.swift`.

use crate::s5l8930x_spi::SPISlave;

/// The iPad's boot flash on `spi0`, modeled as the SST25VF080B: 1 MiB, 4 KiB
/// erase sectors, 256 byte pages.
pub struct SST25VF080BFlash {



    storage: Vec<u8>,
    dirty: bool,
    status: u8,
    write_status_enabled: bool,
    selected: bool,
    command: Vec<u8>,
    read_address: usize,
    auto_increment_address: usize,
}

impl SST25VF080BFlash {
    pub const SIZE: usize = 1 << 20;
    pub const SECTOR_SIZE: usize = 4096;
    pub const PAGE_SIZE: usize = 256;
    pub const JEDEC_ID: [u8; 3] = [0xBF, 0x25, 0x8E];
    #[allow(dead_code)]
    const BUSY: u8 = 1 << 0;
    const STATUS_WRITE_ENABLE: u8 = 1 << 1;
    const PROTECT_MASK: u8 = 0x3C;
    const AUTO_INCREMENT: u8 = 1 << 6;
    const PROTECT_LOCK: u8 = 1 << 7;
    const WRITE_STATUS: u8 = 0x01;
    const PROGRAM: u8 = 0x02;
    const READ: u8 = 0x03;
    const WRITE_DISABLE: u8 = 0x04;
    const READ_STATUS: u8 = 0x05;
    const WRITE_ENABLE: u8 = 0x06;
    const FAST_READ: u8 = 0x0B;
    const SECTOR_ERASE: u8 = 0x20;
    const ENABLE_WRITE_STATUS: u8 = 0x50;
    const BLOCK_ERASE_32: u8 = 0x52;
    const CHIP_ERASE_ALTERNATE: u8 = 0x60;
    const READ_ID: u8 = 0x90;
    const JEDEC: u8 = 0x9F;
    const RELEASE_POWER_DOWN: u8 = 0xAB;
    const AUTO_INCREMENT_PROGRAM: u8 = 0xAD;
    const CHIP_ERASE: u8 = 0xC7;
    const BLOCK_ERASE_64: u8 = 0xD8;
}

impl Default for SST25VF080BFlash {
    fn default() -> Self {
        Self::new(None)
    }
}

impl SST25VF080BFlash {
    /// `contents` is a flash image of exactly `SIZE` bytes, anything else
    /// starts erased.
    pub fn new(contents: Option<&[u8]>) -> Self {
        let storage = match contents {
            Some(contents) if contents.len() == Self::SIZE => contents.to_vec(),
            _ => vec![0xFF; Self::SIZE],
        };
        Self {
            storage,
            dirty: false,
            status: Self::PROTECT_MASK,
            write_status_enabled: false,
            selected: false,
            command: Vec::new(),
            read_address: 0,
            auto_increment_address: 0,
        }
    }

    pub fn storage(&self) -> &[u8] {
        &self.storage
    }

    pub fn dirty(&self) -> bool {
        self.dirty
    }

    pub fn mark_clean(&mut self) {
        self.dirty = false;
    }

    fn address(bytes: &[u8]) -> usize {
        let mut value = 0usize;
        for byte in bytes {
            value = (value << 8) | usize::from(*byte);
        }
        value & (Self::SIZE - 1)
    }

    fn read_data(&mut self, after_address_bytes: usize, index: usize) -> u8 {
        if index == 3 {
            self.read_address = Self::address(&self.command[1..4]);
        }
        if index <= after_address_bytes {
            return 0xFF;
        }
        let value = self.storage[self.read_address & (Self::SIZE - 1)];
        self.read_address += 1;
        value
    }

    fn finish(&mut self) {
        let Some(&opcode) = self.command.first() else {
            return;
        };
        match opcode {
            Self::WRITE_ENABLE => self.status |= Self::STATUS_WRITE_ENABLE,
            Self::WRITE_DISABLE => {
                self.status &= !(Self::STATUS_WRITE_ENABLE | Self::AUTO_INCREMENT);
            }
            Self::ENABLE_WRITE_STATUS => {
                self.write_status_enabled = true;
                return;
            }
            Self::WRITE_STATUS => self.write_status_register(),
            Self::PROGRAM => {
                if self.command.len() > 4 {
                    let start = Self::address(&self.command[1..4]);
                    let data = self.command[4..].to_vec();
                    self.program(start, &data, true);
                }
            }
            Self::AUTO_INCREMENT_PROGRAM => self.auto_increment_program(),
            Self::SECTOR_ERASE => {
                if self.command.len() == 4 {
                    let start = Self::address(&self.command[1..4]);
                    self.erase(start, Self::SECTOR_SIZE);
                }
            }
            Self::BLOCK_ERASE_32 => {
                if self.command.len() == 4 {
                    let start = Self::address(&self.command[1..4]);
                    self.erase(start, 32 << 10);
                }
            }
            Self::BLOCK_ERASE_64 => {
                if self.command.len() == 4 {
                    let start = Self::address(&self.command[1..4]);
                    self.erase(start, 64 << 10);
                }
            }
            Self::CHIP_ERASE | Self::CHIP_ERASE_ALTERNATE => {
                if self.command.len() == 1 {
                    self.erase(0, Self::SIZE);
                }
            }
            _ => {}
        }
        self.write_status_enabled = false;
    }

    fn write_status_register(&mut self) {
        if self.command.len() != 2
            || self.status & Self::PROTECT_LOCK != 0
            || (self.status & Self::STATUS_WRITE_ENABLE == 0 && !self.write_status_enabled)
        {
            return;
        }
        let mask = Self::PROTECT_MASK | Self::PROTECT_LOCK;
        self.status = (self.status & !mask) | (self.command[1] & mask);
        self.status &= !Self::STATUS_WRITE_ENABLE;
    }

    fn protected_start(&self) -> usize {
        match (self.status & Self::PROTECT_MASK) >> 2 {
            0 => Self::SIZE,
            1 => Self::SIZE - Self::SIZE / 16,
            2 => Self::SIZE - Self::SIZE / 8,
            3 => Self::SIZE - Self::SIZE / 4,
            4 => Self::SIZE - Self::SIZE / 2,
            _ => 0,
        }
    }

    fn erase(&mut self, start: usize, length: usize) {
        if self.status & Self::STATUS_WRITE_ENABLE == 0 {
            return;
        }
        self.status &= !Self::STATUS_WRITE_ENABLE;
        let first = start & !(length - 1);
        if first + length > self.protected_start() {
            return;
        }
        for index in first..first + length {
            self.storage[index] = 0xFF;
        }
        self.dirty = true;
    }

    fn program(&mut self, start: usize, data: &[u8], wraps_in_page: bool) {
        if self.status & Self::STATUS_WRITE_ENABLE == 0 {
            return;
        }
        if wraps_in_page {
            self.status &= !Self::STATUS_WRITE_ENABLE;
        }
        let page = start & !(Self::PAGE_SIZE - 1);
        let protected_start = self.protected_start();
        for (offset, byte) in data.iter().enumerate() {
            let target = if wraps_in_page {
                page + ((start & (Self::PAGE_SIZE - 1)) + offset) % Self::PAGE_SIZE
            } else {
                (start + offset) & (Self::SIZE - 1)
            };
            if target < protected_start {
                self.storage[target] &= *byte;
                self.dirty = true;
            }
        }
    }

    fn auto_increment_program(&mut self) {
        let starting = self.status & Self::AUTO_INCREMENT == 0;
        let header = if starting { 4 } else { 1 };
        if self.command.len() != header + 2 {
            return;
        }
        if starting {
            if self.status & Self::STATUS_WRITE_ENABLE == 0 {
                return;
            }
            self.auto_increment_address = Self::address(&self.command[1..4]);
            self.status |= Self::AUTO_INCREMENT;
        }
        let data = self.command[header..].to_vec();
        let address = self.auto_increment_address;
        self.program(address, &data, false);
        self.auto_increment_address = (self.auto_increment_address + 2) & (Self::SIZE - 1);
    }
}

impl SPISlave for SST25VF080BFlash {
    fn chip_select_changed(&mut self, selected: bool) {
        if self.selected && !selected {
            self.finish();
        }
        if selected && !self.selected {
            self.command.clear();
            self.read_address = 0;
        }
        self.selected = selected;
    }

    fn exchange(&mut self, byte: u8) -> u8 {
        if !self.selected {
            return 0xFF;
        }
        self.command.push(byte);
        let index = self.command.len() - 1;
        if index == 0 {
            return 0xFF;
        }
        match self.command[0] {
            Self::READ_STATUS => self.status,
            Self::JEDEC => {
                if index <= Self::JEDEC_ID.len() {
                    Self::JEDEC_ID[index - 1]
                } else {
                    0xFF
                }
            }
            Self::READ_ID => {
                if index <= 3 {
                    return 0xFF;
                }
                let first = usize::from(self.command[3]) & 1;
                [0xBF, 0x8E][(first + index - 4) & 1]
            }
            Self::RELEASE_POWER_DOWN => {
                if index > 3 {
                    0x8E
                } else {
                    0xFF
                }
            }
            Self::READ => self.read_data(3, index),
            Self::FAST_READ => self.read_data(4, index),
            _ => 0xFF,
        }
    }
}
