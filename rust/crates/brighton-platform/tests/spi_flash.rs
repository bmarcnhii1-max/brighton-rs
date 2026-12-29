use std::cell::{Cell, RefCell};
use std::rc::Rc;

use brighton_platform::{SPISlave, S5L8930XSPI, SST25VF080BFlash};

fn send(flash: &mut SST25VF080BFlash, bytes: &[u8]) -> Vec<u8> {
    flash.chip_select_changed(true);
    let reply = bytes.iter().map(|byte| flash.exchange(*byte)).collect();
    flash.chip_select_changed(false);
    reply
}

#[test]
fn flash_jedec_id_and_power_up_status() {
    let mut flash = SST25VF080BFlash::default();
    assert_eq!(flash.storage().len(), SST25VF080BFlash::SIZE);
    assert!(flash.storage().iter().all(|byte| *byte == 0xFF));
    assert_eq!(send(&mut flash, &[0x9F, 0, 0, 0]), vec![0xFF, 0xBF, 0x25, 0x8E]);
    assert_eq!(send(&mut flash, &[0x05, 0])[1], 0x3C);
    assert_eq!(send(&mut flash, &[0x90, 0, 0, 0, 0, 0])[4], 0xBF);
    assert_eq!(send(&mut flash, &[0x90, 0, 0, 1, 0, 0])[4], 0x8E);
    assert_eq!(send(&mut flash, &[0xAB, 0, 0, 0, 0])[4], 0x8E);
}

#[test]
fn flash_unlock_program_read_erase_and_mark_clean() {
    let mut flash = SST25VF080BFlash::default();
    send(&mut flash, &[0x50]);
    send(&mut flash, &[0x01, 0x00]);
    assert_eq!(send(&mut flash, &[0x05, 0])[1], 0x00);
    send(&mut flash, &[0x06]);
    assert_eq!(send(&mut flash, &[0x05, 0])[1], 0x02);
    send(&mut flash, &[0x02, 0x0F, 0xA0, 0x00, 0x42]);
    assert!(flash.dirty());
    assert_eq!(flash.storage()[0xFA000], 0x42);
    assert_eq!(send(&mut flash, &[0x05, 0])[1], 0x00);
    let read = send(&mut flash, &[0x03, 0x0F, 0xA0, 0x00, 0]);
    assert_eq!(read[4], 0x42);
    flash.mark_clean();
    assert!(!flash.dirty());

    send(&mut flash, &[0x06]);
    send(&mut flash, &[0x20, 0x0F, 0xA0, 0x00]);
    assert_eq!(flash.storage()[0xFA000], 0xFF);
    assert!(flash.dirty());

    // The page program wraps within its 256-byte page.
    send(&mut flash, &[0x06]);
    send(&mut flash, &[0x02, 0x00, 0x10, 0xFE, 0x11, 0x22, 0x33]);
    assert_eq!(flash.storage()[0x10FE], 0x11);
    assert_eq!(flash.storage()[0x10FF], 0x22);
    assert_eq!(flash.storage()[0x1000], 0x33);
}

#[test]
fn flash_protection_blocks_programming() {
    let mut flash = SST25VF080BFlash::default();
    // Initial status has all block protect bits set, protecting the whole chip.
    send(&mut flash, &[0x06]);
    send(&mut flash, &[0x02, 0x00, 0x00, 0x00, 0x12]);
    assert_eq!(flash.storage()[0], 0xFF);
    assert!(!flash.dirty());
}

#[test]
fn flash_auto_increment_word_program_and_erase_lengths() {
    let mut flash = SST25VF080BFlash::default();
    send(&mut flash, &[0x50]);
    send(&mut flash, &[0x01, 0x00]);
    send(&mut flash, &[0x06]);
    send(&mut flash, &[0xAD, 0x00, 0x20, 0x00, 0xAA, 0xBB]);
    send(&mut flash, &[0xAD, 0xCC, 0xDD]);
    assert_eq!(&flash.storage()[0x2000..0x2004], &[0xAA, 0xBB, 0xCC, 0xDD]);
    assert!(send(&mut flash, &[0x05, 0])[1] & 0x40 != 0);
    send(&mut flash, &[0x04]);
    assert_eq!(send(&mut flash, &[0x05, 0])[1] & 0x42, 0);

    send(&mut flash, &[0x06]);
    send(&mut flash, &[0x52, 0x00, 0x20, 0x00]);
    assert!(flash.storage()[0x2000..0x8000].iter().all(|b| *b == 0xFF));
    assert_eq!(flash.storage()[0x8000], 0xFF);

    send(&mut flash, &[0x06]);
    send(&mut flash, &[0xD8, 0x01, 0x00, 0x00]);
    assert!(flash.storage()[0..0x10000].iter().all(|b| *b == 0xFF));
    send(&mut flash, &[0x06]);
    send(&mut flash, &[0xC7]);
    assert!(flash.storage().iter().all(|b| *b == 0xFF));
}

