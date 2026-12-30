//! Disk preparation options and resizing (port of `BrightonDiskOptions.swift`).

use std::collections::BTreeMap;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::firmware::MAXIMUM_DISK_BYTES;
use crate::hfs::{FileVolumeSource, HFSPlusError, HFSPlusVolumeHeader};
use crate::hfs_volume::HFSPlusVolume;
use crate::host_files::{create_host_disk_file, host_file_info, replace_host_file};
use crate::plist::{self, PlistFormat, PlistValue};
use crate::rootfs::RootFilesystemBuilder;
use crate::time_zone;

pub const CYDIA: u32 = 1;
pub const CERTIFICATES: u32 = 2;
pub const NETWORK: u32 = 4;
pub const FAST_BOOT: u32 = 8;
pub const INTERFACE_ARTWORK: u32 = 16;
pub const STATUS_BAR_NAME: u32 = 32;
/// What an unmarked disk is assumed to want.
pub const ALL: u32 = 63;
/// Default sparse disk capacity when a caller does not specify one.
pub const DEFAULT_BYTES: u64 = 4 << 30;
// Old bit 64 removed fonts and input languages, bit 128 marked the opt-in
// host GL driver. Disks and callers of earlier builds still carry them, so
// they are accepted and dropped.
pub const PERMITTED: u32 = 255;
pub const RETIRED: u32 = 64 | 128;
pub const PATH: &str = "/private/etc/brighton-preparation.plist";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BrightonDiskOptions {
    pub bytes: u64,
    pub flags: u32,
    /// Android zone id such as Europe/Moscow, empty keeps the firmware's zone.
    pub time_zone: String,
    /// The Android device's UTC offset in seconds when it configures the disk.
    pub utc_offset: Option<i64>,
}

impl BrightonDiskOptions {
    pub fn new(
        bytes: u64,
        flags: u32,
        time_zone: String,
        utc_offset: Option<i64>,
    ) -> Result<Self, HFSPlusError> {
        if bytes < 1 << 30
            || bytes > MAXIMUM_DISK_BYTES
            || bytes % (1 << 20) != 0
            || flags & !PERMITTED != 0
        {
            return Err(HFSPlusError::unsupported(
                "disk options, capacity must be 1 to 16 GiB",
            ));
        }
        if !time_zone.is_empty() && time_zone::candidates(&time_zone).is_empty() {
            return Err(HFSPlusError::unsupported(format!(
                "disk options, {time_zone} is not a time zone name"
            )));
        }
        Ok(Self {
            bytes,
            flags: flags & !RETIRED,
            time_zone,
            utc_offset,
        })
    }

    pub fn enabled(&self, flag: u32) -> bool {
        self.flags & flag != 0
    }

    pub fn write(
        flags: u32,
        time_zone: &str,
        builder: &mut RootFilesystemBuilder,
    ) -> Result<(), HFSPlusError> {
        let mut values: BTreeMap<String, PlistValue> = BTreeMap::new();
        values.insert("version".to_owned(), PlistValue::Integer(1));
        values.insert(
            "flags".to_owned(),
            PlistValue::Integer(i64::from(flags & !RETIRED)),
        );
        values.insert(
            "timeZone".to_owned(),
            PlistValue::String(time_zone.to_owned()),
        );
        if builder.contains(PATH) {
            let previous = builder.contents(PATH)?;
            if let Ok((PlistValue::Dictionary(previous), _)) = plist::parse(&previous) {
                if let Some(PlistValue::Bool(network)) = previous.get("network") {
                    values.insert("network".to_owned(), PlistValue::Bool(*network));
                }
            }
        }
        let data = plist::serialize_with_format(
            &PlistValue::Dictionary(values),
            PlistFormat::Binary,
        )
        .map_err(|error| HFSPlusError::corrupt(format!("disk options: {error}")))?;
        builder.install_file(PATH, &data, 0, 0, 0o644)
    }

    pub fn time_zone(builder: &mut RootFilesystemBuilder) -> String {
        if !builder.contains(PATH) {
            return String::new();
        }
        let Ok(bytes) = builder.contents(PATH) else {
            return String::new();
        };
        let Ok((PlistValue::Dictionary(values), _)) = plist::parse(&bytes) else {
            return String::new();
        };
        match values.get("timeZone") {
            Some(PlistValue::String(zone)) => zone.clone(),
            _ => String::new(),
        }
    }

    pub fn flags(builder: &mut RootFilesystemBuilder) -> Result<u32, HFSPlusError> {
        if !builder.contains(PATH) {
            return Ok(ALL);
        }
        let bytes = builder.contents(PATH)?;
        let Ok((PlistValue::Dictionary(values), _)) = plist::parse(&bytes) else {
            return Err(HFSPlusError::corrupt("ios preparation options"));
        };
        let version = values.get("version").and_then(plist_int64);
        let flags = values.get("flags").and_then(plist_int64);
        let (Some(version), Some(flags)) = (version, flags) else {
            return Err(HFSPlusError::corrupt("ios preparation options"));
        };
        if version != 1 || flags < 0 || flags > i64::from(PERMITTED) {
            return Err(HFSPlusError::corrupt("ios preparation options"));
        }
        Ok((flags as u32) & !RETIRED)
    }
}

