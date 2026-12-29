//! Ported from `engine/platform/S5L8930XGPIO.swift`.
//!
//! The GPIO block's state lives behind a `RefCell` and its methods take
//! `&self`: the touch controller's reset callback runs from inside a pin
//! write and calls back into `set_input_level`, so the state borrow must be
//! released before external callbacks fire.

use std::cell::RefCell;
use std::collections::HashMap;

use brighton_memory::MMIODevice;

use crate::shared::SharedMMIODevice;

pub struct Pin;
impl Pin {
    pub const MENU: usize = 0;
    pub const HOLD: usize = 1;
    pub const VOLUME_UP: usize = 2;
    pub const VOLUME_DOWN: usize = 3;
    pub const TOUCH_INTERRUPT: usize = 21;
}

struct GpioState {
    registers: Vec<u32>,
    enabled: Vec<u32>,
    status: Vec<u32>,
    input_levels: HashMap<usize, bool>,
}

pub struct S5L8930XGPIO {

    state: RefCell<GpioState>,
    input_pin_count: usize,
    interrupt_status_base: u32,
    s5l8922: bool,
    set_interrupt_line: RefCell<Box<dyn FnMut(bool)>>,
    trace_pin_write: RefCell<Option<Box<dyn FnMut(usize, u32, u32)>>>,
    on_output_enabled_changed: RefCell<Option<Box<dyn FnMut(usize, bool)>>>,
    on_output_changed: RefCell<Option<Box<dyn FnMut(usize, bool)>>>,
}

impl S5L8930XGPIO {
    pub const WINDOW_LENGTH: u32 = 0x1000;
    pub const PIN_COUNT: usize = 192;
    pub const BLOCK_COUNT: usize = Self::PIN_COUNT / 32;
    pub const DISABLE_BASE: u32 = 0x800;
    pub const ENABLE_BASE: u32 = 0x840;
    pub const STATUS_BASE: u32 = 0x880;
    pub const PENDING: u32 = 0xC00;
}

impl S5L8930XGPIO {
    pub fn new(set_interrupt_line: impl FnMut(bool) + 'static) -> Self {
        Self::new_with_pins(
            &[
                Pin::MENU,
                Pin::HOLD,
                Pin::VOLUME_UP,
                Pin::VOLUME_DOWN,
                Pin::TOUCH_INTERRUPT,
            ],
            false,
            set_interrupt_line,
        )
    }

    pub fn new_with_pins(
        input_pins: &[usize],
        s5l8922: bool,
        set_interrupt_line: impl FnMut(bool) + 'static,
    ) -> Self {
        let input_pin_count = if s5l8922 { 368 } else { Self::PIN_COUNT };
        let interrupt_status_base = if s5l8922 { 0x800 } else { Self::STATUS_BASE };
        let block_count = if s5l8922 { 7 } else { Self::BLOCK_COUNT };
        let mut input_levels = HashMap::new();
        for pin in input_pins {
            input_levels.insert(*pin, true);
        }
        Self {
            state: RefCell::new(GpioState {
                registers: vec![0; (Self::WINDOW_LENGTH / 4) as usize],
                enabled: vec![0; block_count],
                status: vec![0; block_count],
                input_levels,
            }),
            input_pin_count,
            interrupt_status_base,
            s5l8922,
            set_interrupt_line: RefCell::new(Box::new(set_interrupt_line)),
            trace_pin_write: RefCell::new(None),
            on_output_enabled_changed: RefCell::new(None),
            on_output_changed: RefCell::new(None),
        }
    }

    pub fn set_trace_pin_write(&self, callback: impl FnMut(usize, u32, u32) + 'static) {
        *self.trace_pin_write.borrow_mut() = Some(Box::new(callback));
    }

    pub fn set_on_output_enabled_changed(&self, callback: impl FnMut(usize, bool) + 'static) {
        *self.on_output_enabled_changed.borrow_mut() = Some(Box::new(callback));
    }

    pub fn set_on_output_changed(&self, callback: impl FnMut(usize, bool) + 'static) {
        *self.on_output_changed.borrow_mut() = Some(Box::new(callback));
    }

