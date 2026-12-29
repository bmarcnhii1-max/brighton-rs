//! Byte-order helpers ported from `engine/shared/DataByteReading.swift`.

/// Reads a little-endian `u16` at `offset`.
///
/// # Panics
/// Panics when `offset + 2 > data.len()`, matching the Swift subscript.
pub fn read_u16_le(data: &[u8], offset: usize) -> u16 {
    u16::from_le_bytes([data[offset], data[offset + 1]])
}

/// Reads a little-endian `u32` at `offset`.
pub fn read_u32_le(data: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes([
        data[offset],
        data[offset + 1],
        data[offset + 2],
        data[offset + 3],
    ])
}

/// Writes a little-endian `u32` at `offset`.
pub fn write_u32_le(data: &mut [u8], offset: usize, value: u32) {
    let bytes = value.to_le_bytes();
    data[offset..offset + 4].copy_from_slice(&bytes);
}

/// Reads a big-endian `u32` at `offset`.
pub fn read_u32_be(data: &[u8], offset: usize) -> u32 {
    u32::from_be_bytes([
        data[offset],
        data[offset + 1],
        data[offset + 2],
        data[offset + 3],
    ])
}

/// Reads a fixed-width ASCII tag (e.g. a 4-character IMG3 magic) and reverses
/// byte order; IMG3 stores every tag this way.
pub fn read_reversed_ascii_tag(data: &[u8], offset: usize, length: usize) -> String {
    let bytes = &data[offset..offset + length];
    let reversed: Vec<u8> = bytes.iter().rev().copied().collect();
    String::from_utf8_lossy(&reversed).into_owned()
}

/// Decodes a hex string into bytes; traps on malformed input (odd length or
/// non-hex characters). Call sites pass compile-time constants, so a typo
/// should fail loudly at first run.
pub fn decode_hex(hex: &str) -> Vec<u8> {
    let bytes = hex.as_bytes();
    assert!(
        bytes.len() % 2 == 0,
        "hex string must have an even number of characters"
    );
    let mut out = Vec::with_capacity(bytes.len() / 2);
    for pair in bytes.chunks_exact(2) {
        match (hex_digit(pair[0]), hex_digit(pair[1])) {
            (Some(hi), Some(lo)) => out.push((hi << 4) | lo),
            _ => panic!("invalid hex string"),
        }
    }
    out
}

fn hex_digit(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_little_endian_values() {
        let data = [0xCD, 0xAB, 0x34, 0x12, 0x00];
        assert_eq!(read_u16_le(&data, 0), 0xABCD);
        assert_eq!(read_u32_le(&data, 0), 0x1234_ABCD);
        assert_eq!(read_u16_le(&data, 1), 0x34AB);
    }

    #[test]
    fn writes_little_endian_values() {
        let mut data = [0u8; 6];
        write_u32_le(&mut data, 2, 0x1122_3344);
        assert_eq!(&data[2..6], &[0x44, 0x33, 0x22, 0x11]);
        assert_eq!(&data[..2], &[0, 0]);
    }

    #[test]
    fn reads_big_endian_values() {
        let data = [0x12, 0x34, 0x56, 0x78];
        assert_eq!(read_u32_be(&data, 0), 0x1234_5678);
    }

    #[test]
    fn reversed_tag_reverses_bytes() {
        let data = b"3gmI";
        assert_eq!(read_reversed_ascii_tag(data, 0, 4), "Img3");
        let data = b"XXapL";
        assert_eq!(read_reversed_ascii_tag(data, 2, 3), "Lpa");
    }

    #[test]
    fn decodes_hex() {
        assert_eq!(decode_hex("00ffAB10"), vec![0x00, 0xFF, 0xAB, 0x10]);
        assert!(decode_hex("").is_empty());
    }

    #[test]
    #[should_panic(expected = "hex string must have an even number of characters")]
    fn rejects_odd_length_hex() {
        decode_hex("abc");
    }

    #[test]
    #[should_panic(expected = "invalid hex string")]
    fn rejects_non_hex_characters() {
        decode_hex("zz");
    }
}
