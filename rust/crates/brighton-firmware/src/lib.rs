//! Firmware preparation, parsing and disk image code ported from
//! `engine/firmware/**`. Wave 3 grows this crate one module at a time.

pub mod dt_map;
pub mod dt_patch;
mod error;
mod lzss;
mod zip;

pub use error::FirmwareParsingError;
pub use lzss::{adler32, decode as lzss_decode, decompress as lzss_decompress, AppleLzssError};
pub use zip::{ZipArchiveReader, ZipEntry};
