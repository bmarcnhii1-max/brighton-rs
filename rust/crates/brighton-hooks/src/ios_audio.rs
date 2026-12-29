//! Audio PLL clock hook, ported from `BrightonIOSAudio.swift`.
//!
//! PMGR does not model the audio PLL; observe the driver's requested rate.

use crate::context::{Access, HookContext};

const CLOCK_ADDRESS: u32 = 0x80BB_82AC;
const SIGNATURE: [u8; 16] = [
    0xF0, 0xB5, 0x03, 0xAF, 0x2D, 0xE9, 0x00, 0x0D, 0x04, 0x46, 0x9B, 0x46, 0xD4, 0xF8, 0x88, 0x00,
];

const IPAD_CLOCK_ADDRESS: u32 = 0x809C_9158;
const IPAD_SIGNATURE: [u8; 16] = [
    0xF0, 0xB5, 0x03, 0xAF, 0x2D, 0xE9, 0x00, 0x0D, 0x8B, 0xB0, 0x04, 0x46, 0x40, 0xF2, 0xC2, 0x20,
];

const IOS3_CLOCK_ADDRESS: u32 = 0xC05D_0688;
const IOS3_SIGNATURE: [u8; 16] = [
    0xF0, 0xB5, 0x03, 0xAF, 0x2D, 0xE9, 0x00, 0x05, 0x1D, 0x46, 0x90, 0xF8, 0xA8, 0x30, 0x06, 0x46,
];

/// Device build selects the audio clock firmware signature.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AudioDevice {
    IPodTouch3,
    IPad1,
    IPodTouch4,
}

pub struct BrightonIOSAudio;

impl BrightonIOSAudio {
    pub const CLOCK_ADDRESS: u32 = CLOCK_ADDRESS;
    pub const SIGNATURE: [u8; 16] = SIGNATURE;
    pub const IPAD_CLOCK_ADDRESS: u32 = IPAD_CLOCK_ADDRESS;
    pub const IPAD_SIGNATURE: [u8; 16] = IPAD_SIGNATURE;
    pub const IOS3_CLOCK_ADDRESS: u32 = IOS3_CLOCK_ADDRESS;
    pub const IOS3_SIGNATURE: [u8; 16] = IOS3_SIGNATURE;

    pub fn install<S, F>(
        ctx: &mut HookContext,
        device: AudioDevice,
        mut set_sample_rate: S,
        mut report: F,
    ) where
        S: FnMut(u32) + 'static,
        F: FnMut(&str) + 'static,
    {
        let (clock_address, signature, build): (u32, &[u8; 16], &str) = match device {
            AudioDevice::IPodTouch3 => (IOS3_CLOCK_ADDRESS, &IOS3_SIGNATURE, "7C145"),
            AudioDevice::IPad1 => (IPAD_CLOCK_ADDRESS, &IPAD_SIGNATURE, "9B206"),
            AudioDevice::IPodTouch4 => (CLOCK_ADDRESS, &SIGNATURE, "10B500"),
        };
        let signature = *signature;
        // PMGR does not model the audio PLL; observe the driver's requested rate.
        ctx.install_native(clock_address, move |ctx| {
            if !ctx.cpsr.thumb_state() {
                return false;
            }
            ctx.memory_begin();
            let Some(bytes) = ctx.bytes_access(clock_address, signature.len(), Access::Execute)
            else {
                return false;
            };
            if bytes != signature {
                ctx.remove_native(clock_address);
                report(&format!(
                    "audio clock hook rejected: code differs from {build}"
                ));
                return false;
            }
            if device == AudioDevice::IPad1 {
                // 9B206 passes a 32-bit rate, port 0 is the speaker and r3 forces a clock update.
                if ctx.registers[1] == 0 && ctx.registers[2] != 0 {
                    set_sample_rate(ctx.registers[2]);
                }
            } else if ctx.registers[3] == 0 {
                set_sample_rate(ctx.registers[2]);
            } else {
                report("audio clock rate exceeds 32 bits");
            }
            false
        });
    }
}
