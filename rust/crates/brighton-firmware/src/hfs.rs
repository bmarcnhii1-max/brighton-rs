//! Shared HFS+ volume types ported from `HFSPlusVolume.swift` (the subset
//! needed by the journal, decmpfs and code-signature modules).

use std::fmt;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

/// Random access to the bytes of a volume, by byte offset from its start.
pub trait VolumeByteSource {
    fn read_bytes(&mut self, count: usize, at: u64) -> Result<Vec<u8>, HFSPlusError>;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HFSPlusError {
    NotHFSPlus,
    Corrupt(String),
    Unsupported(String),
    MissingPath(String),
}

impl HFSPlusError {
    pub fn corrupt(what: impl Into<String>) -> Self {
        Self::Corrupt(what.into())
    }

    pub fn unsupported(what: impl Into<String>) -> Self {
        Self::Unsupported(what.into())
    }
}

impl fmt::Display for HFSPlusError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotHFSPlus => write!(f, "not an HFS+ volume"),
            Self::Corrupt(what) => write!(f, "corrupt HFS+ volume: {what}"),
            Self::Unsupported(what) => write!(f, "unsupported HFS+ feature: {what}"),
            Self::MissingPath(path) => write!(f, "no such path in the volume: {path}"),
        }
    }
}

impl std::error::Error for HFSPlusError {}

pub fn be16(bytes: &[u8], offset: usize) -> u16 {
    u16::from_be_bytes([bytes[offset], bytes[offset + 1]])
}

pub fn be32(bytes: &[u8], offset: usize) -> u32 {
    u32::from_be_bytes([
        bytes[offset],
        bytes[offset + 1],
        bytes[offset + 2],
        bytes[offset + 3],
    ])
}

pub fn be64(bytes: &[u8], offset: usize) -> u64 {
    u64::from_be_bytes([
        bytes[offset],
        bytes[offset + 1],
        bytes[offset + 2],
        bytes[offset + 3],
        bytes[offset + 4],
        bytes[offset + 5],
        bytes[offset + 6],
        bytes[offset + 7],
    ])
}

pub fn put_be16(bytes: &mut [u8], offset: usize, value: u16) {
    bytes[offset..offset + 2].copy_from_slice(&value.to_be_bytes());
}

pub fn put_be32(bytes: &mut [u8], offset: usize, value: u32) {
    bytes[offset..offset + 4].copy_from_slice(&value.to_be_bytes());
}

pub fn put_be64(bytes: &mut [u8], offset: usize, value: u64) {
    bytes[offset..offset + 8].copy_from_slice(&value.to_be_bytes());
}

/// The volume header at byte 1024 (TN1150), as raw bytes with accessors.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HFSPlusVolumeHeader {
    pub bytes: Vec<u8>,
}

impl HFSPlusVolumeHeader {
    pub const OFFSET: u64 = 1024;
    pub const BYTE_COUNT: usize = 512;
    pub const SIGNATURE_HFS_PLUS: u16 = 0x482B; // "H+"
    pub const SIGNATURE_HFSX: u16 = 0x4858; // "HX"
    pub const JOURNALED_ATTRIBUTE: u32 = 1 << 13;
    pub const UNMOUNTED_ATTRIBUTE: u32 = 1 << 8;
    pub const INCONSISTENT_ATTRIBUTE: u32 = 1 << 11;

    pub fn new(bytes: Vec<u8>) -> Self {
        Self { bytes }
    }

    pub fn signature(&self) -> u16 {
        be16(&self.bytes, 0)
    }

    pub fn attributes(&self) -> u32 {
        be32(&self.bytes, 4)
    }

    pub fn set_attributes(&mut self, value: u32) {
        put_be32(&mut self.bytes, 4, value);
    }

    pub fn modify_date(&self) -> u32 {
        be32(&self.bytes, 16)
    }

    pub fn block_size(&self) -> u32 {
        be32(&self.bytes, 40)
    }

    pub fn total_blocks(&self) -> u32 {
        be32(&self.bytes, 44)
    }

    pub fn free_blocks(&self) -> u32 {
        be32(&self.bytes, 48)
    }

