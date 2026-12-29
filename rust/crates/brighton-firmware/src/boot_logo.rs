//! Decodes the boot logo iBoot draws before the kernel starts
//! (ported from `BrightonBootLogo.swift`).

use std::fmt;

use crate::decryption::{aes256_cbc_decrypt, DecryptionError};
use crate::img3::{Img3Container, Img3Error};
use crate::keys::ComponentKey;
use crate::lzss::{adler32, decode as lzss_decode};

pub const PATH: &str = "/usr/standalone/firmware/applelogo@2x.s5l8930x.img3";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BootLogoError {
    Img3(Img3Error),
    Decryption(DecryptionError),
    NotIBootImage,
    Unsupported(String),
    ChecksumMismatch,
}

impl fmt::Display for BootLogoError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Img3(error) => write!(f, "{error}"),
            Self::Decryption(error) => write!(f, "{error}"),
            Self::NotIBootImage => write!(f, "not an iBoot image"),
            Self::Unsupported(detail) => write!(f, "unsupported boot logo: {detail}"),
            Self::ChecksumMismatch => write!(f, "boot logo checksum mismatch"),
        }
    }
}

impl std::error::Error for BootLogoError {}

impl From<Img3Error> for BootLogoError {
    fn from(error: Img3Error) -> Self {
        Self::Img3(error)
    }
}

impl From<DecryptionError> for BootLogoError {
    fn from(error: DecryptionError) -> Self {
        Self::Decryption(error)
    }
}

/// Grey and inverted-alpha pixels, as the iBootIm `grey` format stores them:
/// 0 alpha byte is opaque.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BootLogoImage {
    pub width: usize,
    pub height: usize,
    pub pixels: Vec<u8>,
}

const HEADER_SIZE: usize = 0x40;
const MAXIMUM_SIDE: usize = 960;

fn read_u32_le(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes([
        bytes[offset],
        bytes[offset + 1],
        bytes[offset + 2],
        bytes[offset + 3],
    ])
}

fn reversed_tag(bytes: &[u8], offset: usize) -> String {
    let reversed: Vec<u8> = bytes[offset..offset + 4].iter().rev().copied().collect();
    String::from_utf8_lossy(&reversed).into_owned()
}

/// Decodes the img3 as the IPSW ships it, decrypting when it has a KBAG.
pub fn decode_img3(img3: &[u8], key: &ComponentKey) -> Result<BootLogoImage, BootLogoError> {
    let container = Img3Container::parse(img3)?;
    let plain = if container.is_encrypted {
        aes256_cbc_decrypt(&container.payload, &key.key, &key.iv)?
    } else {
        container.payload.clone()
    };
    let length = container.declared_data_length as usize;
    if length > plain.len() {
        return Err(BootLogoError::NotIBootImage);
    }
    decode_iboot_image(&plain[..length])
}

/// iBootIm: magic, Adler-32 of everything after it, compression and format
/// tags stored byte-reversed, width and height, then LZSS data at 0x40.
pub fn decode_iboot_image(bytes: &[u8]) -> Result<BootLogoImage, BootLogoError> {
    if bytes.len() <= HEADER_SIZE || !bytes.starts_with(b"iBootIm\0") {
        return Err(BootLogoError::NotIBootImage);
    }
    if adler32(&bytes[12..]) != read_u32_le(bytes, 8) {
        return Err(BootLogoError::ChecksumMismatch);
    }
    let compression = reversed_tag(bytes, 12);
    if compression != "lzss" {
        return Err(BootLogoError::Unsupported(format!(
            "compression {compression}"
        )));
    }
    let format = reversed_tag(bytes, 16);
    if format != "grey" {
        return Err(BootLogoError::Unsupported(format!("format {format}")));
    }
    let width = usize::from(bytes[20]) | (usize::from(bytes[21]) << 8);
    let height = usize::from(bytes[22]) | (usize::from(bytes[23]) << 8);
    if width == 0 || height == 0 || width > MAXIMUM_SIDE || height > MAXIMUM_SIDE {
        return Err(BootLogoError::Unsupported(format!("size {width}x{height}")));
    }
    let pixels = lzss_decode(&bytes[HEADER_SIZE..], width * height * 2);
    if pixels.len() != width * height * 2 {
        return Err(BootLogoError::NotIBootImage);
    }
    Ok(BootLogoImage {
        width,
        height,
        pixels,
    })
}

/// BGRA8 pixels of a black screen with the logo centered.
pub fn screen(image: &BootLogoImage, width: usize, height: usize) -> Vec<u32> {
    let mut output = vec![0xFF00_0000u32; width * height];
    let left = (width as isize - image.width as isize) / 2;
    let top = (height as isize - image.height as isize) / 2;
    for y in 0..image.height {
        let target_y = top + y as isize;
        if target_y < 0 || target_y >= height as isize {
            continue;
        }
        for x in 0..image.width {
            let target_x = left + x as isize;
            if target_x < 0 || target_x >= width as isize {
                continue;
            }
            let grey = u32::from(image.pixels[(y * image.width + x) * 2]);
            let alpha = 255 - u32::from(image.pixels[(y * image.width + x) * 2 + 1]);
            let value = grey * alpha / 255;
            output[target_y as usize * width + target_x as usize] =
                0xFF00_0000 | (value << 16) | (value << 8) | value;
        }
    }
    output
}
