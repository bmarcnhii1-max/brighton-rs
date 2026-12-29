use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use brighton_memory::{FlatPhysicalMemory, MemoryBus};
use brighton_platform::{SharedMemory, S5L8930XCDMA};

struct Harness {
    ram: Rc<RefCell<FlatPhysicalMemory>>,
    lines: Rc<RefCell<HashMap<usize, bool>>>,
    cdma: S5L8930XCDMA,
}

fn harness() -> Harness {
    let ram = Rc::new(RefCell::new(FlatPhysicalMemory::new(0x1000, 0)));
    let shared: SharedMemory = ram.clone();
    let lines = Rc::new(RefCell::new(HashMap::new()));
    let observed = lines.clone();
    let cdma = S5L8930XCDMA::new(shared, move |line, asserted| {
        observed.borrow_mut().insert(line, asserted);
    });
    Harness { ram, lines, cdma }
}

impl Harness {
    fn write(&self, bytes: &[u8], at: u32) {
        self.ram.borrow_mut().write_bytes(bytes, at).unwrap();
    }

    fn write_u32(&self, value: u32, at: u32) {
        self.ram.borrow_mut().write_word32(value, at).unwrap();
    }

    fn read_bytes(&self, count: usize, at: u32) -> Vec<u8> {
        self.ram.borrow_mut().read_bytes(count, at).unwrap()
    }

    fn words(bytes: &[u8]) -> Vec<u32> {
        bytes
            .chunks_exact(4)
            .map(|chunk| u32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]))
            .collect()
    }

    fn chain(&self, address: u32, command: u32, buffer: u32, length: u32) {
        for (offset, value) in [
            (0u32, address + 0x20),
            (4, command),
            (8, buffer),
            (12, length),
            (0x24, 0),
        ] {
            self.write_u32(value, address + offset);
        }
    }

    fn line(&self, line: usize) -> bool {
        *self.lines.borrow().get(&line).unwrap_or(&false)
    }

    fn run_pair(&mut self, aes_control: u32, key: &[u8], iv: &[u8]) {
        self.cdma.aes.write_register(aes_control, 0x1000);
        for (index, word) in Self::words(iv).into_iter().enumerate() {
            self.cdma
                .aes
                .write_register(word, 0x1010 + 4 * index as u32);
        }
        for (index, word) in Self::words(key).into_iter().enumerate() {
            self.cdma
                .aes
                .write_register(word, 0x1020 + 4 * index as u32);
        }
        self.cdma.write_register(0x6, 0);
        for (channel, csr, chain) in [(1u32, 0x188u32, 0x100u32), (2, 0x88, 0x200)] {
            self.cdma.write_register(2, channel << 12);
            self.cdma.write_register(chain, channel << 12 | 0x14);
            self.cdma.write_register(csr, channel << 12);
            self.cdma.write_register(16, channel << 12 | 0xC);
        }
        for channel in [1u32, 2] {
            let csr = self.cdma.read_register(channel << 12) | 1;
            self.cdma.write_register(csr, channel << 12);
        }
    }
}

#[test]
fn memory_to_memory_aes_with_registered_key_matches_nist_vector() {
    let mut h = harness();
    let key: [u8; 16] = [
        0x2b, 0x7e, 0x15, 0x16, 0x28, 0xae, 0xd2, 0xa6,
        0xab, 0xf7, 0x15, 0x88, 0x09, 0xcf, 0x4f, 0x3c,
    ];
    let iv: Vec<u8> = (0..16u8).collect();
    let plaintext: [u8; 16] = [
        0x6b, 0xc1, 0xbe, 0xe2, 0x2e, 0x40, 0x9f, 0x96,
        0xe9, 0x3d, 0x7e, 0x11, 0x73, 0x93, 0x17, 0x2a,
    ];
    h.write(&plaintext, 0x400);
    h.chain(0x100, 0x30103, 0x400, 16);
    h.chain(0x200, 0x103, 0x500, 16);
    h.run_pair(1 << 8 | 1 << 16 | 1 << 17 | 1 << 20, &key, &iv);
    assert_eq!(
        h.read_bytes(16, 0x500),
        vec![
            0x76, 0x49, 0xab, 0xac, 0x81, 0x19, 0xb2, 0x46,
            0xce, 0xe9, 0x8e, 0x9b, 0x12, 0xe9, 0x19, 0x7d,
        ]
    );
}

#[test]
fn completion_raises_done_and_interrupt_then_write_back_clears_them() {
    let mut h = harness();
    h.chain(0x100, 0x30103, 0x400, 16);
    h.chain(0x200, 0x103, 0x500, 16);
    h.run_pair(1 << 8 | 1 << 16 | 1 << 17, &[], &[0; 16]);
    for channel in [1u32, 2] {
        let csr = h.cdma.read_register(channel << 12);
        assert_eq!(csr & (1 << 19), 1 << 19);
        assert_eq!(csr & (3 << 16), 0);
        assert_eq!(csr & 1, 0);
        assert_eq!(h.cdma.read_register(channel << 12 | 0xC), 0);
        assert!(h.line(0x30 + channel as usize));
        h.cdma.write_register(csr, channel << 12);
        assert_eq!(h.cdma.read_register(channel << 12) & (1 << 19), 0);
        assert!(!h.line(0x30 + channel as usize));
    }
}

#[test]
fn uid_operations_round_trip_through_the_stand_in_key() {
    let plaintext = vec![0x01u8; 16];
    let mut h = harness();
    h.write(&plaintext, 0x400);
    h.chain(0x100, 0x30103, 0x400, 16);
    h.chain(0x200, 0x103, 0x500, 16);
    h.run_pair(1 << 8 | 1 << 16 | 1 << 17, &[], &[0; 16]);
    let wrapped = h.read_bytes(16, 0x500);
    assert_ne!(wrapped, plaintext);

    let mut h = harness();
    h.write(&wrapped, 0x400);
    h.chain(0x100, 0x30103, 0x400, 16);
    h.chain(0x200, 0x103, 0x500, 16);
    h.run_pair(1 << 8 | 1 << 17, &[], &[0; 16]);
    assert_eq!(h.read_bytes(16, 0x500), plaintext);
}

#[test]
fn channel_enable_bits_read_back() {
    let mut h = harness();
    h.cdma.write_register(0b110, 0x0);
    h.cdma.write_register(0b010, 0x8);
    assert_eq!(h.cdma.read_register(0x10), 0b100);
}

#[test]
fn aes_leaves_trailing_bytes_intact() {
    let input: Vec<u8> = (0..20u8).collect();
    let key = [0u8; 16];
    let iv = [0u8; 16];
    let output = S5L8930XCDMA::aes(&input, &key, &iv, true, false).unwrap();
    assert_eq!(output.len(), input.len());
    assert_eq!(&output[16..], &input[16..]);
}
