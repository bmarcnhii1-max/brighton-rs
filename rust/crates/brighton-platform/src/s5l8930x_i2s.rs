//! Ported from `engine/platform/S5L8930XI2S.swift`.

use std::cell::RefCell;

use brighton_memory::MMIODevice;

use crate::dma::DMAEndpoint;
use crate::shared::SharedMMIODevice;

struct I2sState {
    registers: Vec<u32>,
    fifo: Vec<u8>,
    head: usize,
    count: usize,
    last_tick: u64,
    fractional_frames: u64,
    sample_rate: u32,
}

pub struct S5L8930XI2S {

    state: RefCell<I2sState>,
    mono: bool,
    current_tick: RefCell<Option<Box<dyn FnMut() -> u64>>>,
    dma_request: RefCell<Option<Box<dyn FnMut()>>>,
    schedule_changed: RefCell<Option<Box<dyn FnMut()>>>,
    output: RefCell<Option<Box<dyn FnMut(&[f32], u32)>>>,
    report: RefCell<Option<Box<dyn FnMut(&str)>>>,
}

impl S5L8930XI2S {
    pub const WINDOW_LENGTH: u32 = 0xC00;
    pub const CONTROL_CHANNEL_IDLE: u32 = 1 << 1;
    pub const TRANSMIT_DATA: u32 = 0x10;
    const FIFO_CAPACITY: usize = 1024;
}

impl Default for S5L8930XI2S {
    fn default() -> Self {
        Self::new(false)
    }
}

impl S5L8930XI2S {
    pub fn new(mono: bool) -> Self {
        Self {
            state: RefCell::new(I2sState {
                registers: vec![0; (Self::WINDOW_LENGTH / 4) as usize],
                fifo: vec![0; Self::FIFO_CAPACITY],
                head: 0,
                count: 0,
                last_tick: 0,
                fractional_frames: 0,
                sample_rate: 0,
            }),
            mono,
            current_tick: RefCell::new(None),
            dma_request: RefCell::new(None),
            schedule_changed: RefCell::new(None),
            output: RefCell::new(None),
            report: RefCell::new(None),
        }
    }

    pub fn set_current_tick(&self, callback: impl FnMut() -> u64 + 'static) {
        *self.current_tick.borrow_mut() = Some(Box::new(callback));
    }

    pub fn set_dma_request(&self, callback: impl FnMut() + 'static) {
        *self.dma_request.borrow_mut() = Some(Box::new(callback));
    }

    pub fn set_schedule_changed(&self, callback: impl FnMut() + 'static) {
        *self.schedule_changed.borrow_mut() = Some(Box::new(callback));
    }

    pub fn set_output(&self, callback: impl FnMut(&[f32], u32) + 'static) {
        *self.output.borrow_mut() = Some(Box::new(callback));
    }

    pub fn set_report(&self, callback: impl FnMut(&str) + 'static) {
        *self.report.borrow_mut() = Some(Box::new(callback));
    }

