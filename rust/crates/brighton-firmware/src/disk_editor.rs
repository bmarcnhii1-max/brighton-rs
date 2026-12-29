//! Edits the files of a stopped iOS disk: applications, media, options
//! (port of `BrightonDiskEditor.swift`).

use std::collections::HashSet;
use std::fmt;
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::application_registration;
use crate::apps::{self, BrightonApp};
use crate::code_directory;
use crate::ctl_bootstrap;
use crate::cydia_bootstrap;
use crate::disk_options::{self, BrightonDiskOptions};
use crate::firmware::Firmware;
use crate::hfs::{FileVolumeSource, HFSPlusError, HFSPlusVolumeHeader};
use crate::hfs_volume::HFSPlusVolume;
use crate::host_files::{host_file_info, replace_host_file};
use crate::ipa_installer::{self, InstallError, InstalledApp};
use crate::ios5_network;
use crate::plist::{self, PlistValue};
use crate::rootfs::{
    RootFilesystemBuilder, RootFilesystemRecipe, LOCKDOWND_IOS5_ACTIVATION,
};
use crate::ssh_bootstrap;
use crate::time_zone;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Failure {
    NotHFSPlus,
    BadName(String),
    UnknownApp(String),
}

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotHFSPlus => write!(f, "the ios disk is not an hfs+ volume"),
            Self::BadName(name) => write!(f, "{name} is not a usable file name"),
            Self::UnknownApp(name) => write!(f, "no application {name} in the ios"),
        }
    }
}

impl std::error::Error for Failure {}

#[derive(Debug)]
pub enum DiskEditorError {
    Failure(Failure),
    Hfs(HFSPlusError),
    Io(std::io::Error),
    Install(InstallError),
}

impl fmt::Display for DiskEditorError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Failure(error) => write!(f, "{error}"),
            Self::Hfs(error) => write!(f, "{error}"),
            Self::Io(error) => write!(f, "{error}"),
            Self::Install(error) => write!(f, "{error}"),
        }
    }
}

impl std::error::Error for DiskEditorError {}

impl From<Failure> for DiskEditorError {
    fn from(error: Failure) -> Self {
        Self::Failure(error)
    }
}

impl From<HFSPlusError> for DiskEditorError {
    fn from(error: HFSPlusError) -> Self {
        Self::Hfs(error)
    }
}

impl From<std::io::Error> for DiskEditorError {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error)
    }
}

impl From<InstallError> for DiskEditorError {
    fn from(error: InstallError) -> Self {
        Self::Install(error)
    }
}

/// Edits the files of a stopped iOS disk. The edits collect in memory and
/// `commit` rewrites the volume next to the disk and swaps it in with one
/// rename, so a failure at any point leaves the previous disk as it was.
pub struct BrightonDiskEditor {
    disk: PathBuf,
    builder: RootFilesystemBuilder,
    original_size: u64,
    journaled: bool,
    changed: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u32)]
pub enum Kind {
    /// Goes to `/var/mobile/Media/DCIM/100APPLE`, the photos app finds it after the next scan.
    Photo = 1,
    /// Goes to `/var/mobile/Media/Brighton/Inbox`, the iOS installs or imports it at boot.
    Inbox = 2,
    /// Goes to `/var/mobile/Media/Brighton/Files`.
    File = 3,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OptionKind {
    StatusBarName,
}

impl OptionKind {
    pub fn flag(self) -> u32 {
        match self {
            Self::StatusBarName => disk_options::STATUS_BAR_NAME,
        }
    }
}

pub const PHOTO_FOLDER: &str = "/private/var/mobile/Media/DCIM/100APPLE";
pub const INBOX_FOLDER: &str = "/private/var/mobile/Media/Brighton/Inbox";
pub const FILES_FOLDER: &str = "/private/var/mobile/Media/Brighton/Files";
pub const MOBILE: u32 = 501;
const NAME_LIMIT: usize = 128;
pub const SPRINGBOARD_PREFERENCES: &str =
    "/private/var/mobile/Library/Preferences/com.apple.springboard.plist";
pub const CARRIER_KEY: &str = "SBFakeCarrier";
pub const CARRIER_NAME_LIMIT: usize = 24;

static UNIQUE_COUNTER: AtomicU64 = AtomicU64::new(0);

fn unique_id() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    let counter = UNIQUE_COUNTER.fetch_add(1, Ordering::Relaxed);
    format!("{:x}{:x}{:x}", std::process::id(), nanos, counter)
}

