//! Ported from `engine/platform/S5L8930XCDMA.swift`.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use brighton_crypto::aes_crypt_vec;
use brighton_memory::MMIODevice;

use crate::dma::DMAEndpoint;
use crate::shared::SharedMemory;

/// The AES filter contexts' own register window.
#[derive(Clone)]
pub struct AESContexts {
    registers: Rc<RefCell<Vec<u32>>>,
}

impl Default for AESContexts {
    fn default() -> Self {
        Self::new()
    }
}

impl AESContexts {
    pub fn new() -> Self {
        Self {
            registers: Rc::new(RefCell::new(vec![0; (S5L8930XCDMA::AES_LENGTH / 4) as usize])),
        }
    }

    pub fn read_register(&mut self, offset: u32) -> u32 {
        self.registers.borrow()[(offset / 4) as usize]
    }

    pub fn write_register(&mut self, value: u32, offset: u32) {
        self.registers.borrow_mut()[(offset / 4) as usize] = value;
    }

    fn word(&self, context: usize, offset: u32) -> u32 {
        let index = (((context as u32) << 12) | offset) / 4;
        self.registers.borrow()[index as usize]
    }
}

impl MMIODevice for AESContexts {
    fn read_register(&mut self, offset: u32) -> u32 {
        AESContexts::read_register(self, offset)
    }

    fn write_register(&mut self, value: u32, offset: u32) {
        AESContexts::write_register(self, value, offset);
    }
}

#[derive(Clone, Copy)]
struct Segment {
    address: u32,
    length: usize,
    descriptor: u32,
}

struct Chain {
    segments: Vec<Segment>,
    end: u32,
    commands: String,
}

struct PeripheralTransfer {
    to_peripheral: bool,
    endpoint: Rc<dyn DMAEndpoint>,
    segments: Vec<Segment>,
    /// Where the controller's command pointer (CAR) comes to rest.
    end: u32,
    segment: usize,
    offset: usize,
    moved: usize,
}

/// The S5L8930X "CDMA" DMA engine.
pub struct S5L8930XCDMA {
    memory: SharedMemory,
    set_interrupt_line: Box<dyn FnMut(usize, bool)>,
    registers: Vec<u32>,
    enabled_channels: [u32; 2],
    /// Diagnostic hooks: one line per memory-to-memory transfer, and (when
    /// set) one per register access.
    pub log: Option<Box<dyn FnMut(&str)>>,
    pub trace_access: Option<Box<dyn FnMut(&str)>>,
    pub aes: AESContexts,
    endpoints: HashMap<u32, Rc<dyn DMAEndpoint>>,
    peripheral_transfers: HashMap<usize, PeripheralTransfer>,
    pumping: bool,
}

impl S5L8930XCDMA {
    pub const CHANNELS_BASE: u32 = 0x0700_0000;
    pub const CHANNELS_LENGTH: u32 = 0x26000;
    pub const AES_BASE: u32 = 0x0780_0000;
    pub const AES_LENGTH: u32 = 0x9000;
    pub const FIRST_INTERRUPT_LINE: usize = 0x30;
    const CSR_START: u32 = 1 << 0;
    const CSR_ABORT: u32 = 1 << 1;
    const CSR_PAUSE: u32 = 1 << 2;
    const CSR_PAUSED: u32 = 1 << 21;
    const CSR_INTERRUPT_ENABLE: u32 = 1 << 3;
    const CSR_MEMORY_TO_MEMORY: u32 = 1 << 7;
    const CSR_STATE_MASK: u32 = 3 << 16;
    const CSR_STATE_RUNNING: u32 = 1 << 16;
    const CSR_ERROR: u32 = 1 << 18;
    const CSR_DONE: u32 = 1 << 19;
    const CSR_WRITE_ONE_TO_CLEAR: u32 = 7 << 18;

