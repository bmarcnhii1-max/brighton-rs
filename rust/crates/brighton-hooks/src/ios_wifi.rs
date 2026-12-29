//! iOS Wi-Fi media query accommodation, ported from `BrightonIOSWiFi.swift`.
//!
//! The iOS kernel has no Wi-Fi chip. Preferences lists a Wi-Fi interface only
//! when `ioctl(SIOCGIFMEDIA)` on it succeeds with the IEEE 802.11 media type,
//! so the AirPort entity that brighton_netd publishes in configd stays hidden
//! and Settings shows Wi-Fi off. This answers that one query for `en0` and
//! leaves every other ioctl to the iOS.

use crate::context::{Access, HookContext};

const INTERFACE: &str = "en0";
const IOCTL_ADDRESS: u32 = 0x3929_8424;
const IOCTL_SIGNATURE: [u8; 16] = [
    0x82, 0xB0, 0x80, 0xB5, 0x6F, 0x46, 0x81, 0xB0, 0xFB, 0x60, 0xBA, 0x60, 0x07, 0xF1, 0x08, 0x02,
];
const GET_MEDIA: u32 = 0xC028_6938;
/// struct ifmediareq: name[16], current, mask, status, active, count, list pointer
const REQUEST_SIZE: usize = 40;
const IEEE80211: u32 = 0x80;
const STATUS_VALID_ACTIVE: u32 = 3;

pub struct BrightonIOSWiFi;

impl BrightonIOSWiFi {
    pub const INTERFACE: &'static str = INTERFACE;
    pub const IOCTL_ADDRESS: u32 = IOCTL_ADDRESS;
    pub const IOCTL_SIGNATURE: [u8; 16] = IOCTL_SIGNATURE;
    pub const GET_MEDIA: u32 = GET_MEDIA;
    pub const REQUEST_SIZE: usize = REQUEST_SIZE;

    pub fn install<F>(ctx: &mut HookContext, slide: u32, mut report: F)
    where
        F: FnMut(&str) + 'static,
    {
        let name = [b'e', b'n', b'0', 0];
        let address = IOCTL_ADDRESS.wrapping_add(slide);
        let mut verified = false;
        ctx.install_native(address, move |ctx| {
            if ctx.registers[1] != GET_MEDIA || !ctx.cpsr.thumb_state() {
                return false;
            }
            ctx.memory_begin();
            if !verified {
                if ctx
                    .bytes_access(address, IOCTL_SIGNATURE.len(), Access::Execute)
                    .as_deref()
                    != Some(&IOCTL_SIGNATURE[..])
                {
                    ctx.remove_native(address);
                    report(&format!(
                        "ios wifi hook rejected at {address:08x}: code differs from 10B500"
                    ));
                    return false;
                }
                verified = true;
            }
            let request = ctx.registers[2];
            if request == 0 || request > u32::MAX - REQUEST_SIZE as u32 {
                return false;
            }
            if ctx.bytes(request, name.len()).as_deref() != Some(&name[..]) {
                return false;
            }
            let Some(host) = ctx.contiguous_span(request, REQUEST_SIZE, Access::Write) else {
                return false;
            };
            let values = [IEEE80211, 0, STATUS_VALID_ACTIVE, IEEE80211, 0, 0];
            for (index, &value) in values.iter().enumerate() {
                if !ctx.write_physical(
                    host.wrapping_add(16 + (index * 4) as u32),
                    &value.to_le_bytes(),
                ) {
                    return false;
                }
            }
            ctx.registers[0] = 0;
            true
        });
    }
}
