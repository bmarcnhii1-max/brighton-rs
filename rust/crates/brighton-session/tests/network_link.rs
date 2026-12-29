use std::cell::{Cell, RefCell};
use std::rc::Rc;

use brighton_platform::{S5L8930XUART, SerialLink};
use brighton_session::{
    BrightonNetworkError, BrightonNetworkLink, CNetworkBackend, MemoryNetworkBackend,
    NetworkBackend,
};

struct WakingBackend {
    inner: MemoryNetworkBackend,
    wake: Option<Box<dyn FnMut()>>,
}

impl NetworkBackend for WakingBackend {
    fn write(&mut self, bytes: &[u8]) -> usize {
        self.inner.write(bytes)
    }
    fn read(&mut self, buffer: &mut [u8]) -> usize {
        if buffer.is_empty() {
            0
        } else if let Some(wake) = self.wake.as_mut() {
            wake();
            let count = self.inner.read(buffer);
            count
        } else {
            self.inner.read(buffer)
        }
    }
    fn open_forward(
        &mut self,
        host_port: u16,
        ios_port: u16,
        lan: bool,
    ) -> Result<u16, BrightonNetworkError> {
        self.inner.open_forward(host_port, ios_port, lan)
    }
    fn statistics(&self) -> brighton_session::BrightonNetStatistics {
        self.inner.statistics()
    }
    fn set_wake(&mut self, wake: Box<dyn FnMut()>) {
        self.wake = Some(wake);
    }
}

#[test]
fn memory_backend_round_trips_bytes_and_forwards() {
    let backend = MemoryNetworkBackend::new();
    let mut link = BrightonNetworkLink::with_backend(Box::new(backend), || {});
    assert_eq!(link.transmit(b"hello"), 5);
    assert_eq!(link.statistics().packets_from_ios, 1);
    assert_eq!(link.receive(&mut [0u8; 4]), 0);
    let mut incoming = [0u8; 8];
    let mut backend = MemoryNetworkBackend::new();
    backend.push_incoming(b"abcdef");
    let mut link2 = BrightonNetworkLink::with_backend(Box::new(backend), || {});
    assert_eq!(link2.receive(&mut incoming), 6);
    assert_eq!(&incoming[..6], b"abcdef");
    assert_eq!(link2.receive(&mut incoming), 0);
    assert_eq!(link2.open_forward(0, 22, false).unwrap(), 40_001);
    assert_eq!(link2.open_forward(2222, 22, true).unwrap(), 2222);
    assert_eq!(link2.open_forward(0, 80, false).unwrap(), 40_002);
    assert_eq!(link2.open_forward(0, 443, false).unwrap(), 40_003);
    assert!(matches!(
        link2.open_forward(0, 22, false),
        Err(BrightonNetworkError::Forward { status: -2, .. })
    ));
}

#[test]
fn serial_link_trait_and_wake_callback_work() {
    let woke = Rc::new(Cell::new(0u32));
    let wake_counter = woke.clone();
    let backend = WakingBackend {
        inner: MemoryNetworkBackend::new(),
        wake: None,
    };
    let mut link = BrightonNetworkLink::new(backend, move || {
        wake_counter.set(wake_counter.get() + 1);
    });
    let transmitted = SerialLink::transmit(&mut link, b"slip");
    assert_eq!(transmitted, 4);
    let mut buffer = [0u8; 8];
    assert_eq!(SerialLink::receive(&mut link, &mut buffer), 0);
    assert_eq!(woke.get(), 1);
    assert_eq!(link.statistics().packets_to_ios, 0);
    assert_eq!(link.open_forward(0, 22, false).unwrap(), 40_001);
}

#[test]
fn c_backend_creates_link_and_opens_a_host_listener() {
    let result = CNetworkBackend::new(0);
    let Ok(backend) = result else {
        // The C lwIP stack keeps one link per process; another test in the
        // same binary must not hold it while this test runs.
        panic!("C network backend unavailable: {:?}", result.err());
    };
    let mut link = BrightonNetworkLink::with_backend(Box::new(backend), || {});
    let bound = link.open_forward(0, 22, false).expect("forward opens");
    assert_ne!(bound, 0);
    // The listener is a real host TCP socket: connecting succeeds even though
    // the guest has no SSH server in this unit test.
    let stream = std::net::TcpStream::connect(("127.0.0.1", bound))
        .expect("connect to forwarded host port");
    let _ = stream.set_read_timeout(Some(std::time::Duration::from_millis(50)));
    drop(stream);
    let _stats = link.statistics();
    // Closing the link must close the host listener with it.
    drop(link);
    assert!(
        std::net::TcpListener::bind(("127.0.0.1", bound)).is_ok(),
        "forwarded port should be released with the link"
    );
}

