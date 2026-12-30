//! Prepares a bootable iOS disk from decrypted IPSW components (port of
//! `BrightonIOSPreparation.swift`).

use std::cell::RefCell;
use std::fmt;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use crate::boot_logo;
use crate::decryption::{aes256_cbc_decrypt, DecryptionError};
use crate::disk_options::{self, BrightonDiskOptions};
use crate::dt_map;
use crate::dt_patch;
use crate::firmware::GuestServices;
use crate::hfs::{FileVolumeSource, HFSPlusError};
use crate::hfs_volume::HFSPlusVolume;
use crate::img3::{Img3Container, Img3Error};
use crate::ios3_resources;
use crate::keys::{self, ComponentKey, DeviceKind};
use crate::lzss::{self, AppleLzssError};
use crate::plist::{self, PlistFormat, PlistValue};
use crate::rootfs::{RootFilesystemBuilder, RootFilesystemRecipe};
use crate::time_zone;
use crate::udif::{DecryptError, DiskImageError, EncryptedDiskImageDecryptor, UdifDiskImage};

#[derive(Debug)]
pub enum PrepareError {
    Hfs(HFSPlusError),
    Io(std::io::Error),
    Img3(Img3Error),
    Decryption(DecryptionError),
    Lzss(AppleLzssError),
    BootLogo(boot_logo::BootLogoError),
    DiskImage(DiskImageError),
    Decrypt(DecryptError),
    OutputExists(PathBuf),
}

impl fmt::Display for PrepareError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Hfs(error) => write!(f, "{error}"),
            Self::Io(error) => write!(f, "{error}"),
            Self::Img3(error) => write!(f, "{error}"),
            Self::Decryption(error) => write!(f, "{error}"),
            Self::Lzss(error) => write!(f, "{error}"),
            Self::BootLogo(error) => write!(f, "{error}"),
            Self::DiskImage(error) => write!(f, "{error}"),
            Self::Decrypt(error) => write!(f, "{error}"),
            Self::OutputExists(path) => {
                write!(f, "output already exists: {}", path.display())
            }
        }
    }
}

impl std::error::Error for PrepareError {}

impl From<HFSPlusError> for PrepareError {
    fn from(error: HFSPlusError) -> Self {
        Self::Hfs(error)
    }
}

impl From<std::io::Error> for PrepareError {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error)
    }
}

impl From<Img3Error> for PrepareError {
    fn from(error: Img3Error) -> Self {
        Self::Img3(error)
    }
}

impl From<DecryptionError> for PrepareError {
    fn from(error: DecryptionError) -> Self {
        Self::Decryption(error)
    }
}

impl From<AppleLzssError> for PrepareError {
    fn from(error: AppleLzssError) -> Self {
        Self::Lzss(error)
    }
}

impl From<boot_logo::BootLogoError> for PrepareError {
    fn from(error: boot_logo::BootLogoError) -> Self {
        Self::BootLogo(error)
    }
}

impl From<DecryptError> for PrepareError {
    fn from(error: DecryptError) -> Self {
        Self::Decrypt(error)
    }
}

impl From<DiskImageError> for PrepareError {
    fn from(error: DiskImageError) -> Self {
        Self::DiskImage(error)
    }
}

fn read_u32_le(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes([
        bytes[offset],
        bytes[offset + 1],
        bytes[offset + 2],
        bytes[offset + 3],
    ])
}

fn unwrap_component(
    components: &Path,
    name: &str,
    key: &ComponentKey,
    limit: u64,
) -> Result<(Vec<u8>, usize), PrepareError> {
    let url = components.join(name);
    let size = fs::metadata(&url)?.len();
    if size == 0 || size > limit {
        return Err(HFSPlusError::corrupt("component size").into());
    }
    let data = fs::read(&url)?;
    let container = Img3Container::parse(&data)?;
    let payload = if container.is_encrypted {
        aes256_cbc_decrypt(&container.payload, &key.key, &key.iv)?
    } else {
        container.payload
    };
    Ok((payload, container.declared_data_length as usize))
}

