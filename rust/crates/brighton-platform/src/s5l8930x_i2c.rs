//! Ported from `engine/platform/S5L8930XI2C.swift`: the IВІC controller and
//! the IВІC devices attached to the A4 board.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use brighton_memory::MMIODevice;

/// A device on an IВІC bus, addressed by its 7-bit address. Every transfer
/// the A4's controller makes starts with one register-address byte.
pub trait I2CDevice {
    /// `count` bytes starting at `register`, or `None` to NAK.
    fn read(&mut self, register: u8, count: i32) -> Option<Vec<u8>>;
    /// Returns `false` to NAK.
    fn write(&mut self, register: u8, bytes: &[u8]) -> bool;
}

pub type SharedI2CDevice = Rc<RefCell<dyn I2CDevice>>;

fn hex_bytes(bytes: &[u8]) -> String {
    bytes
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<Vec<_>>()
        .join(" ")
}

/// One S5L8930X IВІC controller (device tree `i2c0`, `i2c2`).
pub struct S5L8930XI2C {

    set_interrupt_line: Box<dyn FnMut(bool)>,
    devices: HashMap<u8, SharedI2CDevice>,
    registers: Vec<u32>,
    transmit: Vec<u8>,
    receive: Vec<u8>,
    status: u32,
    /// Diagnostic hook: one line per transfer.
    pub log: Option<Box<dyn FnMut(&str)>>,
}

impl S5L8930XI2C {
    pub const WINDOW_LENGTH: u32 = 0x1000;
    pub const STATUS_DONE: u32 = 1 << 4;
    pub const STATUS_NOT_ACKNOWLEDGED: u32 = 1 << 5;
}

impl S5L8930XI2C {
    pub fn new(set_interrupt_line: impl FnMut(bool) + 'static) -> Self {
        Self {
            set_interrupt_line: Box::new(set_interrupt_line),
            devices: HashMap::new(),
            registers: vec![0; (Self::WINDOW_LENGTH / 4) as usize],
            transmit: Vec::new(),
            receive: Vec::new(),
            status: 0,
            log: None,
        }
    }

    /// Attaches a device the controller owns, returning the shared handle.
    pub fn attach<D: I2CDevice + 'static>(&mut self, device: D, address: u8) -> Rc<RefCell<D>> {
        let handle = Rc::new(RefCell::new(device));
        let shared: SharedI2CDevice = handle.clone();
        self.devices.insert(address, shared);
        handle
    }

    /// Attaches a device another component also holds a handle to.
    pub fn attach_shared<D: I2CDevice + 'static>(
        &mut self,
        device: &Rc<RefCell<D>>,
        address: u8,
    ) {
        let shared: SharedI2CDevice = device.clone();
        self.devices.insert(address, shared);
    }

    /// Attaches an erased shared device.
    pub fn attach_erased(&mut self, device: SharedI2CDevice, address: u8) {
        self.devices.insert(address, device);
    }

    pub fn detach(&mut self, address: u8) {
        self.devices.remove(&address);
    }

    pub fn read_register(&mut self, offset: u32) -> u32 {
        match offset {
            0x0C => self.status,
            0x20 => {
                if self.receive.is_empty() {
                    0
                } else {
                    u32::from(self.receive.remove(0))
                }
            }
            _ => self.registers[(offset / 4) as usize],
        }
    }

    pub fn write_register(&mut self, value: u32, offset: u32) {
        match offset {
            0x0C => {
                self.status &= !value;
                if self.status == 0 {
                    (self.set_interrupt_line)(false);
                }
            }
            0x20 => self.transmit.push(value as u8),
            0x24 => {
                self.registers[(offset / 4) as usize] = value;
                if value & 4 != 0 {
                    self.run_transfer(value & 1 != 0);
                }
            }
            _ => self.registers[(offset / 4) as usize] = value,
        }
    }

    fn run_transfer(&mut self, write: bool) {
        let address = self.registers[0] as u8;
        let register = self.registers[0x10 / 4] as u8;
        let count = (self.registers[0x18 / 4] & 0xFF) as usize;
        let device = self.devices.get(&address).cloned();
        let (acknowledged, log_line) = if write {
            let bytes: Vec<u8> = self.transmit.iter().copied().take(count).collect();
            let acknowledged = match device {
                Some(device) => device.borrow_mut().write(register, &bytes),
                None => false,
            };
            (
                acknowledged,
                format!(
                    "i2c| {address:02x} write reg {register:02x} {}{}",
                    hex_bytes(&bytes),
                    if acknowledged { "" } else { " NAK" }
                ),
            )
        } else {
            let bytes = match device {
                Some(device) => device.borrow_mut().read(register, count as i32),
                None => None,
            };
            self.receive = bytes.clone().unwrap_or_default();
            let acknowledged = bytes.is_some();
            let shown = match &bytes {
                Some(bytes) => hex_bytes(bytes),
                None => "NAK".to_string(),
            };
            (
                acknowledged,
                format!("i2c| {address:02x} read reg {register:02x} x{count} -> {shown}"),
            )
        };
        self.transmit.clear();
        self.status |= if acknowledged {
            Self::STATUS_DONE
        } else {
            Self::STATUS_NOT_ACKNOWLEDGED
        };
        (self.set_interrupt_line)(true);
        if let Some(log) = self.log.as_mut() {
            log(&log_line);
        }
    }
}

