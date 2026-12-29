use std::cell::Cell;
use std::rc::Rc;

use brighton_platform::{
    S5L8922XCLCD, S5L8922XScaler, S5L8930XCLCD, S5L8930XDisplayPipe,
};

#[test]
fn pipe_vblank_interrupt_is_gated_by_enable_and_cleared_by_write_back() {
    let line = Rc::new(Cell::new(false));
    let observed = line.clone();
    let mut pipe = S5L8930XDisplayPipe::new(move |asserted| observed.set(asserted));

    pipe.frame_ended();
    assert!(!line.get());
    pipe.write_register(1, S5L8930XDisplayPipe::INTERRUPT_ENABLE);
    assert!(line.get());
    assert_eq!(pipe.read_register(S5L8930XDisplayPipe::INTERRUPT_STATUS), S5L8930XDisplayPipe::VBLANK);
    pipe.write_register(S5L8930XDisplayPipe::VBLANK, S5L8930XDisplayPipe::INTERRUPT_STATUS);
    assert!(!line.get());
    pipe.frame_ended();
    assert!(line.get());
}

#[test]
fn command_fifo_applies_at_frame_end_with_its_id() {
    let mut pipe = S5L8930XDisplayPipe::new(|_| {});
    let words: [u32; 5] = [0x0002_4044, 0x1234_0000, 0x0000_0A00, 0x0001_2040, 0x00FF_0002];
    pipe.write_register(
        0xA000_0000 | ((words.len() as u32) << 16) | 9,
        S5L8930XDisplayPipe::COMMAND_FIFO,
    );
    for word in words {
        pipe.write_register(word, S5L8930XDisplayPipe::COMMAND_FIFO);
    }
    assert_eq!(pipe.read_register(0x4044), 0);
    pipe.frame_ended();
    assert_eq!(pipe.read_register(0x4044), 0x1234_0000);
    assert_eq!(pipe.read_register(0x4048), 0x0000_0A00);
    assert_eq!(pipe.read_register(0x2040), 0x00FF_0002);
    assert_eq!(pipe.read_register(S5L8930XDisplayPipe::COMPLETED_COMMAND_ID), 9);
    assert_eq!(
        pipe.read_register(S5L8930XDisplayPipe::INTERRUPT_STATUS),
        S5L8930XDisplayPipe::VBLANK | S5L8930XDisplayPipe::COMMAND_DONE
    );
    assert_eq!(pipe.swap_count(), 1);
}

#[test]
fn clcd_vsync_status_and_plain_registers() {
    let line = Rc::new(Cell::new(false));
    let observed = line.clone();
    let mut clcd = S5L8930XCLCD::new(move |asserted| observed.set(asserted));
    clcd.write_register(0x03C0_0280, 0x60);
    assert_eq!(clcd.read_register(0x60), 0x03C0_0280);
    clcd.frame_ended();
    assert!(line.get());
    assert_eq!(
        clcd.read_register(S5L8930XCLCD::INTERRUPT_STATUS) & S5L8930XCLCD::VSYNC,
        S5L8930XCLCD::VSYNC
    );
    clcd.write_register(S5L8930XCLCD::VSYNC, S5L8930XCLCD::INTERRUPT_STATUS);
    assert!(!line.get());
    clcd.write_register(S5L8930XCLCD::SOFT_RESET | 1, S5L8930XCLCD::RESET);
    assert_eq!(clcd.read_register(S5L8930XCLCD::RESET), 1);
    clcd.write_register(1, S5L8930XCLCD::CONTROL);
    assert_eq!(clcd.read_register(S5L8930XCLCD::CONTROL) & 3, 1);
    clcd.write_register(0, S5L8930XCLCD::CONTROL);
    assert_eq!(clcd.read_register(S5L8930XCLCD::CONTROL) & 3, 2);
}

#[test]
fn m2_clcd_masked_vblank_stays_pending_until_acknowledged() {
    let line = Rc::new(Cell::new(false));
    let observed = line.clone();
    let mut display = S5L8922XCLCD::new(move |asserted| observed.set(asserted));
    display.write_register(1, 0);
    display.frame_ended();
    assert_eq!(display.read_register(0xC), 1);
    assert!(!line.get());
    display.write_register(1, 8);
    assert!(line.get());
    display.write_register(0, 0xC);
    assert!(line.get());
    display.write_register(1, 0xC);
    assert!(!line.get());
    assert_eq!(display.read_register(0xC), 0);
    display.frame_ended();
    assert!(line.get());
}

#[test]
fn m2_clcd_stop_and_reset_bits_let_the_driver_finish_polling() {
    let mut display = S5L8922XCLCD::new(|_| {});
    for offset in [0u32, 0x1B10] {
        display.write_register(1, offset);
        assert_eq!(display.read_register(offset) & 3, 1);
        display.write_register(0, offset);
        assert_eq!(display.read_register(offset) & 3, 2);
    }
    display.write_register(0x100, 0);
    assert_eq!(display.read_register(0) & 0x100, 0);
    display.frame_ended();
    assert_eq!(display.read_register(0xC), 0);
}

#[test]
fn m2_scaler_software_reset_completes_and_clears_previous_state() {
    let mut scaler = S5L8922XScaler::new();
    for _ in 0..2 {
        scaler.write_register(0x200, 4);
        scaler.write_register(1, 0xC);
        scaler.write_register(0x254, 0x220);
        let value = scaler.read_register(4) | 2;
        scaler.write_register(value, 4);
        assert_eq!(scaler.read_register(4), 0);
        assert_eq!(scaler.read_register(0xC), 0);
        assert_eq!(scaler.read_register(0x220), 0);
    }
}
