//! Installs apt's wrapped HTTP/HTTPS methods and stock method links (port of
//! `BrightonAptMethods.swift`).

use crate::firmware::Firmware;
use crate::hfs::HFSPlusError;
use crate::ios3_resources;
use crate::resources::{brighton_apt_resources, brighton_apt_resources_ios5};
use crate::rootfs::RootFilesystemBuilder;

pub const FOLDER: &str = "/usr/libexec/brighton-apt/methods";
pub const WRAPPED: [&str; 2] = ["http", "https"];
/// The methods apt7 0.7.25.3 ships besides those two.
pub const LINKED: [&str; 11] = [
    "bzip2", "cdrom", "copy", "file", "ftp", "gpgv", "gzip", "lzma", "rred", "rsh", "ssh",
];
pub const STOCK_FOLDER: &str = "/usr/lib/apt/methods";

pub fn wrapper_bytes(firmware: Firmware) -> &'static [u8] {
    match firmware {
        Firmware::Ios3 => ios3_resources::aptwrap(),
        Firmware::Ios5 => brighton_apt_resources_ios5::wrapper(),
        Firmware::Ios6 => brighton_apt_resources::wrapper(),
    }
}

pub fn install(
    builder: &mut RootFilesystemBuilder,
    firmware: Firmware,
) -> Result<(), HFSPlusError> {
    let mut path = String::new();
    for component in FOLDER.split('/').filter(|component| !component.is_empty()) {
        path.push('/');
        path.push_str(component);
        if !builder.is_folder(&path) {
            builder.add_folder(&path, 0, 0, 0o755)?;
        }
    }
    let wrapper = wrapper_bytes(firmware);
    for name in WRAPPED {
        builder.install_file(&format!("{FOLDER}/{name}"), wrapper, 0, 0, 0o755)?;
    }
    for name in LINKED {
        builder.install_symbolic_link(
            &format!("{FOLDER}/{name}"),
            &format!("{STOCK_FOLDER}/{name}"),
            0,
            0,
        )?;
    }
    Ok(())
}

pub fn is_installed(
    builder: &mut RootFilesystemBuilder,
    firmware: Firmware,
) -> Result<bool, HFSPlusError> {
    if !builder.is_folder(FOLDER) {
        return Ok(false);
    }
    let wrapper = wrapper_bytes(firmware);
    for name in WRAPPED {
        let path = format!("{FOLDER}/{name}");
        if !builder.contains(&path) || builder.contents(&path)? != wrapper {
            return Ok(false);
        }
    }
    for name in LINKED {
        let path = format!("{FOLDER}/{name}");
        if !builder.is_symbolic_link(&path)
            || builder.contents(&path)? != format!("{STOCK_FOLDER}/{name}").as_bytes()
        {
            return Ok(false);
        }
    }
    Ok(true)
}