fn plist_corrupt(path: &str, error: plist::PlistError) -> HFSPlusError {
    HFSPlusError::corrupt(format!("{path}: {error}"))
}

impl BrightonDiskEditor {
    pub fn new(disk: &Path) -> Result<Self, DiskEditorError> {
        let values = host_file_info(disk)?;
        let size = values.size;
        if !values.is_regular_file || values.is_symbolic_link || size <= 1026 {
            return Err(HFSPlusError::unsupported("editing needs a regular ios disk").into());
        }
        let mut input = File::open(disk)?;
        input.seek(SeekFrom::Start(1024))?;
        let mut signature = [0u8; 2];
        input.read_exact(&mut signature)?;
        drop(input);
        if signature != [0x48, 0x2B] && signature != [0x48, 0x58] {
            return Err(Failure::NotHFSPlus.into());
        }
        let volume = HFSPlusVolume::open(Box::new(FileVolumeSource::open(disk)?))?;
        let journaled =
            volume.header.attributes() & HFSPlusVolumeHeader::JOURNALED_ATTRIBUTE != 0;
        let builder = RootFilesystemBuilder::new(volume)?;
        Ok(Self {
            disk: disk.to_path_buf(),
            builder,
            original_size: size,
            journaled,
            changed: false,
        })
    }

    pub fn apps(&mut self, icons: bool) -> Result<Vec<BrightonApp>, HFSPlusError> {
        apps::list(&mut self.builder, icons)
    }

    pub fn exists(&self, path: &str) -> bool {
        self.builder.contains(path)
    }

    pub fn children(&mut self, path: &str) -> Result<Vec<String>, HFSPlusError> {
        Ok(self
            .builder
            .children(path)?
            .into_iter()
            .map(|(name, _)| name)
            .collect())
    }

    pub fn read(&mut self, path: &str) -> Result<Vec<u8>, HFSPlusError> {
        self.builder.contents(path)
    }

    pub fn free_bytes(&self) -> u64 {
        self.builder.volume_free_bytes()
    }

    /// Removes a file or folder, as `rm -rf` would; written by `commit()`.
    pub fn remove_item(&mut self, path: &str) -> Result<(), HFSPlusError> {
        if !self.builder.contains(path) {
            return Ok(());
        }
        self.builder.remove(path)?;
        self.changed = true;
        Ok(())
    }

    /// Copies the apps of the IPA files into /Applications, and returns their names.
    pub fn install_ipas(
        &mut self,
        urls: &[PathBuf],
        staging: &Path,
    ) -> Result<Vec<InstalledApp>, DiskEditorError> {
        let installed = ipa_installer::install(urls, &mut self.builder, staging)?;
        self.forget_installed_apps()?;
        self.changed = true;
        Ok(installed)
    }

    pub fn remove_app(&mut self, folder: &str) -> Result<(), DiskEditorError> {
        if !Self::is_plain_name(folder) {
            return Err(Failure::UnknownApp(folder.to_owned()).into());
        }
        let app = self
            .apps(false)?
            .into_iter()
            .find(|app| app.folder == folder)
            .ok_or_else(|| Failure::UnknownApp(folder.to_owned()))?;
        if app.is_protected {
            return Err(Failure::UnknownApp(folder.to_owned()).into());
        }
        let Some(path) = apps::removable_path(folder, &mut self.builder)? else {
            return Err(Failure::UnknownApp(folder.to_owned()).into());
        };
        self.builder.remove(&path)?;
        self.forget_installed_apps()?;
        self.changed = true;
        Ok(())
    }

