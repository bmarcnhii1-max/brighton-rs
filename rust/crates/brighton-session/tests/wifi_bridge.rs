use brighton_session::host_network::BrightonHostNetwork;
use brighton_session::{BrightonWiFiBridge, BRIDGE_SIZE};

fn message(operation: u32, id: u32) -> Vec<u8> {
    let mut bytes = vec![0u8; BrightonWiFiBridge::SIZE];
    BrightonWiFiBridge::put(1, &mut bytes, 0);
    BrightonWiFiBridge::put(operation, &mut bytes, 4);
    BrightonWiFiBridge::put(id, &mut bytes, 8);
    bytes
}

#[test]
fn host_link_needs_no_android_wifi_and_keeps_requests_owned() {
    let bridge = BrightonWiFiBridge::new(true);
    let state = bridge.exchange(&message(1, 0), 1).unwrap();
    assert_eq!(BrightonWiFiBridge::word(&state, 16), 3);
    assert_eq!(BrightonWiFiBridge::word(&state, 20), 1);
    assert_eq!(String::from_utf8_lossy(&state[112..120]), "Brighton");
    assert!(!bridge.reply(&message(1, 0)));
    let scan = bridge.exchange(&message(2, 0), 1).unwrap();
    let id = BrightonWiFiBridge::word(&scan, 8);
    assert_eq!(BrightonWiFiBridge::word(&scan, 12), 1);
    assert!(bridge.next().is_none());
    assert!(bridge.exchange(&message(4, id), 2).is_none());
    let completed = bridge.exchange(&message(4, id), 1).unwrap();
    assert_eq!(BrightonWiFiBridge::word(&completed, 12), 0);
    assert_eq!(BrightonWiFiBridge::word(&completed, 20), 1);
    assert!(bridge.exchange(&message(4, id), 1).is_none());
    let off = bridge.exchange(&message(6, 0), 1).unwrap();
    let _ = bridge.exchange(&message(4, BrightonWiFiBridge::word(&off, 8)), 1);
    assert_eq!(
        BrightonWiFiBridge::word(&bridge.exchange(&message(1, 0), 1).unwrap(), 16),
        0
    );
    let second = BrightonWiFiBridge::new(true);
    assert_eq!(
        BrightonWiFiBridge::word(&second.exchange(&message(1, 0), 1).unwrap(), 16),
        3
    );
}

#[test]
fn host_association_rejects_foreign_networks_and_credentials() {
    let bridge = BrightonWiFiBridge::new(true);
    let complete = |request: Vec<u8>| -> Vec<u8> {
        let pending = bridge.exchange(&request, 1).unwrap();
        let id = BrightonWiFiBridge::word(&pending, 8);
        bridge.exchange(&message(4, id), 1).unwrap()
    };
    let mut associate = message(3, 0);
    BrightonWiFiBridge::put(1, &mut associate, 20);
    BrightonWiFiBridge::put(8, &mut associate, 108);
    associate[112..120].copy_from_slice(b"Brighton");
    assert_eq!(
        BrightonWiFiBridge::word(&complete(associate.clone()), 12),
        0
    );
    let mut foreign = associate.clone();
    foreign[112] = 0x41;
    assert_eq!(
        BrightonWiFiBridge::word(&complete(foreign), 12) as i32,
        -22
    );
    BrightonWiFiBridge::put(8, &mut associate, 24);
    associate[32..40].copy_from_slice(b"password");
    let refused = complete(associate);
    assert_eq!(BrightonWiFiBridge::word(&refused, 12) as i32, -22);
    assert_eq!(BrightonWiFiBridge::word(&refused, 24), 0);
    assert!(refused[32..96].iter().all(|byte| *byte == 0));
    let _ = complete(message(6, 0));
    assert_eq!(
        BrightonWiFiBridge::word(&complete(message(2, 0)), 20),
        0
    );
    let mut on = message(6, 0);
    BrightonWiFiBridge::put(1, &mut on, 16);
    assert_eq!(BrightonWiFiBridge::word(&complete(on), 16), 3);
}

#[test]
fn pending_ownership_and_one_completion() {
    let bridge = BrightonWiFiBridge::new(false);
    let pending = bridge.exchange(&message(2, 0), 7).unwrap();
    let id = BrightonWiFiBridge::word(&pending, 8);
    assert_ne!(id, 0);
    assert_eq!(BrightonWiFiBridge::word(&pending, 12), 1);
    assert!(bridge.exchange(&message(4, id), 8).is_none());
    let mut reply = bridge.next().unwrap();
    BrightonWiFiBridge::put(0, &mut reply, 12);
    assert!(bridge.reply(&reply));
    assert!(!bridge.reply(&reply));
    assert_eq!(bridge.exchange(&message(4, id), 7), Some(reply));
    assert!(bridge.exchange(&message(4, id), 7).is_none());
    assert!(bridge.next().is_none());
}

