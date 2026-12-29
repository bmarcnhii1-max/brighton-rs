//! Firmware/device services shared by the root-filesystem preparation modules.
//!
//! This is a small Rust counterpart of the pieces of `BrightonGuestServices`
//! and `BrightonDevice` that the firmware preparation code uses.

use std::path::Path;

use crate::ctl_bootstrap;
use crate::cydia_bootstrap;
use crate::disk_options::{self, BrightonDiskOptions};
use crate::hfs::HFSPlusError;
use crate::keys::DeviceKind;
use crate::rootfs::{RootFilesystemBuilder, RootFilesystemRecipe};
use crate::ssh_bootstrap;

/// The guest firmware builds Brighton supports.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Firmware {
    Ios3,
    Ios5,
    Ios6,
}

impl DeviceKind {
    pub fn firmware(self) -> Firmware {
        match self {
            DeviceKind::IPodTouch3 => Firmware::Ios3,
            DeviceKind::IPad1 => Firmware::Ios5,
            DeviceKind::IPodTouch4 => Firmware::Ios6,
        }
    }

    pub fn identifier(self) -> &'static str {
        match self {
            DeviceKind::IPodTouch3 => "iPod3,1",
            DeviceKind::IPad1 => "iPad1,1",
            DeviceKind::IPodTouch4 => "iPod4,1",
        }
    }

    pub fn services(self) -> GuestServices {
        GuestServices {
            firmware: self.firmware(),
        }
    }
}

/// The host-disk size limit shared by `BrightonBlockDisk.maximumBytes`.
pub const MAXIMUM_DISK_BYTES: u64 = 16 << 30;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GuestServices {
    pub firmware: Firmware,
}

impl GuestServices {
    pub fn new(firmware: Firmware) -> Self {
        Self { firmware }
    }

    pub fn ios5(&self) -> bool {
        self.firmware == Firmware::Ios5
    }

    pub fn supported_options(&self) -> u32 {
        disk_options::ALL
    }

    pub fn default_options(&self) -> u32 {
        self.supported_options()
    }

    pub fn maximum_disk_bytes(&self) -> u64 {
        MAXIMUM_DISK_BYTES
    }

    pub fn validate(&self, flags: u32) -> Result<(), HFSPlusError> {
        if flags & !self.supported_options() != 0 {
            return Err(HFSPlusError::unsupported(format!(
                "guest firmware does not support preparation flags {}",
                flags & !self.supported_options()
            )));
        }
        Ok(())
    }

    pub fn install_additions(
        &self,
        builder: &mut RootFilesystemBuilder,
        cydia: &Path,
        options: Option<&BrightonDiskOptions>,
    ) -> Result<(), HFSPlusError> {
        let flags = options
            .map(|options| options.flags)
            .unwrap_or_else(|| self.default_options());
        self.validate(flags)?;
        let network = flags & disk_options::NETWORK != 0;
        let packages = flags & disk_options::CYDIA != 0;
        if packages {
            if self.ios5() {
                let capacity = options
                    .map(|options| options.bytes)
                    .unwrap_or_else(|| builder.volume_bytes());
                RootFilesystemRecipe::make_room_for_cydia_ios5(builder, capacity)?;
            }
            cydia_bootstrap::install(
                cydia,
                builder,
                flags & disk_options::CERTIFICATES != 0,
                self.firmware,
            )?;
        } else if flags & disk_options::CERTIFICATES != 0 {
            cydia_bootstrap::install_trust(builder, self.firmware)?;
        }
        if network {
            ssh_bootstrap::install(builder, self.firmware)?;
        }
        // package scripts also use the control program locally to register applications
        if packages {
            ctl_bootstrap::install(builder, self.firmware)?;
        }
        Ok(())
    }
}