struct SharedBackend(Rc<RefCell<MemoryNetworkBackend>>);

impl NetworkBackend for SharedBackend {
    fn write(&mut self, bytes: &[u8]) -> usize {
        self.0.borrow_mut().write(bytes)
    }
    fn read(&mut self, buffer: &mut [u8]) -> usize {
        self.0.borrow_mut().read(buffer)
    }
    fn open_forward(
        &mut self,
        host_port: u16,
        ios_port: u16,
        lan: bool,
    ) -> Result<u16, BrightonNetworkError> {
        self.0.borrow_mut().open_forward(host_port, ios_port, lan)
    }
    fn statistics(&self) -> brighton_session::BrightonNetStatistics {
        self.0.borrow().statistics()
    }
}

#[test]
fn uart_and_network_link_loop_slip_bytes_in_both_directions() {
    let backend = Rc::new(RefCell::new(MemoryNetworkBackend::new()));
    let link = Rc::new(RefCell::new(BrightonNetworkLink::with_backend(
        Box::new(SharedBackend(backend.clone())),
        || {},
    )));
    let line = Rc::new(Cell::new(false));
    let observed = line.clone();
    let mut uart = S5L8930XUART::new(move |asserted| observed.set(asserted));
    uart.set_link(link);

    // The device tree patch must leave flow control working: no bytes reach
    // the fifo until the driver enables receive mode and rts/auto flow.
    let incoming = [0xC0u8, 0x45, 0x00, 0x00, 0x3C, 0xC0];
    backend.borrow_mut().push_incoming(&incoming);
    uart.service();
    assert_eq!(uart.read_register(S5L8930XUART::FIFO_STATUS) & 0xF, 0);
    assert!(!line.get());

    uart.write_register(
        0x405 | 0x1880,
        S5L8930XUART::CONTROL,
    );
    uart.write_register(0x11, S5L8930XUART::MODEM_CONTROL);
    assert_eq!(uart.read_register(S5L8930XUART::FIFO_STATUS) & 0xF, incoming.len() as u32);
    assert_eq!(uart.read_register(S5L8930XUART::STATUS) & 0x11, 0x11);
    assert!(line.get());

    let mut received = Vec::new();
    for _ in 0..incoming.len() {
        received.push(uart.read_register(S5L8930XUART::RECEIVE_BUFFER) as u8);
    }
    assert_eq!(received, incoming);
    // Acknowledging the receive timeout drops the line once the fifo is empty.
    assert_eq!(uart.read_register(S5L8930XUART::STATUS) & 0x10, 0x10);
    uart.write_register(0x10, S5L8930XUART::STATUS);
    assert!(!line.get());

    // Guest bytes written to the transmitter reach the host backend verbatim.
    let outgoing = [0xC0u8, 0x60, 0x00, 0x00, 0x3C, 0xC0];
    for byte in outgoing {
        uart.write_register(u32::from(byte), S5L8930XUART::TRANSMIT_HOLDING);
    }
    assert_eq!(backend.borrow().written(), outgoing);
    assert_eq!(backend.borrow().statistics().packets_from_ios, outgoing.len() as u64);
    assert_eq!(uart.read_register(S5L8930XUART::FIFO_STATUS) & 0xF0, 0);
}

#[test]
fn network_error_messages_match_swift() {
    assert_eq!(
        BrightonNetworkError::Unavailable {
            status: -1,
            reason: "no".to_owned()
        }
        .to_string(),
        "ios network unavailable (-1): no"
    );
    assert_eq!(
        BrightonNetworkError::Forward {
            status: -2,
            reason: "busy".to_owned()
        }
        .to_string(),
        "ios port forward failed (-2): busy"
    );
}