struct Loopback;

impl SPISlave for Loopback {
    fn chip_select_changed(&mut self, _selected: bool) {}
    fn exchange(&mut self, byte: u8) -> u8 {
        byte ^ 0xFF
    }
}

#[test]
fn spi_clocks_bytes_and_reports_fifo_and_interrupt_state() {
    let line = Rc::new(Cell::new(false));
    let observed = line.clone();
    let spi = S5L8930XSPI::new(move |asserted| observed.set(asserted));
    spi.set_slave(Rc::new(RefCell::new(Loopback)));

    spi.write_register(1, S5L8930XSPI::CONTROL);
    spi.write_register(
        S5L8930XSPI::CONFIG_INTERRUPT
            | S5L8930XSPI::CONFIG_RECEIVE
            | S5L8930XSPI::CONFIG_TRANSMIT
            | S5L8930XSPI::CONFIG_COUNTED,
        S5L8930XSPI::CONFIG,
    );
    spi.write_register(3, S5L8930XSPI::TRANSMIT_COUNT);
    for byte in [0xAAu32, 0x55, 0x00] {
        spi.write_register(byte, S5L8930XSPI::TRANSMIT_DATA);
    }
    assert!(line.get());
    let status = spi.read_register(S5L8930XSPI::STATUS);
    assert_eq!((status >> 11) & 0x1F, 3);
    assert_eq!((status >> 6) & 0x1F, 0);
    assert_eq!(spi.read_register(S5L8930XSPI::RECEIVE_DATA), 0x55);
    assert_eq!(spi.read_register(S5L8930XSPI::RECEIVE_DATA), 0xAA);
    assert_eq!(spi.read_register(S5L8930XSPI::RECEIVE_DATA), 0xFF);
    assert_eq!(spi.read_register(S5L8930XSPI::RECEIVE_DATA), 0);
    assert!(!line.get());

    // Unconnected line returns 0xFF.
    spi.clear_slave();
    spi.write_register(1, S5L8930XSPI::TRANSMIT_COUNT);
    spi.write_register(0x12, S5L8930XSPI::TRANSMIT_DATA);
    assert_eq!(spi.read_register(S5L8930XSPI::RECEIVE_DATA), 0xFF);

    // FIFO reset bits clear themselves.
    spi.write_register((1 << 2) | (1 << 3) | 1, S5L8930XSPI::CONTROL);
    assert_eq!(spi.read_register(S5L8930XSPI::CONTROL), 1);
}

#[test]
fn spi_status_write_is_ignored_and_count_gates_clocking() {
    let spi = S5L8930XSPI::new(|_| {});
    spi.write_register(0xFFFF_FFFF, S5L8930XSPI::STATUS);
    assert_eq!(spi.read_register(S5L8930XSPI::STATUS) & 0xFFC0, 0);
    spi.write_register(1, S5L8930XSPI::CONTROL);
    spi.write_register(
        S5L8930XSPI::CONFIG_DMA | S5L8930XSPI::CONFIG_RECEIVE | S5L8930XSPI::CONFIG_COUNTED,
        S5L8930XSPI::CONFIG,
    );
    spi.write_register(2, S5L8930XSPI::TRANSMIT_COUNT);
    spi.write_register(0x41, S5L8930XSPI::TRANSMIT_DATA);
    // Counted transfer with count 2: one byte clocked out and returned
    // 0xFF from the unconnected bus.
    let status = spi.read_register(S5L8930XSPI::STATUS);
    assert_eq!((status >> 6) & 0x1F, 0);
    assert_eq!((status >> 11) & 0x1F, 1);
    spi.write_register(0x42, S5L8930XSPI::TRANSMIT_DATA);
    spi.write_register(0x43, S5L8930XSPI::TRANSMIT_DATA);
    // Count is exhausted, so the third byte stays in the transmit FIFO.
    let status = spi.read_register(S5L8930XSPI::STATUS);
    assert_eq!((status >> 6) & 0x1F, 1);
    assert_eq!((status >> 11) & 0x1F, 2);
}