    pub fn next_catalog_id(&self) -> u32 {
        be32(&self.bytes, 64)
    }

    pub fn set_next_catalog_id(&mut self, value: u32) {
        put_be32(&mut self.bytes, 64, value);
    }

    pub fn allocation_file(&self) -> HFSPlusForkData {
        HFSPlusForkData::from_bytes(&self.bytes, 112)
    }

    pub fn extents_file(&self) -> HFSPlusForkData {
        HFSPlusForkData::from_bytes(&self.bytes, 192)
    }

    pub fn catalog_file(&self) -> HFSPlusForkData {
        HFSPlusForkData::from_bytes(&self.bytes, 272)
    }

    pub fn attributes_file(&self) -> HFSPlusForkData {
        HFSPlusForkData::from_bytes(&self.bytes, 352)
    }
}

/// An HFS+ extent descriptor: a run of allocation blocks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct HFSPlusExtent {
    pub start_block: u32,
    pub block_count: u32,
}

/// \`HFSPlusForkData\`: a fork's size and its first eight extents (80 bytes on disk).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HFSPlusForkData {
    pub logical_size: u64,
    pub clump_size: u32,
    pub total_blocks: u32,
    pub extents: [HFSPlusExtent; 8],
}

impl Default for HFSPlusForkData {
    fn default() -> Self {
        Self {
            logical_size: 0,
            clump_size: 0,
            total_blocks: 0,
            extents: [HFSPlusExtent::default(); 8],
        }
    }
}

impl HFSPlusForkData {
    pub const BYTE_COUNT: usize = 80;

    pub fn from_bytes(bytes: &[u8], at: usize) -> Self {
        let mut extents = [HFSPlusExtent::default(); 8];
        for (index, extent) in extents.iter_mut().enumerate() {
            *extent = HFSPlusExtent {
                start_block: be32(bytes, at + 16 + index * 8),
                block_count: be32(bytes, at + 20 + index * 8),
            };
        }
        Self {
            logical_size: be64(bytes, at),
            clump_size: be32(bytes, at + 8),
            total_blocks: be32(bytes, at + 12),
            extents,
        }
    }

    pub fn write(&self, bytes: &mut [u8], at: usize) {
        put_be64(bytes, at, self.logical_size);
        put_be32(bytes, at + 8, self.clump_size);
        put_be32(bytes, at + 12, self.total_blocks);
        for (index, extent) in self.extents.iter().enumerate() {
            put_be32(bytes, at + 16 + index * 8, extent.start_block);
            put_be32(bytes, at + 20 + index * 8, extent.block_count);
        }
    }

    pub fn contiguous(
        logical_size: u64,
        start_block: u32,
        block_count: u32,
        clump_size: u32,
    ) -> Self {
        let mut fork = Self::default();
        fork.logical_size = logical_size;
        fork.clump_size = clump_size;
        fork.total_blocks = block_count;
        if block_count > 0 {
            fork.extents[0] = HFSPlusExtent {
                start_block,
                block_count,
            };
        }
        fork
    }
}

/// A file read through standard I/O as a volume byte source.
pub struct FileVolumeSource {
    file: File,
    pub size: u64,
}

impl FileVolumeSource {
    pub fn open(path: impl AsRef<Path>) -> std::io::Result<Self> {
        let file = File::open(path)?;
        let size = file.metadata()?.len();
        Ok(Self { file, size })
    }
}

impl VolumeByteSource for FileVolumeSource {
    fn read_bytes(&mut self, count: usize, at: u64) -> Result<Vec<u8>, HFSPlusError> {
        if at > self.size || count as u64 > self.size - at {
            return Err(HFSPlusError::corrupt(format!(
                "read past the end of the image at {at}"
            )));
        }
        let mut bytes = vec![0u8; count];
        self.file
            .seek(SeekFrom::Start(at))
            .map_err(|error| HFSPlusError::corrupt(error.to_string()))?;
        self.file
            .read_exact(&mut bytes)
            .map_err(|error| HFSPlusError::corrupt(error.to_string()))?;
        Ok(bytes)
    }
}
