//! Ported from `engine/timers/S5L8930XTimer.swift` and
//! `engine/timers/S5L8930XWatchdog.swift`.

use brighton_memory::MMIODevice;

/// The S5L8930X (A4) system timer at `pmgr + 0x2000`: a 64-bit free-running
/// counter, a one-shot countdown and a control register. Interrupt line 6.
pub const TIMER_WINDOW_OFFSET_IN_PMGR: u32 = 0x2000;
pub const TIMER_WINDOW_LENGTH: u32 = 0x20;
pub const TIMER_INTERRUPT_LINE: usize = 6;

pub struct S5L8930XTimer {
    control_offset: u32,
    event_deadline_tick: Option<u64>,
    interrupt_enabled: bool,
    expired: bool,
    unmodeled: [u32; 9],
    current_tick: Box<dyn FnMut() -> u64>,
    deadline_changed: Box<dyn FnMut()>,
    set_interrupt_line: Box<dyn FnMut(bool)>,
}

impl S5L8930XTimer {
    /// `current_tick`: the timebase counter's value right now.
    /// `deadline_changed`: called whenever `event_deadline_tick` changes.
    /// `set_interrupt_line`: drives this timer's interrupt controller input.
    pub fn new(
        control_offset: u32,
        current_tick: impl FnMut() -> u64 + 'static,
        deadline_changed: impl FnMut() + 'static,
        set_interrupt_line: impl FnMut(bool) + 'static,
    ) -> Self {
        Self {
            control_offset,
            event_deadline_tick: None,
            interrupt_enabled: false,
            expired: false,
            unmodeled: [0; 9],
            current_tick: Box::new(current_tick),
            deadline_changed: Box::new(deadline_changed),
            set_interrupt_line: Box::new(set_interrupt_line),
        }
    }

    pub fn event_deadline_tick(&self) -> Option<u64> {
        self.event_deadline_tick
    }

    pub fn read_register(&mut self, offset: u32) -> u32 {
        let now = (self.current_tick)();
        if offset == self.control_offset {
            return u32::from(self.interrupt_enabled) | (u32::from(self.expired) << 1);
        }
        match offset {
            0x00 => now as u32,
            0x04 => (now >> 32) as u32,
            0x08 => match self.event_deadline_tick {
                Some(deadline) if deadline > now => {
                    (deadline - now).min(u64::from(u32::MAX)) as u32
                }
                _ => 0,
            },
            _ => self.unmodeled[(offset / 4) as usize],
        }
    }

    pub fn write_register(&mut self, value: u32, offset: u32) {
        if offset == self.control_offset {
            self.interrupt_enabled = value & 1 != 0;
            if value & 2 != 0 {
                self.expired = false;
            }
            self.update_interrupt_line();
            return;
        }
        match offset {
            0x00 | 0x04 => {}
            0x08 => {
                let tick = (self.current_tick)().wrapping_add(u64::from(value));
                self.event_deadline_tick = Some(tick);
                (self.deadline_changed)();
            }
            _ => self.unmodeled[(offset / 4) as usize] = value,
        }
    }

    /// Called by the platform once time reaches `event_deadline_tick`.
    pub fn advance(&mut self, now: u64) {
        let Some(deadline) = self.event_deadline_tick else {
            return;
        };
        if now < deadline {
            return;
        }
        self.event_deadline_tick = None;
        self.expired = true;
        self.update_interrupt_line();
        (self.deadline_changed)();
    }

    fn update_interrupt_line(&mut self) {
        let level = self.expired && self.interrupt_enabled;
        (self.set_interrupt_line)(level);
    }
}

impl MMIODevice for S5L8930XTimer {
    fn read_register(&mut self, offset: u32) -> u32 {
        S5L8930XTimer::read_register(self, offset)
    }

    fn write_register(&mut self, value: u32, offset: u32) {
        S5L8930XTimer::write_register(self, value, offset)
    }
}

/// The S5L8930X watchdog at `pmgr + 0x2020`. Only the shutdown/restart use is
/// modeled: the counter does not run, so a watchdog the kernel keeps
/// restarting never fires, and one programmed to fire at once does, at once.
pub const WATCHDOG_WINDOW_OFFSET_IN_PMGR: u32 = 0x2020;
pub const WATCHDOG_WINDOW_LENGTH: u32 = 0x10;

pub struct S5L8930XWatchdog {
    registers: [u32; 4],
    /// Called once the watchdog resets the system.
    pub on_reset: Option<Box<dyn FnMut()>>,
}

impl Default for S5L8930XWatchdog {
    fn default() -> Self {
        Self::new()
    }
}

impl S5L8930XWatchdog {
    pub fn new() -> Self {
        Self {
            registers: [0; 4],
            on_reset: None,
        }
    }

    pub fn read_register(&mut self, offset: u32) -> u32 {
        self.registers[(offset / 4) as usize]
    }

    pub fn write_register(&mut self, value: u32, offset: u32) {
        self.registers[(offset / 4) as usize] = if offset == 0xC { value & !2 } else { value };
        let reset_enabled = self.registers[3] & 4 != 0;
        if reset_enabled && self.registers[0] >= self.registers[1] {
            if let Some(callback) = self.on_reset.as_mut() {
                callback();
            }
        }
    }
}

