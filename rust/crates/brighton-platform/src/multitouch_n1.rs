//! Ported from `engine/platform/MultitouchN1.swift`.

use std::collections::HashMap;

use crate::device::BrightonDevice;
use crate::s5l8930x_spi::SPISlave;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    Began,
    Moved,
    Ended,
}

#[derive(Debug, Clone, Copy)]
struct Finger {
    x: f64,
    y: f64,
    velocity_x: f64,
    velocity_y: f64,
    state: u8,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    Bootloader,
    Firmware,
}

pub struct MultitouchN1 {



    mode: Mode,
    selected: bool,
    command: Vec<u8>,
    reply: Vec<u8>,
    reply_index: usize,
    sent_this_frame: Vec<u8>,
    bootloader_registers: HashMap<u32, u32>,

    sensor_x_range: (i32, i32),
    sensor_y_range: (i32, i32),

    reports: HashMap<u8, Vec<u8>>,
    /// Drives the ATN line (true = asserted, i.e. pulled low).
    pub set_attention: Option<Box<dyn FnMut(bool)>>,
    /// Diagnostic hook: one line per transaction.
    pub trace_transaction: Option<Box<dyn FnMut(&str)>>,

    finger: Option<Finger>,
    received_touches: u64,
    read_frames: u64,
    resets: u64,
    frames: Vec<Vec<u8>>,
    announcing: bool,
    answer_pending: bool,
    last_packet: Vec<u8>,
    frame_number: u8,
    last_frame_time: u32,
}

impl MultitouchN1 {
    pub const CHIP_SELECT_PIN: usize = 49;
    pub const RESET_PIN: usize = 20;
    pub const INTERFACE_VERSION: u8 = 1;
    pub const MAX_PACKET_SIZE: usize = 0x294;
    pub const FAMILY_ID: u8 = 81;
    pub const SENSOR_ROWS: u8 = 15;
    pub const SENSOR_COLUMNS: u8 = 10;
    pub const SURFACE_WIDTH: u16 = 5000;
    pub const SURFACE_HEIGHT: u16 = 7500;
    const STATUS_OK: [u8; 2] = [0x4B, 0xC1];
    const STATUS_REGISTER_WRITTEN: [u8; 2] = [0x4A, 0xD1];
}

impl Default for MultitouchN1 {
    fn default() -> Self {
        Self::new(BrightonDevice::IPodTouch4)
    }
}

impl MultitouchN1 {
    pub fn new(device: BrightonDevice) -> Self {
        let (sensor_x_range, sensor_y_range) = if device == BrightonDevice::IPad1 {
            ((-83, 4664), (-84, 7284))
        } else {
            (
                (0, Self::SURFACE_WIDTH as i32),
                (0, Self::SURFACE_HEIGHT as i32),
            )
        };
        let mut reports: HashMap<u8, Vec<u8>> = HashMap::new();
        reports.insert(0xD0, vec![0]);
        reports.insert(0xA1, vec![0]);
        reports.insert(0xD1, vec![Self::FAMILY_ID]);
        reports.insert(
            0xD3,
            vec![1, Self::SENSOR_ROWS, Self::SENSOR_COLUMNS, 51, 0],
        );
        reports.insert(0xD7, vec![0]);
        reports.insert(
            0xD9,
            Self::d9_report(sensor_x_range, sensor_y_range),
        );
        let settings: [(u8, usize); 19] = [
            (0x40, 1),
            (0x41, 1),
            (0x47, 1),
            (0x4F, 1),
            (0x70, 1),
            (0x7E, 8),
            (0x7F, 4),
            (0xA0, 1),
            (0xA3, 1),
            (0xA4, 1),
            (0xA5, 1),
            (0xAF, 1),
            (0xB0, 1),
            (0xB2, 32),
            (0xB4, 40),
            (0xB6, 32),
            (0xBF, 4),
            (0xCB, 4),
            (0xCC, 1),
        ];
        for (id, length) in settings {
            reports.insert(id, vec![0; length]);
        }
        Self {
            mode: Mode::Bootloader,
            selected: false,
            command: Vec::new(),
            reply: Self::repeated(&Self::STATUS_OK),
            reply_index: 0,
            sent_this_frame: Vec::new(),
            bootloader_registers: HashMap::new(),
            sensor_x_range,
            sensor_y_range,
            reports,
            set_attention: None,
            trace_transaction: None,
            finger: None,
            received_touches: 0,
            read_frames: 0,
            resets: 0,
            frames: Vec::new(),
            announcing: false,
            answer_pending: false,
            last_packet: Vec::new(),
            frame_number: 0,
            last_frame_time: 0,
        }
    }

