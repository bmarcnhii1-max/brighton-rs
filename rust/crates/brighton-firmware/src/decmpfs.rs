//! HFS+ transparent compression ("decmpfs"), ported from `Decmpfs.swift`.

use crate::hfs::{be32, HFSPlusError};

pub const ATTRIBUTE_NAME: &str = "com.apple.decmpfs";
const MAGIC: u32 = 0x636D_7066; // "fpmc" on disk
const BLOCK_SIZE: usize = 64 * 1024;

fn le32(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes([
        bytes[offset],
        bytes[offset + 1],
        bytes[offset + 2],
        bytes[offset + 3],
    ])
}

/// Decompresses a `com.apple.decmpfs` attribute. `resource_fork` is only
/// called for compression type 4.
pub fn decompress(
    attribute: &[u8],
    resource_fork: impl FnOnce() -> Result<Vec<u8>, HFSPlusError>,
) -> Result<Vec<u8>, HFSPlusError> {
    if attribute.len() < 16 || le32(attribute, 0) != MAGIC {
        return Err(HFSPlusError::corrupt("bad decmpfs header"));
    }
    let compression_type = le32(attribute, 4);
    let size = (u64::from(le32(attribute, 8)) | (u64::from(le32(attribute, 12)) << 32)) as usize;
    let rest = &attribute[16..];
    match compression_type {
        1 => {
            let count = size.min(rest.len());
            Ok(rest[..count].to_vec())
        }
        3 => inflate(rest, size),
        4 => {
            let fork = resource_fork()?;
            if fork.len() < 0x108 {
                return Err(HFSPlusError::corrupt("short decmpfs resource fork"));
            }
            let data_start = be32(&fork, 0) as usize + 4;
            if data_start + 4 > fork.len() {
                return Err(HFSPlusError::corrupt("short decmpfs resource fork"));
            }
            let blocks = le32(&fork, data_start) as usize;
            let mut out: Vec<u8> = Vec::with_capacity(size);
            for block in 0..blocks {
                let entry = data_start + 4 + block * 8;
                if entry + 8 > fork.len() {
                    return Err(HFSPlusError::corrupt(
                        "decmpfs block past the resource fork's end",
                    ));
                }
                let offset = data_start + le32(&fork, entry) as usize;
                let length = le32(&fork, entry + 4) as usize;
                if offset + length > fork.len() {
                    return Err(HFSPlusError::corrupt(
                        "decmpfs block past the resource fork's end",
                    ));
                }
                let expected = BLOCK_SIZE.min(size.saturating_sub(out.len()));
                out.extend_from_slice(&inflate(&fork[offset..offset + length], expected)?);
            }
            if out.len() != size {
                return Err(HFSPlusError::corrupt(format!(
                    "decmpfs file decompressed to {} of {} bytes",
                    out.len(),
                    size
                )));
            }
            Ok(out)
        }
        other => Err(HFSPlusError::unsupported(format!(
            "decmpfs compression type {other}"
        ))),
    }
}

/// One zlib stream, or, marked by a leading 0xFF, stored bytes.
fn inflate(bytes: &[u8], expected: usize) -> Result<Vec<u8>, HFSPlusError> {
    let Some(&first) = bytes.first() else {
        return Ok(Vec::new());
    };
    if first == 0xFF {
        return Ok(bytes[1..].iter().take(expected).copied().collect());
    }
    if bytes.len() <= 2 || expected == 0 {
        return Ok(Vec::new());
    }
    let mut out = vec![0u8; expected];
    let status = brighton_compression::inflate_raw(&bytes[2..], &mut out);
    if status != 0 {
        return Err(HFSPlusError::corrupt(format!(
            "zlib block inflated incorrectly (expected {expected} bytes)"
        )));
    }
    Ok(out)
}
