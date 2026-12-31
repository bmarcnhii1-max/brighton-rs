//! Cydia bootstrap, apt configuration and repair (port of
//! `BrightonCydiaBootstrap.swift`).

use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::application_registration;
use crate::apt_methods;
use crate::ctl_bootstrap;
use crate::disk_editor;
use crate::disk_options::{self, BrightonDiskOptions};
use crate::firmware::Firmware;
use crate::hfs::{FileVolumeSource, HFSPlusError, HFSPlusVolumeHeader};
use crate::hfs_volume::HFSPlusVolume;
use crate::keys::DeviceKind;
use crate::keys_bootstrap;
use crate::plist::{self, PlistFormat, PlistValue};
use crate::resources::{
    brighton_ios3_resources, brighton_trust_resources, brighton_trust_resources_ios3,
    brighton_trust_resources_ios5,
};
use crate::rootfs::{
    RootFilesystemBuilder, RootFilesystemRecipe, LOCKDOWND_IOS3_ACTIVATION,
};
use crate::ssh_bootstrap;
use crate::host_files::{host_file_info, replace_host_file};

pub const APT_CONFIGURATION_PATH: &str = "/private/etc/apt/apt.conf.d/99brighton";
pub const APT_CONFIGURATION: &[u8] = b"// the small ios disk cannot hold APT's two preallocated binary caches\nDir::Cache::pkgcache \"\";\nDir::Cache::srcpkgcache \"\";\n// a source that stops answering fails after 30 s instead of holding the refresh, see ios-tools/aptwrap\nDir::Bin::methods \"/usr/libexec/brighton-apt/methods\";\n// closed default repositories must not hold the entire refresh indefinitely\nAcquire::http::Timeout \"20\";\nAcquire::https::Timeout \"20\";\nAcquire::Retries \"0\";\n";
pub const APT_CACHE_PATHS: [&str; 4] = [
    "/private/var/cache/apt/pkgcache.bin",
    "/private/var/cache/apt/srcpkgcache.bin",
    "/private/var/mobile/Library/Caches/com.saurik.Cydia/pkgcache.bin",
    "/private/var/mobile/Library/Caches/com.saurik.Cydia/srcpkgcache.bin",
];
pub const CYDIA_PREFERENCES_PATH: &str = "/private/var/mobile/Library/Preferences/com.saurik.Cydia.plist";
pub const BOOTSTRAP_PATH: &str = "/usr/libexec/brighton-cydia/bootstrap";
pub const CYDIA_READY_PATH: &str = "/private/var/lib/brighton/cydia-ready";
pub const DEAD_SOURCE_KEYS: [&str; 1] = ["deb:http://repo666.ultrasn0w.com/:./"];

/// Windows checkouts without `eol=lf` wrote CRLF into the bootstrap script,
/// which bash rejects (`set -euo pipefail\r`). Strips every carriage return.
fn strip_carriage_returns(bytes: &[u8]) -> Vec<u8> {
    bytes.iter().copied().filter(|byte| *byte != 0x0D).collect()
}

/// Repairs CRLF line endings in an already-installed bootstrap script.
/// Returns whether the script changed.
pub fn repair_bootstrap_line_endings(
    builder: &mut RootFilesystemBuilder,
) -> Result<bool, HFSPlusError> {
    if !builder.contains(BOOTSTRAP_PATH) || builder.contains(CYDIA_READY_PATH) {
        return Ok(false);
    }
    let original = builder.contents(BOOTSTRAP_PATH)?;
    if !original.contains(&0x0D) {
        return Ok(false);
    }
    builder.replace_contents(BOOTSTRAP_PATH, &strip_carriage_returns(&original))?;
    Ok(true)
}

fn cydia_source(uri: &str, distribution: &str) -> (String, PlistValue) {
    let mut map = BTreeMap::new();
    map.insert("Type".to_owned(), PlistValue::String("deb".to_owned()));
    map.insert("URI".to_owned(), PlistValue::String(uri.to_owned()));
    map.insert(
        "Distribution".to_owned(),
        PlistValue::String(distribution.to_owned()),
    );
    map.insert(
        "Sections".to_owned(),
        PlistValue::Array(vec![PlistValue::String("main".to_owned())]),
    );
    (
        format!("deb:{uri}:{distribution}"),
        PlistValue::Dictionary(map),
    )
}

/// The sources Cydia starts with, minus the dead ones, in the form Cydia
/// itself stores them.
pub fn default_sources() -> PlistValue {
    let mut map = BTreeMap::new();
    for (key, value) in [
        cydia_source(
            "http://apt.thebigboss.org/repofiles/cydia/",
            "stable",
        ),
        cydia_source("http://modmyi.saurik.com/", "stable"),
        cydia_source("http://zodttd.saurik.com/repo/cydia/", "stable"),
    ] {
        map.insert(key, value);
    }
    PlistValue::Dictionary(map)
}

enum Preferences {
    Absent,
    Unreadable,
    Plist(BTreeMap<String, PlistValue>),
}

fn cydia_preferences(builder: &mut RootFilesystemBuilder) -> Result<Preferences, HFSPlusError> {
    if !builder.contains(CYDIA_PREFERENCES_PATH) {
        return Ok(Preferences::Absent);
    }
    let bytes = builder.contents(CYDIA_PREFERENCES_PATH)?;
    match plist::parse(&bytes) {
        Ok((PlistValue::Dictionary(values), _)) => Ok(Preferences::Plist(values)),
        _ => Ok(Preferences::Unreadable),
    }
}

