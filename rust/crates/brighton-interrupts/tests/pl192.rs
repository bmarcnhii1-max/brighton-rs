use std::cell::RefCell;
use std::rc::Rc;

use brighton_interrupts::{PL192InterruptController, VIC_STRIDE};

struct Harness {
    irq: Rc<RefCell<(bool, bool)>>,
    vic: PL192InterruptController,
}

fn harness() -> Harness {
    let state = Rc::new(RefCell::new((false, false)));
    let observed = state.clone();
    let vic = PL192InterruptController::new(move |irq, fiq| {
        *observed.borrow_mut() = (irq, fiq);
    });
    Harness { irq: state, vic }
}

impl Harness {
    /// Programs `line` the way AppleARMPL192VIC does: vector address
    /// `line | 0x80000000` in its VIC's slot, then enabled.
    fn enable(&mut self, line: usize) {
        let base = ((line / 32) as u32) * VIC_STRIDE;
        self.vic.write_register(
            (line as u32) | 0x8000_0000,
            base + 0x100 + ((line % 32) as u32) * 4,
        );
        self.vic
            .write_register(1 << (line % 32), base + 0x10);
    }

    fn vic_address(&mut self, index: u32) -> u32 {
        self.vic.read_register(index * VIC_STRIDE + 0xF00)
    }

    fn end_of_interrupt(&mut self, index: u32) {
        self.vic.write_register(0, index * VIC_STRIDE + 0xF00);
    }
}

#[test]
fn vic0_hands_out_a_line_from_vic1_through_the_daisy_chain() {
    let mut h = harness();
    h.enable(6);
    h.vic.set_line(6, true);
    assert_eq!(h.vic_address(0), 0x8000_0006);
    h.end_of_interrupt(0);
    h.vic.set_line(6, false);

    h.enable(0x31);
    h.vic.set_line(0x31, true);
    assert!(h.irq.borrow().0);
    assert_eq!(h.vic_address(0), 0x8000_0031);
    h.end_of_interrupt(1);
    h.end_of_interrupt(0);
}

#[test]
fn deeper_line_and_end_of_interrupt_sequence() {
    let mut h = harness();
    h.enable(0x45);
    h.vic.set_line(0x45, true);
    assert_eq!(h.vic_address(0), 0x8000_0045);
    assert_eq!(h.vic_address(1), 0x8000_0045);
    for index in [2, 1, 0] {
        h.end_of_interrupt(index);
    }
    h.vic.set_line(0x45, false);

    h.enable(0x31);
    h.vic.set_line(0x31, true);
    assert_eq!(h.vic_address(0), 0x8000_0031);
}

#[test]
fn own_line_outranks_daisy_chain_at_equal_priority() {
    let mut h = harness();
    h.enable(6);
    h.enable(0x31);
    h.vic.set_line(0x31, true);
    h.vic.set_line(6, true);
    assert_eq!(h.vic_address(0), 0x8000_0006);
}

#[test]
fn identification_registers_and_irq_fiq_status() {
    let mut h = harness();
    assert_eq!(h.vic.read_register(0xFE0), 0x92);
    assert_eq!(h.vic.read_register(0xFE4), 0x11);
    assert_eq!(h.vic.read_register(0xFE8), 0x04);
    assert_eq!(h.vic.read_register(0xFEC), 0x00);
    assert_eq!(h.vic.read_register(0xFF0), 0x0D);
    assert_eq!(h.vic.read_register(0xFF4), 0xF0);
    assert_eq!(h.vic.read_register(0xFF8), 0x05);
    assert_eq!(h.vic.read_register(0xFFC), 0xB1);
    // interrupt line 0 disabled: neither IRQ nor FIQ reports it
    h.vic.set_line(0, true);
    assert_eq!(h.vic.read_register(0x000), 0);
    assert_eq!(h.vic.read_register(0x008), 1);
    // select as FIQ, then enable
    h.vic.write_register(1, 0x00C);
    h.vic.write_register(1, 0x010);
    assert_eq!(h.vic.read_register(0x004), 1);
    assert_eq!(h.vic.read_register(0x000), 0);
    assert!(h.irq.borrow().1);
}
