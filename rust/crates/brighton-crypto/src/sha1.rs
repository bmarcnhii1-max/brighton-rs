//! SHA-1, HMAC-SHA1 and the raw block compression used by the S5L8922 driver,
//! ported from `core/crypto/hash.c` and `core/crypto/sha1_block.c`.

const INITIAL_STATE: [u32; 5] = [0x6745_2301, 0xEFCD_AB89, 0x98BA_DCFE, 0x1032_5476, 0xC3D2_E1F0];

fn compress(state: &mut [u32; 5], block: &[u8]) {
    let mut schedule = [0u32; 80];
    for (index, word) in block.chunks_exact(4).take(16).enumerate() {
        schedule[index] = u32::from_be_bytes([word[0], word[1], word[2], word[3]]);
    }
    for index in 16..80 {
        schedule[index] = (schedule[index - 3]
            ^ schedule[index - 8]
            ^ schedule[index - 14]
            ^ schedule[index - 16])
            .rotate_left(1);
    }
    let (mut a, mut b, mut c, mut d, mut e) =
        (state[0], state[1], state[2], state[3], state[4]);
    for (index, word) in schedule.iter().enumerate() {
        let (function, constant) = match index {
            0..=19 => ((b & c) | (!b & d), 0x5A82_7999),
            20..=39 => (b ^ c ^ d, 0x6ED9_EBA1),
            40..=59 => ((b & c) | (b & d) | (c & d), 0x8F1B_BCDC),
            _ => (b ^ c ^ d, 0xCA62_C1D6),
        };
        let next = a
            .rotate_left(5)
            .wrapping_add(function)
            .wrapping_add(e)
            .wrapping_add(constant)
            .wrapping_add(*word);
        e = d;
        d = c;
        c = b.rotate_left(30);
        b = a;
        a = next;
    }
    state[0] = state[0].wrapping_add(a);
    state[1] = state[1].wrapping_add(b);
    state[2] = state[2].wrapping_add(c);
    state[3] = state[3].wrapping_add(d);
    state[4] = state[4].wrapping_add(e);
}

fn digest(input: &[u8]) -> [u8; 20] {
    let mut state = INITIAL_STATE;
    let mut chunks = input.chunks_exact(64);
    for chunk in &mut chunks {
        compress(&mut state, chunk);
    }
    let remainder = chunks.remainder();
    let mut tail = [0u8; 128];
    tail[..remainder.len()].copy_from_slice(remainder);
    tail[remainder.len()] = 0x80;
    let total = if remainder.len() < 56 { 64 } else { 128 };
    let bit_length = (input.len() as u64).wrapping_mul(8);
    tail[total - 8..total].copy_from_slice(&bit_length.to_be_bytes());
    compress(&mut state, &tail[..64]);
    if total == 128 {
        compress(&mut state, &tail[64..128]);
    }
    let mut output = [0u8; 20];
    for (index, word) in state.iter().enumerate() {
        output[index * 4..index * 4 + 4].copy_from_slice(&word.to_be_bytes());
    }
    output
}

/// SHA-1 of `input`. `Err(-1)` when the length exceeds `i32::MAX`, matching the
/// C entry point.
pub fn sha1(input: &[u8]) -> Result<[u8; 20], i32> {
    if input.len() > i32::MAX as usize {
        return Err(-1);
    }
    Ok(digest(input))
}

/// HMAC-SHA1. An empty key is rejected with `Err(-1)`, matching `brighton_hmac_sha1`.
pub fn hmac_sha1(input: &[u8], key: &[u8]) -> Result<[u8; 20], i32> {
    if key.is_empty() || key.len() > i32::MAX as usize || input.len() > i32::MAX as usize {
        return Err(-1);
    }
    let mut key_block = [0u8; 64];
    if key.len() > 64 {
        let hashed = digest(key);
        key_block[..20].copy_from_slice(&hashed);
    } else {
        key_block[..key.len()].copy_from_slice(key);
    }
    let mut inner = Vec::with_capacity(64 + input.len());
    inner.extend(key_block.iter().map(|byte| byte ^ 0x36));
    inner.extend_from_slice(input);
    let inner_hash = digest(&inner);
    let mut outer = [0u8; 84];
    for index in 0..64 {
        outer[index] = key_block[index] ^ 0x5c;
    }
    outer[64..].copy_from_slice(&inner_hash);
    Ok(digest(&outer))
}

/// Compresses one already-padded 64-byte block into a five-word state, as the
/// S5L8922 SHA-1 driver needs.
pub fn sha1_block(state: &mut [u32; 5], block: &[u8; 64]) -> Result<(), i32> {
    compress(state, block);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(bytes: &[u8]) -> String {
        bytes.iter().map(|byte| format!("{byte:02x}")).collect()
    }

    #[test]
    fn sha1_known_vectors() {
        assert_eq!(
            hex(&sha1(b"").unwrap()),
            "da39a3ee5e6b4b0d3255bfef95601890afd80709"
        );
        assert_eq!(
            hex(&sha1(b"abc").unwrap()),
            "a9993e364706816aba3e25717850c26c9cd0d89d"
        );
        assert_eq!(
            hex(&sha1(b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq").unwrap()),
            "84983e441c3bd26ebaae4aa1f95129e5e54670f1"
        );
    }

    #[test]
    fn sha1_block_matches_padded_digest() {
        let mut block = [0u8; 64];
        block[..3].copy_from_slice(b"abc");
        block[3] = 0x80;
        block[63] = 24;
        let mut state = INITIAL_STATE;
        sha1_block(&mut state, &block).unwrap();
        let mut output = [0u8; 20];
        for (index, word) in state.iter().enumerate() {
            output[index * 4..index * 4 + 4].copy_from_slice(&word.to_be_bytes());
        }
        assert_eq!(hex(&output), "a9993e364706816aba3e25717850c26c9cd0d89d");
    }

    #[test]
    fn hmac_sha1_rfc2202_vectors() {
        let key = [0x0bu8; 20];
        assert_eq!(
            hex(&hmac_sha1(b"Hi There", &key).unwrap()),
            "b617318655057264e28bc0b6fb378c8ef146be00"
        );
        assert_eq!(
            hex(&hmac_sha1(b"what do ya want for nothing?", b"Jefe").unwrap()),
            "effcdf6ae5eb2fa2d27416d5f184df9c259a7c79"
        );
    }

    #[test]
    fn hmac_sha1_long_key_is_hashed() {
        let key = [0xaau8; 80];
        let expected = {
            let mut block = [0u8; 64];
            let hashed = digest(&key);
            block[..20].copy_from_slice(&hashed);
            let mut inner = Vec::new();
            inner.extend(block.iter().map(|b| b ^ 0x36));
            inner.extend_from_slice(b"Test Using Larger Than Block-Size Key - Hash Key First");
            let inner_hash = digest(&inner);
            let mut outer = [0u8; 84];
            for i in 0..64 {
                outer[i] = block[i] ^ 0x5c;
            }
            outer[64..].copy_from_slice(&inner_hash);
            digest(&outer)
        };
        assert_eq!(
            hmac_sha1(
                b"Test Using Larger Than Block-Size Key - Hash Key First",
                &key
            )
            .unwrap(),
            expected
        );
    }

    #[test]
    fn hmac_rejects_empty_key() {
        assert_eq!(hmac_sha1(b"x", &[]), Err(-1));
    }
}