impl MMIODevice for S5L8930XWatchdog {
    fn read_register(&mut self, offset: u32) -> u32 {
        S5L8930XWatchdog::read_register(self, offset)
    }

    fn write_register(&mut self, value: u32, offset: u32) {
        S5L8930XWatchdog::write_register(self, value, offset)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use std::rc::Rc;

    fn timer(
        tick: Rc<Cell<u64>>,
        deadline_changes: Rc<Cell<u32>>,
        line: Rc<Cell<bool>>,
    ) -> S5L8930XTimer {
        S5L8930XTimer::new(
            0x10,
            move || tick.get(),
            move || deadline_changes.set(deadline_changes.get() + 1),
            move |value| line.set(value),
        )
    }

    #[test]
    fn counter_reads_low_and_high_words() {
        let tick = Rc::new(Cell::new(0x0000_0001_2345_6789u64));
        let mut timer = timer(tick, Rc::new(Cell::new(0)), Rc::new(Cell::new(false)));
        assert_eq!(timer.read_register(0x00), 0x2345_6789);
        assert_eq!(timer.read_register(0x04), 0x0000_0001);
    }

    #[test]
    fn unmodeled_registers_keep_plain_storage() {
        let mut timer = timer(
            Rc::new(Cell::new(0)),
            Rc::new(Cell::new(0)),
            Rc::new(Cell::new(false)),
        );
        timer.write_register(0xDEAD_BEEF, 0x14);
        assert_eq!(timer.read_register(0x14), 0xDEAD_BEEF);
    }

    #[test]
    fn countdown_reads_remaining_and_advance_expires() {
        let tick = Rc::new(Cell::new(100u64));
        let changes = Rc::new(Cell::new(0u32));
        let line = Rc::new(Cell::new(false));
        let mut timer = timer(tick.clone(), changes.clone(), line.clone());

        timer.write_register(50, 0x08);
        assert_eq!(timer.event_deadline_tick(), Some(150));
        assert_eq!(changes.get(), 1);
        assert_eq!(timer.read_register(0x08), 50);

        // enable the interrupt and clear any stale expiry
        timer.write_register(3, 0x10);
        assert_eq!(timer.read_register(0x10), 1);
        assert!(!line.get());

        // before the deadline nothing happens
        timer.advance(149);
        assert_eq!(timer.event_deadline_tick(), Some(150));
        assert!(!line.get());

        tick.set(150);
        timer.advance(150);
        assert_eq!(timer.event_deadline_tick(), None);
        assert_eq!(changes.get(), 2);
        assert_eq!(timer.read_register(0x08), 0);
        assert_eq!(timer.read_register(0x10), 3);
        assert!(line.get());
    }

    #[test]
    fn expired_bit_is_write_one_to_clear() {
        let tick = Rc::new(Cell::new(0u64));
        let line = Rc::new(Cell::new(false));
        let mut timer = timer(tick.clone(), Rc::new(Cell::new(0)), line.clone());
        timer.write_register(3, 0x10); // enable
        timer.write_register(10, 0x08);
        tick.set(10);
        timer.advance(10);
        assert_eq!(timer.read_register(0x10), 3);
        assert!(line.get());
        timer.write_register(1, 0x10); // keep enabled, do not clear
        assert_eq!(timer.read_register(0x10), 3);
        timer.write_register(3, 0x10); // clear bit 1
        assert_eq!(timer.read_register(0x10), 1);
        assert!(!line.get());
    }

    #[test]
    fn disabled_interrupt_never_raises_line() {
        let tick = Rc::new(Cell::new(0u64));
        let line = Rc::new(Cell::new(false));
        let mut timer = timer(tick.clone(), Rc::new(Cell::new(0)), line.clone());
        timer.write_register(5, 0x08);
        tick.set(5);
        timer.advance(5);
        assert_eq!(timer.read_register(0x10), 2);
        assert!(!line.get());
    }

    #[test]
    fn watchdog_fires_when_counter_reaches_reset_count() {
        let fired = Rc::new(Cell::new(0u32));
        let observed = fired.clone();
        let mut watchdog = S5L8930XWatchdog::new();
        watchdog.on_reset = Some(Box::new(move || observed.set(observed.get() + 1)));

        watchdog.write_register(1, 0x4); // reset count
        watchdog.write_register(0x6, 0xC); // reset enabled; bit 1 (ack) reads back clear
        assert_eq!(watchdog.read_register(0xC), 4);

        watchdog.write_register(0, 0); // counter < reset count
        assert_eq!(fired.get(), 0);

        watchdog.write_register(1, 0); // counter >= reset count
        assert_eq!(fired.get(), 1);
    }

    #[test]
    fn watchdog_does_not_fire_without_reset_enable() {
        let fired = Rc::new(Cell::new(false));
        let observed = fired.clone();
        let mut watchdog = S5L8930XWatchdog::new();
        watchdog.on_reset = Some(Box::new(move || observed.set(true)));
        watchdog.write_register(0, 0x0);
        watchdog.write_register(0x10, 0x0); // counter high, reset disabled
        assert!(!fired.get());
    }
}
