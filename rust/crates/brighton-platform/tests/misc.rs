use brighton_platform::{S5L8930XIOP, S5L8930XPowerManager, S5L8930XSWI};

#[test]
fn iop_stop_then_run_handshake() {
    let mut iop = S5L8930XIOP::new();
    let control = S5L8930XIOP::CONTROL_REGISTER;
    iop.write_register(1 << 4, control);
    assert_eq!(iop.read_register(control) & (1 << 1), 1 << 1);
    iop.write_register(1 << 0, control);
    assert_eq!(iop.read_register(control) & (1 << 1), 0);
    assert_eq!(iop.read_register(control) & 1, 1);
}

#[test]
fn iop_other_registers_are_plain_storage() {
    let mut iop = S5L8930XIOP::new();
    iop.write_register(0x4012_3000, 0x110);
    assert_eq!(iop.read_register(0x110), 0x4012_3000);
}

#[test]
fn swi_transaction_start_bit_never_reads_back_busy() {
    let mut swi = S5L8930XSWI::new();
    swi.write_register(0x0000_00A5, 0x18);
    swi.write_register(1, S5L8930XSWI::CONTROL_REGISTER);
    assert_eq!(swi.read_register(S5L8930XSWI::CONTROL_REGISTER) & 1, 0);
    assert_eq!(swi.read_register(0x18), 0xA5);
}

#[test]
fn swi_other_control_bits_are_kept() {
    let mut swi = S5L8930XSWI::new();
    swi.write_register(0x0000_0301, S5L8930XSWI::CONTROL_REGISTER);
    assert_eq!(swi.read_register(S5L8930XSWI::CONTROL_REGISTER), 0x300);
}

#[test]
fn pmgr_power_state_reports_requested_state_as_actual() {
    let mut pmgr = S5L8930XPowerManager::new();
    let offset = 0x1010 + 5 * 4;
    pmgr.write_register(0x0000_010F, offset);
    let value = pmgr.read_register(offset);
    assert_eq!(value & 0xF, 0xF);
    assert_eq!((value >> 4) & 0xF, 0xF);
    assert_eq!((value ^ (value >> 4)) & 0xF, 0);
    pmgr.write_register(0x0000_0004, offset);
    assert_eq!(pmgr.read_register(offset) & 0xFF, 0x44);
}

#[test]
fn pmgr_other_registers_are_plain_storage() {
    let mut pmgr = S5L8930XPowerManager::new();
    pmgr.write_register(0xDEAD_BEEF, 0x40);
    assert_eq!(pmgr.read_register(0x40), 0xDEAD_BEEF);
}