    fn d9_report(x_range: (i32, i32), y_range: (i32, i32)) -> Vec<u8> {
        let mut report = Vec::new();
        report.extend_from_slice(&Self::le32(Self::SURFACE_WIDTH as u32));
        report.extend_from_slice(&Self::le32(Self::SURFACE_HEIGHT as u32));
        report.extend_from_slice(&Self::le16(x_range.0));
        report.extend_from_slice(&Self::le16(y_range.0));
        report.extend_from_slice(&Self::le16(x_range.1));
        report.extend_from_slice(&Self::le16(y_range.1));
        report
    }

    /// One-line controller status used by the session diagnostics.
    pub fn diagnostics(&self) -> String {
        let mode = if self.mode == Mode::Firmware { "firmware" } else { "bootloader" };
        let command = self
            .last_packet
            .iter()
            .take(5)
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>();
        format!(
            "touch controller: {mode}, input {}, read {}, queued {}, reset {}, announced {}, answer {}, command {command}",
            self.received_touches,
            self.read_frames,
            self.frames.len(),
            self.resets,
            self.announcing,
            self.answer_pending,
        )
    }

    pub fn reports(&self) -> &HashMap<u8, Vec<u8>> {
        &self.reports
    }

    pub fn report(&self, id: u8) -> Option<&[u8]> {
        self.reports.get(&id).map(|v| v.as_slice())
    }

    /// Back to the bootloader, as after a reset.
    pub fn reset(&mut self) {
        self.resets = self.resets.wrapping_add(1);
        self.mode = Mode::Bootloader;
        self.reply = Self::repeated(&Self::STATUS_OK);
        self.reply_index = 0;
        self.command.clear();
        self.sent_this_frame.clear();
        self.last_packet.clear();
        self.frame_number = 0;
        self.last_frame_time = 0;
        self.finger = None;
        self.frames.clear();
        self.announcing = false;
        self.answer_pending = false;
        self.attention(false);
    }

    fn attention(&mut self, asserted: bool) {
        if let Some(callback) = self.set_attention.as_mut() {
            callback(asserted);
        }
    }

    fn trace(&mut self, line: &str) {
        if let Some(callback) = self.trace_transaction.as_mut() {
            callback(line);
        }
    }

    pub fn chip_select_changed(&mut self, selected: bool) {
        if self.selected && !selected {
            if !self.command.is_empty() {
                if self.trace_transaction.is_some() {
                    let preview = self
                        .command
                        .iter()
                        .take(24)
                        .map(|byte| format!("{byte:02x}"))
                        .collect::<Vec<_>>()
                        .join(" ");
                    let suffix = if self.command.len() > 24 {
                        format!(" … ({} bytes)", self.command.len())
                    } else {
                        String::new()
                    };
                    let rx = self
                        .sent_this_frame
                        .iter()
                        .take(16)
                        .map(|byte| format!("{byte:02x}"))
                        .collect::<Vec<_>>()
                        .join(" ");
                    let line = format!("tx {preview}{suffix} | rx {rx}");
                    self.trace(&line);
                }
                let command = std::mem::take(&mut self.command);
                self.respond(&command);
            }
            self.command.clear();
            self.sent_this_frame.clear();
            self.reply_index = 0;
        }
        self.selected = selected;
    }

    pub fn exchange(&mut self, byte: u8) -> u8 {
        self.command.push(byte);
        let out = self.reply.get(self.reply_index).copied().unwrap_or(0);
        self.reply_index += 1;
        if self.trace_transaction.is_some() && self.sent_this_frame.len() < 16 {
            self.sent_this_frame.push(out);
        }
        out
    }

