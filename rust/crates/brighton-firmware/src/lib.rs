//! Firmware preparation, parsing and disk image code ported from
//! `engine/firmware/**`. Wave 3 grows this crate one module at a time.

pub mod application_registration;
pub mod apps;
pub mod apt_methods;
pub mod boot_logo;
pub mod code_directory;
pub mod ctl_bootstrap;
pub mod cydia_bootstrap;
pub mod decmpfs;
pub mod decryption;
pub mod disk_editor;
pub mod disk_options;
pub mod dt_map;
pub mod dt_patch;
mod error;
pub mod firmware;
pub mod hfs;
pub mod hfs_journal;
pub mod host_files;
pub mod hfs_volume;
pub mod hfs_writer;
pub mod img3;
pub mod inflate;
pub mod ios3_resources;
pub mod ios5_network;
pub mod ios_preparation;
pub mod ipa_installer;
pub mod keys;
pub mod keys_bootstrap;
pub mod plist;
pub mod resources;
pub mod rootfs;
pub mod ssh_bootstrap;
pub mod time_zone;
pub mod uikit_artwork;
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