    fn current_tick_now(&self) -> u64 {
        match self.current_tick.borrow_mut().as_mut() {
            Some(callback) => callback(),
            None => 0,
        }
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

    fn invoke_schedule_changed(&self) {
        let callback = self.schedule_changed.borrow_mut().take();
        if let Some(mut callback) = callback {
            callback();
            let mut slot = self.schedule_changed.borrow_mut();
            if slot.is_none() {
                *slot = Some(callback);
            }
        }
    }

    fn invoke_output(&self, samples: &[f32], rate: u32) {
        let callback = self.output.borrow_mut().take();
        if let Some(mut callback) = callback {
            callback(samples, rate);
            let mut slot = self.output.borrow_mut();
            if slot.is_none() {
                *slot = Some(callback);
            }
        }
    }

    fn report_line(&self, line: &str) {
        let callback = self.report.borrow_mut().take();
        if let Some(mut callback) = callback {
            callback(line);
            let mut slot = self.report.borrow_mut();
            if slot.is_none() {
                *slot = Some(callback);
            }
        }
    }

    fn running(state: &I2sState) -> bool {
        state.registers[2] & 4 != 0
    }

    fn sample_bytes(state: &I2sState) -> usize {
        if state.registers[1] & 0x60 == 0 {
            2
        } else {
            4
        }
    }

    pub fn sample_rate(&self) -> u32 {
        self.state.borrow().sample_rate
    }

    pub fn event_deadline_tick(&self) -> Option<u64> {
        let state = self.state.borrow();
        if Self::running(&state) && state.sample_rate != 0 {
            Some(state.last_tick.wrapping_add(24000))
        } else {
            None
        }
    }

    pub fn set_sample_rate(&self, rate: u32) {
        if !(8000..=192000).contains(&rate) {
            self.report_line(&format!("i2s unsupported sample rate {rate}"));
            return;
        }
        let now = self.current_tick_now();
        self.advance(now);
        {
            let mut state = self.state.borrow_mut();
            state.sample_rate = rate;
            state.fractional_frames = 0;
        }
        let now = self.current_tick_now();
        self.state.borrow_mut().last_tick = now;
        self.invoke_schedule_changed();
        self.report_line(&format!("i2s sample rate {rate} Hz"));
    }

    pub fn read_register(&self, offset: u32) -> u32 {
        let state = self.state.borrow();
        let value = state.registers[(offset / 4) as usize];
        if offset == 0 && !Self::running(&state) && state.registers[(0x34 / 4) as usize] & 4 == 0 {
            value | Self::CONTROL_CHANNEL_IDLE
        } else {
            value
        }
    }

    pub fn write_register(&self, value: u32, offset: u32) {
        if offset == Self::TRANSMIT_DATA {
            let width = Self::sample_bytes(&self.state.borrow());
            for byte in 0..width {
                self.dma_push((value >> (byte * 8)) as u8);
            }
            return;
        }
        if offset == 4 || offset == 8 {
            let now = self.current_tick_now();
            self.advance(now);
        }
        {
            let mut state = self.state.borrow_mut();
            state.registers[(offset / 4) as usize] = value;
            if offset == 8 {
                if !Self::running(&state) {
                    state.head = 0;
                    state.count = 0;
                }
                state.fractional_frames = 0;
            }
        }
        if offset == 8 {
            let now = self.current_tick_now();
            let txcon = {
                let mut state = self.state.borrow_mut();
                state.last_tick = now;
                state.registers[1]
            };
            self.report_line(&format!("i2s TXCOM={value:08x} TXCON={txcon:08x}"));
            self.invoke_dma_request();
            self.invoke_schedule_changed();
        }
    }

    pub fn advance(&self, tick: u64) {
        let (mut frames, sample_rate, width) = {
            let mut state = self.state.borrow_mut();
            if tick < state.last_tick {
                state.last_tick = tick;
                state.fractional_frames = 0;
                return;
            }
            let elapsed = tick - state.last_tick;
            state.last_tick = tick;
            if !Self::running(&state) || state.sample_rate == 0 {
                return;
            }
            let numerator = elapsed
                .min(24_000_000)
                .wrapping_mul(u64::from(state.sample_rate))
                .wrapping_add(state.fractional_frames);
            let frames = (numerator / 24_000_000) as usize;
            state.fractional_frames = numerator % 24_000_000;
            (frames, state.sample_rate, Self::sample_bytes(&state))
        };
        let channels = if self.mono { 1 } else { 2 };
        let mut samples: Vec<f32> = Vec::with_capacity(frames.min(1024) * 2);
        while frames > 0 {
            if self.state.borrow().count < width * channels {
                self.invoke_dma_request();
            }
            let frame_samples = {
                let mut state = self.state.borrow_mut();
                if state.count < width * channels {
                    None
                } else {
                    let mut out = [0.0f32; 2];
                    for channel in 0..channels {
                        let mut word = 0u32;
                        for byte in 0..width {
                            word |= u32::from(state.fifo[state.head]) << (byte * 8);
                            state.head = (state.head + 1) % Self::FIFO_CAPACITY;
                            state.count -= 1;
                        }
                        let sample = if width == 2 {
                            (word as u16 as i16) as f32 / 32768.0
                        } else {
                            (word as i32) as f32 / 2147483648.0
                        };
                        out[channel] = sample;
                        if self.mono {
                            out[1] = sample;
                        }
                    }
                    Some(out)
                }
            };
            let Some(frame_samples) = frame_samples else {
                break;
            };
            samples.push(frame_samples[0]);
            samples.push(frame_samples[1]);
            if samples.len() == 2048 {
                self.invoke_output(&samples, sample_rate);
                samples.clear();
            }
            frames -= 1;
        }
        if !samples.is_empty() {
            self.invoke_output(&samples, sample_rate);
        }
        self.invoke_dma_request();
    }
}

impl DMAEndpoint for S5L8930XI2S {
    fn dma_space(&self) -> usize {
        Self::FIFO_CAPACITY - self.state.borrow().count
    }

    fn dma_push(&self, byte: u8) {
        let overflow = {
            let mut state = self.state.borrow_mut();
            if state.count < Self::FIFO_CAPACITY {
                let index = (state.head + state.count) % Self::FIFO_CAPACITY;
                state.fifo[index] = byte;
                state.count += 1;
                false
            } else {
                true
            }
        };
        if overflow {
            self.report_line("i2s transmit fifo overflow");
        }
    }

    fn dma_available(&self) -> usize {
        0
    }

    fn dma_pop(&self) -> u8 {
        panic!("i2s transmit fifo cannot supply capture data")
    }
}

impl SharedMMIODevice for S5L8930XI2S {
    fn read_register_shared(&self, offset: u32) -> u32 {
        self.read_register(offset)
    }

    fn write_register_shared(&self, value: u32, offset: u32) {
        self.write_register(value, offset);
    }
}

impl MMIODevice for S5L8930XI2S {
    fn read_register(&mut self, offset: u32) -> u32 {
        S5L8930XI2S::read_register(self, offset)
    }

    fn write_register(&mut self, value: u32, offset: u32) {
        S5L8930XI2S::write_register(self, value, offset);
    }
}
