//! Firmware adapters own guest ABIs; devices own hardware descriptions.
//! Ported from `engine/boot/BrightonGuestServices.swift`.

use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;

use brighton_firmware::disk_options::{self, BrightonDiskOptions};
use brighton_firmware::firmware::GuestServices as FirmwareGuestServices;
use brighton_firmware::hfs::HFSPlusError;
use brighton_firmware::rootfs::RootFilesystemBuilder;
use brighton_hooks::{
    BrightonIOS5WiFi, BrightonIOSCall, BrightonIOSHaptics, BrightonIOSSymbols, BrightonIOSWiFi,
    BrightonVibration, BrightonWiFiBridge, HookContext,
};

/// The guest firmware builds Brighton supports.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Firmware {
    Ios3,
    Ios5,
    Ios6,
}

impl From<Firmware> for brighton_firmware::firmware::Firmware {
    fn from(firmware: Firmware) -> Self {
        match firmware {
            Firmware::Ios3 => brighton_firmware::firmware::Firmware::Ios3,
            Firmware::Ios5 => brighton_firmware::firmware::Firmware::Ios5,
            Firmware::Ios6 => brighton_firmware::firmware::Firmware::Ios6,
        }
    }
}

impl From<brighton_firmware::firmware::Firmware> for Firmware {
    fn from(firmware: brighton_firmware::firmware::Firmware) -> Self {
        match firmware {
            brighton_firmware::firmware::Firmware::Ios3 => Firmware::Ios3,
            brighton_firmware::firmware::Firmware::Ios5 => Firmware::Ios5,
            brighton_firmware::firmware::Firmware::Ios6 => Firmware::Ios6,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BrightonGuestServices {
    pub firmware: Firmware,
}

impl BrightonGuestServices {
    pub const fn new(firmware: Firmware) -> Self {
        Self { firmware }
    }

    /// The EAGL gli entry points are served by the host driver.
    pub fn hooks_eagl(&self) -> bool {
        true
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
        crate::block_disk::BrightonBlockDisk::MAXIMUM_BYTES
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

    /// Install the guest ABI hooks for this firmware.
    ///
    /// The Swift APIs took an `ARMv7CPU` and Swift closures; here the CPU view
    /// is `brighton_hooks::HookContext` and the callbacks are generic closures
    /// (or trait objects through them).
    pub fn install_hooks<V, R>(
        &self,
        ctx: &mut HookContext,
        slide: u32,
        ios_call: BrightonIOSCall,
        network: BrightonWiFiBridge,
        vibrate: V,
        report: R,
    ) where
        V: FnMut(BrightonVibration) + 'static,
        R: FnMut(&str) + 'static,
    {
        let report: Rc<RefCell<Box<dyn FnMut(&str)>>> =
            Rc::new(RefCell::new(Box::new(report)));
        match self.firmware {
            Firmware::Ios3 => {
                (report.borrow_mut())(
                    "iPhone OS 3.1.1 uses host GLES, USB, TV-out and vibration are unavailable",
                );
            }
            Firmware::Ios5 => {
                let report_for_hook = Rc::clone(&report);
                BrightonIOS5WiFi::install(
                    ctx,
                    slide,
                    ios_call,
                    network,
                    move |message| (report_for_hook.borrow_mut())(message),
                );
            }
            Firmware::Ios6 => {
                let vibrate: Rc<RefCell<Box<dyn FnMut(BrightonVibration)>>> =
                    Rc::new(RefCell::new(Box::new(vibrate)));
                {
                    let vibrate_for_hook = Rc::clone(&vibrate);
                    let report_for_hook = Rc::clone(&report);
                    BrightonIOSHaptics::install(
                        ctx,
                        slide,
                        move |pattern| (vibrate_for_hook.borrow_mut())(pattern),
                        move |message| (report_for_hook.borrow_mut())(message),
                    );
                }
                {
                    let report_for_hook = Rc::clone(&report);
                    BrightonIOSWiFi::install(ctx, slide, move |message| {
                        (report_for_hook.borrow_mut())(message)
                    });
                }
                {
                    let report_for_hook = Rc::clone(&report);
                    let memset = 0x3926_839Cu32.wrapping_add(slide);
                    BrightonIOSSymbols::install(
                        ctx,
                        slide,
                        ios_call,
                        memset,
                        move |message| (report_for_hook.borrow_mut())(message),
                    );
                }
            }
        }
    }

    pub fn install_additions(
        &self,
        builder: &mut RootFilesystemBuilder,
        cydia: &Path,
        options: Option<&BrightonDiskOptions>,
    ) -> Result<(), HFSPlusError> {
        let services = FirmwareGuestServices::new(self.firmware.into());
        services.install_additions(builder, cydia, options)
    }
}