    /// SpringBoard lists the apps of its installation cache and launch
    /// services database, and builds them again from /Applications when missing.
    fn forget_installed_apps(&mut self) -> Result<(), HFSPlusError> {
        let build = self.build_version()?;
        let installation_map = matches!(build.as_deref(), Some("9B206" | "7C145"));
        if installation_map {
            application_registration::update(&mut self.builder)?;
        }
        let caches = "/private/var/mobile/Library/Caches";
        if !self.builder.is_folder(caches) {
            return Ok(());
        }
        let names: Vec<String> = self
            .builder
            .children(caches)?
            .into_iter()
            .map(|(name, _)| name)
            .collect();
        for name in names {
            if (!installation_map && name.starts_with("com.apple.mobile.installation"))
                || name.starts_with("com.apple.LaunchServices-")
                || name == "com.apple.IconsCache"
            {
                self.builder.remove(&format!("{caches}/{name}"))?;
            }
        }
        Ok(())
    }

    pub fn is_available(&mut self, option: OptionKind) -> Result<bool, DiskEditorError> {
        match option {
            OptionKind::StatusBarName => {
                let spring_board =
                    self.builder.contents(RootFilesystemRecipe::SPRING_BOARD_PATH)?;
                Ok(RootFilesystemRecipe::status_bar_name(&spring_board).is_some())
            }
        }
    }

    fn build_version(&mut self) -> Result<Option<String>, HFSPlusError> {
        let version_path = "/System/Library/CoreServices/SystemVersion.plist";
        let bytes = self.builder.contents(version_path)?;
        let value = match plist::parse(&bytes) {
            Ok((value, _)) => value,
            Err(error) => return Err(plist_corrupt(version_path, error)),
        };
        Ok(match value {
            PlistValue::Dictionary(values) => match values.get("ProductBuildVersion") {
                Some(PlistValue::String(build)) => Some(build.clone()),
                _ => None,
            },
            _ => None,
        })
    }

    /// 7C145 SpringBoard returns the SBFakeCarrier preference where it would
    /// answer "iPod", so the name is text in its preferences instead of a patch.
    pub fn carrier_name_available(&mut self) -> Result<bool, DiskEditorError> {
        Ok(self.build_version()?.as_deref() == Some("7C145"))
    }

    /// The name shown in place of "iPod", `None` while the disk shows the stock label.
    pub fn carrier_name(&mut self) -> Result<Option<String>, DiskEditorError> {
        if !self.carrier_name_available()? {
            return Ok(None);
        }
        if !self.builder.contains(SPRINGBOARD_PREFERENCES) {
            return Ok(None);
        }
        let bytes = self.builder.contents(SPRINGBOARD_PREFERENCES)?;
        let value = match plist::parse(&bytes) {
            Ok((value, _)) => value,
            Err(error) => return Err(plist_corrupt(SPRINGBOARD_PREFERENCES, error).into()),
        };
        Ok(match value {
            PlistValue::Dictionary(values) => match values.get(CARRIER_KEY) {
                Some(PlistValue::String(name)) => Some(name.clone()),
                _ => None,
            },
            _ => None,
        })
    }

    /// `None` or an empty name brings the stock label back.
    pub fn set_carrier_name(&mut self, name: Option<&str>) -> Result<(), HFSPlusError> {
        if !self.carrier_name_available().map_err(|error| match error {
            DiskEditorError::Hfs(error) => error,
            other => HFSPlusError::corrupt(other.to_string()),
        })? {
            return Err(HFSPlusError::unsupported(
                "a status bar name needs ios 3.1.1 7C145",
            ));
        }
        let value = name.unwrap_or("");
        let chars: Vec<char> = value.chars().collect();
        if chars.len() > CARRIER_NAME_LIMIT
            || value.to_lowercase() == "default"
            || chars
                .iter()
                .any(|character| (*character as u32) < 0x20 || (*character as u32) == 0x7F)
        {
            return Err(HFSPlusError::unsupported(
                "the status bar name is at most 24 characters without controls",
            ));
        }
        let stored = value.to_owned();
        self.builder
            .edit_property_list(SPRINGBOARD_PREFERENCES, move |plist| {
                if let Some(dictionary) = plist.as_dictionary_mut() {
                    if stored.is_empty() {
                        dictionary.remove(CARRIER_KEY);
                    } else {
                        dictionary.insert(CARRIER_KEY.to_owned(), PlistValue::String(stored));
                    }
                }
            })?;
        self.changed = true;
        Ok(())
    }