    /// A finger landing on, moving across or leaving the screen, at `x`, `y`
    /// as fractions of its width and height from the top left. `time` is the
    /// iOS clock in milliseconds.
    pub fn touch(&mut self, phase: Phase, x: f64, y: f64, time: u32) {
        self.received_touches = self.received_touches.wrapping_add(1);
        let x = x.clamp(0.0, 1.0);
        let y = y.clamp(0.0, 1.0);
        let sensor_x = self.sensor_x_range.0 as f64
            + x * (self.sensor_x_range.1 - self.sensor_x_range.0) as f64;
        let sensor_y = self.sensor_y_range.0 as f64
            + (1.0 - y) * (self.sensor_y_range.1 - self.sensor_y_range.0) as f64;
        match phase {
            Phase::Began => {
                self.finger = Some(Finger {
                    x: sensor_x,
                    y: sensor_y,
                    velocity_x: 0.0,
                    velocity_y: 0.0,
                    state: 3,
                });
            }
            Phase::Moved => {
                let Some(mut current) = self.finger else {
                    return;
                };
                let elapsed = (time.wrapping_sub(self.last_frame_time).max(1)) as f64 / 1000.0;
                current.velocity_x = (sensor_x - current.x) / elapsed;
                current.velocity_y = (sensor_y - current.y) / elapsed;
                current.x = sensor_x;
                current.y = sensor_y;
                current.state = 4;
                self.finger = Some(current);
            }
            Phase::Ended => {
                let Some(mut current) = self.finger else {
                    return;
                };
                current.x = sensor_x;
                current.y = sensor_y;
                current.velocity_x = 0.0;
                current.velocity_y = 0.0;
                current.state = 5;
                self.finger = Some(current);
            }
        }
        self.emit_frame(time);
    }

    /// The controller's scan.
    pub fn scan(&mut self, time: u32) {
        if self.finger.is_none() || !self.frames.is_empty() {
            return;
        }
        self.emit_frame(time);
    }

    fn emit_frame(&mut self, time: u32) {
        if self.mode != Mode::Firmware {
            return;
        }
        let mut fingers: Vec<u8> = Vec::new();
        if let Some(mut current) = self.finger {
            if current.state != 0 {
                fingers.extend_from_slice(&Self::finger_record(&current));
            }
            match current.state {
                3 => {
                    current.state = 4;
                    self.finger = Some(current);
                }
                5 => {
                    current.state = 7;
                    self.finger = Some(current);
                }
                7 => {
                    current.state = 0;
                    self.finger = Some(current);
                }
                0 => self.finger = None,
                _ => self.finger = Some(current),
            }
        }
        let finger_count = (fingers.len() / 28) as u8;
        let mut header = vec![0u8; 24];
        header[0] = 0x44;
        header[1] = self.frame_number;
        header[2] = 24;
        header[4..8].copy_from_slice(&Self::le32(time));
        header[16] = finger_count;
        header[17] = 28;
        self.frame_number = self.frame_number.wrapping_add(1);
        self.last_frame_time = time;
        let mut frame = header;
        frame.extend_from_slice(&fingers);
        self.frames.push(frame);
        self.announce_if_idle();
    }

    fn finger_record(finger: &Finger) -> Vec<u8> {
        let touching = finger.state == 3 || finger.state == 4;
        let mut record = vec![0u8; 28];
        record[0] = 1;
        record[1] = finger.state;
        record[2] = 2;
        record[3] = 1;
        let x = finger.x as i32;
        let y = finger.y as i32;
        record[4..8].copy_from_slice(&[
            Self::le16(x)[0],
            Self::le16(x)[1],
            Self::le16(y)[0],
            Self::le16(y)[1],
        ]);
        let vx = finger.velocity_x as i32;
        let vy = finger.velocity_y as i32;
        record[8..12].copy_from_slice(&[
            Self::le16(vx)[0],
            Self::le16(vx)[1],
            Self::le16(vy)[0],
            Self::le16(vy)[1],
        ]);
        let mut ellipse = Vec::new();
        ellipse.extend_from_slice(&Self::le16(if touching { 660 } else { 0 }));
        ellipse.extend_from_slice(&Self::le16(if touching { 580 } else { 0 }));
        ellipse.extend_from_slice(&Self::le16(19317));
        ellipse.extend_from_slice(&Self::le16(if touching { 100 } else { 0 }));
        ellipse.extend_from_slice(&Self::le16(if touching { 150 } else { 0 }));
        record[12..22].copy_from_slice(&ellipse);
        record
    }

