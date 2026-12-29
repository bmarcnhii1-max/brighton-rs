//! UDIF (\`.dmg\`) disk image reader and encrcdsa stream decryptor, ported
//! from \`UDIFDiskImage.swift\`.

use std::fmt;
use std::path::Path;

use crate::hfs::{be32, be64, FileVolumeSource, HFSPlusError, VolumeByteSource};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DiskImageError {
    NotUdif,
    NoHfsPartition,
    UnsupportedChunk(u32),
    Corrupt(String),
}

impl DiskImageError {
    fn corrupt(what: impl Into<String>) -> Self {
        Self::Corrupt(what.into())
    }
}

impl fmt::Display for DiskImageError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotUdif => write!(f, "not a UDIF disk image"),
            Self::NoHfsPartition => write!(f, "the disk image has no HFS partition"),
            Self::UnsupportedChunk(chunk) => {
                write!(f, "unsupported disk image chunk type 0x{chunk:08x}")
            }
            Self::Corrupt(what) => write!(f, "corrupt disk image: {what}"),
        }
    }
}

impl std::error::Error for DiskImageError {}

fn base64_decode(text: &str) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let mut buffer: u32 = 0;
    let mut bits: u32 = 0;
    for byte in text.bytes() {
        let value = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' | b'\n' | b'\r' | b' ' | b'\t' => continue,
            _ => return None,
        };
        buffer = (buffer << 6) | u32::from(value);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((buffer >> bits) as u8);
        }
    }
    Some(out)
}

fn extract_tag_value(dict: &str, key: &str, tag: &str) -> Option<String> {
    let key_marker = format!("<key>{key}</key>");
    let position = dict.find(&key_marker)?;
    let after = &dict[position + key_marker.len()..];
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let start = after.find(&open)? + open.len();
    let end = after[start..].find(&close)? + start;
    Some(after[start..end].to_string())
}

fn parse_blkx_entries(xml: &[u8]) -> Result<Vec<(String, Vec<u8>)>, DiskImageError> {
    let text = String::from_utf8_lossy(xml);
    let key_marker = "<key>blkx</key>";
    let key_position = text
        .find(key_marker)
        .ok_or_else(|| DiskImageError::corrupt("no blkx table"))?;
    let after_key = &text[key_position + key_marker.len()..];
    let array_start = after_key
        .find("<array>")
        .ok_or_else(|| DiskImageError::corrupt("no blkx table"))?;
    let after_array = &after_key[array_start + "<array>".len()..];
    let array_end = after_array
        .find("</array>")
        .ok_or_else(|| DiskImageError::corrupt("no blkx table"))?;
    let mut rest = &after_array[..array_end];
    let mut entries = Vec::new();
    while let Some(dict_start) = rest.find("<dict>") {
        let after_dict = &rest[dict_start + "<dict>".len()..];
        let Some(dict_end) = after_dict.find("</dict>") else {
            break;
        };
        let dict = &after_dict[..dict_end];
        rest = &after_dict[dict_end + "</dict>".len()..];
        let name = extract_tag_value(dict, "Name", "string").unwrap_or_default();
        let data_text = extract_tag_value(dict, "Data", "data")
            .ok_or_else(|| DiskImageError::corrupt("no blkx table"))?;
        let data = base64_decode(&data_text)
            .ok_or_else(|| DiskImageError::corrupt("bad blkx data"))?;
        entries.push((name, data));
    }
    if entries.is_empty() {
        return Err(DiskImageError::corrupt("no blkx table"));
    }
    Ok(entries)
}

pub struct Chunk {
    pub chunk_type: u32,
    pub first_sector: u64,
    pub sector_count: u64,
    pub data_offset: u64,
    pub data_length: u64,
}

/// Reads one partition of a UDIF (.dmg) disk image as a flat run of bytes.
pub struct UdifDiskImage {
    source: FileVolumeSource,
    chunks: Vec<Chunk>,
    pub partition_name: String,
    /// The partition's size in bytes.
    pub length: u64,
    cache: Vec<(usize, Vec<u8>)>,
}

