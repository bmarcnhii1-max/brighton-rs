mod common;

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use brighton_platform::S5L8930XUART;
use common::BufferLink;

fn uart_with_line() -> (S5L8930XUART, Rc<Cell<bool>>) {
    let line = Rc::new(Cell::new(false));
    let observed = line.clone();
    let uart = S5L8930XUART::new(move |asserted| observed.set(asserted));
    (uart, line)
}

fn open(uart: &mut S5L8930XUART, transmit_interrupt: bool) {
    uart.write_register(
        0x405 | 0x1880 | if transmit_interrupt { 0x2000 } else { 0 },
        S5L8930XUART::CONTROL,
    );
    uart.write_register(0x11, S5L8930XUART::MODEM_CONTROL);
}

#[test]
fn receiver_waits_for_mode_and_request_to_send() {
    let (mut uart, line) = uart_with_line();
    let link = Rc::new(RefCell::new(BufferLink::new()));
    link.borrow_mut().waiting = (0..20).collect();
    uart.set_link(link.clone());
    uart.write_register(0x405 | 0x1880, S5L8930XUART::CONTROL);
    assert_eq!(link.borrow().waiting.len(), 20);
    assert!(!line.get());
    uart.write_register(0x1, S5L8930XUART::MODEM_CONTROL);
    assert_eq!(link.borrow().waiting.len(), 4);
    assert!(line.get());
    assert_eq!(
        uart.read_register(S5L8930XUART::FIFO_STATUS) & 0x10F,
        0x100
    );
    assert_eq!(uart.read_register(S5L8930XUART::STATUS) & 0x11, 0x11);
}

#[test]
fn receive_timeout_interrupt_delivers_every_byte() {
    let (mut uart, line) = uart_with_line();
    let link = Rc::new(RefCell::new(BufferLink::new()));
    link.borrow_mut().waiting = (0..20).collect();
    uart.set_link(link);
    open(&mut uart, false);
    let mut received = Vec::new();
    let mut interrupts = 0;
    while line.get() {
        interrupts += 1;
        let pending = uart.read_register(S5L8930XUART::STATUS) & 0x178;
        assert_eq!(pending & 0x18, 0x10);
        uart.write_register(pending, S5L8930XUART::STATUS);
        let status = uart.read_register(S5L8930XUART::FIFO_STATUS);
        let count = (status & 0xF) | ((status >> 4) & 0x10);
        for _ in 0..count {
            received.push(uart.read_register(S5L8930XUART::RECEIVE_BUFFER) as u8);
        }
    }
    assert_eq!(received, (0..20).collect::<Vec<u8>>());
    assert_eq!(interrupts, 2);
    assert_eq!(uart.read_register(S5L8930XUART::STATUS) & 0x1, 0);
}

#[test]
fn dropped_request_to_send_holds_bytes_in_the_link() {
    let (mut uart, _line) = uart_with_line();
    let link = Rc::new(RefCell::new(BufferLink::new()));
    uart.set_link(link.clone());
    open(&mut uart, false);
    uart.write_register(0, S5L8930XUART::MODEM_CONTROL);
    link.borrow_mut().waiting = vec![1, 2, 3];
    uart.service();
    assert_eq!(link.borrow().waiting, vec![1, 2, 3]);
    uart.write_register(0x10, S5L8930XUART::MODEM_CONTROL);
    assert!(link.borrow().waiting.is_empty());
}

#[test]
fn transmit_pulses_when_the_fifo_drains() {
    let (mut uart, line) = uart_with_line();
    let link = Rc::new(RefCell::new(BufferLink::new()));
    uart.set_link(link.clone());
    open(&mut uart, false);
    uart.write_register(0x20, S5L8930XUART::STATUS);
    assert!(!line.get());
    for byte in [0xC0u32, 0x45, 0xC0] {
        uart.write_register(byte, S5L8930XUART::TRANSMIT_HOLDING);
    }
    assert_eq!(link.borrow().transmitted, vec![0xC0, 0x45, 0xC0]);
    assert!(!line.get());
    uart.write_register(
        0x405 | 0x1880 | 0x2000,
        S5L8930XUART::CONTROL,
    );
    assert!(line.get());
    uart.write_register(0x20, S5L8930XUART::STATUS);
    assert!(!line.get());
}

#[test]
fn full_link_backs_up_the_transmit_fifo() {
    let (mut uart, line) = uart_with_line();
    let link = Rc::new(RefCell::new(BufferLink::new()));
    link.borrow_mut().accepting = 0;
    uart.set_link(link.clone());
    open(&mut uart, true);
    uart.write_register(0x20, S5L8930XUART::STATUS);
    for byte in 0..20u32 {
        uart.write_register(byte, S5L8930XUART::TRANSMIT_HOLDING);
    }
    assert_eq!(
        uart.read_register(S5L8930XUART::FIFO_STATUS) & 0x2F0,
        0x200
    );
    assert_eq!(uart.read_register(S5L8930XUART::STATUS) & 0x6, 0);
    assert!(!line.get());
    link.borrow_mut().accepting = 10;
    uart.service();
    assert_eq!(
        uart.read_register(S5L8930XUART::FIFO_STATUS) & 0xF0,
        6 << 4
    );
    assert!(!line.get());
    link.borrow_mut().accepting = usize::MAX;
    uart.service();
    assert_eq!(link.borrow().transmitted, (0..16u8).collect::<Vec<u8>>());
    assert!(line.get());
}

#[test]
fn fifo_resets_and_unconnected_line() {
    let (mut uart, _line) = uart_with_line();
    uart.write_register(0x55, S5L8930XUART::TRANSMIT_HOLDING);
    assert_eq!(uart.read_register(S5L8930XUART::STATUS) & 0x6, 0x6);
    let link = Rc::new(RefCell::new(BufferLink::new()));
    link.borrow_mut().waiting = vec![9, 9];
    uart.set_link(link);
    open(&mut uart, false);
    assert_eq!(uart.read_register(S5L8930XUART::STATUS) & 0x1, 1);
    uart.write_register(0x1 | 0x2, S5L8930XUART::FIFO_CONTROL);
    assert_eq!(uart.read_register(S5L8930XUART::STATUS) & 0x1, 0);
    assert_eq!(uart.read_register(S5L8930XUART::FIFO_CONTROL), 0x1);
}