    fn announce_if_idle(&mut self) {
        if self.mode != Mode::Firmware || self.announcing || self.answer_pending {
            return;
        }
        let Some(frame) = self.frames.first() else {
            return;
        };
        let length = frame.len() + 2;
        self.reply = Self::packet(&[0xEA, (length & 0xFF) as u8, (length >> 8) as u8]);
        self.announcing = true;
        self.attention(true);
    }

    fn respond(&mut self, packet: &[u8]) {
        match self.mode {
            Mode::Bootloader => self.respond_in_bootloader(packet),
            Mode::Firmware => self.respond_in_firmware(packet),
        }
    }

    fn respond_in_bootloader(&mut self, packet: &[u8]) {
        let opcode = if packet.len() >= 2 {
            (u16::from(packet[0]) << 8) | u16::from(packet[1])
        } else {
            0
        };
        match opcode {
            0x1AA1 => {
                self.attention(false);
                self.reply = Self::repeated(&Self::STATUS_OK);
            }
            0x1C73 if packet.len() >= 6 => {
                let value = self
                    .bootloader_registers
                    .get(&Self::hbpp_address(packet, 2))
                    .copied()
                    .unwrap_or(0);
                let mut reply = Vec::new();
                reply.extend_from_slice(&Self::STATUS_OK);
                reply.extend_from_slice(&[
                    ((value >> 8) & 0xFF) as u8,
                    (value & 0xFF) as u8,
                    ((value >> 24) & 0xFF) as u8,
                    ((value >> 16) & 0xFF) as u8,
                ]);
                reply.extend_from_slice(&Self::repeated(&Self::STATUS_OK));
                self.reply = reply;
                self.attention(true);
            }
            0x1E33 if packet.len() >= 14 => {
                let address = Self::hbpp_address(packet, 2);
                let mask = Self::hbpp_address(packet, 6);
                let value = Self::hbpp_address(packet, 10);
                let old = self.bootloader_registers.get(&address).copied().unwrap_or(0);
                self.bootloader_registers
                    .insert(address, (old & !mask) | (value & mask));
                self.reply = Self::repeated(&Self::STATUS_REGISTER_WRITTEN);
                self.attention(true);
            }
            0x1D53 => {
                self.mode = Mode::Firmware;
                self.reply = Self::idle_reply();
            }
            0x19C1 => {
                self.reply = Self::repeated(&Self::STATUS_OK);
            }
            _ => {
                self.reply = Self::repeated(&Self::STATUS_OK);
                self.attention(true);
            }
        }
    }

