//! Ported from `core/crypto/*.c`, `engine/crypto/BrightonAES.swift` and
//! `engine/crypto/BrightonHash.swift`. Pure Rust, no host crypto libraries.

mod aes;
mod sha1;

pub use aes::{aes_crypt, aes_crypt_vec, AesStatus};
pub use sha1::{hmac_sha1, sha1, sha1_block};
