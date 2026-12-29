//! Per-firmware GL driver descriptions ported from `BrightonIOSGLFirmware.swift`.

#[derive(Debug, Clone, Copy)]
pub struct Function {
    pub unslid_address: u32,
    pub signature: &'static [u8],
}

#[derive(Debug, Clone, Copy)]
pub struct Engine {
    pub private_offset: u32,
    pub surface_lock: Function,
    pub surface_unlock: Function,
    pub create_context: Function,
    pub destroy_context: Function,
    pub set_integer: Function,
    pub get_integer: Function,
    pub attach_drawable: Function,
    pub attach_drawable_with_options: Function,
    pub bind_view_es: Function,
    pub present_view_es: Function,
    pub copy_attributes: Function,
    pub tex_image_iosurface: Function,
    pub swap_set_layer: Function,
    pub swap_notification: Function,
    pub swap_signal: Function,
}

#[derive(Debug, Clone, Copy)]
pub struct BrightonIOSGLFirmware {
    pub build: &'static str,
    pub slot_count: usize,
    /// `None` on iOS 3, whose GLEngine bundle is reached through the loader
    /// and IOS3Compositor profile.
    pub engine: Option<Engine>,
}

impl BrightonIOSGLFirmware {
    /// The common driver uses the iOS 6 field order; older clients keep their
    /// mapping, offset and seed elsewhere.
    pub fn surface_client(&self, raw: &[u32]) -> Option<Vec<u32>> {
        if raw.len() != 17 {
            return None;
        }
        let mut client = raw.to_vec();
        if self.build == "7C145" {
            for (target, source) in [
                (2, 2),
                (4, 15),
                (6, 3),
                (8, 5),
                (9, 6),
                (10, 7),
                (11, 8),
                (12, 9),
            ] {
                client[target] = raw[source];
            }
            client[16] = raw[13] & 0xFFFF;
        } else if self.build == "9B206" {
            for (target, source) in [
                (4, 16),
                (6, 4),
                (8, 6),
                (9, 7),
                (10, 8),
                (11, 9),
                (12, 10),
                (16, 14),
            ] {
                client[target] = raw[source];
            }
        }
        Some(client)
    }

    /// `(count, first, allocation)` offsets of the planar IOSurface records.
    pub fn surface_planes(&self) -> Option<(u32, u32, u32)> {
        match self.build {
            "10B500" => Some((56, 88, 28)),
            "9B206" => Some((48, 80, 20)),
            _ => None,
        }
    }

    pub fn ios6() -> Self {
        Self::IOS6
    }

    pub fn ios5() -> Self {
        Self::IOS5
    }

    pub fn ios3() -> Self {
        Self::IOS3
    }

