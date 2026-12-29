//! UIKit `.artwork` file editing (port of `UIKitArtwork.swift`).

use std::fmt;

use crate::hfs::HFSPlusError;
use crate::rootfs::RootFilesystemBuilder;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ArtworkError {
    Malformed(String),
    MissingImage(String),
    Hfs(HFSPlusError),
}

impl fmt::Display for ArtworkError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Malformed(path) => write!(f, "malformed artwork: {path}"),
            Self::MissingImage(name) => write!(f, "missing artwork image: {name}"),
            Self::Hfs(error) => write!(f, "{error}"),
        }
    }
}

impl std::error::Error for ArtworkError {}

impl From<HFSPlusError> for ArtworkError {
    fn from(error: HFSPlusError) -> Self {
        Self::Hfs(error)
    }
}

fn word(bytes: &[u8], offset: usize) -> usize {
    u32::from_le_bytes([
        bytes[offset],
        bytes[offset + 1],
        bytes[offset + 2],
        bytes[offset + 3],
    ]) as usize
}

fn half(bytes: &[u8], offset: usize) -> usize {
    u16::from_le_bytes([bytes[offset], bytes[offset + 1]]) as usize
}

fn put(bytes: &mut [u8], offset: usize, value: usize, size: usize) {
    for index in 0..size {
        bytes[offset + index] = (value >> (8 * index)) as u8;
    }
}

/// Replaces image `image` with itself repeated out to `width` by `height`
/// pixels (whole multiples of its size).
pub fn tile(
    image: &str,
    path: &str,
    width: usize,
    height: usize,
    builder: &mut RootFilesystemBuilder,
) -> Result<(), ArtworkError> {
    let mut bytes = builder.contents(path)?;
    if bytes.len() < 8 {
        return Err(ArtworkError::Malformed(path.to_owned()));
    }
    let count = word(&bytes, 0);
    let descriptors = word(&bytes, 4);
    let names_end = 8usize
        .checked_add(count.checked_mul(4).ok_or_else(|| {
            ArtworkError::Malformed(path.to_owned())
        })?)
        .ok_or_else(|| ArtworkError::Malformed(path.to_owned()))?;
    let descriptors_end = descriptors
        .checked_add(count.checked_mul(12).ok_or_else(|| {
            ArtworkError::Malformed(path.to_owned())
        })?)
        .ok_or_else(|| ArtworkError::Malformed(path.to_owned()))?;
    if count == 0 || names_end > bytes.len() || descriptors_end > bytes.len() {
        return Err(ArtworkError::Malformed(path.to_owned()));
    }
    let mut wanted = image.as_bytes().to_vec();
    wanted.push(0);
    for index in 0..count {
        let name_offset = word(&bytes, 8 + 4 * index);
        let name_end = match name_offset.checked_add(wanted.len()) {
            Some(end) if end <= bytes.len() => end,
            _ => continue,
        };
        if bytes[name_offset..name_end] != wanted {
            continue;
        }
        let descriptor = descriptors + 12 * index;
        let tile_width = half(&bytes, descriptor + 4);
        let tile_height = half(&bytes, descriptor + 6);
        let pixels = word(&bytes, descriptor + 8);
        let tile_bytes = tile_width.checked_mul(tile_height).and_then(|value| value.checked_mul(4));
        let pixels_end = tile_bytes.and_then(|value| pixels.checked_add(value));
        if tile_width == 0
            || tile_height == 0
            || width % tile_width != 0
            || height % tile_height != 0
            || width > 0xFFFF
            || height > 0xFFFF
            || pixels_end.is_none_or(|end| end > bytes.len())
        {
            return Err(ArtworkError::Malformed(image.to_owned()));
        }
        let output_len = width
            .checked_mul(height)
            .and_then(|value| value.checked_mul(4))
            .ok_or_else(|| ArtworkError::Malformed(image.to_owned()))?;
        let mut tiled = vec![0u8; output_len];
        for y in 0..height {
            for x in 0..width {
                let from = pixels + ((y % tile_height) * tile_width + x % tile_width) * 4;
                let to = (y * width + x) * 4;
                tiled[to..to + 4].copy_from_slice(&bytes[from..from + 4]);
            }
        }
        while bytes.len() % 16 != 0 {
            bytes.push(0);
        }
        let moved = bytes.len();
        bytes.extend_from_slice(&tiled);
        put(&mut bytes, descriptor + 4, width, 2);
        put(&mut bytes, descriptor + 6, height, 2);
        put(&mut bytes, descriptor + 8, moved, 4);
        builder.replace_contents(path, &bytes)?;
        return Ok(());
    }
    Err(ArtworkError::MissingImage(image.to_owned()))
}
