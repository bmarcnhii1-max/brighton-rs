//! Wi-Fi control bridge re-export.
//!
//! The bridge logic from `engine/session/BrightonWiFiBridge.swift` already
//! lives in `brighton-hooks` (it is shared with the iOS 5 MobileWiFi hooks).
//! This module is the session layer's stable surface over that port, with the
//! same message size and ioctl constants.

pub use brighton_hooks::wifi_bridge::{BRIDGE_SIZE, CONTROL};
pub use brighton_hooks::BrightonWiFiBridge;

/// Size of the fixed control message in bytes (`BRIDGE_SIZE`).
pub const SIZE: usize = BRIDGE_SIZE;