pub fn prepare(
    components: &Path,
    resources: &Path,
    output: &Path,
    cydia: &Path,
    options: Option<&BrightonDiskOptions>,
    device: DeviceKind,
) -> Result<(), PrepareError> {
    let keys = keys::keys(device);
    let services: GuestServices = device.services();
    let flags = options
        .map(|options| options.flags)
        .unwrap_or_else(|| services.supported_options());
    services.validate(flags)?;
    let disk_bytes = options
        .map(|options| options.bytes)
        .unwrap_or(disk_options::DEFAULT_BYTES);
    if disk_bytes > services.maximum_disk_bytes() {
        return Err(HFSPlusError::unsupported(format!(
            "guest firmware supports disks up to {} GiB",
            services.maximum_disk_bytes() >> 30
        ))
        .into());
    }
    if output.exists() {
        return Err(PrepareError::OutputExists(output.to_path_buf()));
    }
    fs::create_dir(output)?;

    let (compressed, _) = unwrap_component(components, "kernel.img3", &keys.kernelcache, 64 << 20)?;
    let kernel = lzss::decompress(&compressed)?;
    if kernel.len() < 12
        || read_u32_le(&kernel, 0) != 0xFEED_FACE
        || read_u32_le(&kernel, 4) != 12
    {
        return Err(HFSPlusError::corrupt("kernel is not arm Mach-O").into());
    }
    fs::write(output.join("kernel.macho"), &kernel)?;

    let (tree_payload, tree_length) =
        unwrap_component(components, "tree.img3", &keys.device_tree, 4 << 20)?;
    if tree_length == 0 || tree_length > tree_payload.len() {
        return Err(HFSPlusError::corrupt("device tree length").into());
    }
    let tree = &tree_payload[..tree_length];
    if dt_map::nodes(tree).is_empty() {
        return Err(HFSPlusError::corrupt("device tree").into());
    }
    if dt_patch::root_model(tree).as_deref() != Some(device.identifier()) {
        return Err(HFSPlusError::corrupt("device tree model does not match firmware").into());
    }
    fs::write(output.join("tree.bin"), tree)?;

    let decoded_url = output.join("root-decoded.dmg");
    let mut input = File::open(components.join("root-encrypted.dmg"))?;
    let mut decoded = File::create(&decoded_url)?;
    let write_error: Rc<RefCell<Option<std::io::Error>>> = Rc::new(RefCell::new(None));
    let error_slot = Rc::clone(&write_error);
    let mut decryptor = EncryptedDiskImageDecryptor::new(&keys.root_filesystem, move |chunk| {
        if error_slot.borrow().is_none() {
            if let Err(error) = decoded.write_all(chunk) {
                *error_slot.borrow_mut() = Some(error);
            }
        }
        Ok(())
    })?;
    let mut buffer = vec![0u8; 65536];
    loop {
        let read = input.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        decryptor.feed(&buffer[..read])?;
        if let Some(error) = write_error.borrow_mut().take() {
            return Err(PrepareError::Io(error));
        }
    }
    if !decryptor.is_complete() {
        return Err(HFSPlusError::corrupt("truncated encrypted disk").into());
    }
    drop(decryptor);
    if let Some(error) = write_error.borrow_mut().take() {
        return Err(PrepareError::Io(error));
    }
    // Reopen the decoded file briefly to flush it.
    File::options().write(true).open(&decoded_url)?.sync_all()?;
    println!("decrypted root filesystem");

    // Decoded once here so a wrong key or file fails preparation, not boots.
    let boot_logo_bytes = fs::read(components.join("applelogo.img3"))?;
    let _ = boot_logo::decode_img3(&boot_logo_bytes, &keys.apple_logo)?;
    let image = UdifDiskImage::open(&decoded_url, "Apple_HFS")?;
    let volume = HFSPlusVolume::open(Box::new(image))?;
    let mut builder = RootFilesystemBuilder::new(volume)?;

    let resource = |name: &str| -> Result<Vec<u8>, PrepareError> {
        Ok(fs::read(resources.join(name))?)
    };
    let network_disabled = options.is_some_and(|options| !options.enabled(disk_options::NETWORK));
    let fast_boot_disabled = options.is_some_and(|options| !options.enabled(disk_options::FAST_BOOT));
    let interface_artwork = options
        .map(|options| options.enabled(disk_options::INTERFACE_ARTWORK))
        .unwrap_or(true);

    if services.firmware == crate::firmware::Firmware::Ios3 {
        let network_daemon: Option<Vec<u8>> = if network_disabled {
            None
        } else {
            Some(ios3_resources::netd().to_vec())
        };
        let boot_read_files = if fast_boot_disabled {
            Vec::new()
        } else {
            RootFilesystemRecipe::file_list(&String::from_utf8_lossy(&resource(
                "boot_read_files_ios3.txt",
            )?))
        };
        RootFilesystemRecipe::apply_ios3(
            &mut builder,
            &boot_logo_bytes,
            network_daemon.as_deref(),
            &boot_read_files,
            interface_artwork,
            true,
        )?;
    } else if !services.ios5() {
        let keybag_bootstrap = resource("keybag_bootstrap.bin")?;
        let sync_daemon = resource("brighton_syncd.bin")?;
        let network_daemon: Option<Vec<u8>> = if network_disabled {
            None
        } else {
            Some(resource("brighton_netd.bin")?)
        };
        let first_boot_state: Option<Vec<u8>> = if fast_boot_disabled {
            None
        } else {
            Some(resource("first_boot_state.plist")?)
        };
        let boot_read_files = if fast_boot_disabled {
            Vec::new()
        } else {
            RootFilesystemRecipe::file_list(&String::from_utf8_lossy(&resource(
                "boot_read_files.txt",
            )?))
        };
        RootFilesystemRecipe::apply(
            &mut builder,
            &keybag_bootstrap,
            Some(&sync_daemon),
            network_daemon.as_deref(),
            Some(&boot_logo_bytes),
            first_boot_state.as_deref(),
            &boot_read_files,
            interface_artwork,
            true,
        )?;
    } else {
        let keybag_bootstrap = resource("keybag_bootstrap_ios5.bin")?;
        let diagnostics = fs::read(resources.join("brighton_diag.bin")).ok();
        let network_daemon: Option<Vec<u8>> = if network_disabled {
            None
        } else {
            Some(resource("brighton_netd_ios5.bin")?)
        };
        let wifi_driver: Option<Vec<u8>> = if network_disabled {
            None
        } else {
            Some(resource("brighton_wifi_ios5.dylib")?)
        };
        let boot_read_files = if fast_boot_disabled {
            Vec::new()
        } else {
            RootFilesystemRecipe::file_list(&String::from_utf8_lossy(&resource(
                "boot_read_files.txt",
            )?))
        };
        RootFilesystemRecipe::apply_ios5(
            &mut builder,
            &keybag_bootstrap,
            Some(&boot_logo_bytes),
            diagnostics.as_deref(),
            network_daemon.as_deref(),
            wifi_driver.as_deref(),
            &boot_read_files,
            interface_artwork,
            true,
        )?;
    }
    services.install_additions(&mut builder, cydia, options)?;
    if let Some(options) = options {
        if !options.time_zone.is_empty() {
            time_zone::install(&options.time_zone, options.utc_offset, &mut builder)?;
        }
    }
    if let Some(options) = options {
        let mut values = std::collections::BTreeMap::new();
        values.insert("version".to_owned(), PlistValue::Integer(1));
        values.insert(
            "flags".to_owned(),
            PlistValue::Integer(i64::from(options.flags)),
        );
        values.insert(
            "timeZone".to_owned(),
            PlistValue::String(options.time_zone.clone()),
        );
        values.insert(
            "network".to_owned(),
            PlistValue::Bool(options.enabled(disk_options::NETWORK)),
        );
        let data = plist::serialize_with_format(
            &PlistValue::Dictionary(values),
            PlistFormat::Binary,
        )
        .map_err(|error| HFSPlusError::corrupt(format!("disk options: {error}")))?;
        builder.install_file(disk_options::PATH, &data, 0, 0, 0o644)?;
    }
    let disk_url = output.join("disk.hfs");
    builder.write(
        &disk_url,
        RootFilesystemRecipe::FREE_SPACE,
        Some(disk_bytes),
        |_| {},
    )?;
    let mut verified = RootFilesystemBuilder::new(HFSPlusVolume::open(Box::new(
        FileVolumeSource::open(&disk_url)?,
    ))?)?;
    let _ = verified.contents("/sbin/launchd")?;
    let _ = verified.contents("/private/etc/fstab")?;
    fs::remove_file(&decoded_url)?;
    println!(
        "prepared and verified kernel, tree and root filesystem (recipe {})",
        RootFilesystemRecipe::VERSION
    );
    Ok(())
}
