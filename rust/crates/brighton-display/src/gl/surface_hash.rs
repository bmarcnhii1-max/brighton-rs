//! IOSurface change hash ported from `BrightonSurfaceHash.swift`.
//!
//! Four independent lanes of 8-byte words; the value depends only on the bytes
//! and their count, never on where `update` calls split them.

pub struct BrightonSurfaceHash {
    lanes: [u64; 4],
    pending: [u8; 32],
    pending_count: usize,
}

impl BrightonSurfaceHash {
    const PRIME: u64 = 0x0000_0100_0000_01B3;
    const BASIS: u64 = 0xCBF2_9CE4_8422_2325;
    const SPREAD: u64 = 0x9E37_79B9_7F4A_7C15;
    const BLOCK: usize = 32;

    /// `length` is the number of bytes the whole surface holds, so equal
    /// prefixes of different surfaces differ.
    pub fn new(length: usize) -> Self {
        let start = Self::BASIS ^ length as u64;
        Self {
            lanes: [
                start,
                start.wrapping_add(Self::SPREAD),
                start.wrapping_add(2u64.wrapping_mul(Self::SPREAD)),
                start.wrapping_add(3u64.wrapping_mul(Self::SPREAD)),
            ],
            pending: [0; Self::BLOCK],
            pending_count: 0,
        }
    }

    #[inline(always)]
    fn mix(hash: u64, word: u64) -> u64 {
        let product = (hash ^ word).wrapping_mul(Self::PRIME);
        product ^ (product >> 29)
    }

    #[inline(always)]
    fn consume(&mut self, bytes: &[u8]) {
        for lane in 0..4 {
            let offset = lane * 8;
            let word = u64::from_le_bytes([
                bytes[offset],
                bytes[offset + 1],
                bytes[offset + 2],
                bytes[offset + 3],
                bytes[offset + 4],
                bytes[offset + 5],
                bytes[offset + 6],
                bytes[offset + 7],
            ]);
            self.lanes[lane] = Self::mix(self.lanes[lane], word);
        }
    }

    pub fn update(&mut self, bytes: &[u8]) {
        if bytes.is_empty() {
            return;
        }
        let mut offset = 0usize;
        if self.pending_count > 0 {
            let take = (Self::BLOCK - self.pending_count).min(bytes.len());
            self.pending[self.pending_count..self.pending_count + take]
                .copy_from_slice(&bytes[..take]);
            self.pending_count += take;
            offset = take;
            if self.pending_count != Self::BLOCK {
                return;
            }
            let full = self.pending;
            self.consume(&full);
            self.pending_count = 0;
        }
        while offset + Self::BLOCK <= bytes.len() {
            self.consume(&bytes[offset..offset + Self::BLOCK]);
            offset += Self::BLOCK;
        }
        let rest = bytes.len() - offset;
        if rest > 0 {
            self.pending[..rest].copy_from_slice(&bytes[offset..]);
            self.pending_count = rest;
        }
    }

    /// The hash of everything given to `update`; the hasher can go on
    /// afterwards.
    pub fn value(&self) -> u64 {
        let mut tail = self.lanes[0];
        for index in 0..self.pending_count {
            tail = (tail ^ u64::from(self.pending[index])).wrapping_mul(Self::PRIME);
        }
        Self::mix(
            Self::mix(Self::mix(tail, self.lanes[1]), self.lanes[2]),
            self.lanes[3],
        )
    }
}

/// Hash a byte slice as one surface (the driver's fingerprint helper).
pub fn fingerprint_of_bytes(pixels: &[u8]) -> u64 {
    let mut hasher = BrightonSurfaceHash::new(pixels.len());
    hasher.update(pixels);
    hasher.value()
}