    /// Keep the existing UID key bytes so saved keybags remain readable.
    pub const STAND_IN_HARDWARE_KEY: [u8; 32] = [
        0x50, 0x6f, 0x64, 0x69, 0x75, 0x6d, 0x20, 0x73,
        0x74, 0x61, 0x6e, 0x64, 0x2d, 0x69, 0x6e, 0x20,
        0x41, 0x34, 0x20, 0x55, 0x49, 0x44, 0x20, 0x6b,
        0x65, 0x79, 0x20, 0x30, 0x30, 0x30, 0x30, 0x31,
    ];
}

impl S5L8930XCDMA {
    pub fn new(
        memory: SharedMemory,
        set_interrupt_line: impl FnMut(usize, bool) + 'static,
    ) -> Self {
        Self {
            memory,
            set_interrupt_line: Box::new(set_interrupt_line),
            registers: vec![0; (Self::CHANNELS_LENGTH / 4) as usize],
            enabled_channels: [0; 2],
            log: None,
            trace_access: None,
            aes: AESContexts::new(),
            endpoints: HashMap::new(),
            peripheral_transfers: HashMap::new(),
            pumping: false,
        }
    }

    /// Attaches a peripheral endpoint shared with another component.
    pub fn attach<E: DMAEndpoint + 'static>(
        &mut self,
        endpoint: &Rc<E>,
        data_register: u32,
    ) {
        let shared: Rc<dyn DMAEndpoint> = endpoint.clone();
        self.endpoints
            .insert(data_register & 0x7FFF_FFFF, shared);
    }

    pub fn attach_shared(&mut self, endpoint: Rc<dyn DMAEndpoint>, data_register: u32) {
        self.endpoints
            .insert(data_register & 0x7FFF_FFFF, endpoint);
    }

    fn register(&self, channel: usize, offset: u32) -> u32 {
        let index = (((channel as u32) << 12) | offset) / 4;
        self.registers[index as usize]
    }

    fn set_register(&mut self, channel: usize, offset: u32, value: u32) {
        let index = (((channel as u32) << 12) | offset) / 4;
        self.registers[index as usize] = value;
    }

    pub fn read_register(&mut self, offset: u32) -> u32 {
        let value = match offset {
            0x10 => self.enabled_channels[0],
            0x14 => self.enabled_channels[1],
            _ => self.registers[(offset / 4) as usize],
        };
        if let Some(trace) = self.trace_access.as_mut() {
            trace(&format!("R {offset:05x} = {value:08x}"));
        }
        value
    }

    pub fn write_register(&mut self, value: u32, offset: u32) {
        if let Some(trace) = self.trace_access.as_mut() {
            trace(&format!("W {offset:05x} = {value:08x}"));
        }
        let channel = (offset >> 12) as usize;
        let register = offset & 0xFFF;
        if channel == 0 {
            match offset {
                0x0 | 0x4 => self.enabled_channels[(offset / 4) as usize] |= value,
                0x8 | 0xC => {
                    self.enabled_channels[((offset - 8) / 4) as usize] &= !value;
                }
                _ => self.registers[(offset / 4) as usize] = value,
            }
            return;
        }
        if register != 0 {
            self.registers[(offset / 4) as usize] = value;
            return;
        }
        let old = self.registers[(offset / 4) as usize];
        let mut csr = (value & !(Self::CSR_WRITE_ONE_TO_CLEAR | Self::CSR_STATE_MASK))
            | (old & (Self::CSR_WRITE_ONE_TO_CLEAR | Self::CSR_STATE_MASK));
        csr &= !(value & Self::CSR_WRITE_ONE_TO_CLEAR);
        if value & Self::CSR_PAUSE != 0 || old & Self::CSR_PAUSED != 0 {
            csr |= Self::CSR_PAUSED;
        }
        if value & Self::CSR_ABORT != 0 {
            csr &= !(Self::CSR_STATE_MASK
                | Self::CSR_START
                | Self::CSR_ABORT
                | Self::CSR_PAUSE
                | Self::CSR_PAUSED);
            self.peripheral_transfers.remove(&channel);
        }
        if value & Self::CSR_START != 0 && old & Self::CSR_STATE_MASK == 0 {
            csr = (csr & !(Self::CSR_STATE_MASK | Self::CSR_PAUSE | Self::CSR_PAUSED))
                | Self::CSR_STATE_RUNNING;
        }
        self.registers[(offset / 4) as usize] = csr;
        if csr & (Self::CSR_ERROR | Self::CSR_DONE) == 0 {
            (self.set_interrupt_line)(Self::FIRST_INTERRUPT_LINE + channel, false);
        }
        if value & Self::CSR_START != 0
            && old & Self::CSR_STATE_MASK == 0
            && csr & Self::CSR_STATE_MASK == Self::CSR_STATE_RUNNING
        {
            self.start_if_ready(channel);
        }
    }

    fn log_line(&mut self, line: &str) {
        if let Some(log) = self.log.as_mut() {
            log(line);
        }
    }

    /// A memory-to-memory pair (odd source, even sink) runs once both halves
    /// have been started.
    fn start_if_ready(&mut self, channel: usize) {
        let csr = self.register(channel, 0);
        if csr & Self::CSR_MEMORY_TO_MEMORY == 0 {
            let data_register = self.register(channel, 0x8) & 0x7FFF_FFFF;
            let Some(endpoint) = self.endpoints.get(&data_register).cloned() else {
                let line = format!(
                    "cdma| channel {channel}: peripheral register {data_register:08x} not modeled (csr {csr:08x})"
                );
                self.log_line(&line);
                return;
            };
            let chain = self.walk_chain(self.register(channel, 0x14));
            let to_peripheral = self.register(channel, 0x4) & 2 != 0;
            let descriptor = self.register(channel, 0x14);
            let dcr = self.register(channel, 0x4);
            let total: usize = chain.segments.iter().map(|s| s.length).sum();
            let first = chain.segments.first().copied();
            let commands = chain.commands;
            let end = chain.end;
            let segments = chain.segments;
            self.peripheral_transfers.insert(
                channel,
                PeripheralTransfer {
                    to_peripheral,
                    endpoint,
                    segments,
                    end,
                    segment: 0,
                    offset: 0,
                    moved: 0,
                },
            );
            if let Some(first) = first {
                self.set_register(channel, 0x10, first.address);
                self.set_register(channel, 0xC, first.length as u32);
            }
            self.log_line(&format!(
                "cdma| channel {channel} chain at {descriptor:08x}: {commands} -> {end:08x}"
            ));
            self.log_line(&format!(
                "cdma| channel {channel} started: {} {data_register:08x}, dcr {dcr:08x}, {total} bytes",
                if to_peripheral { "to" } else { "from" }
            ));
            self.pump_peripherals();
            return;
        }
        let source = if channel & 1 == 1 { channel } else { channel - 1 };
        let sink = source + 1;
        if source < 1 || sink >= (Self::CHANNELS_LENGTH >> 12) as usize {
            return;
        }
        let running = |cdma: &Self, c: usize| {
            cdma.register(c, 0) & Self::CSR_STATE_MASK == Self::CSR_STATE_RUNNING
        };
        if !running(self, source) || !running(self, sink) {
            return;
        }
        self.transfer(source, sink);
    }

    /// Moves bytes between running peripheral channels and their endpoints
    /// until nothing can move.
    pub fn pump_peripherals(&mut self) {
        if self.pumping || self.peripheral_transfers.is_empty() {
            return;
        }
        self.pumping = true;
        let mut progress = true;
        while progress {
            progress = false;
            let mut channels: Vec<usize> = self.peripheral_transfers.keys().copied().collect();
            channels.sort_unstable();
            for channel in channels {
                if self.register(channel, 0) & Self::CSR_PAUSED != 0 {
                    continue;
                }
                let Some(mut transfer) = self.peripheral_transfers.remove(&channel) else {
                    continue;
                };
                while transfer.segment < transfer.segments.len() {
                    let segment = transfer.segments[transfer.segment];
                    if transfer.offset >= segment.length {
                        transfer.segment += 1;
                        transfer.offset = 0;
                        continue;
                    }
                    let address = segment.address.wrapping_add(transfer.offset as u32);
                    if transfer.to_peripheral {
                        if transfer.endpoint.dma_space() == 0 {
                            break;
                        }
                        let byte = self
                            .memory
                            .borrow_mut()
                            .read_byte(address)
                            .unwrap_or(0);
                        transfer.endpoint.dma_push(byte);
                    } else {
                        if transfer.endpoint.dma_available() == 0 {
                            break;
                        }
                        let byte = transfer.endpoint.dma_pop();
                        let _ = self.memory.borrow_mut().write_byte(byte, address);
                    }
                    transfer.offset += 1;
                    transfer.moved += 1;
                    progress = true;
                }
                if transfer.segment >= transfer.segments.len() {
                    if let Some(last) = transfer.segments.last() {
                        let next = last.address.wrapping_add(last.length as u32);
                        self.set_register(channel, 0x10, next);
                    }
                    self.set_register(channel, 0x14, transfer.end);
                    self.finish(channel);
                    self.log_line(&format!(
                        "cdma| channel {channel}: {} bytes {} peripheral",
                        transfer.moved,
                        if transfer.to_peripheral { "to" } else { "from" }
                    ));
                } else {
                    let current = transfer.segments[transfer.segment];
                    self.set_register(channel, 0x14, current.descriptor);
                    let next = current.address.wrapping_add(transfer.offset as u32);
                    self.set_register(channel, 0x10, next);
                    self.set_register(channel, 0xC, (current.length - transfer.offset) as u32);
                    self.peripheral_transfers.insert(channel, transfer);
                }
            }
        }
        self.pumping = false;
    }

    fn finish(&mut self, channel: usize) {
        let csr = self.register(channel, 0);
        self.set_register(
            channel,
            0,
            (csr & !(Self::CSR_STATE_MASK | Self::CSR_START)) | Self::CSR_DONE,
        );
        self.set_register(channel, 0xC, 0);
        if csr & Self::CSR_INTERRUPT_ENABLE != 0 {
            (self.set_interrupt_line)(Self::FIRST_INTERRUPT_LINE + channel, true);
        }
    }

    /// Follows a command chain from `start`, collecting its data segments.
    fn walk_chain(&self, start: u32) -> Chain {
        let mut segments = Vec::new();
        let mut commands = Vec::new();
        let mut descriptor = start;
        let bus = self.memory.clone();
        let mut bus = bus.borrow_mut();
        for _ in 0..4096 {
            let Ok(command) = bus.read_word32(descriptor.wrapping_add(4)) else {
                break;
            };
            if command == 0 {
                break;
            }
            commands.push(format!("{command:x}"));
            if command & 3 == 3 {
                if let (Ok(address), Ok(length)) = (
                    bus.read_word32(descriptor.wrapping_add(8)),
                    bus.read_word32(descriptor.wrapping_add(12)),
                ) {
                    segments.push(Segment {
                        address,
                        length: length as usize,
                        descriptor,
                    });
                }
            }
            let Ok(next) = bus.read_word32(descriptor) else {
                break;
            };
            if command & 0x100 != 0 {
                descriptor = next;
                break;
            }
            descriptor = next;
        }
        Chain {
            segments,
            end: descriptor,
            commands: commands.join(","),
        }
    }

    fn transfer(&mut self, source: usize, sink: usize) {
        let mut input = Vec::new();
        let start = self.register(source, 0x14);
        for segment in self.walk_chain(start).segments {
            let data = self
                .memory
                .borrow_mut()
                .read_bytes(segment.length, segment.address)
                .unwrap_or_else(|_| vec![0; segment.length]);
            input.extend_from_slice(&data);
        }
        let mut output = input.clone();
        let mut description = "copy".to_string();
        let context_field = |cdma: &Self, channel: usize| ((cdma.register(channel, 0) >> 8) & 0xFF) as usize;
        let context = [context_field(self, source), context_field(self, sink)]
            .into_iter()
            .find(|value| *value != 0 && *value < 9);
        if let Some(context) = context {
            let control = self.aes.word(context, 0);
            let encrypt = control & (1 << 16) != 0;
            let cbc = control & (1 << 17) != 0;
            let key_select = (control >> 21) & 0xF;
            let key: Vec<u8> = if control & (1 << 20) != 0 || key_select == 0xF {
                let words = [4usize, 6, 8][(((control >> 18) & 3).min(2)) as usize];
                let mut key = Vec::new();
                for index in 0..words {
                    let word = self.aes.word(context, 0x20 + (index * 4) as u32);
                    key.extend_from_slice(&word.to_le_bytes());
                }
                description = format!("custom-{}", words * 32);
                key
            } else {
                description = if key_select == 1 {
                    "GID(stand-in)".to_string()
                } else if key_select == 0 {
                    "UID(stand-in)".to_string()
                } else {
                    format!("key {key_select}(stand-in)")
                };
                Self::STAND_IN_HARDWARE_KEY.to_vec()
            };
            let mut iv = Vec::new();
            for index in 0..4 {
                let word = self.aes.word(context, 0x10 + (index * 4) as u32);
                iv.extend_from_slice(&word.to_le_bytes());
            }
            match Self::aes(&input, &key, &iv, encrypt, cbc) {
                Ok(result) => output = result,
                Err(error) => {
                    self.log_line(&format!("cdma| aes failed: {error:?}"));
                    for channel in [source, sink] {
                        let csr = self.register(channel, 0);
                        self.set_register(
                            channel,
                            0,
                            (csr & !(Self::CSR_STATE_MASK | Self::CSR_START | Self::CSR_DONE))
                                | Self::CSR_ERROR,
                        );
                        if csr & Self::CSR_INTERRUPT_ENABLE != 0 {
                            (self.set_interrupt_line)(Self::FIRST_INTERRUPT_LINE + channel, true);
                        }
                    }
                    return;
                }
            }
            description += &format!(
                " {} {} ctx {context} (control {control:08x})",
                if encrypt { "encrypt" } else { "decrypt" },
                if cbc { "CBC" } else { "ECB" }
            );
        }
        let sink_start = self.register(sink, 0x14);
        let mut cursor = 0usize;
        for segment in self.walk_chain(sink_start).segments {
            if cursor >= output.len() {
                break;
            }
            let end = (cursor + segment.length).min(output.len());
            let chunk = &output[cursor..end];
            let _ = self.memory.borrow_mut().write_bytes(chunk, segment.address);
            cursor += chunk.len();
        }
        self.log_line(&format!(
            "cdma| channels {source}->{sink}: {} bytes, {description}",
            input.len()
        ));
        for channel in [source, sink] {
            let csr = self.register(channel, 0);
            self.set_register(
                channel,
                0,
                (csr & !(Self::CSR_STATE_MASK | Self::CSR_START)) | Self::CSR_DONE,
            );
            self.set_register(channel, 0xC, 0);
            if csr & Self::CSR_INTERRUPT_ENABLE != 0 {
                (self.set_interrupt_line)(Self::FIRST_INTERRUPT_LINE + channel, true);
            }
        }
    }

    /// The device transforms whole blocks and leaves its trailing bytes intact.
    pub fn aes(
        input: &[u8],
        key: &[u8],
        iv: &[u8],
        encrypt: bool,
        cbc: bool,
    ) -> Result<Vec<u8>, brighton_crypto::AesStatus> {
        let length = input.len() & !15;
        if length == 0 {
            return Ok(input.to_vec());
        }
        let mut output = aes_crypt_vec(&input[..length], key, iv, encrypt, cbc)?;
        output.extend_from_slice(&input[length..]);
        Ok(output)
    }
}

impl MMIODevice for S5L8930XCDMA {
    fn read_register(&mut self, offset: u32) -> u32 {
        S5L8930XCDMA::read_register(self, offset)
    }

    fn write_register(&mut self, value: u32, offset: u32) {
        S5L8930XCDMA::write_register(self, value, offset);
    }
}
