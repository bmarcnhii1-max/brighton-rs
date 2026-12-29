//! Updates iOS 5's mobile installation cache (port of
//! `BrightonApplicationRegistration.swift`).

use std::collections::{BTreeMap, HashSet};

use crate::hfs::HFSPlusError;
use crate::plist::{self, PlistValue};
use crate::rootfs::RootFilesystemBuilder;

pub const PATH: &str = "/private/var/mobile/Library/Caches/com.apple.mobile.installation.plist";

/// Returns whether the cache file changed.
pub fn update(builder: &mut RootFilesystemBuilder) -> Result<bool, HFSPlusError> {
    let mut cache: BTreeMap<String, PlistValue> = BTreeMap::new();
    if builder.contains(PATH) {
        let bytes = builder.contents_with_limit(PATH, 16 << 20)?;
        cache = match plist::parse(&bytes) {
            Ok((PlistValue::Dictionary(values), _)) => values,
            _ => return Err(HFSPlusError::corrupt("mobile installation cache")),
        };
    }
    let previous = cache.clone();
    if cache
        .get("System")
        .is_some_and(|value| !matches!(value, PlistValue::Dictionary(_)))
        || cache
            .get("User")
            .is_some_and(|value| !matches!(value, PlistValue::Dictionary(_)))
    {
        return Err(HFSPlusError::corrupt(
            "mobile installation cache sections",
        ));
    }
    let mut system = match cache.get("System") {
        Some(PlistValue::Dictionary(values)) => values.clone(),
        _ => BTreeMap::new(),
    };
    let mut installed: HashSet<String> = HashSet::new();
    let applications = builder.children("/Applications")?;
    if applications.len() > 4096 {
        return Err(HFSPlusError::unsupported("too many application bundles"));
    }
    for (name, _) in &applications {
        if !name.ends_with(".app") {
            continue;
        }
        let bundle = format!("/Applications/{name}");
        let info_path = format!("{bundle}/Info.plist");
        if !builder.contains(&info_path) {
            continue;
        }
        let info_bytes = builder.contents_with_limit(&info_path, 4 << 20)?;
        let info = match plist::parse(&info_bytes) {
            Ok((PlistValue::Dictionary(values), _)) => values,
            _ => {
                return Err(HFSPlusError::corrupt(format!(
                    "application Info.plist: {bundle}"
                )))
            }
        };
        let identifier = match info.get("CFBundleIdentifier") {
            Some(PlistValue::String(identifier))
                if !identifier.is_empty() && identifier.len() <= 255 =>
            {
                identifier.clone()
            }
            _ => {
                return Err(HFSPlusError::corrupt(format!(
                    "application Info.plist: {bundle}"
                )))
            }
        };
        if !installed.insert(identifier.clone()) {
            return Err(HFSPlusError::corrupt(format!(
                "duplicate application identifier: {identifier}"
            )));
        }
        let mut entry = match system.get(&identifier) {
            Some(PlistValue::Dictionary(values)) => values.clone(),
            _ => BTreeMap::new(),
        };
        for (key, value) in info {
            entry.insert(key, value);
        }
        entry.insert("Path".to_owned(), PlistValue::String(bundle));
        entry.insert(
            "ApplicationType".to_owned(),
            PlistValue::String("System".to_owned()),
        );
        system.insert(identifier, PlistValue::Dictionary(entry));
    }
    let identifiers: Vec<String> = system.keys().cloned().collect();
    for identifier in identifiers {
        let remove = match system.get(&identifier) {
            Some(PlistValue::Dictionary(entry)) => match entry.get("Path") {
                Some(PlistValue::String(bundle)) if bundle.starts_with("/Applications/") => {
                    let rest = &bundle[14..];
                    let count = rest
                        .split('/')
                        .filter(|component| !component.is_empty())
                        .count();
                    count == 1 && !installed.contains(&identifier)
                }
                _ => false,
            },
            _ => false,
        };
        if remove {
            system.remove(&identifier);
        }
    }
    cache.insert("System".to_owned(), PlistValue::Dictionary(system));
    if !cache.contains_key("User") {
        cache.insert(
            "User".to_owned(),
            PlistValue::Dictionary(BTreeMap::new()),
        );
    }
    if !cache.contains_key("Metadata") {
        let version_path = "/System/Library/CoreServices/SystemVersion.plist";
        let bytes = builder.contents(version_path)?;
        let value = match plist::parse(&bytes) {
            Ok((value, _)) => value,
            Err(error) => {
                return Err(HFSPlusError::corrupt(format!(
                    "{version_path}: {error}"
                )))
            }
        };
        cache.insert("Metadata".to_owned(), value);
    }
    if cache == previous {
        return Ok(false);
    }
    let data = plist::serialize_with_format(
        &PlistValue::Dictionary(cache),
        plist::PlistFormat::Binary,
    )
    .map_err(|error| HFSPlusError::corrupt(format!("installation cache: {error}")))?;
    builder.add_folder("/private/var/mobile/Library/Caches", 501, 501, 0o755)?;
    builder.install_file(PATH, &data, 501, 501, 0o644)?;
    Ok(true)
}
