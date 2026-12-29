use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

use crate::FirmwareParsingError;

const END_OF_CENTRAL_DIRECTORY_SIGNATURE: u32 = 0x0605_4B50;
const CENTRAL_DIRECTORY_HEADER_SIGNATURE: u32 = 0x0201_4B50;
const LOCAL_FILE_HEADER_SIGNATURE: u32 = 0x0403_4B50;

fn read_u16_le(data: &[u8], offset: usize) -> u16 {
    u16::from_le_bytes([data[offset], data[offset + 1]])
}

fn read_u32_le(data: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes([
        data[offset],
        data[offset + 1],
        data[offset + 2],
        data[offset + 3],
    ])
}

fn unreadable(error: std::io::Error) -> FirmwareParsingError {
    FirmwareParsingError::UnreadableFile(error.to_string())
}

/// One file entry from a ZIP central directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ZipEntry {
    pub name: String,
    pub compression_method: u16,
    pub general_purpose_flags: u16,
    pub compressed_size: u64,
    pub uncompressed_size: u64,
    pub local_header_offset: u64,
    pub crc32: u32,
    /// Unix permission/type bits from the central-directory external attributes
    pub unix_mode: u16,
}

impl ZipEntry {
    pub fn is_directory(&self) -> bool {
        self.name.ends_with('/') || self.unix_mode & 0o170000 == 0o040000
    }
}

/// Reads the central directory of a ZIP archive and extracts individual
/// entries on demand, without loading the whole archive into memory.
pub struct ZipArchiveReader {
    file: File,
    entries: Vec<ZipEntry>,
}

impl ZipArchiveReader {
    pub fn open(path: impl AsRef<Path>) -> Result<Self, FirmwareParsingError> {
        let mut file = File::open(path).map_err(unreadable)?;
        let length = file.metadata().map_err(unreadable)?.len();
        let entries = Self::read_central_directory(&mut file, length)?;
        Ok(Self { file, entries })
    }

    pub fn entries(&self) -> &[ZipEntry] {
        &self.entries
    }

    pub fn entry(&self, name: &str) -> Option<&ZipEntry> {
        self.entries.iter().find(|entry| entry.name == name)
    }

    /// Extracts and, if needed, decompresses a single entry's data.
    pub fn data_for(&mut self, entry: &ZipEntry) -> Result<Vec<u8>, FirmwareParsingError> {
        self.file
            .seek(SeekFrom::Start(entry.local_header_offset))
            .map_err(unreadable)?;
        let mut header = [0u8; 30];
        if self.file.read_exact(&mut header).is_err() {
            return Err(FirmwareParsingError::UnreadableFile(
                "file read corrupt".into(),
            ));
        }
        if read_u32_le(&header, 0) != LOCAL_FILE_HEADER_SIGNATURE {
            return Err(FirmwareParsingError::NotAZipArchive);
        }
        let name_length = u64::from(read_u16_le(&header, 26));
        let extra_length = u64::from(read_u16_le(&header, 28));
        let name_and_extra = name_length
            .checked_add(extra_length)
            .ok_or(FirmwareParsingError::NotAZipArchive)?;
        let data_offset = entry
            .local_header_offset
            .checked_add(30)
            .and_then(|value| value.checked_add(name_and_extra))
            .ok_or(FirmwareParsingError::NotAZipArchive)?;
        self.file
            .seek(SeekFrom::Start(data_offset))
            .map_err(unreadable)?;
        let compressed_size = usize::try_from(entry.compressed_size)
            .map_err(|_| FirmwareParsingError::UnsupportedZipFeature("Entry is too large.".into()))?;
        let compressed = self.read_exact(compressed_size)?;

        match entry.compression_method {
            0 => Ok(compressed),
            8 => {
                let expected = usize::try_from(entry.uncompressed_size).map_err(|_| {
                    FirmwareParsingError::UnsupportedZipFeature("Entry is too large.".into())
                })?;
                if expected == 0 {
                    return Ok(Vec::new());
                }
                let mut output = vec![0u8; expected];
                let status = brighton_compression::inflate_raw(&compressed, &mut output);
                if status != 0 {
                    return Err(FirmwareParsingError::UnsupportedZipFeature(format!(
                        "Deflate output size mismatch (expected {expected})."
                    )));
                }
                Ok(output)
            }
            method => Err(FirmwareParsingError::UnsupportedZipFeature(format!(
                "Compression method {method} is not supported."
            ))),
        }
    }

    fn read_exact(&mut self, count: usize) -> Result<Vec<u8>, FirmwareParsingError> {
        let mut data = vec![0u8; count];
        self.file.read_exact(&mut data).map_err(unreadable)?;
        Ok(data)
    }

