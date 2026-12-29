//! Installs dropbear SSH and scp (port of `BrightonSSHBootstrap.swift`).

use std::collections::BTreeMap;

use crate::firmware::Firmware;
use crate::hfs::HFSPlusError;
use crate::plist::{self, PlistValue};
use crate::resources::{
    brighton_ssh_resources, brighton_ssh_resources_ios3, brighton_ssh_resources_ios5,
};
use crate::rootfs::RootFilesystemBuilder;

pub const DROPBEAR_PATH: &str = "/usr/sbin/dropbear";
pub const SCP_PATH: &str = "/usr/bin/scp";
pub const HOST_KEY_FOLDER: &str = "/private/etc/dropbear";
pub const HOST_KEY_PATH: &str = "/private/etc/dropbear/dropbear_ed25519_host_key";
pub const ECDSA_HOST_KEY_PATH: &str = "/private/etc/dropbear/dropbear_ecdsa_host_key";
pub const JOB_PATH: &str = "/System/Library/LaunchDaemons/dev.brighton.dropbear.plist";
pub const PORT: u16 = 22;

fn job_value() -> PlistValue {
    let mut map = BTreeMap::new();
    map.insert(
        "Label".to_owned(),
        PlistValue::String("dev.brighton.dropbear".to_owned()),
    );
    map.insert("RunAtLoad".to_owned(), PlistValue::Bool(true));
    map.insert("KeepAlive".to_owned(), PlistValue::Bool(true));
    // -R makes the host keys on the first connection; ed25519 and ecdsa are quick.
    map.insert(
        "ProgramArguments".to_owned(),
        PlistValue::Array(vec![
            PlistValue::String(DROPBEAR_PATH.to_owned()),
            PlistValue::String("-F".to_owned()),
            PlistValue::String("-R".to_owned()),
            PlistValue::String("-r".to_owned()),
            PlistValue::String(HOST_KEY_PATH.to_owned()),
            PlistValue::String("-r".to_owned()),
            PlistValue::String(ECDSA_HOST_KEY_PATH.to_owned()),
            PlistValue::String("-p".to_owned()),
            PlistValue::String(PORT.to_string()),
        ]),
    );
    map.insert(
        "StandardOutPath".to_owned(),
        PlistValue::String("/var/log/brighton-dropbear.log".to_owned()),
    );
    map.insert(
        "StandardErrorPath".to_owned(),
        PlistValue::String("/var/log/brighton-dropbear.log".to_owned()),
    );
    PlistValue::Dictionary(map)
}

pub fn job() -> Result<Vec<u8>, HFSPlusError> {
    plist::serialize_with_format(&job_value(), plist::PlistFormat::Binary)
        .map_err(|error| HFSPlusError::corrupt(format!("dropbear job: {error}")))
}

/// A binary plist does not serialize the same twice, so the job is compared as parsed.
fn is_job(bytes: &[u8]) -> bool {
    match plist::parse(bytes) {
        Ok((value, _)) => value == job_value(),
        Err(_) => false,
    }
}

fn programs(firmware: Firmware) -> (&'static [u8], &'static [u8]) {
    match firmware {
        Firmware::Ios3 => (
            brighton_ssh_resources_ios3::dropbear(),
            brighton_ssh_resources_ios3::scp(),
        ),
        Firmware::Ios5 => (
            brighton_ssh_resources_ios5::dropbear(),
            brighton_ssh_resources_ios5::scp(),
        ),
        Firmware::Ios6 => (
            brighton_ssh_resources::dropbear(),
            brighton_ssh_resources::scp(),
        ),
    }
}

pub fn install(
    builder: &mut RootFilesystemBuilder,
    firmware: Firmware,
) -> Result<(), HFSPlusError> {
    let (dropbear, scp) = programs(firmware);
    builder.install_file(DROPBEAR_PATH, dropbear, 0, 0, 0o755)?;
    builder.install_file(SCP_PATH, scp, 0, 0, 0o755)?;
    builder.add_folder(HOST_KEY_FOLDER, 0, 0, 0o755)?;
    builder.install_file(JOB_PATH, &job()?, 0, 0, 0o644)
}

/// The installed files are the bundled ones, so a disk from an older build is replaced.
pub fn is_installed(
    builder: &mut RootFilesystemBuilder,
    firmware: Firmware,
) -> Result<bool, HFSPlusError> {
    if !builder.contains(DROPBEAR_PATH)
        || !builder.contains(SCP_PATH)
        || !builder.is_folder(HOST_KEY_FOLDER)
        || !builder.contains(JOB_PATH)
    {
        return Ok(false);
    }
    let (dropbear, scp) = programs(firmware);
    Ok(builder.contents(DROPBEAR_PATH)? == dropbear
        && builder.contents(SCP_PATH)? == scp
        && is_job(&builder.contents(JOB_PATH)?))
}
