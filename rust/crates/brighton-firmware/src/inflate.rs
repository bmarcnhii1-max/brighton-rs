//! Raw deflate inflation wrapper (port of `BrightonInflate.swift`).

use crate::hfs::HFSPlusError;

pub const MAXIMUM_INFLATED_BYTES: usize = 128 << 20;

/// Inflates a raw deflate block to exactly `expected` bytes.
pub fn raw(bytes: &[u8], expected: usize) -> Result<Vec<u8>, HFSPlusError> {
    if expected == 0 || expected > MAXIMUM_INFLATED_BYTES {
        return Err(HFSPlusError::corrupt("invalid inflated block size"));
    }
    let mut output = vec![0u8; expected];
    let status = brighton_compression::inflate_raw(bytes, &mut output);
    if status != 0 {
        return Err(HFSPlusError::corrupt(
            "deflate block is malformed or has the wrong size",
        ));
    }
    Ok(output)
}