    pub fn set_status_name(&mut self, name: &str) -> Result<(), DiskEditorError> {
        if self.carrier_name_available()? {
            self.set_carrier_name(Some(name))?;
        } else if name.is_empty() {
            self.set(OptionKind::StatusBarName, false)?;
        } else {
            let mut binary = self
                .builder
                .contents(RootFilesystemRecipe::SPRING_BOARD_PATH)?;
            RootFilesystemRecipe::set_status_bar_name(name, &mut binary)?;
            code_directory::update_page_hashes(&mut binary)
                .map_err(|error| HFSPlusError::unsupported(format!("code signature: {error}")))?;
            self.builder
                .replace_contents(RootFilesystemRecipe::SPRING_BOARD_PATH, &binary)?;
            self.changed = true;
        }
        Ok(())
    }

    pub fn apply_desktop_status_bar_name(&mut self) -> Result<(), DiskEditorError> {
        if self.build_version()?.as_deref() != Some("10B500") {
            return Err(
                HFSPlusError::unsupported("the desktop name needs iOS 6.1.6 10B500").into(),
            );
        }
        if RootFilesystemRecipe::apply_desktop_status_bar_name(&mut self.builder)? {
            self.changed = true;
        }
        Ok(())
    }

    pub fn configure_desktop_link(
        &mut self,
        helper: Option<&[u8]>,
    ) -> Result<(), DiskEditorError> {
        const SERVICE: &str = "/System/Library/LaunchDaemons/dev.brighton.netd.plist";
        const STOCK: &str = "/usr/libexec/brighton_netd";
        const DESKTOP: &str = "/usr/libexec/brighton_netd_desktop";
        const DIAGNOSTICS: &str = "/var/log/brighton-netd-desktop.log";
        if !self.builder.contains(SERVICE) {
            if helper.is_some() {
                return Err(HFSPlusError::unsupported(
                    "the iOS disk has no Brighton network service",
                )
                .into());
            }
            return Ok(());
        }
        let bytes = self.builder.contents(SERVICE)?;
        let object = match plist::parse(&bytes) {
            Ok((value, _)) => value,
            Err(error) => return Err(plist_corrupt(SERVICE, error).into()),
        };
        let (job, arguments) = match object {
            PlistValue::Dictionary(job) => {
                let arguments = match job.get("ProgramArguments") {
                    Some(PlistValue::Array(items)) => {
                        let mut strings = Vec::new();
                        let mut valid = true;
                        for item in items {
                            if let PlistValue::String(value) = item {
                                strings.push(value.clone());
                            } else {
                                valid = false;
                                break;
                            }
                        }
                        if valid {
                            Some(strings)
                        } else {
                            None
                        }
                    }
                    _ => None,
                };
                match arguments {
                    Some(arguments) => (job, arguments),
                    None => {
                        if helper.is_some() {
                            return Err(HFSPlusError::unsupported(
                                "the iOS disk has a custom Brighton network service",
                            )
                            .into());
                        }
                        return Ok(());
                    }
                }
            }
            _ => {
                if helper.is_some() {
                    return Err(HFSPlusError::unsupported(
                        "the iOS disk has a custom Brighton network service",
                    )
                    .into());
                }
                return Ok(());
            }
        };
        let executable = if helper.is_none() { STOCK } else { DESKTOP };
        if let Some(helper) = helper {
            if self.build_version()?.as_deref() != Some("10B500") {
                return Err(HFSPlusError::unsupported(
                    "the desktop link needs iOS 6.1.6 10B500",
                )
                .into());
            }
            if !helper.starts_with(&[0xCE, 0xFA, 0xED, 0xFE]) {
                return Err(HFSPlusError::corrupt("Brighton desktop network daemon").into());
            }
            if !self.builder.contains(DESKTOP) || self.builder.contents(DESKTOP)? != helper {
                self.builder.install_file(DESKTOP, helper, 0, 0, 0o755)?;
                self.changed = true;
            }
        }
        if arguments != vec![STOCK.to_owned()] && arguments != vec![DESKTOP.to_owned()] {
            if helper.is_some() {
                return Err(HFSPlusError::unsupported(
                    "the iOS disk has a custom Brighton network service",
                )
                .into());
            }
            return Ok(());
        }
        let old_log = match job.get("StandardErrorPath") {
            Some(PlistValue::String(path)) => Some(path.clone()),
            _ => None,
        };
        let log = if helper.is_some() {
            Some(old_log.clone().unwrap_or_else(|| DIAGNOSTICS.to_owned()))
        } else if old_log.as_deref() == Some(DIAGNOSTICS) {
            None
        } else {
            old_log.clone()
        };
        if arguments != vec![executable.to_owned()] || old_log != log {
            let executable = executable.to_owned();
            self.builder.edit_property_list(SERVICE, move |plist| {
                if let Some(dictionary) = plist.as_dictionary_mut() {
                    dictionary.insert(
                        "ProgramArguments".to_owned(),
                        PlistValue::Array(vec![PlistValue::String(executable)]),
                    );
                    match &log {
                        Some(log) => {
                            dictionary.insert(
                                "StandardErrorPath".to_owned(),
                                PlistValue::String(log.clone()),
                            );
                        }
                        None => {
                            dictionary.remove("StandardErrorPath");
                        }
                    }
                }
            })?;
            self.changed = true;
        }
        Ok(())
    }

