//! Code signature CodeDirectory page hashes for iOS 6 (32-bit) Mach-O
//! binaries (ported from `CodeDirectory.swift`).

use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CodeDirectoryError {
    Unsigned,
    Unsupported(String),
}

impl fmt::Display for CodeDirectoryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unsigned => write!(f, "no code signature"),
            Self::Unsupported(detail) => write!(f, "{detail}"),
        }
    }
}

impl std::error::Error for CodeDirectoryError {}

const LOAD_COMMAND_CODE_SIGNATURE: usize = 0x1D;

fn le32(bytes: &[u8], offset: usize) -> usize {
    u32::from_le_bytes([
        bytes[offset],
        bytes[offset + 1],
        bytes[offset + 2],
        bytes[offset + 3],
    ]) as usize
}

fn be32(bytes: &[u8], offset: usize) -> usize {
    u32::from_be_bytes([
        bytes[offset],
        bytes[offset + 1],
        bytes[offset + 2],
        bytes[offset + 3],
    ]) as usize
}

/// Recomputes every code page hash in `binary`'s CodeDirectory.
pub fn update_page_hashes(binary: &mut [u8]) -> Result<(), CodeDirectoryError> {
    if binary.len() < 28 || le32(binary, 0) != 0xFEED_FACE {
        return Err(CodeDirectoryError::Unsupported(
            "not a thin 32-bit Mach-O".into(),
        ));
    }
    let mut signature_offset: Option<usize> = None;
    let mut command = 28usize;
    let command_count = le32(binary, 16);
    for _ in 0..command_count {
        if command + 12 > binary.len() {
            return Err(CodeDirectoryError::Unsupported(
                "truncated Mach-O load commands".into(),
            ));
        }
        if le32(binary, command) == LOAD_COMMAND_CODE_SIGNATURE {
            signature_offset = Some(le32(binary, command + 8));
        }
        let command_size = le32(binary, command + 4);
        if command_size == 0 {
            break;
        }
        command += command_size;
    }
    let Some(superblob) = signature_offset else {
        return Err(CodeDirectoryError::Unsigned);
    };
    if superblob + 12 > binary.len() || be32(binary, superblob) != 0xFADE_0CC0 {
        return Err(CodeDirectoryError::Unsigned);
    }
    let count = be32(binary, superblob + 8);
    for index in 0..count {
        let entry = superblob + 12 + index * 8;
        if entry + 8 > binary.len() {
            return Err(CodeDirectoryError::Unsupported(
                "signature superblob is truncated".into(),
            ));
        }
        if be32(binary, entry) != 0 {
            continue;
        }
        let directory = superblob + be32(binary, entry + 4);
        if directory + 40 > binary.len() || be32(binary, directory) != 0xFADE_0C02 {
            return Err(CodeDirectoryError::Unsupported(
                "slot 0 isn't a CodeDirectory".into(),
            ));
        }
        let hash_offset = be32(binary, directory + 16);
        let code_slots = be32(binary, directory + 28);
        let code_limit = be32(binary, directory + 32);
        let hash_size = binary[directory + 36] as usize;
        let hash_type = binary[directory + 37] as usize;
        let page_size = 1usize
            .checked_shl(u32::from(binary[directory + 39]))
            .ok_or_else(|| CodeDirectoryError::Unsupported("page size".into()))?;
        if hash_size != 20 || hash_type != 1 {
            return Err(CodeDirectoryError::Unsupported(format!(
                "hash type {hash_type}"
            )));
        }
        if code_limit > binary.len() {
            return Err(CodeDirectoryError::Unsupported(
                "code limit past the file end".into(),
            ));
        }
        for page in 0..code_slots {
            let start = page.checked_mul(page_size).ok_or_else(|| {
                CodeDirectoryError::Unsupported("page offset overflow".into())
            })?;
            let end = (start + page_size).min(code_limit);
            let digest = brighton_crypto::sha1(&binary[start..end])
                .map_err(|_| CodeDirectoryError::Unsupported("sha1 failed".into()))?;
            let slot = directory + hash_offset + page * 20;
            if slot + 20 > binary.len() {
                return Err(CodeDirectoryError::Unsupported(
                    "hash slot past the file end".into(),
                ));
            }
            binary[slot..slot + 20].copy_from_slice(&digest);
        }
        return Ok(());
    }
    Err(CodeDirectoryError::Unsupported("no CodeDirectory".into()))
}