pub fn sources_need_repair(builder: &mut RootFilesystemBuilder) -> Result<bool, HFSPlusError> {
    match cydia_preferences(builder)? {
        Preferences::Absent => Ok(true),
        Preferences::Unreadable => Ok(false),
        Preferences::Plist(plist) => {
            let Some(PlistValue::Dictionary(sources)) = plist.get("CydiaSources") else {
                return Ok(false);
            };
            Ok(DEAD_SOURCE_KEYS
                .iter()
                .any(|key| sources.contains_key(*key)))
        }
    }
}

/// A disk that never ran Cydia gets the live defaults; one that did keeps
/// every source of the user's except the dead ones.
pub fn repair_sources(builder: &mut RootFilesystemBuilder) -> Result<(), HFSPlusError> {
    let mut plist = match cydia_preferences(builder)? {
        Preferences::Absent => {
            let mut map = BTreeMap::new();
            map.insert("CydiaVersion".to_owned(), PlistValue::Integer(1));
            map.insert("CydiaSources".to_owned(), default_sources());
            map
        }
        Preferences::Unreadable => return Ok(()),
        Preferences::Plist(existing) => existing,
    };
    if let Some(PlistValue::Dictionary(sources)) = plist.get_mut("CydiaSources") {
        for key in DEAD_SOURCE_KEYS {
            sources.remove(key);
        }
    }
    let data = plist::serialize_with_format(
        &PlistValue::Dictionary(plist),
        PlistFormat::Binary,
    )
    .map_err(|error| HFSPlusError::corrupt(format!("Cydia preferences: {error}")))?;
    builder.install_file(CYDIA_PREFERENCES_PATH, &data, 501, 501, 0o600)
}

/// Root and /var share one RAM disk, relocating directories cannot free another partition.
pub fn prevent_stashing(builder: &mut RootFilesystemBuilder) -> Result<(), HFSPlusError> {
    builder.install_file("/.cydia_no_stash", &[], 0, 0, 0o644)
}

/// pam's preinst calls move.sh even when Cydia stashing is disabled, its setnsfpn needs iOS 4.
pub fn prevent_ios3_package_stashing(
    builder: &mut RootFilesystemBuilder,
) -> Result<bool, HFSPlusError> {
    const PATH: &str = "/usr/libexec/cydia/move.sh";
    const ORIGINAL: &str = "/usr/libexec/cydia/move.brighton-original.sh";
    const REGISTRY: &str = "/private/var/lib/dpkg/diversions";
    const WRAPPER: &[u8] = b"#!/bin/bash\nset -euo pipefail\nif [[ -f /.cydia_no_stash ]]; then\n    echo 'brighton: stashing disabled on the unified iOS 3 root' >&2\n    exit 0\nfi\nexec /usr/libexec/cydia/move.brighton-original.sh \"$@\"\n";
    let saved = if builder.contains(REGISTRY) {
        builder.contents_with_limit(REGISTRY, 1 << 20)?
    } else {
        Vec::new()
    };
    let Ok(text) = String::from_utf8(saved.clone()) else {
        return Err(HFSPlusError::corrupt("dpkg diversions"));
    };
    if text.contains('\0') {
        return Err(HFSPlusError::corrupt("dpkg diversions"));
    }
    let lines: Vec<&str> = text.split('\n').collect();
    if !text.is_empty() && !(text.ends_with('\n') && (lines.len() - 1) % 3 == 0) {
        return Err(HFSPlusError::corrupt("dpkg diversions"));
    }
    let mut found = false;
    let max = lines.len().saturating_sub(1);
    let mut index = 0;
    while index < max {
        if lines[index] == PATH {
            if lines.get(index + 1) != Some(&ORIGINAL) || lines.get(index + 2) != Some(&":") {
                return Err(HFSPlusError::unsupported(
                    "Cydia move.sh already has another diversion",
                ));
            }
            found = true;
        }
        index += 3;
    }
    if !found {
        if builder.contains(PATH) {
            let contents = builder.contents_with_limit(PATH, 64 << 10)?;
            builder.install_file(ORIGINAL, &contents, 0, 0, 0o755)?;
        }
        let mut updated = saved;
        updated.extend_from_slice(format!("{PATH}\n{ORIGINAL}\n:\n").as_bytes());
        builder.install_file(REGISTRY, &updated, 0, 0, 0o644)?;
    }
    let changed = !found
        || !builder.contains(PATH)
        || builder.contents(PATH)? != WRAPPER;
    if !builder.contains("/usr/libexec/cydia") {
        builder.add_folder("/usr/libexec/cydia", 0, 0, 0o755)?;
    }
    builder.install_file(PATH, WRAPPER, 0, 0, 0o755)?;
    Ok(changed)
}

pub fn trust_helper(firmware: Firmware) -> &'static [u8] {
    match firmware {
        Firmware::Ios3 => brighton_trust_resources_ios3::helper(),
        Firmware::Ios5 => brighton_trust_resources_ios5::helper(),
        Firmware::Ios6 => brighton_trust_resources::helper(),
    }
}

