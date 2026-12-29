//! IMG3 AES-256-CBC decryption (ported from `FirmwareDecryption.swift`).

use std::fmt;

use brighton_crypto::{aes_crypt_vec, AesStatus};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DecryptionError {
    InvalidKeyOrIvLength,
    CryptoFailed(i32),
}

impl DecryptionError {
    pub fn user_message(&self) -> &'static str {
        "Brighton couldn't decrypt this firmware component."
    }

    pub fn developer_detail(&self) -> String {
        match self {
            Self::InvalidKeyOrIvLength => "Key must be 32 bytes (AES-256) and IV 16 bytes.".into(),
            Self::CryptoFailed(status) => format!("AES backend failed with status {status}."),
        }
    }
}

impl fmt::Display for DecryptionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} ({})", self.user_message(), self.developer_detail())
    }
}

impl std::error::Error for DecryptionError {}

/// AES-256-CBC over whole blocks, no padding; the container supplies its own
/// meaningful length.
pub fn aes256_cbc_decrypt(
    ciphertext: &[u8],
    key: &[u8],
    iv: &[u8],
) -> Result<Vec<u8>, DecryptionError> {
    if key.len() != 32 || iv.len() != 16 {
        return Err(DecryptionError::InvalidKeyOrIvLength);
    }
    match aes_crypt_vec(ciphertext, key, iv, false, true) {
        Ok(plain) => Ok(plain),
        Err(status) => Err(DecryptionError::CryptoFailed(status as i32)),
    }
}

impl From<AesStatus> for DecryptionError {
    fn from(status: AesStatus) -> Self {
        Self::CryptoFailed(status as i32)
    }
}
