//! Firmware preparation, parsing and disk image code ported from
//! `engine/firmware/**`. Wave 3 grows this crate one module at a time.

pub mod boot_logo;
pub mod code_directory;
pub mod decmpfs;
pub mod decryption;
pub mod dt_map;
pub mod dt_patch;
mod error;
pub mod hfs;
pub mod hfs_journal;
pub mod host_files;
pub mod hfs_volume;
pub mod hfs_writer;
pub mod img3;
pub mod keys;
pub mod plist;
pub mod resources;
pub mod rootfs;
mod lzss;
pub mod udif;
mod zip;

pub use boot_logo::{BootLogoError, BootLogoImage};
pub use decryption::{aes256_cbc_decrypt, DecryptionError};
pub use error::FirmwareParsingError;
pub use img3::{Img3Container, Img3Error};
pub use keys::{keys, ComponentKey, DeviceKind, KeySet};
pub use lzss::{adler32, decode as lzss_decode, decompress as lzss_decompress, AppleLzssError};
pub use zip::{ZipArchiveReader, ZipEntry};
