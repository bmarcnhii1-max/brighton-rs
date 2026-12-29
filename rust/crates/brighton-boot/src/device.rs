//! Guest hardware descriptions, including the kernel map and panel.
//! Ported from `engine/boot/BrightonDevice.swift`.

use std::sync::OnceLock;

use brighton_firmware::dt_patch;

use crate::guest_services::{BrightonGuestServices, Firmware};
use crate::memory_layout::IOSMemoryLayout;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SoC {
    A4,
    S5L8922,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ButtonPins {
    pub menu: usize,
    pub hold: usize,
    pub up: usize,
    pub down: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TouchPins {
    pub reset: usize,
    pub select: usize,
    pub interrupt: usize,
}

/// Guest hardware description, including the kernel map and panel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BrightonDevice {
    pub identifier: &'static str,
    pub soc: SoC,
    pub board: &'static str,
    pub services: BrightonGuestServices,
    /// Portrait panel size in pixels, which is also the boot framebuffer.
    pub panel_width: usize,
    pub panel_height: usize,
    /// The panel's dots per inch, for `/arm-io/clcd` `dot-pitch`.
    pub dots_per_inch: u32,
    /// Pixels per point, for `/chosen` `display-scale`.
    pub display_scale: u32,
    /// The `uart` node whose `debug` child the iOS opens as
    /// `/dev/uart.debug`: uart2 on the iPod touch 4 and uart1 on the iPad,
    /// where uart2 is the cellular modem.
    pub network_uart: usize,
    /// Whether the kernel may start the ARM7 coprocessor (`iop`), which
    /// nothing here runs. The iOS 6.1.6 EmbeddedIOP kext logs a coprocessor
    /// that never answers. The iOS 5.1.1 one panics at its startup ping
    /// ("startup ping failed") and again when the coprocessor's watchdog
    /// stays quiet ("watchdog panic"). 7C145 also panics on the missing ARM7
    /// response, so both trees leave it unmatched.
    pub starts_iop: bool,
    /// Whether `spi0` carries a NOR flash. The iPad keeps its effaceable
    /// lockers there, which the iOS 5.1.1 keybag needs; the iPod touch 4 has
    /// none.
    pub has_nor_flash: bool,
}

fn ipod_touch4_panel_height() -> usize {
    static HEIGHT: OnceLock<usize> = OnceLock::new();
    *HEIGHT.get_or_init(|| match std::env::var("BRIGHTON_PANEL_HEIGHT") {
        Ok(value) if value == "1136" => 1136,
        _ => 960,
    })
}

impl BrightonDevice {
    pub const IPOD_TOUCH_4_PANEL_HEIGHT: usize = 960;
    pub const IPOD_TOUCH_4_PANEL_HEIGHT_TALL: usize = 1136;

    /// The iPod touch 4 panel is 640 x 960. `BRIGHTON_PANEL_HEIGHT=1136`
    /// gives it the 4-inch 640 x 1136 of the iPhone 5 instead, the size iOS 6
    /// lays out its taller screens for.
    pub fn ipod_touch4_panel_height() -> usize {
        ipod_touch4_panel_height()
    }

    /// 10B500, iOS 6.1.6, the iPod touch 4.
    pub const IPOD_TOUCH_4: BrightonDevice = BrightonDevice {
        identifier: "iPod4,1",
        soc: SoC::A4,
        board: "N81AP",
        services: BrightonGuestServices::new(Firmware::Ios6),
        panel_width: 640,
        panel_height: Self::IPOD_TOUCH_4_PANEL_HEIGHT,
        dots_per_inch: 326,
        display_scale: 2,
        network_uart: 2,
        starts_iop: true,
        has_nor_flash: false,
    };

    /// 9B206, iOS 5.1.1, the iPad.
    pub const IPAD1: BrightonDevice = BrightonDevice {
        identifier: "iPad1,1",
        soc: SoC::A4,
        board: "K48AP",
        services: BrightonGuestServices::new(Firmware::Ios5),
        panel_width: 768,
        panel_height: 1024,
        dots_per_inch: 132,
        display_scale: 1,
        network_uart: 1,
        starts_iop: false,
        has_nor_flash: true,
    };

    /// 7C145, iOS 3.1.1, the iPod touch 3.
    pub const IPOD_TOUCH_3: BrightonDevice = BrightonDevice {
        identifier: "iPod3,1",
        soc: SoC::S5L8922,
        board: "N18AP",
        services: BrightonGuestServices::new(Firmware::Ios3),
        panel_width: 320,
        panel_height: 480,
        dots_per_inch: 163,
        display_scale: 1,
        network_uart: 0,
        starts_iop: false,
        has_nor_flash: false,
    };

    pub fn ipod_touch_4() -> BrightonDevice {
        let mut device = Self::IPOD_TOUCH_4;
        device.panel_height = ipod_touch4_panel_height();
        device
    }

    pub fn ipad1() -> BrightonDevice {
        Self::IPAD1
    }

    pub fn ipod_touch_3() -> BrightonDevice {
        Self::IPOD_TOUCH_3
    }

    pub fn all() -> [BrightonDevice; 3] {
        [
            Self::ipod_touch_4(),
            Self::IPAD1,
            Self::IPOD_TOUCH_3,
        ]
    }

    pub fn kernel_virtual_base(&self) -> u32 {
        match self.services.firmware {
            Firmware::Ios3 => 0xC000_0000,
            Firmware::Ios5 | Firmware::Ios6 => IOSMemoryLayout::KERNEL_VIRTUAL_BASE,
        }
    }

    pub fn boot_args_version(&self) -> u16 {
        match self.services.firmware {
            Firmware::Ios3 => 2,
            Firmware::Ios5 | Firmware::Ios6 => 3,
        }
    }

    pub fn preferred_ram_bytes(&self) -> usize {
        match self.soc {
            SoC::S5L8922 => 256 << 20,
            SoC::A4 => IOSMemoryLayout::RAM_SIZE,
        }
    }

    pub fn button_pins(&self) -> ButtonPins {
        match self.soc {
            SoC::S5L8922 => ButtonPins {
                menu: 182,
                hold: 183,
                up: 176,
                down: 177,
            },
            SoC::A4 => ButtonPins {
                menu: 0,
                hold: 1,
                up: 2,
                down: 3,
            },
        }
    }

    pub fn touch_pins(&self) -> TouchPins {
        match self.soc {
            SoC::S5L8922 => TouchPins {
                reset: 161,
                select: 152,
                interrupt: 180,
            },
            SoC::A4 => TouchPins {
                reset: 20,
                select: 49,
                interrupt: 21,
            },
        }
    }

    pub fn physical_from_kernel_virtual(&self, address: u32) -> u32 {
        address
            .wrapping_sub(self.kernel_virtual_base())
            .wrapping_add(IOSMemoryLayout::RAM_PHYSICAL_BASE)
    }

    pub fn kernel_virtual_from_physical(&self, address: u32) -> u32 {
        address
            .wrapping_sub(IOSMemoryLayout::RAM_PHYSICAL_BASE)
            .wrapping_add(self.kernel_virtual_base())
    }

    pub fn framebuffer_row_bytes(&self) -> u32 {
        (self.panel_width * 4) as u32
    }

    pub fn framebuffer_size(&self) -> u32 {
        self.framebuffer_row_bytes()
            .wrapping_mul(self.panel_height as u32)
    }

    /// The device a device tree describes, by its root `model` property.
    pub fn identify(device_tree: &[u8]) -> Option<BrightonDevice> {
        let model = dt_patch::root_model(device_tree)?;
        Self::all()
            .into_iter()
            .find(|device| device.identifier == model)
    }
}
