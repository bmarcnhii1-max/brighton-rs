//! Installs `brighton_keys` and its launch job (port of
//! `BrightonKeysBootstrap.swift`).

use std::collections::BTreeMap;

use crate::hfs::HFSPlusError;
use crate::plist::{self, PlistValue};
use crate::resources::brighton_keys_resources;
use crate::rootfs::RootFilesystemBuilder;

pub const PATH: &str = "/usr/libexec/brighton_keys";
pub const JOB_PATH: &str = "/System/Library/LaunchDaemons/dev.brighton.keys.plist";
pub const PORT: u16 = 2324;

fn job_value() -> PlistValue {
    let mut map = BTreeMap::new();
    map.insert(
        "Label".to_owned(),
        PlistValue::String("dev.brighton.keys".to_owned()),
    );
    map.insert("RunAtLoad".to_owned(), PlistValue::Bool(true));
    map.insert("KeepAlive".to_owned(), PlistValue::Bool(true));
    map.insert(
        "ProgramArguments".to_owned(),
        PlistValue::Array(vec![PlistValue::String(PATH.to_owned())]),
    );
    map.insert(
        "StandardErrorPath".to_owned(),
        PlistValue::String("/var/log/brighton-keys.log".to_owned()),
    );
    PlistValue::Dictionary(map)
}

pub fn job() -> Result<Vec<u8>, HFSPlusError> {
    plist::serialize_with_format(&job_value(), plist::PlistFormat::Binary)
        .map_err(|error| HFSPlusError::corrupt(format!("keys job: {error}")))
}

fn is_job(bytes: &[u8]) -> bool {
    match plist::parse(bytes) {
        Ok((value, _)) => value == job_value(),
        Err(_) => false,
    }
}

pub fn install(builder: &mut RootFilesystemBuilder) -> Result<(), HFSPlusError> {
    builder.install_file(PATH, brighton_keys_resources::keys(), 0, 0, 0o755)?;
    builder.install_file(JOB_PATH, &job()?, 0, 0, 0o644)
}

pub fn is_installed(builder: &mut RootFilesystemBuilder) -> Result<bool, HFSPlusError> {
    if !builder.contains(PATH) || !builder.contains(JOB_PATH) {
        return Ok(false);
    }
    if builder.contents(PATH)? != brighton_keys_resources::keys() {
        return Ok(false);
    }
    Ok(is_job(&builder.contents(JOB_PATH)?))
}