    pub fn is_enabled(&mut self, option: OptionKind) -> Result<bool, DiskEditorError> {
        match option {
            OptionKind::StatusBarName => {
                let spring_board =
                    self.builder.contents(RootFilesystemRecipe::SPRING_BOARD_PATH)?;
                Ok(RootFilesystemRecipe::status_bar_name(&spring_board) == Some(true))
            }
        }
    }

    /// The disk starts the way the option says. The option flags of the disk
    /// follow, so the checks at the next start keep what was chosen here.
    pub fn set(&mut self, option: OptionKind, enabled: bool) -> Result<(), DiskEditorError> {
        match option {
            OptionKind::StatusBarName => {
                if enabled {
                    RootFilesystemRecipe::apply_status_bar_name(&mut self.builder)?;
                } else {
                    RootFilesystemRecipe::revert_status_bar_name(&mut self.builder)?;
                }
            }
        }
        let flags = BrightonDiskOptions::flags(&mut self.builder)?;
        let time_zone = BrightonDiskOptions::time_zone(&mut self.builder);
        let updated = if enabled {
            flags | option.flag()
        } else {
            flags & !option.flag()
        };
        BrightonDiskOptions::write(updated, &time_zone, &mut self.builder)?;
        self.changed = true;
        Ok(())
    }

    /// Points the iOS at an Android zone, see `BrightonTimeZone`.
    pub fn set_time_zone(
        &mut self,
        id: &str,
        utc_offset: Option<i64>,
    ) -> Result<(), DiskEditorError> {
        time_zone::install(id, utc_offset, &mut self.builder)?;
        let flags = BrightonDiskOptions::flags(&mut self.builder)?;
        BrightonDiskOptions::write(flags, id, &mut self.builder)?;
        self.changed = true;
        Ok(())
    }

    /// Adds a file. `name` is the file name only; an existing file of that
    /// name is replaced. A photo keeps only the extension of `name` and gets
    /// the next free `IMG_NNNN`, as a camera names them.
    pub fn put(
        &mut self,
        source: &Path,
        kind: Kind,
        requested: &str,
    ) -> Result<(), DiskEditorError> {
        if !Self::is_plain_name(requested) {
            return Err(Failure::BadName(requested.to_owned()).into());
        }
        let mut name = requested.to_owned();
        if kind == Kind::Photo {
            let taken: HashSet<String> = if self.builder.contains(PHOTO_FOLDER) {
                self.builder
                    .children(PHOTO_FOLDER)?
                    .into_iter()
                    .map(|(name, _)| name.to_uppercase().chars().take(8).collect())
                    .collect()
            } else {
                HashSet::new()
            };
            let extension = match requested.rsplit_once('.') {
                Some((_, extension)) => extension.to_uppercase(),
                None => String::new(),
            };
            if extension.is_empty()
                || extension.len() > 5
                || !extension
                    .chars()
                    .all(|character| character.is_ascii_uppercase() || character.is_ascii_digit())
            {
                return Err(Failure::BadName(requested.to_owned()).into());
            }
            let Some(number) = (1..=9999).find(|number| {
                !taken.contains(&format!("IMG_{number:04}"))
            }) else {
                return Err(Failure::BadName(requested.to_owned()).into());
            };
            name = format!("IMG_{number:04}.{extension}");
        }
        let length = fs::metadata(source)?.len();
        let folder = match kind {
            Kind::Photo => PHOTO_FOLDER,
            Kind::Inbox => INBOX_FOLDER,
            Kind::File => FILES_FOLDER,
        };
        self.ensure_folder(folder)?;
        self.builder.install_file_from(
            &format!("{folder}/{name}"),
            source,
            length,
            MOBILE,
            MOBILE,
            0o644,
        )?;
        self.changed = true;
        Ok(())
    }

