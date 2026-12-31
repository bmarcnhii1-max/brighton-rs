//! Lists and removes application bundles on the iOS volume (port of
//! `BrightonApps.swift`).

use std::collections::{BTreeMap, HashSet};

use crate::hfs::HFSPlusError;
use crate::plist::{self, PlistValue};
use crate::rootfs::RootFilesystemBuilder;

pub const ROOT: &str = "/Applications";
/// Where installd keeps user apps, each in a container of its own.
pub const USER_APPLICATIONS: &str = "/private/var/mobile/Applications";
const PROTECTED_IDENTIFIERS: [&str; 2] = ["com.saurik.Cydia", "com.koutsie.melder"];
const ICON_LIMIT: usize = 512 << 10;
const INFO_LIMIT: usize = 4 << 20;

/// An application bundle in the iOS `/Applications` that the user can manage.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BrightonApp {
    pub folder: String,
    pub name: String,
    pub bundle_identifier: String,
    pub version: String,
    /// PNG bytes as the bundle ships them; iOS compresses them in a form Android cannot decode.
    pub icon: Option<Vec<u8>>,
    /// The app is part of the system image or of the package manager.
    pub is_protected: bool,
}

/// An app bundle outside Apple's own: a system app of `/Applications`, or a
/// user app with its container.
#[derive(Debug, Clone, PartialEq)]
pub struct InstalledBundle {
    pub identifier: String,
    pub bundle: String,
    pub container: Option<String>,
    pub info: BTreeMap<String, PlistValue>,
}

pub fn info_of(
    bundle: &str,
    builder: &mut RootFilesystemBuilder,
) -> Result<Option<BTreeMap<String, PlistValue>>, HFSPlusError> {
    let path = format!("{bundle}/Info.plist");
    if !builder.contains(&path) {
        return Ok(None);
    }
    let bytes = builder.contents(&path)?;
    if bytes.len() > INFO_LIMIT {
        return Ok(None);
    }
    Ok(match plist::parse(&bytes) {
        Ok((PlistValue::Dictionary(values), _)) => Some(values),
        _ => None,
    })
}

fn add_bundle(
    bundle: String,
    container: Option<String>,
    builder: &mut RootFilesystemBuilder,
    found: &mut Vec<InstalledBundle>,
) -> Result<(), HFSPlusError> {
    if !builder.is_folder(&bundle) {
        return Ok(());
    }
    let Some(info) = info_of(&bundle, builder)? else {
        return Ok(());
    };
    let Some(PlistValue::String(identifier)) = info.get("CFBundleIdentifier") else {
        return Ok(());
    };
    if identifier.starts_with("com.apple.") {
        return Ok(());
    }
    found.push(InstalledBundle {
        identifier: identifier.clone(),
        bundle,
        container,
        info,
    });
    Ok(())
}

pub fn installed_bundles(
    builder: &mut RootFilesystemBuilder,
) -> Result<Vec<InstalledBundle>, HFSPlusError> {
    let mut found = Vec::new();
    let applications = builder.resolved_path(ROOT)?;
    if builder.is_folder(&applications) {
        let children = builder.children(&applications)?;
        for (name, _) in children {
            if name.ends_with(".app") {
                add_bundle(
                    format!("{applications}/{name}"),
                    None,
                    builder,
                    &mut found,
                )?;
            }
        }
    }
    if builder.is_folder(USER_APPLICATIONS) {
        let containers = builder.children(USER_APPLICATIONS)?;
        for (container_name, _) in containers {
            let home = format!("{USER_APPLICATIONS}/{container_name}");
            if !builder.is_folder(&home) || builder.is_symbolic_link(&home) {
                continue;
            }
            let children = builder.children(&home)?;
            for (name, _) in children {
                if name.ends_with(".app") {
                    add_bundle(format!("{home}/{name}"), Some(home.clone()), builder, &mut found)?;
                }
            }
        }
    }
    Ok(found)
}

fn non_empty_string(info: &BTreeMap<String, PlistValue>, key: &str) -> Option<String> {
    match info.get(key) {
        Some(PlistValue::String(value)) if !value.is_empty() => Some(value.clone()),
        _ => None,
    }
}

fn string_or_empty(info: &BTreeMap<String, PlistValue>, key: &str) -> String {
    match info.get(key) {
        Some(PlistValue::String(value)) => value.clone(),
        _ => String::new(),
    }
}

