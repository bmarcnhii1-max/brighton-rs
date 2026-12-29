use brighton_platform::{DMAEndpoint, S5L8922XSHA1};

fn padded(bytes: &[u8]) -> Vec<u8> {
    let mut block = bytes.to_vec();
    block.push(0x80);
    while block.len() % 64 != 56 {
        block.push(0);
    }
    let length = (bytes.len() as u64) * 8;
    block.extend_from_slice(&length.to_be_bytes());
    block
}

fn digest(device: &S5L8922XSHA1) -> [u8; 20] {
    let mut out = [0u8; 20];
    for index in 0..5usize {
        let word = device.read_register(0x20 + (index as u32) * 4);
        out[index * 4..index * 4 + 4].copy_from_slice(&word.to_be_bytes());
    }
    out
}

#[test]
fn fifo_hashes_padded_blocks_and_restores_intermediate_state() {
    for count in [0usize, 3, 55, 56, 64, 1000] {
        let input: Vec<u8> = (0..count).map(|index| index as u8).collect();
        let bytes = padded(&input);
        let device = S5L8922XSHA1::new();
        device.write_register(1, 4);
        for byte in bytes.iter().take(64) {
            device.dma_push(*byte);
        }
        let resumed = S5L8922XSHA1::new();
        for offset in (0x20..0x34).step_by(4) {
            resumed.write_register(device.read_register(offset), offset);
        }
        for byte in bytes.iter().skip(64) {
            resumed.dma_push(*byte);
        }
        assert_eq!(digest(&resumed), brighton_crypto::sha1(&input).unwrap());
        assert_eq!(resumed.dma_space(), 64);
        assert_eq!(resumed.dma_available(), 0);
    }
}

#[test]
fn reset_drops_partial_block() {
    let device = S5L8922XSHA1::new();
    device.dma_push(1);
    assert_eq!(device.dma_space(), 63);
    device.write_register(1, 4);
    for byte in padded(&[]) {
        device.dma_push(byte);
    }
    assert_eq!(digest(&device), brighton_crypto::sha1(&[]).unwrap());
}

#[test]
#[should_panic(expected = "SHA1 FIFO only accepts input")]
fn sha1_fifo_cannot_supply_capture_data() {
    let device = S5L8922XSHA1::new();
    let _ = device.dma_pop();
}