impl UdifDiskImage {
    pub const SECTOR_SIZE: u64 = 512;
    pub const ZLIB_CHUNK: u32 = 0x8000_0005;
    pub const RAW_CHUNK: u32 = 0x0000_0001;
    pub const ZERO_CHUNKS: [u32; 2] = [0x0000_0000, 0x0000_0002];
    pub const COMMENT_CHUNK: u32 = 0x7FFF_FFFE;
    pub const TERMINATOR_CHUNK: u32 = 0xFFFF_FFFF;

    pub fn open(
        path: impl AsRef<Path>,
        wanted: &str,
    ) -> Result<Self, DiskImageError> {
        let mut source =
            FileVolumeSource::open(path).map_err(|error| DiskImageError::corrupt(error.to_string()))?;
        let file_size = source.size;
        if file_size < 512 {
            return Err(DiskImageError::NotUdif);
        }
        let trailer = source
            .read_bytes(512, file_size - 512)
            .map_err(|error| DiskImageError::corrupt(error.to_string()))?;
        if !trailer.starts_with(b"koly") {
            return Err(DiskImageError::NotUdif);
        }
        let data_fork_offset = be64(&trailer, 24);
        let xml_offset = be64(&trailer, 0xD8);
        let xml_length = be64(&trailer, 0xE0);
        if xml_offset > file_size
            || xml_length > file_size - xml_offset
            || xml_length > usize::MAX as u64
        {
            return Err(DiskImageError::corrupt("plist outside the file"));
        }
        let xml = source
            .read_bytes(xml_length as usize, xml_offset)
            .map_err(|error| DiskImageError::corrupt(error.to_string()))?;
        let entries = parse_blkx_entries(&xml)?;
        let (partition_name, table) = entries
            .iter()
            .find(|(name, _)| name.contains(wanted))
            .cloned()
            .ok_or(DiskImageError::NoHfsPartition)?;
        let mish = table;
        if mish.len() < 204 || !mish.starts_with(b"mish") {
            return Err(DiskImageError::corrupt("bad mish header"));
        }
        let partition_sectors = be64(&mish, 16);
        let chunk_data_offset = be64(&mish, 24);
        let count = be32(&mish, 200) as usize;
        if mish.len() < 204 + count * 40 {
            return Err(DiskImageError::corrupt("truncated chunk table"));
        }
        let mut chunks = Vec::new();
        for index in 0..count {
            let offset = 204 + index * 40;
            let chunk_type = be32(&mish, offset);
            if chunk_type == Self::COMMENT_CHUNK || chunk_type == Self::TERMINATOR_CHUNK {
                continue;
            }
            chunks.push(Chunk {
                chunk_type,
                first_sector: be64(&mish, offset + 8),
                sector_count: be64(&mish, offset + 16),
                data_offset: data_fork_offset + chunk_data_offset + be64(&mish, offset + 24),
                data_length: be64(&mish, offset + 32),
            });
        }
        chunks.sort_by_key(|chunk| chunk.first_sector);
        Ok(Self {
            source,
            chunks,
            partition_name,
            length: partition_sectors * Self::SECTOR_SIZE,
            cache: Vec::new(),
        })
    }

    pub fn read_bytes(&mut self, count: usize, at: u64) -> Result<Vec<u8>, DiskImageError> {
        let end = at
            .checked_add(count as u64)
            .filter(|end| *end <= self.length)
            .ok_or_else(|| DiskImageError::corrupt("read past the partition's end"))?;
        let mut out = Vec::with_capacity(count);
        let mut position = at;
        while position < end {
            let sector = position / Self::SECTOR_SIZE;
            let index = self
                .chunk_index(sector)
                .ok_or_else(|| DiskImageError::corrupt(format!("no chunk covers sector {sector}")))?;
            let chunk_start = self.chunks[index].first_sector * Self::SECTOR_SIZE;
            let chunk_end =
                chunk_start + self.chunks[index].sector_count * Self::SECTOR_SIZE;
            let chunk_type = self.chunks[index].chunk_type;
            let take = end.min(chunk_end) - position;
            if Self::ZERO_CHUNKS.contains(&chunk_type) {
                out.extend(std::iter::repeat_n(0u8, take as usize));
            } else {
                let bytes = self.decoded(index)?;
                let from = (position - chunk_start) as usize;
                let to = from + take as usize;
                if to > bytes.len() {
                    return Err(DiskImageError::corrupt("chunk shorter than its sectors"));
                }
                out.extend_from_slice(&bytes[from..to]);
            }
            position += take;
        }
        Ok(out)
    }

