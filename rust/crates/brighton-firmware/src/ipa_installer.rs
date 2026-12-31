//! Extracts ordinary single-app IPA archives as user apps on the iOS volume
//! (port of `IPAInstaller.swift`).

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::apps::{self, USER_APPLICATIONS};
use crate::hfs::HFSPlusError;
use crate::host_files::host_file_info;
use crate::plist::{self, PlistValue};
use crate::rootfs::RootFilesystemBuilder;
use crate::zip::{ZipArchiveReader, ZipEntry};
use crate::FirmwareParsingError;

const MAXIMUM_IPA_BYTES: u64 = u32::MAX as u64;
const MAXIMUM_ENTRIES: usize = 50_000;
const MAXIMUM_INFO_PLIST_BYTES: u64 = 4 << 20;
const MAXIMUM_LINK_BYTES: u64 = 1 << 10;
const MAXIMUM_PATH_BYTES: usize = 1024;
const MINIMUM_FREE_RESERVE: u64 = 8 << 20;
const MOBILE: u32 = 501;
const TEMPLATE: &str = "/private/etc/fstab";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstalledApp {
    pub name: String,
    pub bundle_identifier: String,
    pub payload_bytes: u64,
}

#[derive(Debug)]
pub enum InstallError {
    Unsupported(String),
    InvalidArchive(String),
    UnsafePath(String),
    AlreadyInstalled(String),
    InsufficientSpace,
    InsufficientDeviceSpace,
    Hfs(HFSPlusError),
    Io(std::io::Error),
    Archive(FirmwareParsingError),
}

impl fmt::Display for InstallError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unsupported(detail) => write!(f, "This IPA can't be installed: {detail}"),
            Self::InvalidArchive(detail) => write!(f, "Invalid IPA archive: {detail}"),
            Self::UnsafePath(path) => write!(f, "The IPA contains an unsafe path: {path}"),
            Self::AlreadyInstalled(app) => write!(f, "The selected IPAs hold {app} twice."),
            Self::InsufficientSpace => write!(
                f,
                "There isn't enough free space on the ios disk for this app. Make the disk larger in the settings or remove apps."
            ),
            Self::InsufficientDeviceSpace => write!(
                f,
                "There isn't enough free space on the phone to unpack this IPA."
            ),
            Self::Hfs(error) => write!(f, "{error}"),
            Self::Io(error) => write!(f, "{error}"),
            Self::Archive(error) => write!(f, "{error}"),
        }
    }
}

impl std::error::Error for InstallError {}

impl From<HFSPlusError> for InstallError {
    fn from(error: HFSPlusError) -> Self {
        Self::Hfs(error)
    }
}

impl From<std::io::Error> for InstallError {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error)
    }
}