impl MMIODevice for S5L8930XI2C {
    fn read_register(&mut self, offset: u32) -> u32 {
        S5L8930XI2C::read_register(self, offset)
    }

    fn write_register(&mut self, value: u32, offset: u32) {
        S5L8930XI2C::write_register(self, value, offset);
    }
}

/// A plain IВІC register file: reads return what was last written (or the
/// initial contents), and multi-byte transfers walk consecutive registers.
pub struct I2CRegisterFile {
    pub registers: [u8; 256],
}

impl Default for I2CRegisterFile {
    fn default() -> Self {
        Self::new(&[])
    }
}

impl I2CRegisterFile {
    pub fn new(initial_contents: &[u8]) -> Self {
        let mut registers = [0u8; 256];
        for (index, value) in initial_contents.iter().enumerate().take(256) {
            registers[index] = *value;
        }
        Self { registers }
    }
}

impl I2CDevice for I2CRegisterFile {
    fn read(&mut self, register: u8, count: i32) -> Option<Vec<u8>> {
        if count < 0 {
            return None;
        }
        Some(
            (0..count as usize)
                .map(|index| self.registers[(register as usize + index) & 0xFF])
                .collect(),
        )
    }

    fn write(&mut self, register: u8, bytes: &[u8]) -> bool {
        for (index, byte) in bytes.iter().enumerate() {
            self.registers[(register as usize + index) & 0xFF] = *byte;
        }
        true
    }
}

/// The Dialog D1815 PMU (device tree `i2c0/pmu`, address 0x74).
pub struct D1815PMU {
    pub registers: [u8; 256],
}

impl Default for D1815PMU {
    fn default() -> Self {
        Self::new()
    }
}

impl D1815PMU {
    pub const ADDRESS: u8 = 0x74;

    pub fn new() -> Self {
        Self {
            registers: [0; 256],
        }
    }
}

impl I2CDevice for D1815PMU {
    fn read(&mut self, register: u8, count: i32) -> Option<Vec<u8>> {
        if count < 0 {
            return None;
        }
        Some(
            (0..count as usize)
                .map(|index| self.registers[(register as usize + index) & 0xFF])
                .collect(),
        )
    }

    fn write(&mut self, register: u8, bytes: &[u8]) -> bool {
        for (index, byte) in bytes.iter().enumerate() {
            self.registers[(register as usize + index) & 0xFF] = *byte;
        }
        true
    }
}

/// k48 publishes radio power pins through the gpio expander at i2c0 address
/// 0x20; register behavior follows TI's TCA6408A datasheet.
pub struct TCA6408GPIO {

    output: u8,
    polarity: u8,
    configuration: u8,
    inputs: u8,
    sampled_inputs: u8,
    pub set_interrupt_line: Option<Box<dyn FnMut(bool)>>,
}

impl TCA6408GPIO {
    pub const ADDRESS: u8 = 0x20;
    pub const INTERRUPT_PIN: usize = 17;
}

impl Default for TCA6408GPIO {
    fn default() -> Self {
        Self::new(0xFF)
    }
}

impl TCA6408GPIO {
    pub fn new(inputs: u8) -> Self {
        Self {
            output: 0xFF,
            polarity: 0,
            configuration: 0xFF,
            inputs,
            sampled_inputs: inputs,
            set_interrupt_line: None,
        }
    }

    fn pins(&self) -> u8 {
        (self.inputs & self.configuration) | (self.output & !self.configuration)
    }

    fn update_interrupt(&mut self) {
        let asserted = (self.inputs ^ self.sampled_inputs) & self.configuration != 0;
        if let Some(callback) = self.set_interrupt_line.as_mut() {
            callback(asserted);
        }
    }

    pub fn set_inputs(&mut self, value: u8) {
        self.inputs = value;
        self.update_interrupt();
    }

    pub fn reset(&mut self) {
        self.output = 0xFF;
        self.polarity = 0;
        self.configuration = 0xFF;
        self.sampled_inputs = self.inputs;
        self.update_interrupt();
    }
}

impl I2CDevice for TCA6408GPIO {
    fn read(&mut self, register: u8, count: i32) -> Option<Vec<u8>> {
        if register >= 4 || count < 0 || count > 255 {
            return None;
        }
        let value = match register {
            0 => {
                let value = self.pins() ^ (self.polarity & self.configuration);
                self.sampled_inputs = self.inputs;
                self.update_interrupt();
                value
            }
            1 => self.output,
            2 => self.polarity,
            _ => self.configuration,
        };
        Some(vec![value; count as usize])
    }