    fn chunk_index(&self, sector: u64) -> Option<usize> {
        if self.chunks.is_empty() {
            return None;
        }
        let mut low: isize = 0;
        let mut high: isize = self.chunks.len() as isize - 1;
        while low <= high {
            let mid = ((low + high) / 2) as usize;
            let chunk = &self.chunks[mid];
            if sector < chunk.first_sector {
                high = mid as isize - 1;
            } else if sector >= chunk.first_sector + chunk.sector_count {
                low = mid as isize + 1;
            } else {
                return Some(mid);
            }
        }
        None
    }

    fn decoded(&mut self, index: usize) -> Result<Vec<u8>, DiskImageError> {
        if let Some(hit) = self.cache.iter().position(|(entry, _)| *entry == index) {
            let entry = self.cache.remove(hit);
            let bytes = entry.1.clone();
            self.cache.push(entry);
            return Ok(bytes);
        }
        let chunk_type = self.chunks[index].chunk_type;
        let sector_count = self.chunks[index].sector_count;
        let data_offset = self.chunks[index].data_offset;
        let data_length = self.chunks[index].data_length;
        let size = (sector_count * Self::SECTOR_SIZE) as usize;
        let stored = self
            .source
            .read_bytes(data_length as usize, data_offset)
            .map_err(|error| DiskImageError::corrupt(error.to_string()))?;
        let bytes = match chunk_type {
            Self::RAW_CHUNK => {
                if stored.len() < size {
                    return Err(DiskImageError::corrupt("short raw chunk"));
                }
                stored[..size].to_vec()
            }
            Self::ZLIB_CHUNK => {
                if stored.len() <= 2 {
                    return Err(DiskImageError::corrupt("empty zlib chunk"));
                }
                let mut output = vec![0u8; size];
                if brighton_compression::inflate_raw(&stored[2..], &mut output) != 0 {
                    return Err(DiskImageError::corrupt(format!(
                        "zlib chunk {index} inflated incorrectly"
                    )));
                }
                output
            }
            other => return Err(DiskImageError::UnsupportedChunk(other)),
        };
        self.cache.push((index, bytes.clone()));
        if self.cache.len() > 8 {
            self.cache.remove(0);
        }
        Ok(bytes)
    }
}

impl VolumeByteSource for UdifDiskImage {
    fn read_bytes(&mut self, count: usize, at: u64) -> Result<Vec<u8>, HFSPlusError> {
        UdifDiskImage::read_bytes(self, count, at)
            .map_err(|error| HFSPlusError::corrupt(error.to_string()))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DecryptError {
    NotEncrypted,
    BadKey,
    CryptoFailed(i32),
}

impl fmt::Display for DecryptError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotEncrypted => write!(f, "not an encrcdsa image"),
            Self::BadKey => write!(f, "bad key"),
            Self::CryptoFailed(status) => write!(f, "crypto failed with status {status}"),
        }
    }
}

impl std::error::Error for DecryptError {}

/// Decrypts an \`encrcdsa\` (version 2) encrypted disk image as a stream: the
/// key is 16-byte AES-128 + 20-byte HMAC-SHA1; each block is AES-128-CBC with
/// the IV the first 16 bytes of HMAC-SHA1(hmacKey, big-endian block number).
pub struct EncryptedDiskImageDecryptor<F: FnMut(&[u8]) -> Result<(), DecryptError>> {
    aes_key: [u8; 16],
    hmac_key: [u8; 20],
    output: F,
    pending: Vec<u8>,
    consumed: u64,
    header_parsed: bool,
    block_size: usize,
    data_offset: u64,
    remaining: u64,
    block_number: u32,
}