/// Every bundle outside Apple's own, sorted by name.
pub fn list(
    builder: &mut RootFilesystemBuilder,
    icons: bool,
) -> Result<Vec<BrightonApp>, HFSPlusError> {
    let mut apps = Vec::new();
    for installed in installed_bundles(builder)? {
        let info = &installed.info;
        let last = installed
            .bundle
            .split('/')
            .filter(|component| !component.is_empty())
            .last()
            .unwrap_or("");
        let folder = last.strip_suffix(".app").unwrap_or(last).to_owned();
        let name = non_empty_string(info, "CFBundleDisplayName")
            .or_else(|| non_empty_string(info, "CFBundleName"))
            .unwrap_or_else(|| folder.clone());
        let version = match info.get("CFBundleShortVersionString") {
            Some(PlistValue::String(value)) => value.clone(),
            _ => string_or_empty(info, "CFBundleVersion"),
        };
        let icon = if icons {
            icon_of(&installed.bundle, info, builder)?
        } else {
            None
        };
        apps.push(BrightonApp {
            folder,
            name,
            bundle_identifier: installed.identifier.clone(),
            version,
            icon,
            is_protected: PROTECTED_IDENTIFIERS.contains(&installed.identifier.as_str()),
        });
    }
    apps.sort_by(|left, right| {
        left.name
            .to_lowercase()
            .cmp(&right.name.to_lowercase())
    });
    Ok(apps)
}

/// What removing the app of a folder name takes away: the whole container of
/// a user app, with its data.
pub fn removable_path(
    folder: &str,
    builder: &mut RootFilesystemBuilder,
) -> Result<Option<String>, HFSPlusError> {
    let suffix = format!("/{folder}.app");
    Ok(installed_bundles(builder)?
        .into_iter()
        .find(|bundle| bundle.bundle.ends_with(&suffix))
        .map(|bundle| bundle.container.unwrap_or(bundle.bundle)))
}

fn icon_files_from_array(value: Option<&PlistValue>, names: &mut Vec<String>) {
    if let Some(PlistValue::Array(items)) = value {
        for item in items {
            if let PlistValue::String(name) = item {
                names.push(name.clone());
            }
        }
    }
}

/// The icon file that fits a list row best: the largest one up to 256 pixels, else the smallest.
fn icon_of(
    bundle: &str,
    info: &BTreeMap<String, PlistValue>,
    builder: &mut RootFilesystemBuilder,
) -> Result<Option<Vec<u8>>, HFSPlusError> {
    let mut names: Vec<String> = Vec::new();
    icon_files_from_array(info.get("CFBundleIconFiles"), &mut names);
    if let Some(PlistValue::Dictionary(icons)) = info.get("CFBundleIcons") {
        if let Some(PlistValue::Dictionary(primary)) = icons.get("CFBundlePrimaryIcon") {
            icon_files_from_array(primary.get("CFBundleIconFiles"), &mut names);
        }
    }
    if let Some(PlistValue::String(file)) = info.get("CFBundleIconFile") {
        names.push(file.clone());
    }
    names.push("Icon.png".to_owned());
    names.push("Icon@2x.png".to_owned());
    let mut best: Option<(usize, Vec<u8>)> = None;
    let mut seen: HashSet<String> = HashSet::new();
    for name in names {
        if name.len() >= 128 || name.contains('/') {
            continue;
        }
        let base = name.strip_suffix(".png").unwrap_or(&name).to_owned();
        for candidate in [format!("{base}.png"), format!("{base}@2x.png")] {
            if !seen.insert(candidate.clone()) {
                continue;
            }
            let path = format!("{bundle}/{candidate}");
            if !builder.contains(&path) {
                continue;
            }
            let Ok(bytes) = builder.contents(&path) else {
                continue;
            };
            if bytes.len() > ICON_LIMIT {
                continue;
            }
            let Some(width) = png_width(&bytes) else {
                continue;
            };
            let better = match &best {
                Some((current_width, _)) => {
                    (width <= 256 && *current_width > 256)
                        || (width <= 256 && width > *current_width)
                        || (*current_width > 256 && width < *current_width)
                }
                None => true,
            };
            if better {
                best = Some((width, bytes));
            }
        }
    }
    Ok(best.map(|(_, bytes)| bytes))
}

/// Width from the IHDR chunk, which follows the CgBI chunk in iOS's own PNG files.
pub fn png_width(bytes: &[u8]) -> Option<usize> {
    const SIGNATURE: [u8; 8] = [0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A];
    if bytes.len() <= 33 || bytes[..8] != SIGNATURE {
        return None;
    }
    let mut offset = 8usize;
    for _ in 0..2 {
        if offset + 12 > bytes.len() {
            return None;
        }
        let length = u32::from_be_bytes([
            bytes[offset],
            bytes[offset + 1],
            bytes[offset + 2],
            bytes[offset + 3],
        ]) as usize;
        if &bytes[offset + 4..offset + 8] == b"IHDR" {
            if length != 13 || offset + 16 > bytes.len() {
                return None;
            }
            let width = u32::from_be_bytes([
                bytes[offset + 8],
                bytes[offset + 9],
                bytes[offset + 10],
                bytes[offset + 11],
            ]) as usize;
            return if width > 0 && width <= 4096 {
                Some(width)
            } else {
                None
            };
        }
        if length >= 64 {
            return None;
        }
        offset += 12 + length;
    }
    None
}