    fn write(&mut self, register: u8, bytes: &[u8]) -> bool {
        if register >= 4 || bytes.len() > 255 {
            return false;
        }
        for value in bytes {
            match register {
                0 => {}
                1 => self.output = *value,
                2 => self.polarity = *value,
                _ => self.configuration = *value,
            }
        }
        self.update_interrupt();
        true
    }
}

/// AppleCD3282Mikey: resets register 1, then configures headset detection;
/// registers 0x0a...0x0e report accessory inputs, an empty jack reads zero.
pub struct CD3282Mikey {
    configuration: [u8; 10],
}

impl CD3282Mikey {
    pub const ADDRESS: u8 = 0x39;
}

impl Default for CD3282Mikey {
    fn default() -> Self {
        Self::new()
    }
}

impl CD3282Mikey {
    pub fn new() -> Self {
        Self {
            configuration: [0; 10],
        }
    }
}

impl I2CDevice for CD3282Mikey {
    fn read(&mut self, register: u8, count: i32) -> Option<Vec<u8>> {
        let first = (register & 0x7F) as usize;
        if first >= 15 || count < 0 || count > (15 - first) as i32 {
            return None;
        }
        Some(
            (0..count as usize)
                .map(|index| {
                    let address = first + index;
                    if address < self.configuration.len() {
                        self.configuration[address]
                    } else {
                        0
                    }
                })
                .collect(),
        )
    }

    fn write(&mut self, register: u8, bytes: &[u8]) -> bool {
        let first = (register & 0x7F) as usize;
        if first >= self.configuration.len() || bytes.len() > self.configuration.len() - first {
            return false;
        }
        for (index, byte) in bytes.iter().enumerate() {
            let address = first + index;
            if address == 1 && byte & 0x80 != 0 {
                self.configuration = [0; 10];
            } else {
                self.configuration[address] = *byte;
            }
        }
        true
    }
}

/// k48 uses CS42L61; AppleCS42L61Audio reads the three identification bytes
/// at 0x81.
pub struct CS42L61Codec {
    registers: [u8; 128],
}

impl CS42L61Codec {
    pub const ADDRESS: u8 = 0x4A;
}

impl Default for CS42L61Codec {
    fn default() -> Self {
        Self::new()
    }
}

impl CS42L61Codec {
    pub fn new() -> Self {
        Self {
            registers: [0; 128],
        }
    }

    fn addresses(register: u8, count: i32) -> Option<Vec<usize>> {
        let first = (register & 0x7F) as usize;
        if count < 0 || count > 255 {
            return None;
        }
        let count = count as usize;
        if register & 0x80 != 0 {
            if count > 128 - first {
                return None;
            }
            Some((first..first + count).collect())
        } else {
            Some(vec![first; count])
        }
    }
}

impl I2CDevice for CS42L61Codec {
    fn read(&mut self, register: u8, count: i32) -> Option<Vec<u8>> {
        let addresses = Self::addresses(register, count)?;
        Some(
            addresses
                .into_iter()
                .map(|address| match address {
                    1 => 0x42,
                    2 => 0xA6,
                    3 => 0x10,
                    _ => self.registers[address],
                })
                .collect(),
        )
    }

    fn write(&mut self, register: u8, bytes: &[u8]) -> bool {
        let Some(addresses) = Self::addresses(register, bytes.len() as i32) else {
            return false;
        };
        for (address, byte) in addresses.into_iter().zip(bytes.iter()) {
            if !(1..=3).contains(&address) {
                self.registers[address] = *byte;
            }
        }
        true
    }
}

/// The Cirrus CS42L59 audio codec's control port (device tree
/// `i2c0/audio0`, address 0x4a).
pub struct CS42L59Codec {
    pub registers: [u8; 256],
}

impl Default for CS42L59Codec {
    fn default() -> Self {
        Self::new()
    }
}

impl CS42L59Codec {
    pub const ADDRESS: u8 = 0x4A;
    const POWER_CONTROL: u8 = 0x06;
    const POWER_DOWN: u8 = 0b11;
    const STATUS: u8 = 0x38;
    const POWERED_DOWN: u8 = 1 << 3;

    pub fn new() -> Self {
        Self {
            registers: [0; 256],
        }
    }
}

impl I2CDevice for CS42L59Codec {
    fn read(&mut self, register: u8, count: i32) -> Option<Vec<u8>> {
        if count < 0 {
            return None;
        }
        let first = register & 0x7F;
        Some(
            (0..count as usize)
                .map(|index| {
                    let address = first.wrapping_add(index as u8) & 0x7F;
                    let mut value = self.registers[address as usize];
                    if address == Self::STATUS
                        && self.registers[Self::POWER_CONTROL as usize] & Self::POWER_DOWN
                            == Self::POWER_DOWN
                    {
                        value |= Self::POWERED_DOWN;
                    }
                    value
                })
                .collect(),
        )
    }

    fn write(&mut self, register: u8, bytes: &[u8]) -> bool {
        for (index, byte) in bytes.iter().enumerate() {
            self.registers[((register & 0x7F) as usize + index) & 0xFF] = *byte;
        }
        true
    }
}