    pub fn remove(&mut self, name: &str, kind: Kind) -> Result<(), DiskEditorError> {
        if !Self::is_plain_name(name) {
            return Err(Failure::BadName(name.to_owned()).into());
        }
        let folder = match kind {
            Kind::Photo => PHOTO_FOLDER,
            Kind::Inbox => INBOX_FOLDER,
            Kind::File => FILES_FOLDER,
        };
        let path = format!("{folder}/{name}");
        if self.builder.contains(&path) {
            self.builder.remove(&path)?;
            self.changed = true;
        }
        Ok(())
    }

    pub fn is_plain_name(name: &str) -> bool {
        !name.is_empty()
            && name.len() <= NAME_LIMIT
            && name != "."
            && name != ".."
            && !name.starts_with('.')
            && !name.chars().any(|character| {
                let scalar = character as u32;
                scalar < 0x20
                    || scalar == 0x7F
                    || character == '/'
                    || character == ':'
                    || character == '\\'
            })
    }

    fn ensure_folder(&mut self, path: &str) -> Result<(), HFSPlusError> {
        let mut current = String::new();
        for part in path.split('/').filter(|part| !part.is_empty()) {
            current.push('/');
            current.push_str(part);
            if !self.builder.contains(&current) {
                self.builder
                    .add_folder(&current, MOBILE, MOBILE, 0o755)?;
            }
        }
        Ok(())
    }

    fn require_ios5(&mut self, purpose: &str) -> Result<(), HFSPlusError> {
        let version_path = "/System/Library/CoreServices/SystemVersion.plist";
        let bytes = self.builder.contents(version_path)?;
        let value = match plist::parse(&bytes) {
            Ok((value, _)) => value,
            Err(error) => return Err(plist_corrupt(version_path, error)),
        };
        let product_version = match value.get("ProductVersion") {
            Some(PlistValue::String(value)) => Some(value.as_str()),
            _ => None,
        };
        let build_version = match value.get("ProductBuildVersion") {
            Some(PlistValue::String(value)) => Some(value.as_str()),
            _ => None,
        };
        if product_version != Some("5.1.1") || build_version != Some("9B206") {
            return Err(HFSPlusError::unsupported(format!(
                "{purpose} requires ios 5.1.1 9B206"
            )));
        }
        Ok(())
    }

    /// iPad disks prepared before the activation patch still send Setup to Apple's activation server.
    pub fn skip_ios5_activation(&mut self) -> Result<bool, DiskEditorError> {
        self.require_ios5("activation patch")?;
        let changed = RootFilesystemRecipe::apply_hactivation_with_site(
            &mut self.builder,
            LOCKDOWND_IOS5_ACTIVATION,
            "9B206",
        )
        .map_err(DiskEditorError::Hfs)?;
        if changed {
            self.changed = true;
        }
        Ok(changed)
    }