    fn respond_in_firmware(&mut self, packet: &[u8]) {
        let Some(&opcode) = packet.first() else {
            self.last_packet = packet.to_vec();
            return;
        };
        let stage = if packet.len() > 2 { packet[2] } else { 0 };
        let repeated = packet == self.last_packet.as_slice();
        if opcode != 0xEA && opcode != 0xEB && self.announcing {
            self.announcing = false;
            self.attention(false);
        }
        match opcode {
            0xE1 => {
                self.reply = Self::idle_reply();
                self.answer_pending = false;
            }
            0xE2 => {
                self.reply = Self::packet(&[
                    0xE2,
                    0,
                    Self::INTERFACE_VERSION,
                    (Self::MAX_PACKET_SIZE & 0xFF) as u8,
                    (Self::MAX_PACKET_SIZE >> 8) as u8,
                ]);
                self.answer_pending = !repeated;
            }
            0xE3 if packet.len() > 1 => {
                let id = packet[1];
                let length = self.reports.get(&id).map(|r| r.len()).unwrap_or(0);
                self.reply = Self::packet(&[
                    0xE3,
                    id,
                    if self.reports.contains_key(&id) { 0 } else { 1 },
                    (length & 0xFF) as u8,
                    (length >> 8) as u8,
                ]);
                self.answer_pending = !repeated;
            }
            0xE6 | 0xE7 if packet.len() > 4 => {
                if stage != 0 {
                    self.reply = Self::idle_reply();
                    self.answer_pending = false;
                } else {
                    let id = packet[1];
                    let size = usize::from(packet[3]) | (usize::from(packet[4]) << 8);
                    let mut data = self.reports.get(&id).cloned().unwrap_or_default();
                    if size > data.len() {
                        data.resize(size, 0);
                    }
                    data.truncate(size);
                    if opcode == 0xE6 {
                        let mut body = vec![0xE6, id, 0];
                        body.extend_from_slice(&data);
                        self.reply = Self::packet(&body);
                    } else {
                        let mut body = vec![0xE7, id, 0];
                        body.extend_from_slice(&data);
                        let sum: usize = body.iter().map(|b| usize::from(*b)).sum();
                        let mut reply = body;
                        reply.push((sum & 0xFF) as u8);
                        reply.push(((sum >> 8) & 0xFF) as u8);
                        self.reply = reply;
                    }
                    self.answer_pending = true;
                }
            }
            0xE4 if packet.len() > 2 => {
                self.store_report(packet[1], packet, usize::from(packet[2]));
                self.reply = Self::command_status();
                self.answer_pending = true;
            }
            0xE5 if packet.len() > 4 => {
                if stage == 1 {
                    self.store_report(packet[1], packet, packet.len() - 5);
                    self.reply = Self::command_status();
                    self.answer_pending = true;
                } else {
                    self.reply = Self::idle_reply();
                    self.answer_pending = false;
                }
            }
            0xEA | 0xEB => {
                if stage == 0 && self.announcing && !self.frames.is_empty() {
                    let frame = self.frames[0].clone();
                    let length = frame.len() + 2;
                    let mut header = vec![0xEA, 0, (length & 0xFF) as u8, (length >> 8) as u8];
                    let sum_header: usize = header.iter().map(|b| usize::from(*b)).sum();
                    header.push(((256 - sum_header % 256) % 256) as u8);
                    let sum: usize = frame.iter().map(|b| usize::from(*b)).sum();
                    let mut reply = header;
                    reply.extend_from_slice(&frame);
                    reply.push((sum & 0xFF) as u8);
                    reply.push(((sum >> 8) & 0xFF) as u8);
                    self.reply = reply;
                    self.answer_pending = true;
                } else {
                    if stage == 1 && self.announcing && self.answer_pending {
                        self.frames.remove(0);
                        self.read_frames = self.read_frames.wrapping_add(1);
                        self.announcing = false;
                        self.attention(false);
                    }
                    self.reply = Self::idle_reply();
                    self.answer_pending = false;
                }
            }
            _ => {
                self.reply = Self::idle_reply();
                self.answer_pending = false;
            }
        }
        self.announce_if_idle();
        self.last_packet = packet.to_vec();
    }

    fn store_report(&mut self, id: u8, packet: &[u8], length: usize) {
        if length == 0 || packet.len() < 3 + length {
            return;
        }
        self.reports.insert(id, packet[3..3 + length].to_vec());
    }

    fn idle_reply() -> Vec<u8> {
        Self::packet(&[0xEA])
    }

    fn command_status() -> Vec<u8> {
        Self::packet(&[0xE1])
    }

    fn hbpp_address(packet: &[u8], offset: usize) -> u32 {
        u32::from(packet[offset]) << 8
            | u32::from(packet[offset + 1])
            | u32::from(packet[offset + 2]) << 24
            | u32::from(packet[offset + 3]) << 16
    }

    fn repeated(word: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(word.len() * 8);
        for _ in 0..8 {
            out.extend_from_slice(word);
        }
        out
    }

    fn le16(value: i32) -> [u8; 2] {
        let bits = value as u16;
        [bits as u8, (bits >> 8) as u8]
    }

    fn le32(value: u32) -> [u8; 4] {
        [
            value as u8,
            (value >> 8) as u8,
            (value >> 16) as u8,
            (value >> 24) as u8,
        ]
    }

    /// Pads `body` to 14 bytes and appends its checksum.
    pub fn packet(body: &[u8]) -> Vec<u8> {
        let mut bytes = body.iter().copied().take(14).collect::<Vec<_>>();
        bytes.resize(14, 0);
        let sum: usize = bytes.iter().map(|b| usize::from(*b)).sum();
        bytes.push((sum & 0xFF) as u8);
        bytes.push(((sum >> 8) & 0xFF) as u8);
        bytes
    }
}

impl SPISlave for MultitouchN1 {
    fn chip_select_changed(&mut self, selected: bool) {
        MultitouchN1::chip_select_changed(self, selected);
    }

    fn exchange(&mut self, byte: u8) -> u8 {
        MultitouchN1::exchange(self, byte)
    }
}
