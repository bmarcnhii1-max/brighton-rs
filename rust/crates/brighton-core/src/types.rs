//! `#[repr(C)]` types and callback typedefs shared with the C headers.

use std::ffi::{c_char, c_void};

/// `brighton_gl_memory_access` from `core/session/brighton_gl_bridge.h`.
pub type brighton_gl_memory_access = u32;
/// `brighton_gl_command` from `core/session/brighton_gl_bridge.h`.
pub type brighton_gl_command = u32;

/// `brighton_gl_memory` callback typedef.
pub type brighton_gl_memory = Option<
    unsafe extern "C" fn(*mut c_void, u32, u32, *mut c_void, u32) -> i32,
>;
/// `brighton_gl_execute` callback typedef.
pub type brighton_gl_execute = Option<
    unsafe extern "C" fn(
        u32,
        u32,
        *const u32,
        usize,
        brighton_gl_memory,
        *mut c_void,
        *mut u32,
    ) -> i32,
>;

// Callback types used by `brighton_set_gl_backend`.
pub use brighton_session::runtime::{
    GlContextFunction, GlCreateFunction, GlDrawableFunction, GlErrorFunction,
    GlExecuteFunction, GlImageBindFunction, GlImagePresentFunction, GlImageReadFunction,
    GlImageUploadFunction, GlMemoryFunction, GlStringFunction,
};

/// `brighton_wifi_network` from `core/session/brighton_wifi.h`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct BrightonWiFiNetwork {
    pub security: u32,
    pub rssi: i32,
    pub frequency: u32,
    pub ssid_length: u32,
    pub ssid: [u8; 32],
    pub bssid: [c_char; 20],
}

/// `brighton_wifi_message` from `core/session/brighton_wifi.h`.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct BrightonWiFiMessage {
    pub version: u32,
    pub operation: u32,
    pub identity: u32,
    pub status: i32,
    pub flags: u32,
    pub count: u32,
    pub password_length: u32,
    pub reserved: u32,
    pub password: [u8; 64],
    pub networks: [BrightonWiFiNetwork; 32],
}

impl Default for BrightonWiFiMessage {
    fn default() -> Self {
        Self {
            version: 0,
            operation: 0,
            identity: 0,
            status: 0,
            flags: 0,
            count: 0,
            password_length: 0,
            reserved: 0,
            password: [0; 64],
            networks: [BrightonWiFiNetwork::default(); 32],
        }
    }
}

/// Header-compatible alias for `BrightonWiFiNetwork`.
pub type brighton_wifi_network = BrightonWiFiNetwork;
/// Header-compatible alias for `BrightonWiFiMessage`.
pub type brighton_wifi_message = BrightonWiFiMessage;

// Layout assertions matching `brighton_wifi.h` and the C static size check.
const _: () = {
    assert!(core::mem::size_of::<BrightonWiFiNetwork>() == 68);
    assert!(core::mem::align_of::<BrightonWiFiNetwork>() == 4);
    assert!(core::mem::size_of::<BrightonWiFiMessage>() == 2272);
    assert!(core::mem::size_of::<BrightonWiFiMessage>() == crate::abi::BRIGHTON_WIFI_MESSAGE_SIZE);
};