    /// The disk firmware selects the same package helpers as initial preparation.
    pub fn install_cydia(&mut self, stage: &Path) -> Result<bool, DiskEditorError> {
        let firmware = match self.build_version()?.as_deref() {
            Some("7C145") => Firmware::Ios3,
            Some("9B206") => Firmware::Ios5,
            Some("10B500") => Firmware::Ios6,
            _ => {
                return Err(
                    HFSPlusError::unsupported("cydia requires a supported ios build").into(),
                )
            }
        };
        if self
            .builder
            .contains("/usr/libexec/brighton-cydia/bootstrap")
        {
            return Ok(false);
        }
        if firmware == Firmware::Ios5 {
            RootFilesystemRecipe::make_room_for_cydia_ios5(
                &mut self.builder,
                self.original_size,
            )?;
        }
        cydia_bootstrap::install(stage, &mut self.builder, false, firmware)?;
        ssh_bootstrap::install(&mut self.builder, firmware)?;
        ctl_bootstrap::install(&mut self.builder, firmware)?;
        let flags = BrightonDiskOptions::flags(&mut self.builder)?;
        let time_zone = BrightonDiskOptions::time_zone(&mut self.builder);
        BrightonDiskOptions::write(flags | disk_options::CYDIA, &time_zone, &mut self.builder)?;
        self.changed = true;
        Ok(true)
    }

    pub fn install_ios5_network(
        &mut self,
        network_daemon: &[u8],
        wifi_driver: &[u8],
    ) -> Result<bool, DiskEditorError> {
        self.require_ios5("wifi driver")?;
        if self.builder.contains(disk_options::PATH) {
            let bytes = self.builder.contents(disk_options::PATH)?;
            let value = match plist::parse(&bytes) {
                Ok((value, _)) => value,
                Err(error) => return Err(plist_corrupt(disk_options::PATH, error).into()),
            };
            if let PlistValue::Dictionary(values) = value {
                if values.get("network") == Some(&PlistValue::Bool(false)) {
                    return Ok(false);
                }
            }
        }
        ios5_network::validate(network_daemon, false)?;
        ios5_network::validate(wifi_driver, true)?;
        if ios5_network::is_installed(network_daemon, wifi_driver, &mut self.builder)? {
            return Ok(false);
        }
        ios5_network::install(network_daemon, wifi_driver, &mut self.builder)?;
        self.changed = true;
        Ok(true)
    }

    /// Writes every edit. Returns false when there was nothing to write.
    pub fn commit(&mut self) -> Result<bool, DiskEditorError> {
        if !self.changed {
            return Ok(false);
        }
        let directory = self
            .disk
            .parent()
            .map(|parent| {
                if parent.as_os_str().is_empty() {
                    PathBuf::from(".")
                } else {
                    parent.to_path_buf()
                }
            })
            .unwrap_or_else(|| PathBuf::from("."));
        let temporary = directory.join(format!(".edit-{}.hfs", unique_id()));
        let result = (|| -> Result<bool, DiskEditorError> {
            // 7C145 cannot mount a journaled root after a disk edit.
            if self.journaled {
                self.builder.journal(8 << 20)?;
            }
            let free = self.builder.volume_free_bytes().min(8 << 20);
            self.builder.write(
                &temporary,
                free,
                Some(self.original_size),
                |_| {},
            )?;
            let rebuilt = HFSPlusVolume::open(Box::new(
                FileVolumeSource::open(&temporary)?,
            ))?;
            let verified = RootFilesystemBuilder::new(rebuilt)?;
            if verified.file_count() != self.builder.file_count() {
                return Err(HFSPlusError::corrupt("disk edit verification").into());
            }
            drop(verified);
            let output = File::options().write(true).open(&temporary)?;
            output.sync_all()?;
            drop(output);
            self.builder.release_volume_source();
            replace_host_file(&temporary, &self.disk)?;
            let reopened = HFSPlusVolume::open(Box::new(
                FileVolumeSource::open(&self.disk)?,
            ))?;
            self.builder = RootFilesystemBuilder::new(reopened)?;
            self.changed = false;
            Ok(true)
        })();
        match result {
            Ok(value) => Ok(value),
            Err(error) => {
                if temporary.exists() {
                    if let Err(cleanup) = fs::remove_file(&temporary) {
                        return Err(HFSPlusError::unsupported(format!(
                            "disk edit failed: {error}; cleanup failed: {cleanup}"
                        ))
                        .into());
                    }
                }
                Err(error)
            }
        }
    }
}
