//! AES-128/192/256, ECB and CBC, whole blocks, no padding. Mirrors
//! `brighton_aes_crypt` from `core/crypto/aes.c`.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(i32)]
pub enum AesStatus {
    Ok = 0,
    Argument = -1,
    Capacity = -2,
    Crypto = -3,
}

const fn xtime(x: u8) -> u8 {
    (x << 1) ^ if x & 0x80 != 0 { 0x1b } else { 0 }
}

const fn gmul(mut a: u8, mut b: u8) -> u8 {
    let mut product = 0u8;
    let mut i = 0;
    while i < 8 {
        if b & 1 != 0 {
            product ^= a;
        }
        let high = a & 0x80;
        a <<= 1;
        if high != 0 {
            a ^= 0x1b;
        }
        b >>= 1;
        i += 1;
    }
    product
}

const fn gpow(mut base: u8, mut exponent: u8) -> u8 {
    let mut result = 1u8;
    while exponent > 0 {
        if exponent & 1 != 0 {
            result = gmul(result, base);
        }
        base = gmul(base, base);
        exponent >>= 1;
    }
    result
}

const fn rotl8(value: u8, bits: u32) -> u8 {
    (value << bits) | (value >> (8 - bits))
}

const fn make_sbox() -> [u8; 256] {
    let mut table = [0u8; 256];
    let mut index = 0usize;
    while index < 256 {
        let inverse = if index == 0 { 0 } else { gpow(index as u8, 254) };
        table[index] = inverse
            ^ rotl8(inverse, 1)
            ^ rotl8(inverse, 2)
            ^ rotl8(inverse, 3)
            ^ rotl8(inverse, 4)
            ^ 0x63;
        index += 1;
    }
    table
}

const fn make_inverse_sbox(sbox: &[u8; 256]) -> [u8; 256] {
    let mut inverse = [0u8; 256];
    let mut index = 0usize;
    while index < 256 {
        inverse[sbox[index] as usize] = index as u8;
        index += 1;
    }
    inverse
}

const SBOX: [u8; 256] = make_sbox();
const INV_SBOX: [u8; 256] = make_inverse_sbox(&SBOX);

fn expand_key(key: &[u8]) -> (Vec<u8>, usize) {
    let nk = key.len() / 4;
    let nr = nk + 6;
    let total_words = 4 * (nr + 1);
    let mut words = vec![[0u8; 4]; total_words];
    for index in 0..nk {
        words[index].copy_from_slice(&key[4 * index..4 * index + 4]);
    }
    let mut rcon = 1u8;
    for index in nk..total_words {
        let mut temp = words[index - 1];
        if index % nk == 0 {
            temp = [temp[1], temp[2], temp[3], temp[0]];
            for byte in &mut temp {
                *byte = SBOX[*byte as usize];
            }
            temp[0] ^= rcon;
            rcon = xtime(rcon);
        } else if nk > 6 && index % nk == 4 {
            for byte in &mut temp {
                *byte = SBOX[*byte as usize];
            }
        }
        for lane in 0..4 {
            words[index][lane] = words[index - nk][lane] ^ temp[lane];
        }
    }
    let mut round_keys = Vec::with_capacity(total_words * 4);
    for word in &words {
        round_keys.extend_from_slice(word);
    }
    (round_keys, nr)
}

fn add_round_key(state: &mut [u8; 16], round_keys: &[u8], round: usize) {
    let key = &round_keys[round * 16..round * 16 + 16];
    for index in 0..16 {
        state[index] ^= key[index];
    }
}

fn sub_bytes(state: &mut [u8; 16]) {
    for byte in state.iter_mut() {
        *byte = SBOX[*byte as usize];
    }
}

fn inv_sub_bytes(state: &mut [u8; 16]) {
    for byte in state.iter_mut() {
        *byte = INV_SBOX[*byte as usize];
    }
}

fn shift_rows(state: &mut [u8; 16]) {
    let input = *state;
    for row in 1..4 {
        for column in 0..4 {
            state[4 * column + row] = input[4 * ((column + row) % 4) + row];
        }
    }
}

fn inv_shift_rows(state: &mut [u8; 16]) {
    let input = *state;
    for row in 1..4 {
        for column in 0..4 {
            state[4 * column + row] = input[4 * ((column + 4 - row) % 4) + row];
        }
    }
}

fn mix_columns(state: &mut [u8; 16]) {
    for column in 0..4 {
        let base = 4 * column;
        let a0 = state[base];
        let a1 = state[base + 1];
        let a2 = state[base + 2];
        let a3 = state[base + 3];
        state[base] = gmul(a0, 2) ^ gmul(a1, 3) ^ a2 ^ a3;
        state[base + 1] = a0 ^ gmul(a1, 2) ^ gmul(a2, 3) ^ a3;
        state[base + 2] = a0 ^ a1 ^ gmul(a2, 2) ^ gmul(a3, 3);
        state[base + 3] = gmul(a0, 3) ^ a1 ^ a2 ^ gmul(a3, 2);
    }
}