    /// Drives an input pin, raising its interrupt if its mode says so.
    pub fn set_input_level(&self, level: bool, pin: usize) {
        if pin >= self.input_pin_count {
            return;
        }
        let should_update = {
            let mut state = self.state.borrow_mut();
            let previous = state.input_levels.get(&pin).copied();
            state.input_levels.insert(pin, level);
            if previous == Some(level) || pin / 32 >= state.status.len() {
                false
            } else if self.s5l8922 && state.registers[pin] & 0x10 != 0 {
                false
            } else {
                let mode = state.registers[pin] & 0xE;
                let triggered = match mode {
                    0xC => true,
                    0x8 => level,
                    0xA => !level,
                    0x4 => level,
                    0x6 => !level,
                    _ => false,
                };
                if triggered {
                    state.status[pin / 32] |= 1 << (pin % 32);
                }
                true
            }
        };
        if should_update {
            self.update_interrupt_line();
        }
    }

    pub fn level_of_pin(&self, pin: usize) -> bool {
        let state = self.state.borrow();
        if let Some(level) = state.input_levels.get(&pin) {
            *level
        } else {
            state.registers[pin] & 1 != 0
        }
    }

    fn pending_blocks(state: &GpioState) -> u32 {
        let mut bits = 0u32;
        for block in 0..state.status.len() {
            if state.status[block] & state.enabled[block] != 0 {
                bits |= 1 << block;
            }
        }
        bits
    }

    fn update_interrupt_line(&self) {
        let pending = {
            let state = self.state.borrow();
            Self::pending_blocks(&state)
        };
        (self.set_interrupt_line.borrow_mut())(pending != 0);
    }

    fn reassert_level_interrupt_in(state: &mut GpioState, s5l8922: bool, pin: usize) {
        if pin / 32 >= state.status.len() {
            return;
        }
        let Some(level) = state.input_levels.get(&pin).copied() else {
            return;
        };
        if s5l8922 && state.registers[pin] & 0x10 != 0 {
            return;
        }
        let mode = state.registers[pin] & 0xE;
        if (mode == 0x4 && level) || (mode == 0x6 && !level) {
            state.status[pin / 32] |= 1 << (pin % 32);
        }
    }

    pub fn read_register(&self, offset: u32) -> u32 {
        let state = self.state.borrow();
        if self.s5l8922
            && offset >= self.interrupt_status_base
            && offset < self.interrupt_status_base + (state.status.len() * 4) as u32
        {
            return state.status[((offset - self.interrupt_status_base) / 4) as usize];
        }
        if self.s5l8922 && offset >= (self.input_pin_count * 4) as u32 {
            return state.registers[(offset / 4) as usize];
        }
        let pin_limit = (self.input_pin_count * 4) as u32;
        let block_bytes = (Self::BLOCK_COUNT * 4) as u32;
        if offset < pin_limit {
            let pin = (offset / 4) as usize;
            return match state.input_levels.get(&pin) {
                Some(level) => (state.registers[pin] & !1) | u32::from(*level),
                None => state.registers[pin],
            };
        }
        if (Self::DISABLE_BASE..Self::DISABLE_BASE + block_bytes).contains(&offset)
            || (Self::ENABLE_BASE..Self::ENABLE_BASE + block_bytes).contains(&offset)
        {
            return state.enabled[((offset & 0x3F) / 4) as usize];
        }
        if (Self::STATUS_BASE..Self::STATUS_BASE + block_bytes).contains(&offset) {
            return state.status[((offset - Self::STATUS_BASE) / 4) as usize];
        }
        if offset == Self::PENDING {
            return Self::pending_blocks(&state);
        }
        state.registers[(offset / 4) as usize]
    }

