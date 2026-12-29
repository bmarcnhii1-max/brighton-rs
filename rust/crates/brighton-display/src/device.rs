//! Minimal device descriptions used by the display and GL modules.
//!
//! The full device database lives in the platform/boot layer; display and GL
//! only need the SoC family and which firmware services are present.

/// The SoC families whose display/GL paths differ here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BrightonSoC {
    A4,
    S5L8922,
}

/// iOS firmware generation relevant to GL driver selection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BrightonFirmware {
    IOS3,
    IOS5,
    IOS6,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BrightonDevice {
    pub identifier: &'static str,
    pub soc: BrightonSoC,
    pub firmware: BrightonFirmware,
    pub panel_width: usize,
    pub panel_height: usize,
}

impl BrightonDevice {
    pub const IPOD_TOUCH_4: Self = Self {
        identifier: "iPod4,1",
        soc: BrightonSoC::A4,
        firmware: BrightonFirmware::IOS6,
        panel_width: 640,
        panel_height: 960,
    };

    pub const IPAD_1: Self = Self {
        identifier: "iPad1,1",
        soc: BrightonSoC::A4,
        firmware: BrightonFirmware::IOS5,
        panel_width: 768,
        panel_height: 1024,
    };

    pub const IPOD_TOUCH_3: Self = Self {
        identifier: "iPod3,1",
        soc: BrightonSoC::S5L8922,
        firmware: BrightonFirmware::IOS3,
        panel_width: 320,
        panel_height: 480,
    };

    pub fn is_ios3(&self) -> bool {
        self.firmware == BrightonFirmware::IOS3
    }

    pub fn is_ios5(&self) -> bool {
        self.firmware == BrightonFirmware::IOS5
    }

    pub fn is_m2(&self) -> bool {
        self.soc == BrightonSoC::S5L8922
    }
}
