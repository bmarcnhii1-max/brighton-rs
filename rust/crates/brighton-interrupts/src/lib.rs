//! The A4 interrupt controller ported from
//! `engine/interrupts/PL192InterruptController.swift`: four ARM PrimeCell
//! PL192 VICs, 32 lines each, 64 KB strides.

use brighton_memory::MMIODevice;

pub const VIC_COUNT: usize = 4;
pub const VIC_STRIDE: u32 = 0x1_0000;
pub const WINDOW_LENGTH: u32 = (VIC_COUNT as u32) * VIC_STRIDE;

struct Vic {
    hardware_lines: u32,
    soft_interrupts: u32,
    int_select: u32,
    int_enable: u32,
    protection: u32,
    software_priority_mask: u32,
    priority_daisy: u32,
    vector_address: [u32; 32],
    vector_priority: [u32; 32],
    /// Priorities currently being serviced (pushed by a `VICADDRESS` read,
    /// popped by a write to it).
    in_service: Vec<u32>,
    last_handed_out_address: u32,
}

impl Vic {
    fn new() -> Self {
        Self {
            hardware_lines: 0,
            soft_interrupts: 0,
            int_select: 0,
            int_enable: 0,
            protection: 0,
            software_priority_mask: 0xFFFF,
            priority_daisy: 0xF,
            vector_address: [0; 32],
            vector_priority: [0xF; 32],
            in_service: Vec::new(),
            last_handed_out_address: 0,
        }
    }

    fn raw(&self) -> u32 {
        self.hardware_lines | self.soft_interrupts
    }

    fn irq_status(&self) -> u32 {
        self.raw() & self.int_enable & !self.int_select
    }

    fn fiq_status(&self) -> u32 {
        self.raw() & self.int_enable & self.int_select
    }

    /// IRQ sources allowed to interrupt right now: enabled, not masked by
    /// software priority, and strictly higher priority (lower number) than
    /// whatever is currently in service.
    fn deliverable_irqs(&self) -> u32 {
        let ceiling = self.in_service.last().copied().unwrap_or(16);
        let mut result: u32 = 0;
        let mut pending = self.irq_status();
        while pending != 0 {
            let line = pending.trailing_zeros();
            pending &= pending - 1;
            let priority = self.vector_priority[line as usize] & 0xF;
            if priority < ceiling && self.software_priority_mask & (1 << priority) != 0 {
                result |= 1 << line;
            }
        }
        result
    }
}

pub struct PL192InterruptController {
    vics: Vec<Vic>,
    outputs_changed: Box<dyn FnMut(bool, bool)>,
}

impl PL192InterruptController {
    pub fn new(outputs_changed: impl FnMut(bool, bool) + 'static) -> Self {
        Self {
            vics: (0..VIC_COUNT).map(|_| Vic::new()).collect(),
            outputs_changed: Box::new(outputs_changed),
        }
    }

    /// Asserts or deasserts hardware interrupt line `line` (0..<128).
    pub fn set_line(&mut self, line: usize, asserted: bool) {
        let vic = &mut self.vics[line / 32];
        let bit: u32 = 1 << (line % 32);
        let updated = if asserted {
            vic.hardware_lines | bit
        } else {
            vic.hardware_lines & !bit
        };
        if updated == vic.hardware_lines {
            return;
        }
        vic.hardware_lines = updated;
        self.update_outputs();
    }

    pub fn read_register(&mut self, offset: u32) -> u32 {
        let index = (offset / VIC_STRIDE) as usize;
        let register = offset % VIC_STRIDE;
        match register {
            0x000 => self.vics[index].irq_status(),
            0x004 => self.vics[index].fiq_status(),
            0x008 => self.vics[index].raw(),
            0x00C => self.vics[index].int_select,
            0x010 => self.vics[index].int_enable,
            0x018 => self.vics[index].soft_interrupts,
            0x020 => self.vics[index].protection,
            0x024 => self.vics[index].software_priority_mask,
            0x028 => self.vics[index].priority_daisy,
            0x100..0x180 => {
                self.vics[index].vector_address[((register - 0x100) / 4) as usize]
            }
            0x200..0x280 => {
                self.vics[index].vector_priority[((register - 0x200) / 4) as usize]
            }
            0xF00 => self.hand_out_highest_priority_irq(index),
            0xFE0 => 0x92,
            0xFE4 => 0x11,
            0xFE8 => 0x04,
            0xFEC => 0x00,
            0xFF0 => 0x0D,
            0xFF4 => 0xF0,
            0xFF8 => 0x05,
            0xFFC => 0xB1,
            _ => 0,
        }
    }

