//! The host IP link `en0` describes on every guest, ported from
//! `engine/session/BrightonHostNetwork.swift`.
//!
//! This is a pure, single-threaded model of the host network backend that the
//! Wi-Fi bridge uses in host-link mode: it only reports a powered, associated
//! `Brighton` network and completes scan/associate/power requests.

use crate::wifi_bridge::{BrightonWiFiBridge, BRIDGE_SIZE};

const STATE_POWERED: u32 = 1;
const STATE_CONNECTED: u32 = 2;

/// Host IP link exposed to the guest through the Wi-Fi control bridge.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BrightonHostNetwork {
    powered: bool,
    connected: bool,
}

impl Default for BrightonHostNetwork {
    fn default() -> Self {
        Self::new()
    }
}

impl BrightonHostNetwork {
    pub fn new() -> Self {
        Self {
            powered: true,
            connected: true,
        }
    }

    pub fn powered(&self) -> bool {
        self.powered
    }

    pub fn connected(&self) -> bool {
        self.connected
    }

    fn network() -> [u8; 68] {
        let mut bytes = [0u8; 68];
        BrightonWiFiBridge::put((-30i32) as u32, &mut bytes, 4);
        BrightonWiFiBridge::put(2412, &mut bytes, 8);
        BrightonWiFiBridge::put(8, &mut bytes, 12);
        bytes[16..24].copy_from_slice(b"Brighton");
        bytes[48..65].copy_from_slice(b"02:00:00:00:00:01");
        bytes
    }

    /// The current 2272-byte state message.
    pub fn state(&self) -> Vec<u8> {
        let mut bytes = vec![0u8; BRIDGE_SIZE];
        BrightonWiFiBridge::put(1, &mut bytes, 0);
        BrightonWiFiBridge::put(1, &mut bytes, 4);
        let mut flags = 0u32;
        if self.powered {
            flags |= STATE_POWERED;
        }
        if self.connected {
            flags |= STATE_CONNECTED;
        }
        BrightonWiFiBridge::put(flags, &mut bytes, 16);
        if self.connected {
            BrightonWiFiBridge::put(1, &mut bytes, 20);
            bytes[96..164].copy_from_slice(&Self::network());
        }
        bytes
    }

    /// Completes one scan, associate or power request, returning the state
    /// message with the request's identity and status filled in.
    pub fn complete(&mut self, request: &[u8]) -> Vec<u8> {
        let operation = BrightonWiFiBridge::word(request, 4);
        let mut status: i32 = 0;
        match operation {
            2 => {}
            3 => {
                let length = BrightonWiFiBridge::word(request, 108) as usize;
                let length = length.min(32);
                let ssid = &request[112..112 + length];
                if !self.powered {
                    status = -100;
                } else if ssid != b"Brighton"
                    || BrightonWiFiBridge::word(request, 96) != 0
                    || BrightonWiFiBridge::word(request, 24) != 0
                {
                    status = -22;
                } else {
                    self.connected = true;
                }
            }
            6 => {
                self.powered = BrightonWiFiBridge::word(request, 16) & 1 != 0;
                self.connected = self.powered;
            }
            _ => status = -95,
        }
        let mut response = self.state();
        BrightonWiFiBridge::put(operation, &mut response, 4);
        BrightonWiFiBridge::put(BrightonWiFiBridge::word(request, 8), &mut response, 8);
        BrightonWiFiBridge::put(status as u32, &mut response, 12);
        if operation == 2 && self.powered {
            BrightonWiFiBridge::put(1, &mut response, 20);
            response[96..164].copy_from_slice(&Self::network());
        }
        response
    }
}