    pub const IOS6: BrightonIOSGLFirmware = BrightonIOSGLFirmware {
        build: "10B500",
        slot_count: 914,
        engine: Some(Engine {
            private_offset: 0x39627608,
            surface_lock: Function {
                unslid_address: 0x34F7_0E44,
                signature: &[
                    0xF0, 0xB5, 0x03, 0xAF, 0x4D, 0xF8, 0x04, 0x8D, 0x8A, 0xB0, 0x05, 0x46,
                    0x14, 0x46, 0xA8, 0x69,
                ],
            },
            surface_unlock: Function {
                unslid_address: 0x34F7_0EC4,
                signature: &[
                    0xF0, 0xB5, 0x03, 0xAF, 0x4D, 0xF8, 0x04, 0x8D, 0x8B, 0xB0, 0x05, 0x46,
                    0x14, 0x46, 0xA8, 0x69,
                ],
            },
            create_context: Function {
                unslid_address: 0x324C_D870,
                signature: &[
                    0xF0, 0xB5, 0x03, 0xAF, 0x2D, 0xE9, 0x00, 0x0D, 0x97, 0xB0, 0x0B, 0x93,
                    0x90, 0x46, 0x0D, 0x91,
                ],
            },
            destroy_context: Function {
                unslid_address: 0x324D_C034,
                signature: &[
                    0xF0, 0xB5, 0x03, 0xAF, 0x2D, 0xE9, 0x00, 0x0D, 0x82, 0x46, 0x42, 0xF2,
                    0x14, 0x75, 0xBA, 0xF1,
                ],
            },
            set_integer: Function {
                unslid_address: 0x324D_59D0,
                signature: &[
                    0xF0, 0xB5, 0x03, 0xAF, 0x2D, 0xE9, 0x00, 0x0D, 0xAA, 0xB0, 0x6C, 0x46,
                    0x24, 0xF0, 0x07, 0x04,
                ],
            },
            get_integer: Function {
                unslid_address: 0x3258_93D4,
                signature: &[
                    0xF0, 0xB5, 0x03, 0xAF, 0x2D, 0xE9, 0x00, 0x0D, 0xB6, 0xB0, 0x05, 0x46,
                    0x4A, 0xF6, 0x26, 0x40,
                ],
            },
            attach_drawable: Function {
                unslid_address: 0x3258_91C4,
                signature: &[
                    0x80, 0xB5, 0x6F, 0x46, 0x81, 0xB0, 0x4F, 0xF0, 0x00, 0x09, 0xCD, 0xF8,
                    0x00, 0x90, 0x4F, 0xF7,
                ],
            },
            attach_drawable_with_options: Function {
                unslid_address: 0x324D_8608,
                signature: &[
                    0xF0, 0xB5, 0x03, 0xAF, 0x2D, 0xE9, 0x00, 0x0D, 0x85, 0xB0, 0x04, 0x46,
                    0x1D, 0x46, 0x42, 0xF2,
                ],
            },
            bind_view_es: Function {
                unslid_address: 0x3258_A010,
                signature: &[
                    0xF0, 0xB5, 0x03, 0xAF, 0x2D, 0xE9, 0x00, 0x0D, 0x96, 0xB0, 0x03, 0x92,
                    0x06, 0x46, 0x49, 0xF6,
                ],
            },
            present_view_es: Function {
                unslid_address: 0x3258_A234,
                signature: &[
                    0xF0, 0xB5, 0x03, 0xAF, 0x2D, 0xE9, 0x00, 0x0D, 0x84, 0xB0, 0x05, 0x46,
                    0x48, 0xF2, 0xD0, 0x11,
                ],
            },
            copy_attributes: Function {
                unslid_address: 0x3258_9100,
                signature: &[
                    0xF0, 0xB5, 0x03, 0xAF, 0x2D, 0xE9, 0x00, 0x0D, 0xAD, 0xF5, 0x02, 0x5D,
                    0x82, 0xB0, 0x80, 0x46,
                ],
            },
            tex_image_iosurface: Function {
                unslid_address: 0x3259_3290,
                signature: &[
                    0xF0, 0xB5, 0x03, 0xAF, 0x2D, 0xE9, 0x00, 0x05, 0x8A, 0xB0, 0x05, 0x46,
                    0x43, 0xF6, 0x66, 0x50,
                ],
            },
            swap_set_layer: Function {
                unslid_address: 0x34F6_B128,
                signature: &[
                    0xF0, 0xB5, 0x03, 0xAF, 0x2D, 0xE9, 0x00, 0x0D, 0x88, 0xB0, 0x00, 0x28,
                    0x1C, 0xBF, 0xD0, 0xF8,
                ],
            },
            swap_notification: Function {
                unslid_address: 0x3259_33F0,
                signature: &[
                    0xF0, 0xB5, 0x03, 0xAF, 0x4D, 0xF8, 0x04, 0x8D, 0x84, 0xB0, 0x05, 0x46,
                    0x43, 0xF6, 0x06, 0x40,
                ],
            },
            swap_signal: Function {
                unslid_address: 0x34F6_B1E8,
                signature: &[
                    0x00, 0x28, 0x1C, 0xBF, 0xD0, 0xF8, 0x60, 0x31, 0x00, 0x2B, 0x04, 0xD1,
                    0x40, 0xF2, 0xC2, 0x20,
                ],
            },
        }),
    };

