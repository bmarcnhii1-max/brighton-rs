use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use brighton_firmware::{FirmwareParsingError, ZipArchiveReader};

struct PendingEntry {
    name: String,
    data: Vec<u8>,
    compressed: Option<Vec<u8>>,
}

fn stored(name: &str, data: &[u8]) -> PendingEntry {
    PendingEntry {
        name: name.into(),
        data: data.to_vec(),
        compressed: None,
    }
}

fn deflated(name: &str, data: &[u8], compressed: &[u8]) -> PendingEntry {
    PendingEntry {
        name: name.into(),
        data: data.to_vec(),
        compressed: Some(compressed.to_vec()),
    }
}

fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &byte in data {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            crc = if crc & 1 != 0 {
                (crc >> 1) ^ 0xEDB8_8320
            } else {
                crc >> 1
            };
        }
    }
    crc ^ 0xFFFF_FFFF
}

fn append_u16(out: &mut Vec<u8>, value: u16) {
    out.extend_from_slice(&value.to_le_bytes());
}

fn append_u32(out: &mut Vec<u8>, value: u32) {
    out.extend_from_slice(&value.to_le_bytes());
}

fn build_zip(entries: &[PendingEntry]) -> Vec<u8> {
    let mut output = Vec::new();
    let mut central: Vec<(Vec<u8>, u32, u32, u32, u16, u32)> = Vec::new();
    for entry in entries {
        let name = entry.name.as_bytes().to_vec();
        let crc = crc32(&entry.data);
        let method: u16 = if entry.compressed.is_some() { 8 } else { 0 };
        let payload = entry.compressed.as_deref().unwrap_or(&entry.data);
        let local_offset = output.len() as u32;
        output.extend_from_slice(&0x0403_4B50u32.to_le_bytes());
        append_u16(&mut output, 20);
        append_u16(&mut output, 0);
        append_u16(&mut output, method);
        append_u16(&mut output, 0);
        append_u16(&mut output, 0);
        append_u32(&mut output, crc);
        append_u32(&mut output, payload.len() as u32);
        append_u32(&mut output, entry.data.len() as u32);
        append_u16(&mut output, name.len() as u16);
        append_u16(&mut output, 0);
        output.extend_from_slice(&name);
        output.extend_from_slice(payload);
        central.push((
            name,
            crc,
            payload.len() as u32,
            entry.data.len() as u32,
            method,
            local_offset,
        ));
    }
    let central_start = output.len() as u32;
    for (name, crc, compressed_size, uncompressed_size, method, local_offset) in &central {
        output.extend_from_slice(&0x0201_4B50u32.to_le_bytes());
        append_u16(&mut output, 20);
        append_u16(&mut output, 20);
        append_u16(&mut output, 0);
        append_u16(&mut output, *method);
        append_u16(&mut output, 0);
        append_u16(&mut output, 0);
        append_u32(&mut output, *crc);
        append_u32(&mut output, *compressed_size);
        append_u32(&mut output, *uncompressed_size);
        append_u16(&mut output, name.len() as u16);
        append_u16(&mut output, 0);
        append_u16(&mut output, 0);
        append_u16(&mut output, 0);
        append_u16(&mut output, 0);
        append_u32(&mut output, 0);
        append_u32(&mut output, *local_offset);
        output.extend_from_slice(name);
    }
    let central_size = output.len() as u32 - central_start;
    output.extend_from_slice(&0x0605_4B50u32.to_le_bytes());
    append_u16(&mut output, 0);
    append_u16(&mut output, 0);
    append_u16(&mut output, central.len() as u16);
    append_u16(&mut output, central.len() as u16);
    append_u32(&mut output, central_size);
    append_u32(&mut output, central_start);
    append_u16(&mut output, 0);
    output
}

fn temp_file(name: &str, data: &[u8]) -> PathBuf {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let mut path = std::env::temp_dir();
    path.push(format!(
        "brighton-zip-test-{}-{}-{}",
        std::process::id(),
        COUNTER.fetch_add(1, Ordering::Relaxed),
        name
    ));
    std::fs::write(&path, data).unwrap();
    path
}

fn hex_bytes(hex: &str) -> Vec<u8> {
    (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
        .collect()
}

#[test]
fn reads_stored_entry() {
    let zip = build_zip(&[stored("greeting.txt", b"Hello, Brighton.")]);
    let path = temp_file("stored.zip", &zip);
    let mut reader = ZipArchiveReader::open(&path).unwrap();
    let entry = reader.entry("greeting.txt").unwrap().clone();
    assert_eq!(entry.compression_method, 0);
    assert_eq!(reader.data_for(&entry).unwrap(), b"Hello, Brighton.");
    std::fs::remove_file(path).ok();
}

#[test]
fn reads_deflate_compressed_entry() {
    let payload = format!("{}{}", "Z".repeat(4096), "compressible content repeats repeats repeats");
    let compressed = hex_bytes("edc5bb0900201044c156aceb32950d047f78d73fe696206f9231030000000000bfab6bec23f756ba525d3334231d6de5f0f70b");
    let zip = build_zip(&[deflated("payload.bin", payload.as_bytes(), &compressed)]);
    let path = temp_file("deflate.zip", &zip);
    let mut reader = ZipArchiveReader::open(&path).unwrap();
    let entry = reader.entry("payload.bin").unwrap().clone();
    assert_eq!(entry.compression_method, 8);
    assert_eq!(reader.data_for(&entry).unwrap(), payload.as_bytes());
    std::fs::remove_file(path).ok();
}

#[test]
fn reads_multiple_entries_independently() {
    let compressed = hex_bytes("2b4e4dcecf4bd151485448ca2c51c8c9cf4b4f2d0200");
    let zip = build_zip(&[
        stored("a.txt", b"first"),
        deflated("b.txt", b"second, a bit longer", &compressed),
    ]);
    let path = temp_file("multiple.zip", &zip);
    let mut reader = ZipArchiveReader::open(&path).unwrap();
    assert_eq!(reader.entries().len(), 2);
    let a = reader.entry("a.txt").unwrap().clone();
    let b = reader.entry("b.txt").unwrap().clone();
    assert_eq!(reader.data_for(&a).unwrap(), b"first");
    assert_eq!(reader.data_for(&b).unwrap(), b"second, a bit longer");
    std::fs::remove_file(path).ok();
}

#[test]
fn missing_entry_returns_none() {
    let zip = build_zip(&[stored("present.txt", b"x")]);
    let path = temp_file("missing.zip", &zip);
    let reader = ZipArchiveReader::open(&path).unwrap();
    assert!(reader.entry("missing.txt").is_none());
    std::fs::remove_file(path).ok();
}

#[test]
fn non_zip_file_is_rejected() {
    let path = temp_file("not-a-zip.ipsw", b"this is definitely not a zip file");
    let result = ZipArchiveReader::open(&path);
    assert!(matches!(result, Err(FirmwareParsingError::NotAZipArchive)));
    std::fs::remove_file(path).ok();
}

#[test]
fn directory_entries_are_recognized() {
    let zip = build_zip(&[stored("folder/", b"")]);
    let path = temp_file("directory.zip", &zip);
    let reader = ZipArchiveReader::open(&path).unwrap();
    assert!(reader.entry("folder/").unwrap().is_directory());
    std::fs::remove_file(path).ok();
}
