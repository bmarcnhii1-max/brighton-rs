//! Points iOS's localtime at the Android device's time zone (port of
//! `BrightonTimeZone.swift`).

use std::time::{SystemTime, UNIX_EPOCH};

use crate::hfs::HFSPlusError;
use crate::rootfs::RootFilesystemBuilder;

/// The iOS localtime symbolic link.
pub const LINK: &str = "/private/var/db/timezone/localtime";
pub const ZONEINFO: &str = "/usr/share/zoneinfo/";

/// Zone file names to try for an Android zone id, best match first, empty
/// for an id that is not a zone name. Custom ids such as GMT+03:00 become the
/// inverted `Etc/GMT-3`.
pub fn candidates(id: &str) -> Vec<String> {
    if id.is_empty()
        || id.len() > 64
        || !id.bytes().all(|byte| {
            byte == b'+'
                || byte == b'-'
                || byte == b'/'
                || byte == b':'
                || byte == b'_'
                || ((byte | 0x20) >= b'a' && (byte | 0x20) <= b'z')
                || byte.is_ascii_digit()
        })
        || id.starts_with('/')
        || id.starts_with('-')
        || id.contains("//")
        || id.contains("..")
    {
        return Vec::new();
    }
    let mut names = vec![id.to_owned(), format!("Etc/{id}")];
    if let Some(hours) = whole_hour_offset(id) {
        names.push(fixed_zone_name(hours));
    }
    names
}

fn fixed_zone_name(hours: i64) -> String {
    if hours == 0 {
        "Etc/GMT".to_owned()
    } else {
        format!("Etc/GMT{}{}", if hours > 0 { "-" } else { "+" }, hours.abs())
    }
}

fn whole_hour_offset(id: &str) -> Option<i64> {
    for prefix in ["GMT", "UTC"] {
        if let Some(rest) = id.strip_prefix(prefix) {
            let mut chars = rest.chars();
            let sign = chars.next()?;
            if sign != '+' && sign != '-' {
                return None;
            }
            let rest = chars.as_str();
            let parts: Vec<&str> = rest.split(':').collect();
            if parts.len() > 2 || parts[0].len() > 2 {
                return None;
            }
            let hours: i64 = parts[0].parse().ok()?;
            if !(0..=14).contains(&hours) {
                return None;
            }
            if parts.len() == 2 && parts[1] != "00" {
                return None;
            }
            return Some(if sign == '-' { -hours } else { hours });
        }
    }
    None
}

fn now_epoch() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs() as i64)
        .unwrap_or(0)
}

/// The zone file the link will name: the Android zone when the iOS rules give
/// the same offset as the device has now, else the fixed whole-hour zone of
/// the device.
pub fn choose(
    id: &str,
    offset: Option<i64>,
    builder: &mut RootFilesystemBuilder,
) -> Result<String, HFSPlusError> {
    choose_at(id, offset, now_epoch(), builder)
}

pub fn choose_at(
    id: &str,
    offset: Option<i64>,
    now: i64,
    builder: &mut RootFilesystemBuilder,
) -> Result<String, HFSPlusError> {
    let Some(name) = candidates(id)
        .into_iter()
        .find(|name| builder.contains(&format!("{ZONEINFO}{name}")))
    else {
        return Err(HFSPlusError::unsupported(format!(
            "time zone {id} is not in the ios"
        )));
    };
    let Some(offset) = offset else {
        return Ok(name);
    };
    if offset % 3600 != 0 || !(-12 * 3600..=14 * 3600).contains(&offset) {
        return Ok(name);
    }
    let Some(ios) = ios_offset(&name, now, builder)? else {
        return Ok(name);
    };
    if ios == offset {
        return Ok(name);
    }
    let fixed = fixed_zone_name(offset / 3600);
    if builder.contains(&format!("{ZONEINFO}{fixed}")) {
        Ok(fixed)
    } else {
        Ok(name)
    }
}

pub fn install(
    id: &str,
    offset: Option<i64>,
    builder: &mut RootFilesystemBuilder,
) -> Result<(), HFSPlusError> {
    install_at(id, offset, now_epoch(), builder)
}

pub fn install_at(
    id: &str,
    offset: Option<i64>,
    now: i64,
    builder: &mut RootFilesystemBuilder,
) -> Result<(), HFSPlusError> {
    let name = choose_at(id, offset, now, builder)?;
    builder.install_symbolic_link(LINK, &format!("{ZONEINFO}{name}"), 0, 0)
}

pub fn ios_offset(
    name: &str,
    date: i64,
    builder: &mut RootFilesystemBuilder,
) -> Result<Option<i64>, HFSPlusError> {
    let mut path = format!("{ZONEINFO}{name}");
    let mut data = builder.contents(&path)?;
    // A zone file can be a link to another one.
    for _ in 0..8 {
        if data.starts_with(b"TZif") {
            break;
        }
        let target = String::from_utf8_lossy(&data).into_owned();
        if target.is_empty() || data.len() >= 256 {
            return Ok(None);
        }
        path = if target.starts_with('/') {
            target
        } else {
            format!("{}/{target}", posix_parent(&path))
        };
        data = builder.contents(&path)?;
    }
    if data.len() < 44 || !data.starts_with(b"TZif") {
        return Ok(None);
    }
    let word = |at: usize| -> Option<u32> {
        if at + 4 > data.len() {
            return None;
        }
        Some(u32::from_be_bytes([
            data[at],
            data[at + 1],
            data[at + 2],
            data[at + 3],
        ]))
    };
    let Some(time_count) = word(32) else {
        return Ok(None);
    };
    let Some(type_count) = word(36) else {
        return Ok(None);
    };
    if time_count > 4096 || type_count == 0 || type_count > 256 {
        return Ok(None);
    }
    let time_count = time_count as usize;
    let type_count = type_count as usize;
    let times = 44usize;
    let types = times + time_count * 4;
    let infos = types + time_count;
    if infos + type_count * 6 > data.len() {
        return Ok(None);
    }
    let info = |index: usize| -> Option<i64> {
        if index >= type_count {
            return None;
        }
        let raw = word(infos + index * 6)?;
        Some(i64::from(raw as i32))
    };
    let mut zone_type = 0usize;
    for index in 0..time_count {
        let Some(time) = word(times + index * 4) else {
            return Ok(None);
        };
        if i64::from(time as i32) > date {
            break;
        }
        zone_type = usize::from(data[types + index]);
    }
    Ok(info(zone_type))
}

fn posix_parent(path: &str) -> String {
    if path == "/" {
        return "/".to_owned();
    }
    match path.rfind('/') {
        Some(0) => "/".to_owned(),
        Some(index) => path[..index].to_owned(),
        None => String::new(),
    }
}