    pub const IOS5: BrightonIOSGLFirmware = BrightonIOSGLFirmware {
        build: "9B206",
        slot_count: 905,
        engine: Some(Engine {
            private_offset: 0x3E80B41C,
            surface_lock: Function {
                unslid_address: 0x35C5C588,
                signature: &[
                    0xF0, 0xB5, 0x03, 0xAF, 0x8A, 0xB0, 0x05, 0x46, 0x14, 0x46, 0x28, 0x69,
                    0x48, 0xF2, 0x1E, 0x36,
                ],
            },
            surface_unlock: Function {
                unslid_address: 0x35C5C450,
                signature: &[
                    0xF0, 0xB5, 0x03, 0xAF, 0x4D, 0xF8, 0x04, 0x8D, 0x8B, 0xB0, 0x05, 0x46,
                    0x14, 0x46, 0x28, 0x69,
                ],
            },
            create_context: Function {
                unslid_address: 0x30FA27C4,
                signature: &[
                    0xF0, 0xB5, 0x03, 0xAF, 0x2D, 0xE9, 0x00, 0x0D, 0xA3, 0xB0, 0x19, 0x91,
                    0x01, 0x46, 0x42, 0xF2,
                ],
            },
            destroy_context: Function {
                unslid_address: 0x30FB3290,
                signature: &[
                    0xF0, 0xB5, 0x03, 0xAF, 0x2D, 0xE9, 0x00, 0x05, 0x04, 0x46, 0x44, 0xF2,
                    0xB0, 0x61, 0x60, 0x58,
                ],
            },
            set_integer: Function {
                unslid_address: 0x30FAAE24,
                signature: &[
                    0xF0, 0xB5, 0x03, 0xAF, 0x2D, 0xE9, 0x00, 0x0D, 0xAD, 0xB0, 0x42, 0xF2,
                    0x14, 0x74, 0x15, 0x92,
                ],
            },
            get_integer: Function {
                unslid_address: 0x310639BC,
                signature: &[
                    0xF0, 0xB5, 0x03, 0xAF, 0x2D, 0xE9, 0x00, 0x0D, 0xAD, 0xB0, 0x0C, 0x46,
                    0x05, 0x46, 0x16, 0x46,
                ],
            },
            attach_drawable: Function {
                unslid_address: 0x310637A4,
                signature: &[
                    0x80, 0xB5, 0x6F, 0x46, 0x81, 0xB0, 0x4F, 0xF0, 0x00, 0x0C, 0xCD, 0xF8,
                    0x00, 0xC0, 0x4C, 0xF7,
                ],
            },
            attach_drawable_with_options: Function {
                unslid_address: 0x30FAF800,
                signature: &[
                    0xF0, 0xB5, 0x03, 0xAF, 0x2D, 0xE9, 0x00, 0x0D, 0x84, 0xB0, 0x42, 0xF2,
                    0x14, 0x74, 0x03, 0x93,
                ],
            },
            bind_view_es: Function {
                unslid_address: 0x310646D0,
                signature: &[
                    0xF0, 0xB5, 0x03, 0xAF, 0x2D, 0xE9, 0x00, 0x0D, 0x94, 0xB0, 0x46, 0xF6,
                    0x50, 0x3C, 0x04, 0x90,
                ],
            },
            present_view_es: Function {
                unslid_address: 0x31064B78,
                signature: &[
                    0xF0, 0xB5, 0x03, 0xAF, 0x2D, 0xE9, 0x00, 0x0D, 0x83, 0xB0, 0x46, 0xF6,
                    0x50, 0x31, 0x01, 0x90,
                ],
            },
            copy_attributes: Function {
                unslid_address: 0x310636C8,
                signature: &[
                    0xF0, 0xB5, 0x03, 0xAF, 0x2D, 0xE9, 0x00, 0x0D, 0xAD, 0xF5, 0x00, 0x5D,
                    0x82, 0xB0, 0x0C, 0x46,
                ],
            },
            tex_image_iosurface: Function {
                unslid_address: 0x329921B0,
                signature: &[
                    0xF0, 0xB5, 0x03, 0xAF, 0x4D, 0xF8, 0x04, 0x8D, 0x89, 0xB0, 0x05, 0x46,
                    0x10, 0x46, 0x1C, 0x46,
                ],
            },
            swap_set_layer: Function {
                unslid_address: 0x367677B0,
                signature: &[
                    0xF0, 0xB5, 0x03, 0xAF, 0x2D, 0xE9, 0x00, 0x0D, 0x88, 0xB0, 0x99, 0x46,
                    0x03, 0x46, 0x40, 0xF2,
                ],
            },
            swap_notification: Function {
                unslid_address: 0x329920F4,
                signature: &[
                    0xF0, 0xB5, 0x03, 0xAF, 0x4D, 0xF8, 0x04, 0x8D, 0x84, 0xB0, 0x49, 0xF2,
                    0x0C, 0x34, 0x1E, 0x46,
                ],
            },
            swap_signal: Function {
                unslid_address: 0x367678F0,
                signature: &[
                    0x80, 0xB5, 0x40, 0xF2, 0xC2, 0x23, 0x6F, 0x46, 0xCE, 0xF2, 0x00, 0x03,
                    0x50, 0xB1, 0x40, 0xF2,
                ],
            },
        }),
    };

