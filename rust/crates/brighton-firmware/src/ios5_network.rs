//! iOS 5 network daemon and Wi-Fi driver validation/install (port of
//! `BrightonIOS5Network.swift`).

use std::collections::BTreeMap;

use crate::hfs::HFSPlusError;
use crate::plist::{self, PlistValue};
use crate::rootfs::RootFilesystemBuilder;

pub const DAEMON_PATH: &str = "/usr/libexec/brighton_netd";
pub const DRIVER_PATH: &str = "/usr/lib/libbrighton_wifi.dylib";
pub const JOB_PATH: &str = "/System/Library/LaunchDaemons/dev.brighton.netd.plist";

pub fn job() -> PlistValue {
    let mut map = BTreeMap::new();
    map.insert(
        "Label".to_owned(),
        PlistValue::String("dev.brighton.netd".to_owned()),
    );
    map.insert(
        "ProgramArguments".to_owned(),
        PlistValue::Array(vec![PlistValue::String(DAEMON_PATH.to_owned())]),
    );
    map.insert("RunAtLoad".to_owned(), PlistValue::Bool(true));
    map.insert("KeepAlive".to_owned(), PlistValue::Bool(true));
    map.insert(
        "StandardErrorPath".to_owned(),
        PlistValue::String("/var/log/brighton-netd.log".to_owned()),
    );
    PlistValue::Dictionary(map)
}

fn word(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes([
        bytes[offset],
        bytes[offset + 1],
        bytes[offset + 2],
        bytes[offset + 3],
    ])
}

pub fn validate(bytes: &[u8], library: bool) -> Result<(), HFSPlusError> {
    if !(128..=1_048_576).contains(&bytes.len()) {
        return Err(HFSPlusError::corrupt("ios 5 network tool size"));
    }
    let word = |offset: usize| word(bytes, offset);
    if word(0) != 0xFEED_FACE
        || word(4) != 12
        || word(8) & 0x00FF_FFFF != 9
        || word(12) != if library { 6 } else { 2 }
        || word(16) > 128
        || word(20) > u32::try_from(bytes.len() - 28).unwrap_or(u32::MAX)
    {
        return Err(HFSPlusError::corrupt("ios 5 network tool architecture"));
    }
    let end = 28usize + word(20) as usize;
    let mut offset = 28usize;
    let mut entry = library;
    let mut deployment = false;
    let mut signed = false;
    for _ in 0..word(16) {
        if end < 8 || offset > end - 8 {
            return Err(HFSPlusError::corrupt("ios 5 network load command"));
        }
        let command = word(offset);
        let size = word(offset + 4) as usize;
        if size < 8 || size % 4 != 0 || size > end - offset {
            return Err(HFSPlusError::corrupt("ios 5 network load command size"));
        }
        if command == 0x8000_0028 {
            return Err(HFSPlusError::unsupported("ios 5 dyld cannot read LC_MAIN"));
        }
        if command == 5 {
            entry = true;
        }
        if command == 0x25 {
            if size < 16 || word(offset + 8) < 0x0005_0000 || word(offset + 8) > 0x0005_0100 {
                return Err(HFSPlusError::unsupported(
                    "network tool requires a newer ios",
                ));
            }
            deployment = true;
        }
        if command == 0x1D {
            let data_offset = word(offset + 8);
            let data_size = word(offset + 12);
            let length = u32::try_from(bytes.len()).unwrap_or(u32::MAX);
            if size < 16
                || data_offset > length
                || data_size > length - data_offset
                || data_size < 12
            {
                return Err(HFSPlusError::corrupt("ios 5 network signature bounds"));
            }
            signed = true;
        }
        offset += size;
    }
    if offset != end || !entry || !deployment || !signed {
        return Err(HFSPlusError::corrupt("ios 5 network tool metadata"));
    }
    Ok(())
}

pub fn install(
    network_daemon: &[u8],
    wifi_driver: &[u8],
    builder: &mut RootFilesystemBuilder,
) -> Result<(), HFSPlusError> {
    validate(network_daemon, false)?;
    validate(wifi_driver, true)?;
    builder.install_file(DAEMON_PATH, network_daemon, 0, 0, 0o755)?;
    builder.install_file(DRIVER_PATH, wifi_driver, 0, 0, 0o755)?;
    let plist = plist::serialize_with_format(&job(), plist::PlistFormat::Binary)
        .map_err(|error| HFSPlusError::corrupt(format!("network job: {error}")))?;
    builder.install_file(JOB_PATH, &plist, 0, 0, 0o644)
}

pub fn is_installed(
    network_daemon: &[u8],
    wifi_driver: &[u8],
    builder: &mut RootFilesystemBuilder,
) -> Result<bool, HFSPlusError> {
    if !builder.contains(DAEMON_PATH)
        || !builder.contains(DRIVER_PATH)
        || !builder.contains(JOB_PATH)
    {
        return Ok(false);
    }
    if builder.contents(DAEMON_PATH)? != network_daemon
        || builder.contents(DRIVER_PATH)? != wifi_driver
    {
        return Ok(false);
    }
    let value = match plist::parse(&builder.contents(JOB_PATH)?) {
        Ok((value, _)) => value,
        Err(_) => return Ok(false),
    };
    Ok(value == job())
}