fn inv_mix_columns(state: &mut [u8; 16]) {
    for column in 0..4 {
        let base = 4 * column;
        let a0 = state[base];
        let a1 = state[base + 1];
        let a2 = state[base + 2];
        let a3 = state[base + 3];
        state[base] = gmul(a0, 14) ^ gmul(a1, 11) ^ gmul(a2, 13) ^ gmul(a3, 9);
        state[base + 1] = gmul(a0, 9) ^ gmul(a1, 14) ^ gmul(a2, 11) ^ gmul(a3, 13);
        state[base + 2] = gmul(a0, 13) ^ gmul(a1, 9) ^ gmul(a2, 14) ^ gmul(a3, 11);
        state[base + 3] = gmul(a0, 11) ^ gmul(a1, 13) ^ gmul(a2, 9) ^ gmul(a3, 14);
    }
}

fn encrypt_block(block: &[u8; 16], round_keys: &[u8], nr: usize) -> [u8; 16] {
    let mut state = *block;
    add_round_key(&mut state, round_keys, 0);
    for round in 1..nr {
        sub_bytes(&mut state);
        shift_rows(&mut state);
        mix_columns(&mut state);
        add_round_key(&mut state, round_keys, round);
    }
    sub_bytes(&mut state);
    shift_rows(&mut state);
    add_round_key(&mut state, round_keys, nr);
    state
}

fn decrypt_block(block: &[u8; 16], round_keys: &[u8], nr: usize) -> [u8; 16] {
    let mut state = *block;
    add_round_key(&mut state, round_keys, nr);
    for round in (1..nr).rev() {
        inv_shift_rows(&mut state);
        inv_sub_bytes(&mut state);
        add_round_key(&mut state, round_keys, round);
        inv_mix_columns(&mut state);
    }
    inv_shift_rows(&mut state);
    inv_sub_bytes(&mut state);
    add_round_key(&mut state, round_keys, 0);
    state
}

/// Whole AES blocks, CBC or ECB, without padding. Mirrors `brighton_aes_crypt`:
/// validates arguments in the same order and returns the same status values.
pub fn aes_crypt(
    input: &[u8],
    key: &[u8],
    iv: &[u8],
    encrypt: bool,
    cbc: bool,
    output: &mut [u8],
) -> AesStatus {
    if !matches!(key.len(), 16 | 24 | 32)
        || (cbc && iv.len() != 16)
        || input.len() % 16 != 0
        || input.len() > i32::MAX as usize
    {
        return AesStatus::Argument;
    }
    if output.len() < input.len() {
        return AesStatus::Capacity;
    }
    if input.is_empty() {
        return AesStatus::Ok;
    }

    let (round_keys, nr) = expand_key(key);
    let mut previous = [0u8; 16];
    if cbc {
        previous.copy_from_slice(&iv[..16]);
    }
    for (index, chunk) in input.chunks_exact(16).enumerate() {
        let mut block = [0u8; 16];
        block.copy_from_slice(chunk);
        let result = if encrypt {
            if cbc {
                for byte in 0..16 {
                    block[byte] ^= previous[byte];
                }
            }
            encrypt_block(&block, &round_keys, nr)
        } else {
            let decrypted = decrypt_block(&block, &round_keys, nr);
            if cbc {
                let mut plain = [0u8; 16];
                for byte in 0..16 {
                    plain[byte] = decrypted[byte] ^ previous[byte];
                }
                plain
            } else {
                decrypted
            }
        };
        output[index * 16..index * 16 + 16].copy_from_slice(&result);
        if cbc {
            if encrypt {
                previous = result;
            } else {
                previous = block;
            }
        }
    }
    AesStatus::Ok
}

/// Mirrors `BrightonAES.crypt`: allocates the output and turns a non-OK status
/// into an error.
pub fn aes_crypt_vec(
    input: &[u8],
    key: &[u8],
    iv: &[u8],
    encrypt: bool,
    cbc: bool,
) -> Result<Vec<u8>, AesStatus> {
    let mut output = vec![0u8; input.len()];
    let status = aes_crypt(input, key, iv, encrypt, cbc, &mut output);
    if status == AesStatus::Ok {
        Ok(output)
    } else {
        Err(status)
    }
}

/// The block-level primitive, exposed for tests of the S-box generation.
#[cfg(test)]
pub(crate) fn sbox_value(index: u8) -> u8 {
    SBOX[index as usize]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sbox_matches_the_standard_table() {
        assert_eq!(sbox_value(0x00), 0x63);
        assert_eq!(sbox_value(0x01), 0x7c);
        assert_eq!(sbox_value(0x53), 0xed);
        assert_eq!(sbox_value(0xff), 0x16);
        assert_eq!(INV_SBOX[0x63], 0x00);
        assert_eq!(INV_SBOX[0xed], 0x53);
    }
}
