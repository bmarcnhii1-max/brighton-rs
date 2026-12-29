use brighton_platform::S5L8930XDSIM;

#[test]
fn link_comes_up_stable_and_stopped() {
    let mut dsim = S5L8930XDSIM::new();
    dsim.write_register(0x0010_0080, S5L8930XDSIM::ESCAPE_MODE);
    dsim.write_register(0x80, S5L8930XDSIM::ESCAPE_MODE);
    let status = dsim.read_register(S5L8930XDSIM::STATUS);
    assert_eq!(status & S5L8930XDSIM::PLL_STABLE, S5L8930XDSIM::PLL_STABLE);
    assert_eq!(status & S5L8930XDSIM::RESET_DONE, S5L8930XDSIM::RESET_DONE);
    assert_eq!(status & 0x10F, 0x10F);
    assert_eq!(status & 0x2F0, 0);
}

#[test]
fn ulps_follows_escape_mode_requests() {
    let mut dsim = S5L8930XDSIM::new();
    dsim.write_register(0x8A, S5L8930XDSIM::ESCAPE_MODE);
    assert_eq!(dsim.read_register(S5L8930XDSIM::STATUS) & 0x3FF, 0x2F0);
    dsim.write_register(0x8F, S5L8930XDSIM::ESCAPE_MODE);
    assert_eq!(dsim.read_register(S5L8930XDSIM::STATUS) & 0x2F0, 0);
    dsim.write_register(0x80, S5L8930XDSIM::ESCAPE_MODE);
    assert_eq!(dsim.read_register(S5L8930XDSIM::STATUS) & 0x10F, 0x10F);
}

#[test]
fn high_speed_clock_ready_follows_clock_control() {
    let mut dsim = S5L8930XDSIM::new();
    dsim.write_register(0x9100_0000, S5L8930XDSIM::CLOCK_CONTROL);
    assert_ne!(
        dsim.read_register(S5L8930XDSIM::STATUS) & S5L8930XDSIM::HIGH_SPEED_CLOCK_READY,
        0
    );
    dsim.write_register(0x1100_0000, S5L8930XDSIM::CLOCK_CONTROL);
    assert_eq!(
        dsim.read_register(S5L8930XDSIM::STATUS) & S5L8930XDSIM::HIGH_SPEED_CLOCK_READY,
        0
    );
}

#[test]
fn read_request_is_answered_through_the_read_fifo() {
    let mut dsim = S5L8930XDSIM::new();
    dsim.panel = Box::new(|data_type, data0, _data1| {
        assert_eq!(data_type, 0x06);
        assert_eq!(data0, 0x0A);
        vec![0x0000_9C21]
    });
    dsim.write_register(0xFFFF_FFFF, S5L8930XDSIM::INTERRUPT_SOURCE);
    assert_eq!(dsim.read_register(S5L8930XDSIM::INTERRUPT_SOURCE), 0);
    dsim.write_register(0x0A06, S5L8930XDSIM::PACKET_HEADER);
    assert_eq!(
        dsim.read_register(S5L8930XDSIM::INTERRUPT_SOURCE) & S5L8930XDSIM::READ_DATA_DONE,
        S5L8930XDSIM::READ_DATA_DONE
    );
    assert_eq!(
        dsim.read_register(S5L8930XDSIM::FIFO_CONTROL) & S5L8930XDSIM::READ_FIFO_EMPTY,
        0
    );
    assert_eq!(
        dsim.read_register(S5L8930XDSIM::READ_FIFO),
        0x0000_9C21
    );
    assert_ne!(
        dsim.read_register(S5L8930XDSIM::FIFO_CONTROL) & S5L8930XDSIM::READ_FIFO_EMPTY,
        0
    );
}

#[test]
fn write_packet_raises_nothing() {
    let mut dsim = S5L8930XDSIM::new();
    dsim.write_register(0x2905, S5L8930XDSIM::PACKET_HEADER);
    assert_eq!(dsim.read_register(S5L8930XDSIM::INTERRUPT_SOURCE), 0);
    assert_ne!(
        dsim.read_register(S5L8930XDSIM::FIFO_CONTROL) & S5L8930XDSIM::READ_FIFO_EMPTY,
        0
    );
    assert_eq!(S5L8930XDSIM::silent_panel(0x06, 0, 0), vec![0x21]);
    assert_eq!(S5L8930XDSIM::silent_panel(0x04, 0, 0), vec![0x11]);
    assert!(S5L8930XDSIM::is_read_request(0x24));
    assert!(!S5L8930XDSIM::is_read_request(0x05));
}