    /// Scans backward from the end of the file for the End Of Central
    /// Directory signature (within the last ~64 KB, where it must live).
    fn read_central_directory(
        file: &mut File,
        file_length: u64,
    ) -> Result<Vec<ZipEntry>, FirmwareParsingError> {
        let search_window = file_length.min(66_000) as usize;
        let search_start = file_length - search_window as u64;
        file.seek(SeekFrom::Start(search_start)).map_err(unreadable)?;
        let mut tail = vec![0u8; search_window];
        if file.read_exact(&mut tail).is_err() {
            return Err(FirmwareParsingError::NotAZipArchive);
        }
        let signature = END_OF_CENTRAL_DIRECTORY_SIGNATURE.to_le_bytes();
        let Some(eocd_start) = tail
            .windows(4)
            .rposition(|window| window == signature)
        else {
            return Err(FirmwareParsingError::NotAZipArchive);
        };
        let eocd = &tail[eocd_start..];
        if eocd.len() < 22 {
            return Err(FirmwareParsingError::NotAZipArchive);
        }
        let total_entries = read_u16_le(eocd, 10);
        let central_directory_size = read_u32_le(eocd, 12);
        let central_directory_offset = read_u32_le(eocd, 16);
        if total_entries == 0xFFFF || central_directory_offset == 0xFFFF_FFFF {
            return Err(FirmwareParsingError::UnsupportedZipFeature(
                "This IPSW uses ZIP64, which Brighton doesn't parse yet.".into(),
            ));
        }

        file.seek(SeekFrom::Start(u64::from(central_directory_offset)))
            .map_err(unreadable)?;
        let mut directory_data = vec![0u8; central_directory_size as usize];
        if file.read_exact(&mut directory_data).is_err() {
            return Err(FirmwareParsingError::NotAZipArchive);
        }

        let mut entries: Vec<ZipEntry> = Vec::with_capacity(usize::from(total_entries));
        let mut cursor = 0usize;
        while cursor + 46 <= directory_data.len() {
            if read_u32_le(&directory_data, cursor) != CENTRAL_DIRECTORY_HEADER_SIGNATURE {
                break;
            }
            let version_made_by = read_u16_le(&directory_data, cursor + 4);
            let general_purpose_flags = read_u16_le(&directory_data, cursor + 8);
            let compression_method = read_u16_le(&directory_data, cursor + 10);
            let crc32 = read_u32_le(&directory_data, cursor + 16);
            let compressed_size = read_u32_le(&directory_data, cursor + 20);
            let uncompressed_size = read_u32_le(&directory_data, cursor + 24);
            let name_length = usize::from(read_u16_le(&directory_data, cursor + 28));
            let extra_length = usize::from(read_u16_le(&directory_data, cursor + 30));
            let comment_length = usize::from(read_u16_le(&directory_data, cursor + 32));
            let external_attributes = read_u32_le(&directory_data, cursor + 38);
            let local_header_offset = read_u32_le(&directory_data, cursor + 42);
            if compressed_size == 0xFFFF_FFFF
                || uncompressed_size == 0xFFFF_FFFF
                || local_header_offset == 0xFFFF_FFFF
            {
                return Err(FirmwareParsingError::UnsupportedZipFeature(
                    "This ZIP uses ZIP64 entry sizes or offsets.".into(),
                ));
            }
            let name_start = cursor + 46;
            let name_end = name_start
                .checked_add(name_length)
                .ok_or(FirmwareParsingError::NotAZipArchive)?;
            if name_end > directory_data.len() {
                return Err(FirmwareParsingError::NotAZipArchive);
            }
            let name = std::str::from_utf8(&directory_data[name_start..name_end])
                .map_err(|_| FirmwareParsingError::NotAZipArchive)?
                .to_string();
            entries.push(ZipEntry {
                name,
                compression_method,
                general_purpose_flags,
                compressed_size: u64::from(compressed_size),
                uncompressed_size: u64::from(uncompressed_size),
                local_header_offset: u64::from(local_header_offset),
                crc32,
                unix_mode: if (version_made_by >> 8) == 3 {
                    (external_attributes >> 16) as u16
                } else {
                    0
                },
            });
            cursor = name_end
                .checked_add(extra_length)
                .and_then(|value| value.checked_add(comment_length))
                .ok_or(FirmwareParsingError::NotAZipArchive)?;
        }
        if entries.len() != usize::from(total_entries) {
            return Err(FirmwareParsingError::NotAZipArchive);
        }
        Ok(entries)
    }
}
