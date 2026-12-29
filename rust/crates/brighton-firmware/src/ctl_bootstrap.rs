//! Installs `brighton_ctl` (port of `BrightonCtlBootstrap.swift`).

use crate::firmware::Firmware;
use crate::hfs::HFSPlusError;
use crate::ios3_resources;
use crate::resources::{brighton_ctl_resources, brighton_ctl_resources_ios5};
use crate::rootfs::RootFilesystemBuilder;

pub const PATH: &str = "/usr/libexec/brighton_ctl";

pub fn program(firmware: Firmware) -> &'static [u8] {
    match firmware {
        Firmware::Ios3 => ios3_resources::ctl(),
        Firmware::Ios5 => brighton_ctl_resources_ios5::ctl(),
        Firmware::Ios6 => brighton_ctl_resources::ctl(),
    }
}

pub fn install(
    builder: &mut RootFilesystemBuilder,
    firmware: Firmware,
) -> Result<(), HFSPlusError> {
    builder.install_file(PATH, program(firmware), 0, 0, 0o755)
}

/// The installed file is the bundled one, so a disk from an older build is replaced.
pub fn is_installed(
    builder: &mut RootFilesystemBuilder,
    firmware: Firmware,
) -> Result<bool, HFSPlusError> {
    if !builder.contains(PATH) {
        return Ok(false);
    }
    Ok(builder.contents(PATH)? == program(firmware))
}