fn plist_int64(value: &PlistValue) -> Option<i64> {
    match value {
        PlistValue::Integer(value) => Some(*value),
        PlistValue::Real(value) if value.is_finite() => Some(*value as i64),
        PlistValue::Bool(value) => Some(i64::from(*value)),
        _ => None,
    }
}

static UNIQUE_COUNTER: AtomicU64 = AtomicU64::new(0);

fn unique_id() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    let counter = UNIQUE_COUNTER.fetch_add(1, Ordering::Relaxed);
    format!("{:x}{:x}{:x}", std::process::id(), nanos, counter)
}

fn io_error(error: std::io::Error) -> HFSPlusError {
    HFSPlusError::corrupt(error.to_string())
}

pub struct BrightonDiskResize;

impl BrightonDiskResize {
    // Android app domains deny hard links, so preserve the image with a sparse copy.
    fn copy_backup(disk: &Path, backup: &Path, bytes: u64) -> Result<(), HFSPlusError> {
        let mut output = create_host_disk_file(backup).map_err(io_error)?;
        let mut input = File::open(disk).map_err(io_error)?;
        let mut offset: u64 = 0;
        while offset < bytes {
            let want = ((1u64 << 20).min(bytes - offset)) as usize;
            let mut data = vec![0u8; want];
            input.read_exact(&mut data).map_err(|error| {
                if error.kind() == std::io::ErrorKind::UnexpectedEof {
                    HFSPlusError::corrupt("ios disk ended during backup")
                } else {
                    io_error(error)
                }
            })?;
            if data.iter().any(|&byte| byte != 0) {
                output.seek(SeekFrom::Start(offset)).map_err(io_error)?;
                output.write_all(&data).map_err(io_error)?;
            }
            offset += data.len() as u64;
        }
        output.set_len(bytes).map_err(io_error)?;
        output.sync_all().map_err(io_error)?;
        Ok(())
    }

    pub fn resize(disk: &Path, bytes: u64) -> Result<(), HFSPlusError> {
        let _ = BrightonDiskOptions::new(bytes, 0, String::new(), None)?;
        let attributes = host_file_info(disk).map_err(io_error)?;
        let original_size = attributes.size;
        if !attributes.is_regular_file
            || attributes.is_symbolic_link
            || original_size == 0
            || original_size > MAXIMUM_DISK_BYTES
        {
            return Err(HFSPlusError::unsupported(
                "resize requires a regular ios disk, at most 16 GiB",
            ));
        }
        let volume = HFSPlusVolume::open(Box::new(
            FileVolumeSource::open(disk).map_err(io_error)?,
        ))?;
        if u64::from(volume.header.total_blocks()) * volume.block_size as u64 != original_size {
            return Err(HFSPlusError::corrupt(
                "disk file and HFS+ capacity disagree",
            ));
        }
        if bytes == original_size {
            return Ok(());
        }
        let mut builder = RootFilesystemBuilder::new(volume)?;
        // Keep unjournaled 7C145 volumes writable after resizing.
        if builder.volume().header.attributes() & HFSPlusVolumeHeader::JOURNALED_ATTRIBUTE != 0 {
            builder.journal(8 << 20)?;
        }
        let directory = disk
            .parent()
            .map(|parent| {
                if parent.as_os_str().is_empty() {
                    PathBuf::from(".")
                } else {
                    parent.to_path_buf()
                }
            })
            .unwrap_or_else(|| PathBuf::from("."));
        let temporary = directory.join(format!(".resize-{}.hfs", unique_id()));
        let backup = directory.join("disk.previous.hfs");
        let backup_stage = directory.join(format!(".resize-backup-{}", unique_id()));
        let result = (|| -> Result<(), HFSPlusError> {
            builder.write(&temporary, 8 << 20, Some(bytes), |_| {})?;
            let rebuilt = HFSPlusVolume::open(Box::new(
                FileVolumeSource::open(&temporary).map_err(io_error)?,
            ))?;
            let rebuilt_bytes =
                u64::from(rebuilt.header.total_blocks()) * rebuilt.block_size as u64;
            let free_blocks = rebuilt.header.free_blocks();
            let verified = RootFilesystemBuilder::new(rebuilt)?;
            if rebuilt_bytes != bytes
                || free_blocks == 0
                || verified.file_count() != builder.file_count()
            {
                return Err(HFSPlusError::corrupt("resized volume verification"));
            }
            drop(verified);
            builder.release_volume_source();
            Self::copy_backup(disk, &backup_stage, original_size)?;
            replace_host_file(&backup_stage, &backup).map_err(io_error)?;
            replace_host_file(&temporary, disk).map_err(io_error)?;
            Ok(())
        })();
        if let Err(error) = result {
            for file in [&temporary, &backup_stage] {
                if file.exists() {
                    if let Err(cleanup) = std::fs::remove_file(file) {
                        return Err(HFSPlusError::unsupported(format!(
                            "resize failed: {error}; cleanup failed: {cleanup}"
                        )));
                    }
                }
            }
            return Err(error);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_disk_capacity_is_valid() {
        assert_eq!(DEFAULT_BYTES, 4 << 30);
        let options = BrightonDiskOptions::new(DEFAULT_BYTES, ALL, String::new(), None)
            .expect("default capacity is valid");
        assert_eq!(options.bytes, 4 << 30);
        assert!(DEFAULT_BYTES <= MAXIMUM_DISK_BYTES);
    }
}