    pub fn write_register(&mut self, value: u32, offset: u32) {
        let index = (offset / VIC_STRIDE) as usize;
        let register = offset % VIC_STRIDE;
        let vic = &mut self.vics[index];
        match register {
            0x00C => vic.int_select = value,
            0x010 => vic.int_enable |= value,
            0x014 => vic.int_enable &= !value,
            0x018 => vic.soft_interrupts |= value,
            0x01C => vic.soft_interrupts &= !value,
            0x020 => vic.protection = value & 1,
            0x024 => vic.software_priority_mask = value & 0xFFFF,
            0x028 => vic.priority_daisy = value & 0xF,
            0x100..0x180 => {
                vic.vector_address[((register - 0x100) / 4) as usize] = value
            }
            0x200..0x280 => {
                vic.vector_priority[((register - 0x200) / 4) as usize] = value & 0xF
            }
            0xF00 => {
                vic.in_service.pop();
            }
            _ => return,
        }
        self.update_outputs();
    }

    /// `VICADDRESS` read on VIC `index`: the vector address of the
    /// highest-priority deliverable IRQ (lowest priority number, then lowest
    /// line) among its own lines and whatever the rest of the daisy chain
    /// offers, which then counts as in service. With nothing deliverable, the
    /// last address handed out is returned unchanged.
    fn hand_out_highest_priority_irq(&mut self, index: usize) -> u32 {
        let own = Self::best_deliverable(&self.vics[index]);
        let daisy_priority = self.vics[index].priority_daisy & 0xF;
        let ceiling = self.vics[index].in_service.last().copied().unwrap_or(16);
        let chain_offers = index + 1 < self.vics.len()
            && self.chain_has_deliverable(index + 1)
            && daisy_priority < ceiling
            && self.vics[index].software_priority_mask & (1 << daisy_priority) != 0;
        if let Some((line, priority)) = own {
            if !chain_offers || priority <= daisy_priority {
                self.vics[index].in_service.push(priority);
                self.vics[index].last_handed_out_address =
                    self.vics[index].vector_address[line];
                self.update_outputs();
                return self.vics[index].last_handed_out_address;
            }
        }
        if chain_offers {
            self.vics[index].in_service.push(daisy_priority);
            let address = self.hand_out_highest_priority_irq(index + 1);
            self.vics[index].last_handed_out_address = address;
            self.update_outputs();
            return self.vics[index].last_handed_out_address;
        }
        self.vics[index].last_handed_out_address
    }

    fn best_deliverable(vic: &Vic) -> Option<(usize, u32)> {
        let mut best: Option<(usize, u32)> = None;
        let mut pending = vic.deliverable_irqs();
        while pending != 0 {
            let line = pending.trailing_zeros() as usize;
            pending &= pending - 1;
            let priority = vic.vector_priority[line] & 0xF;
            if best.is_none_or(|(_, best_priority)| priority < best_priority) {
                best = Some((line, priority));
            }
        }
        best
    }

    fn chain_has_deliverable(&self, from: usize) -> bool {
        self.vics[from..]
            .iter()
            .any(|vic| vic.deliverable_irqs() != 0)
    }

    fn update_outputs(&mut self) {
        let mut irq = false;
        let mut fiq = false;
        for vic in &self.vics {
            if vic.deliverable_irqs() != 0 {
                irq = true;
            }
            if vic.fiq_status() != 0 {
                fiq = true;
            }
        }
        (self.outputs_changed)(irq, fiq);
    }
}

impl MMIODevice for PL192InterruptController {
    fn read_register(&mut self, offset: u32) -> u32 {
        PL192InterruptController::read_register(self, offset)
    }

    fn write_register(&mut self, value: u32, offset: u32) {
        PL192InterruptController::write_register(self, value, offset)
    }
}
