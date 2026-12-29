use brighton_crypto::{aes_crypt, aes_crypt_vec, AesStatus};

fn bytes(hex: &str) -> Vec<u8> {
    let chars: Vec<char> = hex.chars().collect();
    (0..chars.len())
        .step_by(2)
        .map(|index| {
            u8::from_str_radix(&chars[index..index + 2].iter().collect::<String>(), 16).unwrap()
        })
        .collect()
}

fn hex(data: &[u8]) -> String {
    data.iter().map(|byte| format!("{byte:02x}")).collect()
}

#[test]
fn nist_vectors_for_every_key_size_and_mode() {
    let input = bytes("6bc1bee22e409f96e93d7e117393172aae2d8a571e03ac9c9eb76fac45af8e51");
    let iv = bytes("000102030405060708090a0b0c0d0e0f");
    let vectors = [
        (
            "2b7e151628aed2a6abf7158809cf4f3c",
            "3ad77bb40d7a3660a89ecaf32466ef97f5d3d58503b9699de785895a96fdbaaf",
            "7649abac8119b246cee98e9b12e9197d5086cb9b507219ee95db113a917678b2",
        ),
        (
            "8e73b0f7da0e6452c810f32b809079e562f8ead2522c6b7b",
            "bd334f1d6e45f25ff712a214571fa5cc974104846d0ad3ad7734ecb3ecee4eef",
            "4f021db243bc633d7178183a9fa071e8b4d9ada9ad7dedf4e5e738763f69145a",
        ),
        (
            "603deb1015ca71be2b73aef0857d77811f352c073b6108d72d9810a30914dff4",
            "f3eed1bdb5d2a03c064b5a7e3db181f8591ccb10d410ed26dc5ba74a31362870",
            "f58c4c04d6e5f1ba779eabfb5f7bfbd69cfc4e967edb808d679f777bc6702c7d",
        ),
    ];
    for (key_hex, ecb_hex, cbc_hex) in vectors {
        let key = bytes(key_hex);
        for (cbc, expected_hex) in [(false, ecb_hex), (true, cbc_hex)] {
            let expected = bytes(expected_hex);
            let encrypted = aes_crypt_vec(&input, &key, &iv, true, cbc).unwrap();
            assert_eq!(hex(&encrypted), expected_hex);
            let decrypted = aes_crypt_vec(&encrypted, &key, &iv, false, cbc).unwrap();
            assert_eq!(decrypted, input);
            let _ = expected;
        }
    }
}

#[test]
fn invalid_lengths_are_rejected_instead_of_returning_plaintext() {
    let key = [0u8; 16];
    let iv = [0u8; 16];
    assert_eq!(
        aes_crypt_vec(&[0u8; 17], &key, &iv, true, true),
        Err(AesStatus::Argument)
    );
    assert_eq!(
        aes_crypt_vec(&[0u8; 16], &[0], &iv, true, true),
        Err(AesStatus::Argument)
    );
    assert_eq!(
        aes_crypt_vec(&[0u8; 16], &key, &[0], true, true),
        Err(AesStatus::Argument)
    );
    // ECB does not need an IV
    assert_eq!(
        aes_crypt_vec(&[0u8; 16], &key, &[], true, false).unwrap().len(),
        16
    );
}

#[test]
fn empty_input_is_ok() {
    let key = [0u8; 16];
    let iv = [0u8; 16];
    assert_eq!(aes_crypt_vec(&[], &key, &iv, true, true).unwrap(), Vec::<u8>::new());
}

#[test]
fn c_backend_rejects_small_output_before_writing() {
    let mut output = [0xABu8; 15];
    let key = [0u8; 16];
    let status = aes_crypt(&[0u8; 16], &key, &[], true, false, &mut output);
    assert_eq!(status, AesStatus::Capacity);
    assert_eq!(output, [0xABu8; 15]);
}