fn binary_plist(map: BTreeMap<String, PlistValue>, what: &str) -> Result<Vec<u8>, HFSPlusError> {
    plist::serialize_with_format(&PlistValue::Dictionary(map), PlistFormat::Binary)
        .map_err(|error| HFSPlusError::corrupt(format!("{what}: {error}")))
}

pub fn install_trust(
    builder: &mut RootFilesystemBuilder,
    firmware: Firmware,
) -> Result<(), HFSPlusError> {
    builder.install_file(
        "/usr/libexec/brighton_trust",
        trust_helper(firmware),
        0,
        0,
        0o755,
    )?;
    let mut job = BTreeMap::new();
    job.insert(
        "Label".to_owned(),
        PlistValue::String("dev.brighton.trust".to_owned()),
    );
    job.insert("RunAtLoad".to_owned(), PlistValue::Bool(true));
    job.insert(
        "ProgramArguments".to_owned(),
        PlistValue::Array(vec![PlistValue::String(
            "/usr/libexec/brighton_trust".to_owned(),
        )]),
    );
    job.insert(
        "StandardOutPath".to_owned(),
        PlistValue::String("/var/log/brighton-trust.log".to_owned()),
    );
    job.insert(
        "StandardErrorPath".to_owned(),
        PlistValue::String("/var/log/brighton-trust.log".to_owned()),
    );
    let data = binary_plist(job, "trust job")?;
    builder.install_file(
        "/System/Library/LaunchDaemons/dev.brighton.trust.plist",
        &data,
        0,
        0,
        0o644,
    )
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

pub fn configure_apt(builder: &mut RootFilesystemBuilder) -> Result<(), HFSPlusError> {
    let path = builder.resolved_path_with_final(APT_CONFIGURATION_PATH, false)?;
    let parent = posix_parent(&path);
    // A fresh iOS 6 root has no /private/etc/apt; apt7 owns it and is installed later.
    let mut missing: Vec<String> = Vec::new();
    let mut folder = parent;
    while folder != "/" && !builder.is_folder(&folder) {
        missing.push(folder.clone());
        folder = posix_parent(&folder);
    }
    for name in missing.iter().rev() {
        builder.add_folder(name, 0, 0, 0o755)?;
    }
    builder.install_file(&path, APT_CONFIGURATION, 0, 0, 0o644)?;
    for cache in APT_CACHE_PATHS {
        let resolved = builder.resolved_path_with_final(cache, false)?;
        if builder.contains(&resolved) {
            if builder.is_folder(&resolved) {
                return Err(HFSPlusError::corrupt(format!(
                    "APT cache is a directory: {cache}"
                )));
            }
            builder.remove(&resolved)?;
        }
    }
    Ok(())
}

/// On 9B206 gssc waits for the graphics service during the first boot,
/// blocking firmware.sh.
pub fn install_ios5_capability_snapshot(
    builder: &mut RootFilesystemBuilder,
) -> Result<bool, HFSPlusError> {
    const BOOTSTRAP: &str = "/usr/libexec/brighton-cydia/bootstrap";
    const DIRECTORY: &str = "/usr/libexec/brighton-cydia/ios5";
    const READY: &str = "/private/var/lib/brighton/cydia-ready";
    if !builder.contains(BOOTSTRAP) || builder.contains(READY) {
        return Ok(false);
    }
    let wrapper_path = format!("{DIRECTORY}/gssc");
    let stock_path = "export PATH=/usr/bin:/bin:/usr/sbin:/sbin";
    let staged_path = format!("export PATH={DIRECTORY}:/usr/bin:/bin:/usr/sbin:/sbin");
    let script = String::from_utf8_lossy(&builder.contents(BOOTSTRAP)?).into_owned();
    let lines: Vec<&str> = script.split('\n').collect();
    if !lines.contains(&stock_path) && !lines.contains(&staged_path.as_str()) {
        return Ok(false);
    }
    let profile_path = "/System/Library/CoreServices/SpringBoard.app/K48AP.plist";
    let data = builder.contents(profile_path)?;
    let capabilities = match plist::parse(&data) {
        Ok((PlistValue::Dictionary(plist), _)) => match plist.get("capabilities") {
            Some(PlistValue::Dictionary(capabilities)) if !capabilities.is_empty() => {
                capabilities.clone()
            }
            _ => return Err(HFSPlusError::corrupt("9B206 SpringBoard capabilities")),
        },
        _ => return Err(HFSPlusError::corrupt("9B206 SpringBoard capabilities")),
    };
    let mut keys: Vec<&String> = capabilities.keys().collect();
    keys.sort();
    let mut entries: Vec<String> = Vec::new();
    for key in keys {
        if !key.bytes().all(|byte| {
            byte.is_ascii_uppercase()
                || byte.is_ascii_lowercase()
                || byte.is_ascii_digit()
                || byte == b'-'
                || byte == b'_'
        }) {
            continue;
        }
        let Some(value) = capabilities.get(key) else {
            continue;
        };
        let number = match value {
            PlistValue::Integer(value) => value.to_string(),
            PlistValue::Real(value) if value.is_finite() => value.to_string(),
            PlistValue::Bool(value) => {
                if *value {
                    "1".to_owned()
                } else {
                    "0".to_owned()
                }
            }
            _ => continue,
        };
        if !number
            .bytes()
            .all(|byte| byte.is_ascii_digit() || byte == b'.')
        {
            continue;
        }
        entries.push(format!("    {key} = {number};"));
    }
    let mut program = String::from("#!/bin/bash\n/bin/cat <<'BRIGHTON_GSSC'\n{\n");
    program.push_str(&entries.join("\n"));
    program.push_str("\n}\nBRIGHTON_GSSC\n");
    let program = program.into_bytes();
    let mut changed = false;
    if !builder.contains(&wrapper_path) || builder.contents(&wrapper_path)? != program {
        if !builder.contains(DIRECTORY) {
            builder.add_folder(DIRECTORY, 0, 0, 0o755)?;
        }
        builder.install_file(&wrapper_path, &program, 0, 0, 0o755)?;
        changed = true;
    }
    if lines.contains(&stock_path) {
        let replaced: Vec<String> = lines
            .iter()
            .map(|line| {
                if *line == stock_path {
                    staged_path.clone()
                } else {
                    (*line).to_owned()
                }
            })
            .collect();
        builder.replace_contents(BOOTSTRAP, replaced.join("\n").as_bytes())?;
        changed = true;
    }
    Ok(changed)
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

/// Repairs a stopped persistent iOS disk without replacing preferences or
/// installed packages.
pub fn repair_if_needed(
    root_filesystem: &Path,
    device: DeviceKind,
) -> Result<bool, HFSPlusError> {
    let firmware = device.firmware();
    let ios5 = firmware == Firmware::Ios5;
    let values = host_file_info(root_filesystem).map_err(io_error)?;
    let original_size = values.size;
    if !values.is_regular_file || values.is_symbolic_link || original_size == 0 {
        return Err(HFSPlusError::unsupported(
            "Cydia repair requires a regular ios disk",
        ));
    }
    // The session API also accepts raw block images; only HFS+ has an iOS file tree.
    if original_size < 1026 {
        return Ok(false);
    }
    let mut input = File::open(root_filesystem).map_err(io_error)?;
    input.seek(SeekFrom::Start(1024)).map_err(io_error)?;
    let mut signature = [0u8; 2];
    input.read_exact(&mut signature).map_err(io_error)?;
    drop(input);
    if signature != [0x48, 0x2B] && signature != [0x48, 0x58] {
        return Ok(false);
    }
    let volume = HFSPlusVolume::open(Box::new(
        FileVolumeSource::open(root_filesystem).map_err(io_error)?,
    ))?;
    let journaled = volume.header.attributes() & HFSPlusVolumeHeader::JOURNALED_ATTRIBUTE != 0;
    let builder = RootFilesystemBuilder::new(volume)?;

    let temporary = root_filesystem.with_file_name(format!(
        ".cydia-repair-{}.hfs",
        unique_id()
    ));
    let temporary_inside = temporary.clone();
    let result = (move || -> Result<bool, HFSPlusError> {
        let mut builder = builder;
        let temporary = temporary_inside.as_path();
        let flags = BrightonDiskOptions::flags(&mut builder)? & disk_options::ALL;
        let services_changed = if firmware == Firmware::Ios3 {
            RootFilesystemRecipe::install_ios3_services(
                &mut builder,
                if flags & disk_options::NETWORK == 0 {
                    None
                } else {
                    Some(brighton_ios3_resources::netd())
                },
            )?
        } else {
            false
        };
        let bootstrap_changed = repair_bootstrap_line_endings(&mut builder)?;
        let capabilities_changed = ios5 && install_ios5_capability_snapshot(&mut builder)?;
        let activation_changed = if firmware == Firmware::Ios3 {
            RootFilesystemRecipe::apply_hactivation_with_site(
                &mut builder,
                LOCKDOWND_IOS3_ACTIVATION,
                "7C145",
            )?
        } else {
            false
        };
        let wants_trust = flags & disk_options::CERTIFICATES != 0;
        // Imported disks of another build keep their SpringBoard untouched.
        let spring_board_path = RootFilesystemRecipe::SPRING_BOARD_PATH;
        let name_changed = if firmware == Firmware::Ios3 {
            if builder.contains(spring_board_path) {
                RootFilesystemRecipe::apply_ios3_status_bar_name(&mut builder)?
            } else {
                false
            }
        } else if builder.contains(spring_board_path) {
            let spring_board = builder.contents(spring_board_path)?;
            if RootFilesystemRecipe::status_bar_name(&spring_board).is_some() {
                RootFilesystemRecipe::apply_status_bar_name(&mut builder)?
            } else {
                false
            }
        } else {
            false
        };
        // Imported disks without brighton_netd have no link for the forward to reach.
        let wants_ssh =
            (ios5 || flags & disk_options::NETWORK != 0) && builder.contains("/usr/libexec/brighton_netd");
        let melder = builder.resolved_path("/Applications/Melder.app/Melder")?;
        let application = if builder.contains(&melder) {
            melder
        } else {
            builder.resolved_path("/Applications/Cydia.app/Cydia")?
        };
        let cydia = builder.contains(&application);
        let stashing_changed =
            cydia && firmware == Firmware::Ios3 && prevent_ios3_package_stashing(&mut builder)?;
        let apt_path = builder.resolved_path_with_final(APT_CONFIGURATION_PATH, false)?;
        let apt = !cydia
            || (builder.contains(&apt_path) && builder.contents(&apt_path)? == APT_CONFIGURATION);
        let sources = !cydia || !sources_need_repair(&mut builder)?;
        let methods = !cydia || apt_methods::is_installed(&mut builder, firmware)?;
        let trust_path = "/usr/libexec/brighton_trust";
        let trust = !wants_trust
            || (builder.contains(trust_path)
                && builder.contains("/System/Library/LaunchDaemons/dev.brighton.trust.plist")
                && builder.contents(trust_path)? == trust_helper(firmware));
        let ssh = !wants_ssh || ssh_bootstrap::is_installed(&mut builder, firmware)?;
        // The PC keyboard reaches iOS 6 through brighton_keys.
        let keys = !wants_ssh
            || firmware != Firmware::Ios6
            || keys_bootstrap::is_installed(&mut builder)?;
        // The control program registers bundles locally during bootstrap and over ssh after boot.
        let wants_ctl =
            cydia || builder.contains("/usr/libexec/brighton-cydia/bootstrap");
        let ctl = !wants_ctl || ctl_bootstrap::is_installed(&mut builder, firmware)?;
        let graphics = RootFilesystemRecipe::hardware_graphics(&mut builder)?;
        let registration = firmware == Firmware::Ios6
            || !application_registration::update(&mut builder)?;
        if (!cydia || builder.contains("/.cydia_no_stash"))
            && trust
            && !name_changed
            && apt
            && ssh
            && ctl
            && sources
            && methods
            && graphics
            && registration
            && keys
            && !activation_changed
            && !services_changed
            && !stashing_changed
            && !bootstrap_changed
            && !capabilities_changed
        {
            return Ok(false);
        }
        if cydia {
            prevent_stashing(&mut builder)?;
            if !apt {
                configure_apt(&mut builder)?;
            }
            if !sources {
                repair_sources(&mut builder)?;
            }
            if !methods {
                apt_methods::install(&mut builder, firmware)?;
            }
        }
        if !trust {
            install_trust(&mut builder, firmware)?;
        }
        if !ssh {
            ssh_bootstrap::install(&mut builder, firmware)?;
        }
        if !keys {
            keys_bootstrap::install(&mut builder)?;
        }
        if !ctl {
            ctl_bootstrap::install(&mut builder, firmware)?;
        }
        if !graphics {
            RootFilesystemRecipe::set_hardware_graphics(&mut builder)?;
        }
        if journaled {
            builder.journal(8 << 20)?;
        }
        let free = builder.volume_free_bytes().min(8 << 20);
        builder.write(&temporary, free, Some(original_size), |_| {})?;
        let mut verified = RootFilesystemBuilder::new(HFSPlusVolume::open(Box::new(
            FileVolumeSource::open(&temporary).map_err(io_error)?,
        ))?)?;
        let name_path = if firmware == Firmware::Ios3 {
            disk_editor::SPRINGBOARD_PREFERENCES
        } else {
            spring_board_path
        };
        let verified_ok = (!cydia
            || (verified.contains("/.cydia_no_stash") && verified.contains(&application)))
            && (!cydia || verified.contents(&apt_path)? == APT_CONFIGURATION)
            && (!wants_trust || verified.contains("/usr/libexec/brighton_trust"))
            && (!wants_ssh || ssh_bootstrap::is_installed(&mut verified, firmware)?)
            && (!wants_ctl || ctl_bootstrap::is_installed(&mut verified, firmware)?)
            && RootFilesystemRecipe::hardware_graphics(&mut verified)?
            && (!cydia || !sources_need_repair(&mut verified)?)
            && (!cydia || apt_methods::is_installed(&mut verified, firmware)?)
            && (!bootstrap_changed
                || verified.contains(BOOTSTRAP_PATH)
                    && !verified.contents(BOOTSTRAP_PATH)?.contains(&0x0D))
            && (!name_changed
                || verified.contents(name_path)? == builder.contents(name_path)?)
            && verified.file_count() == builder.file_count();
        drop(verified);
        if !verified_ok {
            return Err(HFSPlusError::corrupt("Cydia repair verification"));
        }
        drop(builder);
        let output = File::options()
            .write(true)
            .open(temporary)
            .map_err(io_error)?;
        output.sync_all().map_err(io_error)?;
        drop(output);
        replace_host_file(temporary, root_filesystem).map_err(io_error)?;
        Ok(true)
    })();
    match result {
        Ok(changed) => Ok(changed),
        Err(error) => {
            if temporary.exists() {
                if let Err(cleanup) = fs::remove_file(&temporary) {
                    return Err(HFSPlusError::unsupported(format!(
                        "Cydia repair failed: {error}; cleanup failed: {cleanup}"
                    )));
                }
            }
            Err(error)
        }
    }
}

// --- minimal JSON reader for the staged Cydia manifest ----------------------

#[derive(Debug)]
#[allow(dead_code)]
enum JsonValue {
    Null,
    Bool(bool),
    Number(String),
    String(String),
    Array(Vec<JsonValue>),
    Object(BTreeMap<String, JsonValue>),
}

struct JsonParser<'a> {
    bytes: &'a [u8],
    position: usize,
}

impl<'a> JsonParser<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, position: 0 }
    }

    fn skip_whitespace(&mut self) {
        while let Some(&byte) = self.bytes.get(self.position) {
            if matches!(byte, b' ' | b'\t' | b'\n' | b'\r') {
                self.position += 1;
            } else {
                break;
            }
        }
    }

    fn parse(&mut self) -> Result<JsonValue, HFSPlusError> {
        self.skip_whitespace();
        let value = self.parse_value()?;
        self.skip_whitespace();
        if self.position != self.bytes.len() {
            return Err(HFSPlusError::corrupt("Cydia manifest"));
        }
        Ok(value)
    }

    fn parse_value(&mut self) -> Result<JsonValue, HFSPlusError> {
        self.skip_whitespace();
        match self.bytes.get(self.position).copied() {
            Some(b'{') => self.parse_object(),
            Some(b'[') => self.parse_array(),
            Some(b'"') => Ok(JsonValue::String(self.parse_string()?)),
            Some(b't') => {
                self.expect(b"true")?;
                Ok(JsonValue::Bool(true))
            }
            Some(b'f') => {
                self.expect(b"false")?;
                Ok(JsonValue::Bool(false))
            }
            Some(b'n') => {
                self.expect(b"null")?;
                Ok(JsonValue::Null)
            }
            Some(byte) if byte == b'-' || byte.is_ascii_digit() => {
                Ok(JsonValue::Number(self.parse_number()?))
            }
            _ => Err(HFSPlusError::corrupt("Cydia manifest")),
        }
    }

    fn expect(&mut self, text: &[u8]) -> Result<(), HFSPlusError> {
        if self.bytes.get(self.position..self.position + text.len()) == Some(text) {
            self.position += text.len();
            Ok(())
        } else {
            Err(HFSPlusError::corrupt("Cydia manifest"))
        }
    }

    fn parse_string(&mut self) -> Result<String, HFSPlusError> {
        self.expect(b"\"")?;
        let mut out: Vec<u8> = Vec::new();
        loop {
            let Some(&byte) = self.bytes.get(self.position) else {
                return Err(HFSPlusError::corrupt("Cydia manifest"));
            };
            self.position += 1;
            match byte {
                b'"' => break,
                b'\\' => {
                    let Some(&escape) = self.bytes.get(self.position) else {
                        return Err(HFSPlusError::corrupt("Cydia manifest"));
                    };
                    self.position += 1;
                    match escape {
                        b'"' => out.push(b'"'),
                        b'\\' => out.push(b'\\'),
                        b'/' => out.push(b'/'),
                        b'b' => out.push(0x08),
                        b'f' => out.push(0x0C),
                        b'n' => out.push(b'\n'),
                        b'r' => out.push(b'\r'),
                        b't' => out.push(b'\t'),
                        b'u' => {
                            let first = self.parse_hex4()?;
                            let code = if (0xD800..=0xDBFF).contains(&first) {
                                self.expect(b"\\u")?;
                                let second = self.parse_hex4()?;
                                if !(0xDC00..=0xDFFF).contains(&second) {
                                    return Err(HFSPlusError::corrupt("Cydia manifest"));
                                }
                                0x10000
                                    + ((u32::from(first) - 0xD800) << 10)
                                    + (u32::from(second) - 0xDC00)
                            } else {
                                u32::from(first)
                            };
                            let Some(character) = char::from_u32(code) else {
                                return Err(HFSPlusError::corrupt("Cydia manifest"));
                            };
                            let mut buffer = [0u8; 4];
                            out.extend_from_slice(character.encode_utf8(&mut buffer).as_bytes());
                        }
                        _ => return Err(HFSPlusError::corrupt("Cydia manifest")),
                    }
                }
                byte if byte < 0x20 => return Err(HFSPlusError::corrupt("Cydia manifest")),
                other => out.push(other),
            }
        }
        String::from_utf8(out).map_err(|_| HFSPlusError::corrupt("Cydia manifest"))
    }

    fn parse_hex4(&mut self) -> Result<u16, HFSPlusError> {
        let slice = self
            .bytes
            .get(self.position..self.position + 4)
            .ok_or_else(|| HFSPlusError::corrupt("Cydia manifest"))?;
        let text = std::str::from_utf8(slice).map_err(|_| HFSPlusError::corrupt("Cydia manifest"))?;
        let value = u16::from_str_radix(text, 16)
            .map_err(|_| HFSPlusError::corrupt("Cydia manifest"))?;
        self.position += 4;
        Ok(value)
    }

    fn parse_number(&mut self) -> Result<String, HFSPlusError> {
        let start = self.position;
        if self.bytes.get(self.position) == Some(&b'-') {
            self.position += 1;
        }
        while let Some(&byte) = self.bytes.get(self.position) {
            if byte.is_ascii_digit() || matches!(byte, b'.' | b'e' | b'E' | b'+' | b'-') {
                self.position += 1;
            } else {
                break;
            }
        }
        if start == self.position {
            return Err(HFSPlusError::corrupt("Cydia manifest"));
        }
        Ok(String::from_utf8_lossy(&self.bytes[start..self.position]).into_owned())
    }

    fn parse_array(&mut self) -> Result<JsonValue, HFSPlusError> {
        self.expect(b"[")?;
        self.skip_whitespace();
        let mut values = Vec::new();
        if self.bytes.get(self.position) == Some(&b']') {
            self.position += 1;
            return Ok(JsonValue::Array(values));
        }
        loop {
            values.push(self.parse_value()?);
            self.skip_whitespace();
            match self.bytes.get(self.position) {
                Some(b',') => {
                    self.position += 1;
                    self.skip_whitespace();
                }
                Some(b']') => {
                    self.position += 1;
                    break;
                }
                _ => return Err(HFSPlusError::corrupt("Cydia manifest")),
            }
        }
        Ok(JsonValue::Array(values))
    }

    fn parse_object(&mut self) -> Result<JsonValue, HFSPlusError> {
        self.expect(b"{")?;
        self.skip_whitespace();
        let mut map = BTreeMap::new();
        if self.bytes.get(self.position) == Some(&b'}') {
            self.position += 1;
            return Ok(JsonValue::Object(map));
        }
        loop {
            self.skip_whitespace();
            let key = self.parse_string()?;
            self.skip_whitespace();
            self.expect(b":")?;
            let value = self.parse_value()?;
            map.insert(key, value);
            self.skip_whitespace();
            match self.bytes.get(self.position) {
                Some(b',') => {
                    self.position += 1;
                    self.skip_whitespace();
                }
                Some(b'}') => {
                    self.position += 1;
                    break;
                }
                _ => return Err(HFSPlusError::corrupt("Cydia manifest")),
            }
        }
        Ok(JsonValue::Object(map))
    }
}