#[test]
fn credentials_only_reach_the_association_request() {
    let bridge = BrightonWiFiBridge::new(false);
    let mut request = message(3, 0);
    BrightonWiFiBridge::put(1, &mut request, 20);
    BrightonWiFiBridge::put(32, &mut request, 108);
    BrightonWiFiBridge::put(64, &mut request, 24);
    request[32..96].fill(0x41);
    let pending = bridge.exchange(&request, 1).unwrap();
    assert!(pending[32..96].iter().all(|byte| *byte == 0));
    let outgoing = bridge.next().unwrap();
    assert!(outgoing[32..96].iter().all(|byte| *byte == 0x41));
    assert!(!bridge.reply(&outgoing));
    let id = BrightonWiFiBridge::word(&pending, 8);
    assert!(bridge.exchange(&message(5, id), 1).is_some());
    assert!(bridge.exchange(&message(4, id), 1).is_none());
    assert!(!bridge.reply(&outgoing));
}

#[test]
fn bounds_reserved_bits_and_capacity() {
    for (offset, value) in [(0usize, 2u32), (4, 0), (16, 4), (20, 33), (24, 65), (28, 1)] {
        let mut bytes = message(2, 0);
        BrightonWiFiBridge::put(value, &mut bytes, offset);
        assert!(!BrightonWiFiBridge::valid(&bytes));
    }
    let mut network = message(2, 0);
    BrightonWiFiBridge::put(1, &mut network, 20);
    BrightonWiFiBridge::put(33, &mut network, 108);
    assert!(!BrightonWiFiBridge::valid(&network));
    BrightonWiFiBridge::put(32, &mut network, 108);
    assert!(BrightonWiFiBridge::valid(&network));
    network[144..164].fill(0x41);
    assert!(!BrightonWiFiBridge::valid(&network));
    assert!(!BrightonWiFiBridge::valid(&network[..network.len() - 1]));
    let bridge = BrightonWiFiBridge::new(false);
    for _ in 0..16 {
        let response = bridge.exchange(&message(2, 0), 1).unwrap();
        assert_eq!(BrightonWiFiBridge::word(&response, 12), 1);
    }
    let response = bridge.exchange(&message(2, 0), 1).unwrap();
    assert_eq!(BrightonWiFiBridge::word(&response, 12) as i32, -16);
}

#[test]
fn state_and_stale_session_are_independent() {
    let first = BrightonWiFiBridge::new(false);
    let second = BrightonWiFiBridge::new(false);
    let mut state = message(1, 0);
    BrightonWiFiBridge::put(3, &mut state, 16);
    BrightonWiFiBridge::put(1, &mut state, 20);
    assert!(first.reply(&state));
    assert_eq!(first.exchange(&message(1, 0), 5), Some(state));
    assert_eq!(
        BrightonWiFiBridge::word(&second.exchange(&message(1, 0), 5).unwrap(), 16),
        0
    );
    let mut reply = first.exchange(&message(2, 0), 1).unwrap();
    BrightonWiFiBridge::put(0, &mut reply, 12);
    assert!(!second.reply(&reply));
}

#[test]
fn host_network_reports_power_scan_and_association() {
    let mut network = BrightonHostNetwork::new();
    assert!(network.powered());
    assert!(network.connected());
    let state = network.state();
    assert_eq!(state.len(), BRIDGE_SIZE);
    assert_eq!(BrightonWiFiBridge::word(&state, 16), 3);
    assert_eq!(&state[112..120], b"Brighton");
    let scan = network.complete(&message(2, 0));
    assert_eq!(BrightonWiFiBridge::word(&scan, 12), 0);
    assert_eq!(BrightonWiFiBridge::word(&scan, 20), 1);
    let mut associate = message(3, 0);
    BrightonWiFiBridge::put(1, &mut associate, 20);
    BrightonWiFiBridge::put(8, &mut associate, 108);
    associate[112..120].copy_from_slice(b"Brighton");
    assert_eq!(BrightonWiFiBridge::word(&network.complete(&associate), 12), 0);
    let mut foreign = associate.clone();
    foreign[112] = b'A';
    assert_eq!(
        BrightonWiFiBridge::word(&network.complete(&foreign), 12) as i32,
        -22
    );
    let mut off = message(6, 0);
    BrightonWiFiBridge::put(0, &mut off, 16);
    let off_response = network.complete(&off);
    assert_eq!(BrightonWiFiBridge::word(&off_response, 16), 0);
    assert!(!network.powered());
    assert_eq!(
        BrightonWiFiBridge::word(&network.complete(&associate), 12) as i32,
        -100
    );
    let unknown = network.complete(&message(4, 0));
    assert_eq!(BrightonWiFiBridge::word(&unknown, 12) as i32, -95);
}