impl<F: FnMut(&[u8]) -> Result<(), DecryptError>> EncryptedDiskImageDecryptor<F> {
    pub fn new(key: &[u8], output: F) -> Result<Self, DecryptError> {
        if key.len() != 36 {
            return Err(DecryptError::BadKey);
        }
        let mut aes_key = [0u8; 16];
        let mut hmac_key = [0u8; 20];
        aes_key.copy_from_slice(&key[..16]);
        hmac_key.copy_from_slice(&key[16..36]);
        Ok(Self {
            aes_key,
            hmac_key,
            output,
            pending: Vec::new(),
            consumed: 0,
            header_parsed: false,
            block_size: 0,
            data_offset: 0,
            remaining: 0,
            block_number: 0,
        })
    }

    pub fn feed(&mut self, bytes: &[u8]) -> Result<(), DecryptError> {
        if bytes.len() > 1 << 20 {
            return Err(DecryptError::NotEncrypted);
        }
        self.pending.extend_from_slice(bytes);
        if !self.header_parsed {
            if self.pending.len() < 72 {
                return Ok(());
            }
            if !self.pending.starts_with(b"encrcdsa") || be32(&self.pending, 8) != 2 {
                return Err(DecryptError::NotEncrypted);
            }
            self.block_size = be32(&self.pending, 52) as usize;
            self.remaining = be64(&self.pending, 56);
            self.data_offset = be64(&self.pending, 64);
            if !(16..=1 << 20).contains(&self.block_size)
                || self.block_size % 16 != 0
                || self.remaining == 0
                || self.remaining > 2 << 30
                || !(72..=1 << 20).contains(&self.data_offset)
            {
                return Err(DecryptError::NotEncrypted);
            }
            self.header_parsed = true;
        }
        if self.consumed < self.data_offset {
            let skip = (self.pending.len() as u64).min(self.data_offset - self.consumed) as usize;
            self.pending.drain(..skip);
            self.consumed += skip as u64;
            if self.consumed < self.data_offset {
                return Ok(());
            }
        }
        let whole_blocks = self.pending.len() / self.block_size;
        if whole_blocks == 0 || self.remaining == 0 {
            return Ok(());
        }
        let mut plain = vec![0u8; whole_blocks * self.block_size];
        for block in 0..whole_blocks {
            supply_block(
                &mut self.block_number,
                &self.aes_key,
                &self.hmac_key,
                &self.pending[block * self.block_size..(block + 1) * self.block_size],
                &mut plain[block * self.block_size..(block + 1) * self.block_size],
            )?;
        }
        self.pending.drain(..whole_blocks * self.block_size);
        self.consumed += (whole_blocks * self.block_size) as u64;
        let take = (plain.len() as u64).min(self.remaining) as usize;
        self.remaining -= take as u64;
        if take == plain.len() {
            (self.output)(&plain)
        } else {
            (self.output)(&plain[..take])
        }
    }

    pub fn is_complete(&self) -> bool {
        self.header_parsed && self.remaining == 0
    }
}

fn supply_block(
    block_number: &mut u32,
    aes_key: &[u8; 16],
    hmac_key: &[u8; 20],
    cipher: &[u8],
    plain: &mut [u8],
) -> Result<(), DecryptError> {
    let number = block_number.to_be_bytes();
    *block_number = block_number.wrapping_add(1);
    let mac = brighton_crypto::hmac_sha1(&number, hmac_key)
        .map_err(|_| DecryptError::CryptoFailed(-1))?;
    let decoded = brighton_crypto::aes_crypt_vec(cipher, aes_key, &mac[..16], false, true)
        .map_err(|status| DecryptError::CryptoFailed(status as i32))?;
    plain.copy_from_slice(&decoded);
    Ok(())
}