struct Entry {
    path: String,
    kind: String,
    source: Option<String>,
    size: Option<u64>,
    target: Option<String>,
    mode: u16,
    owner: u32,
    group: u32,
}

fn decode_entry(value: JsonValue) -> Result<Entry, HFSPlusError> {
    let JsonValue::Object(mut object) = value else {
        return Err(HFSPlusError::corrupt("Cydia manifest"));
    };
    let required_string = |object: &mut BTreeMap<String, JsonValue>, key: &str| {
        match object.remove(key) {
            Some(JsonValue::String(value)) => Ok(value),
            _ => Err(HFSPlusError::corrupt("Cydia manifest")),
        }
    };
    let optional_string = |object: &mut BTreeMap<String, JsonValue>, key: &str| match object.remove(key) {
        None | Some(JsonValue::Null) => Ok(None),
        Some(JsonValue::String(value)) => Ok(Some(value)),
        _ => Err(HFSPlusError::corrupt("Cydia manifest")),
    };
    let optional_u64 = |object: &mut BTreeMap<String, JsonValue>, key: &str| match object.remove(key) {
        None | Some(JsonValue::Null) => Ok(None),
        Some(JsonValue::Number(text)) => text
            .parse::<u64>()
            .map(Some)
            .map_err(|_| HFSPlusError::corrupt("Cydia manifest")),
        _ => Err(HFSPlusError::corrupt("Cydia manifest")),
    };
    let path = required_string(&mut object, "path")?;
    let kind = required_string(&mut object, "kind")?;
    let source = optional_string(&mut object, "source")?;
    let size = optional_u64(&mut object, "size")?;
    let target = optional_string(&mut object, "target")?;
    let mode_value = optional_u64(&mut object, "mode")?
        .ok_or_else(|| HFSPlusError::corrupt("Cydia manifest"))?;
    let owner_value = optional_u64(&mut object, "owner")?
        .ok_or_else(|| HFSPlusError::corrupt("Cydia manifest"))?;
    let group_value = optional_u64(&mut object, "group")?
        .ok_or_else(|| HFSPlusError::corrupt("Cydia manifest"))?;
    let mode = u16::try_from(mode_value).map_err(|_| HFSPlusError::corrupt("Cydia manifest"))?;
    let owner = u32::try_from(owner_value).map_err(|_| HFSPlusError::corrupt("Cydia manifest"))?;
    let group = u32::try_from(group_value).map_err(|_| HFSPlusError::corrupt("Cydia manifest"))?;
    Ok(Entry {
        path,
        kind,
        source,
        size,
        target,
        mode,
        owner,
        group,
    })
}

