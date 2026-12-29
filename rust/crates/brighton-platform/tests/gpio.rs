use std::cell::{Cell, RefCell};
use std::rc::Rc;

use brighton_platform::{Pin, S5L8930XGPIO};

fn gpio_with_line() -> (S5L8930XGPIO, Rc<Cell<bool>>) {
    let line = Rc::new(Cell::new(false));
    let observed = line.clone();
    let gpio = S5L8930XGPIO::new(move |asserted| observed.set(asserted));
    (gpio, line)
}

#[test]
fn button_press_and_release_interrupt_on_both_edges() {
    let (gpio, line) = gpio_with_line();
    let hold = Pin::HOLD;
    gpio.write_register(0xFFFF_FFFF, S5L8930XGPIO::STATUS_BASE);
    gpio.write_register(0x20C, (hold * 4) as u32);
    gpio.write_register(1 << hold, S5L8930XGPIO::ENABLE_BASE);
    assert_eq!(gpio.read_register((hold * 4) as u32) & 1, 1);
    assert!(!line.get());

    gpio.set_input_level(false, hold);
    assert!(line.get());
    assert_eq!(gpio.read_register(S5L8930XGPIO::PENDING), 1);
    assert_eq!(
        gpio.read_register(S5L8930XGPIO::STATUS_BASE),
        1 << hold
    );
    gpio.write_register(1 << hold, S5L8930XGPIO::STATUS_BASE);
    assert!(!line.get());
    assert_eq!(gpio.read_register((hold * 4) as u32) & 1, 0);

    gpio.set_input_level(true, hold);
    assert!(line.get());
}

#[test]
fn disabled_pin_latches_status_but_does_not_interrupt() {
    let (gpio, line) = gpio_with_line();
    gpio.write_register(0x20C, 0);
    gpio.set_input_level(false, Pin::MENU);
    assert!(!line.get());
    assert_eq!(gpio.read_register(S5L8930XGPIO::STATUS_BASE), 1);
    gpio.write_register(1, S5L8930XGPIO::ENABLE_BASE);
    assert!(line.get());
    gpio.write_register(1, S5L8930XGPIO::DISABLE_BASE);
    assert!(!line.get());
}

#[test]
fn falling_edge_mode_ignores_rising_edge() {
    let (gpio, line) = gpio_with_line();
    let pin = Pin::TOUCH_INTERRUPT;
    gpio.write_register(0x20A, (pin * 4) as u32);
    gpio.write_register(1 << pin, S5L8930XGPIO::ENABLE_BASE);
    gpio.set_input_level(false, pin);
    assert!(line.get());
    gpio.write_register(1 << pin, S5L8930XGPIO::STATUS_BASE);
    gpio.set_input_level(true, pin);
    assert!(!line.get());
}

#[test]
fn level_interrupt_reasserts_until_level_changes() {
    let (gpio, line) = gpio_with_line();
    let pin = Pin::VOLUME_UP;
    gpio.write_register(0x206, (pin * 4) as u32);
    gpio.write_register(1 << pin, S5L8930XGPIO::ENABLE_BASE);
    gpio.set_input_level(false, pin);
    gpio.write_register(1 << pin, S5L8930XGPIO::STATUS_BASE);
    assert!(line.get());
    gpio.set_input_level(true, pin);
    gpio.write_register(1 << pin, S5L8930XGPIO::STATUS_BASE);
    assert!(!line.get());
}

#[test]
fn output_enable_changes_ignore_input_interrupt_modes() {
    let (gpio, _line) = gpio_with_line();
    let changes = Rc::new(RefCell::new(Vec::new()));
    let observed = changes.clone();
    gpio.set_on_output_enabled_changed(move |_pin, enabled| {
        observed.borrow_mut().push(enabled);
    });
    let reset = (20 * 4) as u32;
    for value in [0x202u32, 0x202, 0x203, 0x200, 0x200, 0x202] {
        gpio.write_register(value, reset);
    }
    assert_eq!(*changes.borrow(), vec![true, false, true]);
    gpio.write_register(0x20A, (Pin::TOUCH_INTERRUPT * 4) as u32);
    assert_eq!(*changes.borrow(), vec![true, false, true]);
}

#[test]
fn undriven_pins_are_storage_and_never_interrupt() {
    let (gpio, line) = gpio_with_line();
    gpio.write_register(0x206, (11 * 4) as u32);
    gpio.write_register(1 << 11, S5L8930XGPIO::ENABLE_BASE);
    assert!(!line.get());
    gpio.write_register(0x3, (140 * 4) as u32);
    assert_eq!(gpio.read_register((140 * 4) as u32), 0x3);
}

#[test]
fn s5l8922_button_uses_per_pin_mask_and_status_at_800() {
    let line = Rc::new(Cell::new(false));
    let observed = line.clone();
    let gpio = S5L8930XGPIO::new_with_pins(&[182], true, move |asserted| {
        observed.set(asserted)
    });
    let pin: u32 = 182 * 4;
    let mask: u32 = 1 << 22;
    gpio.write_register(0x21C, pin);
    gpio.set_input_level(false, 182);
    assert_eq!(gpio.read_register(0x814), 0);
    assert!(!line.get());
    gpio.write_register(0x20C, pin);
    gpio.set_input_level(true, 182);
    assert!(line.get());
    assert_eq!(gpio.read_register(0x814), mask);
    gpio.write_register(0, 0x814);
    assert!(line.get());
    gpio.write_register(mask, 0x814);
    assert!(!line.get());
    gpio.set_input_level(false, 182);
    assert!(line.get());
    gpio.write_register(0x21C, pin);
    assert!(!line.get());
}

#[test]
fn seventh_bank_reasserts_active_level_until_acknowledged_after_release() {
    let line = Rc::new(Cell::new(false));
    let observed = line.clone();
    let gpio = S5L8930XGPIO::new_with_pins(&[223], true, move |asserted| {
        observed.set(asserted)
    });
    let mask: u32 = 1 << 31;
    gpio.write_register(0x206, (223 * 4) as u32);
    gpio.set_input_level(false, 223);
    assert_eq!(gpio.read_register(0x818), mask);
    assert!(line.get());
    gpio.write_register(mask, 0x818);
    assert!(line.get());
    gpio.set_input_level(true, 223);
    gpio.write_register(mask, 0x818);
    assert!(!line.get());
    assert_eq!(gpio.read_register(0x814), 0);
}
