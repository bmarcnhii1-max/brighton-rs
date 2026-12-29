use std::fmt;

/// Errors from `AppleLZSS.decompress`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AppleLzssError {
    InvalidHeader,
    TruncatedInput,
    ChecksumMismatch { expected: u32, computed: u32 },
}

impl AppleLzssError {
    pub fn user_message(&self) -> &'static str {
        "Brighton couldn't decompress this firmware component."
    }

    pub fn developer_detail(&self) -> String {
        match self {
            Self::InvalidHeader => "Missing or malformed \"complzss\" header.".into(),
            Self::TruncatedInput => "Compressed data is shorter than the header declares.".into(),
            Self::ChecksumMismatch { expected, computed } => format!(
                "Adler-32 mismatch: expected 0x{expected:08X}, computed 0x{computed:08X}."
            ),
        }
    }
}

impl fmt::Display for AppleLzssError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} ({})", self.user_message(), self.developer_detail())
    }
}

impl std::error::Error for AppleLzssError {}

const HEADER_SIZE: usize = 0x180;
const WINDOW_SIZE: usize = 4096;
const MAX_MATCH_LENGTH: usize = 18;
const MIN_MATCH_THRESHOLD: usize = 2;

/// Standard zlib/RFC-1950 Adler-32.
pub fn adler32(bytes: &[u8]) -> u32 {
    const MODULUS: u32 = 65521;
    let mut a: u32 = 1;
    let mut b: u32 = 0;
    for &byte in bytes {
        a = (a + u32::from(byte)) % MODULUS;
        b = (b + a) % MODULUS;
    }
    (b << 16) | a
}

fn read_u32_be(data: &[u8], offset: usize) -> u32 {
    u32::from_be_bytes([
        data[offset],
        data[offset + 1],
        data[offset + 2],
        data[offset + 3],
    ])
}

/// Decompresses Apple's "complzss" container: an Adler-32-checked header
/// wrapping a classic LZSS bitstream.
pub fn decompress(input: &[u8]) -> Result<Vec<u8>, AppleLzssError> {
    if input.len() < HEADER_SIZE {
        return Err(AppleLzssError::InvalidHeader);
    }
    if &input[..8] != b"complzss" {
        return Err(AppleLzssError::InvalidHeader);
    }
    let expected_checksum = read_u32_be(input, 8);
    let uncompressed_size = read_u32_be(input, 12) as usize;
    let compressed_size = read_u32_be(input, 16) as usize;
    if input.len() < HEADER_SIZE + compressed_size {
        return Err(AppleLzssError::TruncatedInput);
    }
    let compressed = &input[HEADER_SIZE..HEADER_SIZE + compressed_size];
    let decompressed = decode(compressed, uncompressed_size);
    let computed_checksum = adler32(&decompressed);
    if computed_checksum != expected_checksum {
        return Err(AppleLzssError::ChecksumMismatch {
            expected: expected_checksum,
            computed: computed_checksum,
        });
    }
    Ok(decompressed)
}

/// The bare bitstream, as iBoot images carry it without a complzss header.
pub fn decode(compressed: &[u8], expected_output_length: usize) -> Vec<u8> {
    let mut window = vec![0x20u8; WINDOW_SIZE + MAX_MATCH_LENGTH - 1];
    let mut window_position = WINDOW_SIZE - MAX_MATCH_LENGTH;
    let mut output = Vec::with_capacity(expected_output_length);
    let mut position = 0usize;
    let mut flags: u32 = 0;
    let count = compressed.len();
    while output.len() < expected_output_length {
        flags >>= 1;
        if flags & 0x100 == 0 {
            if position >= count {
                break;
            }
            flags = u32::from(compressed[position]) | 0xFF00;
            position += 1;
        }
        if flags & 1 != 0 {
            if position >= count {
                break;
            }
            let byte = compressed[position];
            position += 1;
            output.push(byte);
            window[window_position] = byte;
            window_position = (window_position + 1) % WINDOW_SIZE;
        } else {
            if position + 1 >= count {
                break;
            }
            let low = usize::from(compressed[position]);
            let high = usize::from(compressed[position + 1]);
            position += 2;
            let match_offset = low | ((high & 0xF0) << 4);
            let match_length = (high & 0x0F) + MIN_MATCH_THRESHOLD;
            for step in 0..=match_length {
                let byte = window[(match_offset + step) % WINDOW_SIZE];
                output.push(byte);
                window[window_position] = byte;
                window_position = (window_position + 1) % WINDOW_SIZE;
                if output.len() >= expected_output_length {
                    break;
                }
            }
        }
    }
    output
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_container(tokens: &[u8], decompressed: &[u8]) -> Vec<u8> {
        let mut header = Vec::new();
        header.extend_from_slice(b"complzss");
        header.extend_from_slice(&adler32(decompressed).to_be_bytes());
        header.extend_from_slice(&(decompressed.len() as u32).to_be_bytes());
        header.extend_from_slice(&(tokens.len() as u32).to_be_bytes());
        header.extend_from_slice(&0u32.to_be_bytes());
        header.resize(HEADER_SIZE, 0);
        header.extend_from_slice(tokens);
        header
    }

    #[test]
    fn decompresses_all_literal_tokens() {
        let decompressed = b"Hi!";
        let mut tokens = vec![0b0000_0111];
        tokens.extend_from_slice(decompressed);
        let container = make_container(&tokens, decompressed);
        assert_eq!(decompress(&container).unwrap(), decompressed);
    }

    #[test]
    fn decompresses_back_reference() {
        let decompressed = [b'A'; 10];
        let tokens = [0b0000_0001, b'A', 0xEE, 0xF6];
        let container = make_container(&tokens, &decompressed);
        assert_eq!(decompress(&container).unwrap(), decompressed);
    }

    #[test]
    fn wrong_checksum_is_detected() {
        let decompressed = b"Hi!";
        let mut tokens = vec![0b0000_0111];
        tokens.extend_from_slice(decompressed);
        let mut container = make_container(&tokens, decompressed);
        let last = container.len() - 1;
        container[last] ^= 0xFF;
        assert!(matches!(
            decompress(&container),
            Err(AppleLzssError::ChecksumMismatch { .. })
        ));
    }

    #[test]
    fn missing_signature_is_rejected() {
        assert_eq!(
            decompress(&vec![0u8; 0x200]),
            Err(AppleLzssError::InvalidHeader)
        );
    }

    #[test]
    fn adler32_known_vectors() {
        assert_eq!(adler32(&[b'A'; 10]), 0x0E01_028B);
        assert_eq!(adler32(&[]), 1);
    }
}