    pub fn write_register(&self, value: u32, offset: u32) {
        let mut trace_event: Option<(usize, u32, u32)> = None;
        let mut enabled_event: Option<(usize, bool)> = None;
        let mut output_event: Option<(usize, bool)> = None;

        {
            let mut state = self.state.borrow_mut();
            if self.s5l8922
                && offset >= self.interrupt_status_base
                && offset < self.interrupt_status_base + (state.status.len() * 4) as u32
            {
                let block = ((offset - self.interrupt_status_base) / 4) as usize;
                state.status[block] &= !value;
                for bit in 0..32 {
                    if value & (1 << bit) != 0 {
                        Self::reassert_level_interrupt_in(
                            &mut state,
                            self.s5l8922,
                            block * 32 + bit,
                        );
                    }
                }
                drop(state);
                self.update_interrupt_line();
                return;
            }
            if self.s5l8922 && offset >= (self.input_pin_count * 4) as u32 {
                state.registers[(offset / 4) as usize] = value;
                return;
            }
            let pin_limit = (self.input_pin_count * 4) as u32;
            let block_bytes = (Self::BLOCK_COUNT * 4) as u32;
            match offset {
                o if o < pin_limit => {
                    let pin = (o / 4) as usize;
                    let previous = state.registers[pin];
                    state.registers[pin] = value;
                    if self.s5l8922 && pin / 32 < state.enabled.len() {
                        let mask = 1u32 << (pin % 32);
                        if value & 0x10 == 0 {
                            state.enabled[pin / 32] |= mask;
                        } else {
                            state.enabled[pin / 32] &= !mask;
                        }
                    }
                    trace_event = Some((pin, previous, value));
                    Self::reassert_level_interrupt_in(&mut state, self.s5l8922, pin);
                    let is_input = state.input_levels.contains_key(&pin);
                    if !is_input
                        && (previous & 0xE == 2) != (value & 0xE == 2)
                    {
                        enabled_event = Some((pin, value & 0xE == 2));
                    }
                    if !is_input && (previous ^ value) & 1 != 0 {
                        output_event = Some((pin, value & 1 != 0));
                    }
                }
                o if (Self::DISABLE_BASE..Self::DISABLE_BASE + block_bytes).contains(&o) => {
                    let block = ((o - Self::DISABLE_BASE) / 4) as usize;
                    state.enabled[block] &= !value;
                }
                o if (Self::ENABLE_BASE..Self::ENABLE_BASE + block_bytes).contains(&o) => {
                    let block = ((o - Self::ENABLE_BASE) / 4) as usize;
                    state.enabled[block] |= value;
                }
                o if (Self::STATUS_BASE..Self::STATUS_BASE + block_bytes).contains(&o) => {
                    let block = ((o - Self::STATUS_BASE) / 4) as usize;
                    state.status[block] &= !value;
                    for bit in 0..32 {
                        if value & (1 << bit) != 0 {
                            Self::reassert_level_interrupt_in(
                                &mut state,
                                self.s5l8922,
                                block * 32 + bit,
                            );
                        }
                    }
                }
                Self::PENDING => {}
                o => {
                    state.registers[(o / 4) as usize] = value;
                }
            }
        }

        if let Some((pin, previous, value)) = trace_event {
            if let Some(trace) = self.trace_pin_write.borrow_mut().as_mut() {
                trace(pin, previous, value);
            }
        }
        if let Some((pin, enabled)) = enabled_event {
            if let Some(callback) = self.on_output_enabled_changed.borrow_mut().as_mut() {
                callback(pin, enabled);
            }
        }
        if let Some((pin, level)) = output_event {
            if let Some(callback) = self.on_output_changed.borrow_mut().as_mut() {
                callback(pin, level);
            }
        }
        self.update_interrupt_line();
    }
}

impl SharedMMIODevice for S5L8930XGPIO {
    fn read_register_shared(&self, offset: u32) -> u32 {
        self.read_register(offset)
    }

    fn write_register_shared(&self, value: u32, offset: u32) {
        self.write_register(value, offset);
    }
}

impl MMIODevice for S5L8930XGPIO {
    fn read_register(&mut self, offset: u32) -> u32 {
        S5L8930XGPIO::read_register(self, offset)
    }

    fn write_register(&mut self, value: u32, offset: u32) {
        S5L8930XGPIO::write_register(self, value, offset);
    }
}