impl From<FirmwareParsingError> for InstallError {
    fn from(error: FirmwareParsingError) -> Self {
        Self::Archive(error)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EntryKind {
    Directory,
    File,
    SymbolicLink,
}

#[derive(Debug, Clone)]
struct ArchiveItem {
    entry: ZipEntry,
    archive_path: String,
    bundle_relative_path: String,
    kind: EntryKind,
}

#[derive(Debug, Clone)]
struct ExtractedItem {
    relative_path: String,
    kind: EntryKind,
    source_url: Option<PathBuf>,
    length: u64,
    link_target: Option<String>,
    mode: u16,
}

#[derive(Debug)]
struct AppArchive {
    app_name: String,
    bundle_identifier: String,
    executable: String,
    items: Vec<ExtractedItem>,
    payload_bytes: u64,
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

fn collision_key(value: &str) -> String {
    value.to_lowercase()
}

fn is_out_of_space(error: &InstallError) -> bool {
    if let InstallError::Io(error) = error {
        if matches!(error.raw_os_error(), Some(28 | 112)) {
            return true;
        }
        let text = error.to_string().to_lowercase();
        return text.contains("no space")
            || text.contains("not enough space")
            || text.contains("disk full");
    }
    false
}

fn ensure_directory(
    path: &str,
    builder: &mut RootFilesystemBuilder,
    owner: u32,
) -> Result<(), InstallError> {
    let resolved = builder.resolved_path(path)?;
    if builder.contains(&resolved) {
        if !builder.is_folder(&resolved) {
            return Err(InstallError::Unsupported(format!(
                "app directory conflicts with an existing file: {resolved}"
            )));
        }
    } else {
        let parent = resolved
            .split('/')
            .filter(|component| !component.is_empty())
            .collect::<Vec<_>>()
            .split_last()
            .map(|(_, rest)| rest.join("/"))
            .unwrap_or_default();
        if !parent.is_empty() {
            let parent_path = format!("/{parent}");
            let parent_owner = if parent_path.starts_with(USER_APPLICATIONS) {
                owner
            } else {
                0
            };
            ensure_directory(&parent_path, builder, parent_owner)?;
        }
        builder.add_folder(&resolved, owner, owner, 0o755)?;
    }
    Ok(())
}

fn ensure_bundle_parents(
    relative_path: &str,
    bundle_path: &str,
    builder: &mut RootFilesystemBuilder,
) -> Result<(), InstallError> {
    let components: Vec<&str> = relative_path.split('/').collect();
    let mut path = bundle_path.to_owned();
    for component in components.iter().take(components.len().saturating_sub(1)) {
        path.push('/');
        path.push_str(component);
        ensure_directory(&path, builder, MOBILE)?;
    }
    Ok(())
}

fn is_safe_link_target(target: &str, link_path: &str) -> bool {
    if target.is_empty()
        || target.starts_with('/')
        || target.contains('\\')
        || target.len() > MAXIMUM_LINK_BYTES as usize
        || target.chars().any(|character| {
            let value = character as u32;
            value == 0 || value < 0x20 || value == 0x7F
        })
    {
        return false;
    }
    let mut depth = link_path
        .split('/')
        .filter(|component| !component.is_empty())
        .count()
        .saturating_sub(1) as i64;
    for component in target.split('/') {
        if component.is_empty() || component == "." {
            continue;
        }
        if component == ".." {
            if depth <= 0 {
                return false;
            }
            depth -= 1;
        } else {
            depth += 1;
        }
    }
    true
}

fn is_safe_filename_component(value: &str) -> bool {
    !value.is_empty()
        && value != "."
        && value != ".."
        && value.encode_utf16().count() <= 255
        && !value.ends_with('.')
        && !value.ends_with(' ')
        && !value.chars().any(|character| {
            let scalar = character as u32;
            scalar == 0
                || scalar < 0x20
                || scalar == 0x7F
                || character == '/'
                || character == '\\'
        })
}

fn is_safe_app_name(value: &str) -> bool {
    !value.is_empty()
        && value != "."
        && value != ".."
        && value.encode_utf16().count() <= 251
        && !value.ends_with('.')
        && !value.ends_with(' ')
        && !value.chars().any(|character| {
            let scalar = character as u32;
            scalar == 0
                || scalar < 0x20
                || scalar == 0x7F
                || character == '/'
                || character == '\\'
        })
}

fn is_valid_bundle_identifier(value: &str) -> bool {
    if value.len() > 255 {
        return false;
    }
    let parts: Vec<&str> = value.split('.').collect();
    parts.len() >= 2 && parts.iter().all(|part| is_safe_bundle_identifier_component(part))
}

fn is_safe_bundle_identifier_component(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 255
        && value.bytes().all(|byte| {
            (b'A'..=b'Z').contains(&byte)
                || (b'a'..=b'z').contains(&byte)
                || (b'0'..=b'9').contains(&byte)
                || byte == b'-'
                || byte == b'_'
        })
}

fn crc32_update(mut crc: u32, data: &[u8]) -> u32 {
    for &byte in data {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            crc = if crc & 1 == 1 {
                (crc >> 1) ^ 0xEDB8_8320
            } else {
                crc >> 1
            };
        }
    }
    crc
}

fn stream_and_validate(
    entry: &ZipEntry,
    reader: &mut ZipArchiveReader,
    mut consume: impl FnMut(&[u8]) -> Result<(), InstallError>,
) -> Result<(), InstallError> {
    let data = reader.data_for(entry)?;
    if data.len() as u64 > entry.uncompressed_size {
        return Err(InstallError::InvalidArchive(format!(
            "{} expands beyond its declared size",
            entry.name
        )));
    }
    let crc = !crc32_update(0xFFFF_FFFF, &data);
    consume(&data)?;
    if data.len() as u64 != entry.uncompressed_size || crc != entry.crc32 {
        return Err(InstallError::InvalidArchive(format!(
            "{} has an invalid size or CRC checksum",
            entry.name
        )));
    }
    Ok(())
}

fn extract_and_validate(
    reader: &mut ZipArchiveReader,
    staging: &Path,
    expanded_limit: u64,
) -> Result<AppArchive, InstallError> {
    fs::create_dir_all(staging)?;
    if reader.entries().is_empty() {
        return Err(InstallError::InvalidArchive(
            "the archive is empty".to_owned(),
        ));
    }
    let mut app_roots: HashSet<String> = HashSet::new();
    let mut items: Vec<ArchiveItem> = Vec::new();
    let mut seen_paths: HashSet<String> = HashSet::new();
    let mut kinds_by_path: HashMap<String, EntryKind> = HashMap::new();
    let mut declared_expanded: u64 = 0;

    let entries = reader.entries().to_vec();
    for entry in entries {
        if entry.name.len() > MAXIMUM_PATH_BYTES
            || entry.name.contains('\\')
            || entry.name.chars().any(|character| {
                let scalar = character as u32;
                scalar == 0 || scalar < 0x20 || scalar == 0x7F
            })
        {
            return Err(InstallError::UnsafePath(entry.name));
        }
        let is_dir = entry.is_directory();
        let path = if is_dir && entry.name.ends_with('/') {
            entry.name[..entry.name.len() - 1].to_owned()
        } else {
            entry.name.clone()
        };
        let parts: Vec<&str> = path.split('/').collect();
        if path.starts_with('/')
            || parts.is_empty()
            || parts.iter().any(|part| {
                part.is_empty()
                    || *part == "."
                    || *part == ".."
                    || part.encode_utf16().count() > 255
            })
        {
            return Err(InstallError::UnsafePath(entry.name));
        }
        let app_type = entry.unix_mode & 0o170000;
        let kind = if app_type == 0o120000 {
            EntryKind::SymbolicLink
        } else if app_type == 0o100000 {
            if entry.name.ends_with('/') {
                return Err(InstallError::InvalidArchive(
                    "a regular file path ends with a slash".to_owned(),
                ));
            }
            EntryKind::File
        } else if app_type == 0 {
            if is_dir {
                EntryKind::Directory
            } else {
                EntryKind::File
            }
        } else if app_type == 0o040000 {
            if !is_dir {
                return Err(InstallError::InvalidArchive(
                    "a directory entry lacks a trailing slash".to_owned(),
                ));
            }
            EntryKind::Directory
        } else {
            return Err(InstallError::Unsupported(
                "special files and unsupported Unix file types aren't allowed".to_owned(),
            ));
        };
        if kind == EntryKind::SymbolicLink && is_dir {
            return Err(InstallError::InvalidArchive(
                "a symbolic link is marked as a directory".to_owned(),
            ));
        }
        if kind == EntryKind::Directory && entry.uncompressed_size != 0 {
            return Err(InstallError::InvalidArchive(
                "directory entries must be empty".to_owned(),
            ));
        }
        if kind == EntryKind::SymbolicLink && entry.uncompressed_size > MAXIMUM_LINK_BYTES {
            return Err(InstallError::Unsupported(
                "symbolic link targets exceed 1 KiB".to_owned(),
            ));
        }
        // Files outside Payload are never unpacked.
        if parts[0] == "Payload" {
            let Some(next_size) = declared_expanded.checked_add(entry.uncompressed_size) else {
                return Err(InstallError::InsufficientSpace);
            };
            if next_size > expanded_limit {
                return Err(InstallError::InsufficientSpace);
            }
            declared_expanded = next_size;
        }
        let key = collision_key(&path);
        if !seen_paths.insert(key.clone()) {
            return Err(InstallError::InvalidArchive(format!(
                "duplicate archive path {path}"
            )));
        }
        for count in 1..parts.len() {
            let parent = parts[..count].join("/");
            if let Some(parent_kind) = kinds_by_path.get(&collision_key(&parent)) {
                if *parent_kind != EntryKind::Directory {
                    return Err(InstallError::UnsafePath(path));
                }
            }
        }
        kinds_by_path.insert(key, kind);

        if parts[0] != "Payload" {
            continue;
        }
        if parts.len() == 1 {
            if kind != EntryKind::Directory {
                return Err(InstallError::InvalidArchive(
                    "Payload must be a directory".to_owned(),
                ));
            }
            continue;
        }
        let app_root = parts[1];
        let Some(app_name) = app_root.strip_suffix(".app") else {
            return Err(InstallError::InvalidArchive(
                "Payload must contain one top-level .app bundle".to_owned(),
            ));
        };
        if app_root.chars().count() <= 4 || !is_safe_app_name(app_name) {
            return Err(InstallError::InvalidArchive(
                "Payload must contain one top-level .app bundle".to_owned(),
            ));
        }
        app_roots.insert(app_root.to_owned());
        let relative = parts[2..].join("/");
        if parts.len() == 2 {
            if kind != EntryKind::Directory {
                return Err(InstallError::InvalidArchive(
                    "the .app bundle root must be a directory".to_owned(),
                ));
            }
            continue;
        }
        items.push(ArchiveItem {
            entry,
            archive_path: path,
            bundle_relative_path: relative,
            kind,
        });
    }
    if app_roots.len() != 1 {
        return Err(InstallError::InvalidArchive(
            "the IPA must contain exactly one app bundle".to_owned(),
        ));
    }
    let app_name = app_roots.into_iter().next().unwrap();
    for item in &items {
        if item.bundle_relative_path == "Info.plist" && item.kind != EntryKind::File {
            return Err(InstallError::InvalidArchive(
                "Info.plist must be a regular file".to_owned(),
            ));
        }
        let ancestors: Vec<&str> = item.bundle_relative_path.split('/').collect();
        let mut parent = String::new();
        for component in ancestors.iter().take(ancestors.len().saturating_sub(1)) {
            if parent.is_empty() {
                parent = (*component).to_owned();
            } else {
                parent.push('/');
                parent.push_str(component);
            }
            let key = collision_key(&format!("Payload/{app_name}/{parent}"));
            if let Some(parent_kind) = kinds_by_path.get(&key) {
                if *parent_kind != EntryKind::Directory {
                    return Err(InstallError::UnsafePath(item.archive_path.clone()));
                }
            }
        }
    }

    let app_stage = staging.join("Payload").join(&app_name);
    fs::create_dir_all(&app_stage)?;
    let mut extracted: Vec<ExtractedItem> = Vec::new();
    let mut info_url: Option<PathBuf> = None;
    let mut info_kind: Option<EntryKind> = None;
    let mut payload_bytes: u64 = 0;
    for item in &items {
        let output = if item.bundle_relative_path.is_empty() {
            app_stage.clone()
        } else {
            let mut output = app_stage.clone();
            for component in item.bundle_relative_path.split('/') {
                output.push(component);
            }
            output
        };
        match item.kind {
            EntryKind::Directory => {
                fs::create_dir_all(&output)?;
                extracted.push(ExtractedItem {
                    relative_path: item.bundle_relative_path.clone(),
                    kind: EntryKind::Directory,
                    source_url: None,
                    length: 0,
                    link_target: None,
                    mode: item.entry.unix_mode & 0o777,
                });
            }
            EntryKind::File => {
                if let Some(parent) = output.parent() {
                    fs::create_dir_all(parent)?;
                }
                let mut handle = File::create(&output)?;
                stream_and_validate(&item.entry, reader, |data| {
                    handle.write_all(data).map_err(InstallError::Io)
                })?;
                handle.sync_all()?;
                if item.bundle_relative_path == "Info.plist" {
                    if item.entry.uncompressed_size > MAXIMUM_INFO_PLIST_BYTES {
                        return Err(InstallError::Unsupported(
                            "Info.plist exceeds 4 MiB".to_owned(),
                        ));
                    }
                    info_url = Some(output.clone());
                    info_kind = Some(EntryKind::File);
                }
                if item.bundle_relative_path.is_empty() {
                    return Err(InstallError::InvalidArchive(
                        "an app bundle contains a file without a name".to_owned(),
                    ));
                }
                let Some(next_payload) = payload_bytes.checked_add(item.entry.uncompressed_size)
                else {
                    return Err(InstallError::Unsupported(
                        "app payload size overflows".to_owned(),
                    ));
                };
                payload_bytes = next_payload;
                extracted.push(ExtractedItem {
                    relative_path: item.bundle_relative_path.clone(),
                    kind: EntryKind::File,
                    source_url: Some(output),
                    length: item.entry.uncompressed_size,
                    link_target: None,
                    mode: item.entry.unix_mode & 0o777,
                });
            }
            EntryKind::SymbolicLink => {
                let mut target_data: Vec<u8> = Vec::new();
                stream_and_validate(&item.entry, reader, |data| {
                    if data.len() > MAXIMUM_LINK_BYTES as usize
                        || target_data.len()
                            > MAXIMUM_LINK_BYTES as usize - data.len()
                    {
                        return Err(InstallError::Unsupported(
                            "symbolic link target exceeds 1 KiB".to_owned(),
                        ));
                    }
                    target_data.extend_from_slice(data);
                    Ok(())
                })?;
                let target = match String::from_utf8(target_data) {
                    Ok(target)
                        if is_safe_link_target(&target, &item.bundle_relative_path) =>
                    {
                        target
                    }
                    _ => return Err(InstallError::UnsafePath(item.archive_path.clone())),
                };
                extracted.push(ExtractedItem {
                    relative_path: item.bundle_relative_path.clone(),
                    kind: EntryKind::SymbolicLink,
                    source_url: None,
                    length: item.entry.uncompressed_size,
                    link_target: Some(target),
                    mode: item.entry.unix_mode & 0o777,
                });
            }
        }
    }
    let (Some(info_url), Some(EntryKind::File)) = (info_url, info_kind) else {
        return Err(InstallError::InvalidArchive(
            "Info.plist must declare a valid bundle identifier and a regular CFBundleExecutable"
                .to_owned(),
        ));
    };
    let Ok(info_data) = fs::read(&info_url) else {
        return Err(InstallError::InvalidArchive(
            "Info.plist must declare a valid bundle identifier and a regular CFBundleExecutable"
                .to_owned(),
        ));
    };
    let info = match plist::parse(&info_data) {
        Ok((PlistValue::Dictionary(values), _)) => values,
        _ => {
            return Err(InstallError::InvalidArchive(
                "Info.plist must declare a valid bundle identifier and a regular CFBundleExecutable"
                    .to_owned(),
            ))
        }
    };
    let identifier = match info.get("CFBundleIdentifier") {
        Some(PlistValue::String(identifier)) if is_valid_bundle_identifier(identifier) => {
            identifier.clone()
        }
        _ => {
            return Err(InstallError::InvalidArchive(
                "Info.plist must declare a valid bundle identifier and a regular CFBundleExecutable"
                    .to_owned(),
            ))
        }
    };
    let executable = match info.get("CFBundleExecutable") {
        Some(PlistValue::String(executable)) if is_safe_filename_component(executable) => {
            executable.clone()
        }
        _ => {
            return Err(InstallError::InvalidArchive(
                "Info.plist must declare a valid bundle identifier and a regular CFBundleExecutable"
                    .to_owned(),
            ))
        }
    };
    let executable_item = extracted.iter().find(|item| {
        item.relative_path == executable && item.kind == EntryKind::File
    });
    let Some(executable_item) = executable_item else {
        return Err(InstallError::InvalidArchive(
            "Info.plist must declare a valid bundle identifier and a regular CFBundleExecutable"
                .to_owned(),
        ));
    };
    if executable_item.length == 0 {
        return Err(InstallError::InvalidArchive(
            "the declared app executable is empty".to_owned(),
        ));
    }
    Ok(AppArchive {
        app_name,
        bundle_identifier: identifier,
        executable,
        items: extracted,
        payload_bytes,
    })
}

/// Validate the whole batch before mutating the builder, then add
/// directories, regular files, and finally safe in-bundle relative symlinks.
pub fn install(
    urls: &[PathBuf],
    builder: &mut RootFilesystemBuilder,
    staging_directory: &Path,
) -> Result<Vec<InstalledApp>, InstallError> {
    if urls.is_empty() {
        return Ok(Vec::new());
    }
    if urls.len() > 10 {
        return Err(InstallError::Unsupported(
            "install at most 10 apps at once".to_owned(),
        ));
    }
    let _ = fs::remove_dir_all(staging_directory);
    fs::create_dir_all(staging_directory)?;

    let mut archives: Vec<AppArchive> = Vec::new();
    let mut total_expanded: u64 = 0;
    let mut total_entries: usize = 0;
    let mut identifiers: HashSet<String> = HashSet::new();
    let mut names: HashSet<String> = HashSet::new();
    for (index, url) in urls.iter().enumerate() {
        let attributes = host_file_info(url).ok();
        let valid_file = attributes.as_ref().is_some_and(|info| {
            info.is_regular_file
                && !info.is_symbolic_link
                && info.size > 0
                && info.size <= MAXIMUM_IPA_BYTES
        });
        if !valid_file {
            return Err(InstallError::Unsupported(
                "each IPA must be a regular file no larger than 4 GiB, ZIP64 isn't supported"
                    .to_owned(),
            ));
        }
        let mut reader = ZipArchiveReader::open(url)?;
        let entry_count = reader.entries().len();
        let remaining_entries = MAXIMUM_ENTRIES.saturating_sub(total_entries);
        if entry_count > remaining_entries {
            return Err(InstallError::Unsupported(
                "selected IPAs contain too many archive entries".to_owned(),
            ));
        }
        let stage = staging_directory.join(format!("app-{index}"));
        let free = builder.volume_free_bytes();
        let expanded_limit = if free > total_expanded {
            free - total_expanded
        } else {
            0
        };
        let parsed = match extract_and_validate(&mut reader, &stage, expanded_limit) {
            Ok(parsed) => parsed,
            Err(error) if is_out_of_space(&error) => {
                return Err(InstallError::InsufficientDeviceSpace)
            }
            Err(error) => return Err(error),
        };
        let Some(next_expanded) = total_expanded.checked_add(parsed.payload_bytes) else {
            return Err(InstallError::InsufficientSpace);
        };
        total_expanded = next_expanded;
        total_entries += entry_count;
        let identifier_key = collision_key(&parsed.bundle_identifier);
        let name_key = collision_key(&parsed.app_name);
        if !identifiers.insert(identifier_key) || !names.insert(name_key) {
            return Err(InstallError::AlreadyInstalled(
                parsed.bundle_identifier.clone(),
            ));
        }
        archives.push(parsed);
    }

    let applications = builder.resolved_path("/Applications")?;
    if builder.is_symbolic_link(&applications) {
        return Err(InstallError::Unsupported(
            "/Applications is a symbolic link".to_owned(),
        ));
    }
    let installed = apps::installed_bundles(builder)?;
    // Where each app goes: the container of an installed copy of the same identifier, or a new one.
    let mut containers: Vec<String> = Vec::new();
    let mut replaced: Vec<String> = Vec::new();
    for archive in &archives {
        let key = collision_key(&archive.bundle_identifier);
        let mut container: Option<String> = None;
        for existing in &installed {
            if collision_key(&existing.identifier) == key {
                if let Some(home) = &existing.container {
                    if container.is_none() {
                        container = Some(home.clone());
                    }
                    replaced.push(existing.bundle.clone());
                } else {
                    replaced.push(existing.bundle.clone());
                }
            }
        }
        containers.push(container.unwrap_or_else(|| {
            format!("{USER_APPLICATIONS}/{}", unique_id())
        }));
    }

    let mut destinations: HashSet<String> = HashSet::new();
    let mut total_payload: u64 = 0;
    let mut metadata_reserve: u64 = 1 << 20;
    for (index, archive) in archives.iter().enumerate() {
        let bundle_path = format!("{}/{}", containers[index], archive.app_name);
        if !destinations.insert(collision_key(&bundle_path)) {
            return Err(InstallError::AlreadyInstalled(archive.app_name.clone()));
        }
        for item in &archive.items {
            let destination = if item.relative_path.is_empty() {
                bundle_path.clone()
            } else {
                format!("{bundle_path}/{}", item.relative_path)
            };
            if destination.len() > MAXIMUM_PATH_BYTES {
                return Err(InstallError::UnsafePath(destination));
            }
            let Some(next_metadata) = metadata_reserve
                .checked_add(destination.len() as u64 + 1)
            else {
                return Err(InstallError::InsufficientSpace);
            };
            metadata_reserve = next_metadata;
            if item.kind == EntryKind::File {
                let Some(next_payload) = total_payload.checked_add(item.length) else {
                    return Err(InstallError::InsufficientSpace);
                };
                total_payload = next_payload;
            }
        }
    }
    let Some(required) = total_payload.checked_add(metadata_reserve) else {
        return Err(InstallError::InsufficientSpace);
    };
    let free = builder.volume_free_bytes();
    if required > free || free - required < MINIMUM_FREE_RESERVE {
        return Err(InstallError::InsufficientSpace);
    }

    for bundle in replaced {
        if builder.contains(&bundle) {
            builder.remove(&bundle)?;
        }
    }
    ensure_directory(USER_APPLICATIONS, builder, MOBILE)?;
    for (index, archive) in archives.iter().enumerate() {
        let container = &containers[index];
        ensure_directory(container, builder, MOBILE)?;
        for part in [
            "Documents",
            "Library",
            "Library/Preferences",
            "Library/Caches",
            "tmp",
        ] {
            ensure_directory(&format!("{container}/{part}"), builder, MOBILE)?;
        }
        let bundle_path = format!("{container}/{}", archive.app_name);
        ensure_directory(&bundle_path, builder, MOBILE)?;
        for item in archive.items.iter().filter(|item| item.kind == EntryKind::Directory) {
            ensure_directory(
                &format!("{bundle_path}/{}", item.relative_path),
                builder,
                MOBILE,
            )?;
        }
    }
    for (index, archive) in archives.iter().enumerate() {
        let bundle_path = format!("{}/{}", containers[index], archive.app_name);
        for item in archive.items.iter().filter(|item| item.kind == EntryKind::File) {
            let Some(source) = &item.source_url else {
                return Err(InstallError::InvalidArchive(
                    "an extracted file is missing".to_owned(),
                ));
            };
            let path = format!("{bundle_path}/{}", item.relative_path);
            ensure_bundle_parents(&item.relative_path, &bundle_path, builder)?;
            let mode = if item.relative_path == archive.executable {
                0o755
            } else if item.mode == 0 {
                0o644
            } else {
                item.mode & 0o777
            };
            builder.add_file_from(&path, source, item.length, MOBILE, MOBILE, mode)?;
        }
    }
    for (index, archive) in archives.iter().enumerate() {
        let bundle_path = format!("{}/{}", containers[index], archive.app_name);
        for item in archive
            .items
            .iter()
            .filter(|item| item.kind == EntryKind::SymbolicLink)
        {
            let Some(target) = &item.link_target else {
                return Err(InstallError::InvalidArchive(
                    "a symbolic link has no target".to_owned(),
                ));
            };
            let path = format!("{bundle_path}/{}", item.relative_path);
            ensure_bundle_parents(&item.relative_path, &bundle_path, builder)?;
            builder.add_symbolic_link(&path, target, MOBILE, MOBILE, TEMPLATE)?;
        }
    }
    clear_launch_services_cache(builder)?;
    Ok(archives
        .into_iter()
        .map(|archive| InstalledApp {
            name: archive.app_name,
            bundle_identifier: archive.bundle_identifier,
            payload_bytes: archive.payload_bytes,
        })
        .collect())
}

/// iOS 6 keeps newly installed user apps off the home screen while the old
/// database exists, so remove the LaunchServices cache stores.
fn clear_launch_services_cache(builder: &mut RootFilesystemBuilder) -> Result<(), InstallError> {
    const CACHES: &str = "/private/var/mobile/Library/Caches";
    if !builder.is_folder(CACHES) {
        return Ok(());
    }
    let entries = builder.children(CACHES)?;
    for (name, _) in entries {
        if name.starts_with("com.apple.LaunchServices-") && name.ends_with(".csstore") {
            let path = format!("{CACHES}/{name}");
            if !builder.is_folder(&path) {
                builder.remove(&path)?;
            }
        }
    }
    Ok(())
}