fn decode_manifest(bytes: &[u8]) -> Result<Vec<Entry>, HFSPlusError> {
    let mut parser = JsonParser::new(bytes);
    let value = parser.parse()?;
    let JsonValue::Array(values) = value else {
        return Err(HFSPlusError::corrupt("Cydia manifest"));
    };
    if values.len() > 20_000 {
        return Err(HFSPlusError::corrupt("Cydia entry count"));
    }
    let mut entries = Vec::with_capacity(values.len());
    for value in values {
        entries.push(decode_entry(value)?);
    }
    Ok(entries)
}

fn ensure_directory_tree(
    builder: &mut RootFilesystemBuilder,
    path: &str,
) -> Result<(), HFSPlusError> {
    if path == "/" {
        return Ok(());
    }
    let canonical = builder.resolved_path(path)?;
    if builder.is_folder(&canonical) {
        return Ok(());
    }
    ensure_directory_tree(builder, &posix_parent(&canonical))?;
    builder.add_folder(&canonical, 0, 0, 0o755)
}

pub fn install(
    stage: &Path,
    builder: &mut RootFilesystemBuilder,
    certificates: bool,
    firmware: Firmware,
) -> Result<(), HFSPlusError> {
    prevent_stashing(builder)?;
    if certificates {
        install_trust(builder, firmware)?;
    }
    let manifest = fs::read(stage.join("manifest.json")).map_err(io_error)?;
    if manifest.len() > 8 << 20 {
        return Err(HFSPlusError::corrupt("Cydia manifest size"));
    }
    let entries = decode_manifest(&manifest)?;

    for entry in entries {
        let components: Vec<&str> = entry.path.split('/').collect();
        if !entry.path.starts_with('/')
            || entry.path.len() > 1024
            || entry.path.contains('\0')
            || components
                .iter()
                .skip(1)
                .any(|component| component.is_empty() || *component == "." || *component == "..")
        {
            return Err(HFSPlusError::corrupt("Cydia payload path"));
        }
        let path = builder.resolved_path_with_final(&entry.path, false)?;
        ensure_directory_tree(builder, &posix_parent(&path))?;
        match entry.kind.as_str() {
            "directory" => {
                let folder = builder.resolved_path(&path)?;
                builder.add_folder(&folder, entry.owner, entry.group, entry.mode)?;
            }
            "file" => {
                let Some(source) = entry.source else {
                    return Err(HFSPlusError::corrupt("Cydia staged file"));
                };
                let Some(blob) = source.strip_prefix("blob-") else {
                    return Err(HFSPlusError::corrupt("Cydia staged file"));
                };
                let Some(size) = entry.size else {
                    return Err(HFSPlusError::corrupt("Cydia staged file"));
                };
                if blob.is_empty()
                    || !blob.bytes().all(|byte| byte.is_ascii_digit())
                    || size > 32 << 20
                {
                    return Err(HFSPlusError::corrupt("Cydia staged file"));
                }
                let url = stage.join(&source);
                let metadata = fs::symlink_metadata(&url)
                    .map_err(|_| HFSPlusError::corrupt("Cydia file size"))?;
                if !metadata.is_file()
                    || metadata.file_type().is_symlink()
                    || metadata.len() != size
                {
                    return Err(HFSPlusError::corrupt("Cydia file size"));
                }
                builder.install_file_from(
                    &path,
                    &url,
                    size,
                    entry.owner,
                    entry.group,
                    entry.mode,
                )?;
            }
            "symlink" => {
                let Some(target) = entry.target else {
                    return Err(HFSPlusError::corrupt("Cydia symlink"));
                };
                if target.is_empty() || target.contains('\0') {
                    return Err(HFSPlusError::corrupt("Cydia symlink"));
                }
                builder.install_symbolic_link(
                    &path,
                    &target,
                    entry.owner,
                    entry.group,
                )?;
                let _ = builder.resolved_path(&path)?;
            }
            _ => return Err(HFSPlusError::corrupt("Cydia entry kind")),
        }
    }
    if firmware == Firmware::Ios3 {
        prevent_ios3_package_stashing(builder)?;
    }
    repair_bootstrap_line_endings(builder)?;
    if firmware == Firmware::Ios5 {
        install_ios5_capability_snapshot(builder)?;
    }
    for path in [
        "/var/lib/dpkg/updates",
        "/var/lib/dpkg/triggers",
        "/var/lib/cydia",
        "/var/log",
    ] {
        ensure_directory_tree(builder, path)?;
    }
    configure_apt(builder)?;
    repair_sources(builder)?;
    apt_methods::install(builder, firmware)?;
    let mut job = BTreeMap::new();
    job.insert(
        "Label".to_owned(),
        PlistValue::String("dev.brighton.cydia-bootstrap".to_owned()),
    );
    job.insert("RunAtLoad".to_owned(), PlistValue::Bool(true));
    job.insert(
        "ProgramArguments".to_owned(),
        PlistValue::Array(vec![
            PlistValue::String("/bin/bash".to_owned()),
            PlistValue::String("/usr/libexec/brighton-cydia/bootstrap".to_owned()),
        ]),
    );
    job.insert(
        "StandardOutPath".to_owned(),
        PlistValue::String("/var/log/brighton-cydia-launch.log".to_owned()),
    );
    job.insert(
        "StandardErrorPath".to_owned(),
        PlistValue::String("/var/log/brighton-cydia-launch.log".to_owned()),
    );
    let data = binary_plist(job, "Cydia bootstrap job")?;
    builder.install_file(
        "/System/Library/LaunchDaemons/dev.brighton.cydia-bootstrap.plist",
        &data,
        0,
        0,
        0o644,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crlf_bootstrap_script_normalizes_to_lf() {
        let repaired = strip_carriage_returns(b"#!/bin/bash\r\nset -euo pipefail\r\n");
        assert_eq!(repaired, b"#!/bin/bash\nset -euo pipefail\n");
        assert!(!repaired.contains(&0x0D));
    }

    #[test]
    fn lf_and_empty_scripts_are_unchanged() {
        assert_eq!(strip_carriage_returns(b"#!/bin/bash\n"), b"#!/bin/bash\n");
        assert!(strip_carriage_returns(b"").is_empty());
        // A lone CR (old Mac ending) goes too, matching the Swift repair.
        assert_eq!(strip_carriage_returns(b"a\rb"), b"ab");
    }
}

