mod common;

use std::cell::RefCell;
use std::rc::Rc;

use brighton_platform::{BrightonDevice, MultitouchN1, Phase};

fn exchange(controller: &mut MultitouchN1, bytes: &[u8]) -> Vec<u8> {
    controller.chip_select_changed(true);
    let reply = bytes
        .iter()
        .map(|byte| controller.exchange(*byte))
        .collect();
    controller.chip_select_changed(false);
    reply
}

fn exchange_shared(controller: &Rc<RefCell<MultitouchN1>>, bytes: &[u8]) -> Vec<u8> {
    exchange(&mut controller.borrow_mut(), bytes)
}

#[test]
fn ipad_coordinates_match_ios5_active_grid() {
    let points = [
        (0.0, 0.0, -83i16, 7284i16),
        (1.0, 1.0, 4664, -84),
        (0.5, 0.5, 2290, 3600),
        (290.0 / 768.0, 960.0 / 1024.0, 1709, 376),
        (-1.0, 2.0, -83, -84),
    ];
    for (x, y, expected_x, expected_y) in points {
        let mut controller = MultitouchN1::new(BrightonDevice::IPad1);
        let _ = exchange(&mut controller, &[0x1D, 0x53]);
        controller.touch(Phase::Began, x, y, 100);
        let _ = exchange(&mut controller, &MultitouchN1::packet(&[0xEB, 2, 0]));
        let mut request = vec![0xEB, 2, 1];
        request.resize(59, 0);
        let frame = exchange(&mut controller, &request);
        let signed = |offset: usize| {
            i16::from_le_bytes([frame[offset], frame[offset + 1]])
        };
        assert_eq!(signed(33), expected_x);
        assert_eq!(signed(35), expected_y);
        let d9 = controller.reports().get(&0xD9).unwrap();
        assert_eq!(&d9[d9.len() - 8..], &[0xAD, 0xFF, 0xAC, 0xFF, 0x38, 0x12, 0x74, 0x1C]);
    }
    let ipod = MultitouchN1::default();
    let d9 = ipod.reports().get(&0xD9).unwrap();
    assert_eq!(&d9[d9.len() - 8..], &[0, 0, 0, 0, 0x88, 0x13, 0x4C, 0x1D]);
}

#[test]
fn output_enable_pulse_resets_touch_firmware() {
    let (_cpu, _ram, _shared, platform) =
        common::platform_for(BrightonDevice::IPodTouch4, 4096, None);
    let gpio = platform.gpio.clone();
    let controller = platform.touch.clone();
    let _ = exchange_shared(&controller, &[0x1D, 0x53]);
    gpio.write_register(0x202, (MultitouchN1::RESET_PIN * 4) as u32);
    gpio.write_register(0x200, (MultitouchN1::RESET_PIN * 4) as u32);
    let reply = exchange_shared(&controller, &[0x1A, 0xA1, 0x18, 0xE1]);
    assert_eq!(&reply[..4], &[0x4B, 0xC1, 0x4B, 0xC1]);
}

#[test]
fn report_query_reannounces_queued_frame() {
    let mut controller = MultitouchN1::default();
    let edges = Rc::new(RefCell::new(Vec::new()));
    let observed = edges.clone();
    controller.set_attention = Some(Box::new(move |asserted| {
        observed.borrow_mut().push(asserted);
    }));
    let _ = exchange(&mut controller, &[0x1D, 0x53]);
    controller.touch(Phase::Began, 0.5, 0.5, 100);
    let report = MultitouchN1::packet(&[0xE3, 0xD3]);
    let _ = exchange(&mut controller, &report);
    let reply = exchange(&mut controller, &report);
    assert_eq!(&reply[..5], &[0xE3, 0xD3, 0, 5, 0]);
    let length = exchange(&mut controller, &MultitouchN1::packet(&[0xEB, 2, 0]));
    assert_eq!(&length[..3], &[0xEA, 54, 0]);
    let mut request = vec![0xEB, 2, 1];
    request.resize(59, 0);
    let frame = exchange(&mut controller, &request);
    assert_eq!(frame[5], 0x44);
    assert_eq!(frame[30], 3);
    assert_eq!(*edges.borrow(), vec![true, false, true, false]);
}

#[test]
fn reset_discards_partial_transaction_and_old_reply_offset() {
    let mut controller = MultitouchN1::default();
    let _ = exchange(&mut controller, &[0x1D, 0x53]);
    controller.chip_select_changed(true);
    let _ = controller.exchange(0x1D);
    let _ = controller.exchange(0x53);
    let _ = controller.exchange(0);
    controller.reset();
    controller.chip_select_changed(false);
    assert_eq!(
        exchange(&mut controller, &[0x1A, 0xA1, 0x18, 0xE1]),
        vec![0x4B, 0xC1, 0x4B, 0xC1]
    );
}
