//! Guest hardware descriptions ported from `engine/boot/BrightonDevice.swift`
//! and the memory layout constants from `engine/boot/IOSMemoryLayout.swift`.

/// The SoC family of a guest device.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SoC {
    A4,
    S5L8922,
}

/// One of the supported guest devices.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BrightonDevice {
    IPodTouch4,
    IPad1,
    IPodTouch3,
}

/// The four physical button pins.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ButtonPins {
    pub menu: usize,
    pub hold: usize,
    pub up: usize,
    pub down: usize,
}

/// The touch controller's reset, chip-select and interrupt pins.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TouchPins {
    pub reset: usize,
    pub select: usize,
    pub interrupt: usize,
}

pub const RAM_PHYSICAL_BASE: u32 = 0x4000_0000;
pub const RAM_SIZE: usize = 1024 * 1024 * 1024;
pub const KERNEL_VIRTUAL_BASE: u32 = 0x8000_0000;

impl BrightonDevice {
    pub const ALL: [BrightonDevice; 3] = [
        BrightonDevice::IPodTouch4,
        BrightonDevice::IPad1,
        BrightonDevice::IPodTouch3,
    ];

    pub fn identifier(self) -> &'static str {
        match self {
            BrightonDevice::IPodTouch4 => "iPod4,1",
            BrightonDevice::IPad1 => "iPad1,1",
            BrightonDevice::IPodTouch3 => "iPod3,1",
        }
    }

    pub fn soc(self) -> SoC {
        match self {
            BrightonDevice::IPodTouch3 => SoC::S5L8922,
            BrightonDevice::IPodTouch4 | BrightonDevice::IPad1 => SoC::A4,
        }
    }

    pub fn board(self) -> &'static str {
        match self {
            BrightonDevice::IPodTouch4 => "N81AP",
            BrightonDevice::IPad1 => "K48AP",
            BrightonDevice::IPodTouch3 => "N18AP",
        }
    }

    pub fn panel_width(self) -> u32 {
        match self {
            BrightonDevice::IPodTouch4 => 640,
            BrightonDevice::IPad1 => 768,
            BrightonDevice::IPodTouch3 => 320,
        }
    }

    pub fn panel_height(self) -> u32 {
        match self {
            BrightonDevice::IPodTouch4 => 960,
            BrightonDevice::IPad1 => 1024,
            BrightonDevice::IPodTouch3 => 480,
        }
    }

    pub fn dots_per_inch(self) -> u32 {
        match self {
            BrightonDevice::IPodTouch4 => 326,
            BrightonDevice::IPad1 => 132,
            BrightonDevice::IPodTouch3 => 163,
        }
    }

    pub fn display_scale(self) -> u32 {
        match self {
            BrightonDevice::IPodTouch4 => 2,
            BrightonDevice::IPad1 | BrightonDevice::IPodTouch3 => 1,
        }
    }

    pub fn network_uart(self) -> usize {
        match self {
            BrightonDevice::IPodTouch4 => 2,
            BrightonDevice::IPad1 => 1,
            BrightonDevice::IPodTouch3 => 0,
        }
    }

    pub fn starts_iop(self) -> bool {
        self == BrightonDevice::IPodTouch4
    }

    pub fn has_nor_flash(self) -> bool {
        self == BrightonDevice::IPad1
    }

    pub fn kernel_virtual_base(self) -> u32 {
        match self.soc() {
            SoC::S5L8922 => 0xC000_0000,
            SoC::A4 => KERNEL_VIRTUAL_BASE,
        }
    }

    pub fn physical_from_kernel_virtual(self, address: u32) -> u32 {
        address
            .wrapping_sub(self.kernel_virtual_base())
            .wrapping_add(RAM_PHYSICAL_BASE)
    }

    pub fn kernel_virtual_from_physical(self, address: u32) -> u32 {
        address
            .wrapping_sub(RAM_PHYSICAL_BASE)
            .wrapping_add(self.kernel_virtual_base())
    }

    pub fn button_pins(self) -> ButtonPins {
        match self.soc() {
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

    pub fn touch_pins(self) -> TouchPins {
        match self.soc() {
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

    pub fn framebuffer_row_bytes(self) -> u32 {
        self.panel_width() * 4
    }

    pub fn framebuffer_size(self) -> u32 {
        self.framebuffer_row_bytes() * self.panel_height()
    }
}