    pub const IOS3: BrightonIOSGLFirmware = BrightonIOSGLFirmware {
        build: "7C145",
        slot_count: 822,
        engine: None,
    };
}

/// 7C145 selects its CPU renderer when the SGX service is absent; its native
/// GLES renderer can use the host driver.
pub mod ios3_compositor {
    use super::Function;

    pub const SOFTWARE_RENDERER: Function = Function {
        unslid_address: 0x31457290,
        signature: &[
            0x90, 0xB5, 0x01, 0xAF, 0x4F, 0xF4, 0xA4, 0x70, 0xB2, 0xF7, 0x74, 0xF8, 0x04,
            0x46, 0xEF, 0xF7,
        ],
    };
    pub const MESSAGE: Function = Function {
        unslid_address: 0x3312A6E4,
        signature: &[
            0x90, 0xF0, 0x00, 0x0F, 0x04, 0xBF, 0x00, 0x21, 0x70, 0x47, 0x2D, 0xE9, 0x78,
            0x00, 0x04, 0x68,
        ],
    };
    pub const SELECTOR: Function = Function {
        unslid_address: 0x33128A64,
        signature: &[
            0x80, 0xB5, 0x00, 0xAF, 0x01, 0x21, 0x0A, 0x46, 0x00, 0xF0, 0x02, 0xF8, 0x80,
            0xBD, 0x00, 0xBF,
        ],
    };
    pub const EAGL_CLASS: u32 = 0x383951B0;
    pub const ALLOC_NAME: u32 = 0x31B21A46;
    pub const INIT_NAME: u32 = 0x31B21A94;
    pub const CREATE_RENDERER: Function = Function {
        unslid_address: 0x31461D00,
        signature: &[
            0xB0, 0xB5, 0x02, 0xAF, 0x03, 0x68, 0x05, 0x46, 0x01, 0x2B, 0x03, 0xD0, 0x02,
            0x2B, 0x01, 0xD0,
        ],
    };
    pub const DESTROY_RENDERER: Function = Function {
        unslid_address: 0x31445170,
        signature: &[
            0x90, 0xB5, 0x01, 0xAF, 0x03, 0x68, 0x04, 0x46, 0x01, 0x21, 0x5B, 0x69, 0x98,
            0x47, 0x23, 0x68,
        ],
    };
    pub const RELEASE_OBJECT: Function = Function {
        unslid_address: 0x3166B280,
        signature: &[
            0xB0, 0xB5, 0x02, 0xAF, 0x25, 0x4B, 0x04, 0x46, 0x7B, 0x44, 0x1B, 0x68, 0xD3,
            0xB1, 0x98, 0x47,
        ],
    };
    pub const SURFACE_LOCK: Function = Function {
        unslid_address: 0x313C02F4,
        signature: &[
            0xB0, 0xB5, 0x02, 0xAF, 0x8A, 0xB0, 0xC3, 0x68, 0x15, 0x46, 0x04, 0x46, 0x06,
            0x93, 0x07, 0x91,
        ],
    };
    pub const SURFACE_UNLOCK: Function = Function {
        unslid_address: 0x313C0230,
        signature: &[
            0xF0, 0xB5, 0x03, 0xAF, 0x8B, 0xB0, 0xC3, 0x68, 0x00, 0x24, 0x16, 0x46, 0x06,
            0x93, 0x07, 0x91,
        ],
    };
    pub const SWAP_SET_LAYER: Function = Function {
        unslid_address: 0x31D62498,
        signature: &[
            0x81, 0xB0, 0xF0, 0xB5, 0x03, 0xAF, 0x2D, 0xE9, 0x00, 0x0D, 0x2D, 0xED, 0x10,
            0x8B, 0x91, 0xB0,
        ],
    };
}
