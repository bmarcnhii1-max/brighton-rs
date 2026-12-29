//! iOS 5/6 Wi-Fi control bridge, ported from `BrightonWiFiBridge.swift` and
//! `BrightonHostNetwork.swift`.
//!
//! Requests belong to one iOS address space and one running session. The
//! bridge itself is shared by handle clone (`Rc<RefCell<..>>`), matching the
//! Swift class reference shared between the host and the `BrightonIOS5WiFi`
//! hooks.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Instant;

/// Size of the fixed control message in bytes.
pub const BRIDGE_SIZE: usize = 2272;
/// `ioctl` request code for the private control channel.
pub const CONTROL: u32 = 0xC000_B701;

struct Request {
    owner: u64,
    operation: u32,
    deadline: f64,
    reply: Option<Vec<u8>>,
}

struct HostNetwork {
    powered: bool,
    connected: bool,
}

impl HostNetwork {
    fn new() -> Self {
        Self {
            powered: true,
            connected: true,
        }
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

    fn state(&self) -> Vec<u8> {
        let mut bytes = vec![0u8; BRIDGE_SIZE];
        BrightonWiFiBridge::put(1, &mut bytes, 0);
        BrightonWiFiBridge::put(1, &mut bytes, 4);
        let flags = u32::from(self.powered) | (u32::from(self.connected) << 1);
        BrightonWiFiBridge::put(flags, &mut bytes, 16);
        if self.connected {
            BrightonWiFiBridge::put(1, &mut bytes, 20);
            bytes[96..164].copy_from_slice(&Self::network());
        }
        bytes
    }

    fn complete(&mut self, request: &[u8]) -> Vec<u8> {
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

struct BridgeInner {
    next_id: u32,
    requests: HashMap<u32, Request>,
    outgoing: Vec<Vec<u8>>,
    state: Vec<u8>,
    host: Option<HostNetwork>,
    origin: Instant,
}

impl BridgeInner {
    fn now(&self) -> f64 {
        self.origin.elapsed().as_secs_f64()
    }

    fn expire(&mut self) {
        let now = self.now();
        let expired: Vec<u32> = self
            .requests
            .iter()
            .filter(|(_, request)| request.deadline < now)
            .map(|(&id, _)| id)
            .collect();
        for id in expired {
            self.requests.remove(&id);
            self.outgoing
                .retain(|message| BrightonWiFiBridge::word(message, 8) != id);
            if self.host.is_none() && self.outgoing.len() < 32 {
                let mut cancel = vec![0u8; BRIDGE_SIZE];
                BrightonWiFiBridge::put(1, &mut cancel, 0);
                BrightonWiFiBridge::put(5, &mut cancel, 4);
                BrightonWiFiBridge::put(id, &mut cancel, 8);
                self.outgoing.push(cancel);
            }
        }
    }
}

/// Cloneable shared handle to the Wi-Fi control bridge.
#[derive(Clone)]
pub struct BrightonWiFiBridge {
    inner: Rc<RefCell<BridgeInner>>,
}

impl Default for BrightonWiFiBridge {
    fn default() -> Self {
        Self::new(false)
    }
}

impl BrightonWiFiBridge {
    pub const SIZE: usize = BRIDGE_SIZE;
    pub const CONTROL: u32 = CONTROL;

    pub fn new(host_link: bool) -> Self {
        let mut state = vec![0u8; BRIDGE_SIZE];
        Self::put(1, &mut state, 0);
        Self::put(1, &mut state, 4);
        let mut host = None;
        if host_link {
            let backend = HostNetwork::new();
            state = backend.state();
            host = Some(backend);
        }
        Self {
            inner: Rc::new(RefCell::new(BridgeInner {
                next_id: 0,
                requests: HashMap::new(),
                outgoing: Vec::new(),
                state,
                host,
                origin: Instant::now(),
            })),
        }
    }

    pub fn word(bytes: &[u8], offset: usize) -> u32 {
        u32::from(bytes[offset])
            | (u32::from(bytes[offset + 1]) << 8)
            | (u32::from(bytes[offset + 2]) << 16)
            | (u32::from(bytes[offset + 3]) << 24)
    }

    pub fn put(value: u32, bytes: &mut [u8], offset: usize) {
        for index in 0..4 {
            bytes[offset + index] = ((value >> (index * 8)) & 0xFF) as u8;
        }
    }

    pub fn valid(bytes: &[u8]) -> bool {
        if bytes.len() != BRIDGE_SIZE
            || Self::word(bytes, 0) != 1
            || !(1..=6).contains(&Self::word(bytes, 4))
            || Self::word(bytes, 16) & !3 != 0
            || Self::word(bytes, 20) > 32
            || Self::word(bytes, 24) > 64
            || Self::word(bytes, 28) != 0
        {
            return false;
        }
        let count = Self::word(bytes, 20) as usize;
        for index in 0..count {
            let offset = 96 + index * 68;
            if Self::word(bytes, offset) > 3
                || Self::word(bytes, offset + 12) > 32
                || !bytes[offset + 48..offset + 68].contains(&0)
            {
                return false;
            }
        }
        true
    }

    pub fn next(&self) -> Option<Vec<u8>> {
        let mut inner = self.inner.borrow_mut();
        inner.expire();
        if inner.outgoing.is_empty() {
            return None;
        }
        Some(inner.outgoing.remove(0))
    }

    pub fn reply(&self, bytes: &[u8]) -> bool {
        if !Self::valid(bytes) {
            return false;
        }
        let mut inner = self.inner.borrow_mut();
        inner.expire();
        if inner.host.is_some() {
            return false;
        }
        let id = Self::word(bytes, 8);
        let operation = Self::word(bytes, 4);
        if operation == 1 && id == 0 {
            if Self::word(bytes, 12) != 0
                || Self::word(bytes, 20) > 1
                || Self::word(bytes, 24) != 0
            {
                return false;
            }
            inner.state = bytes.to_vec();
            return true;
        }
        let Some(request) = inner.requests.get_mut(&id) else {
            return false;
        };
        if request.operation != operation
            || request.reply.is_some()
            || Self::word(bytes, 12) == 1
            || Self::word(bytes, 24) != 0
        {
            return false;
        }
        request.reply = Some(bytes.to_vec());
        true
    }

    pub fn exchange(&self, bytes: &[u8], owner: u64) -> Option<Vec<u8>> {
        if !Self::valid(bytes) {
            return None;
        }
        let mut inner = self.inner.borrow_mut();
        inner.expire();
        let operation = Self::word(bytes, 4);
        let id = Self::word(bytes, 8);
        let mut response = bytes.to_vec();
        Self::put(0, &mut response, 12);
        match operation {
            1 => return Some(inner.state.clone()),
            2 | 3 | 6 => {
                let now = inner.now();
                if id != 0
                    || inner.requests.len() >= 16
                    || inner.outgoing.len() >= 32
                    || inner.next_id >= u32::MAX
                {
                    Self::put((-16i32) as u32, &mut response, 12);
                    return Some(response);
                }
                if operation == 3
                    && (Self::word(bytes, 20) != 1 || Self::word(bytes, 108) == 0)
                {
                    return None;
                }
                inner.next_id += 1;
                let next_id = inner.next_id;
                Self::put(next_id, &mut response, 8);
                Self::put(1, &mut response, 12);
                inner.requests.insert(
                    next_id,
                    Request {
                        owner,
                        operation,
                        deadline: now + 110.0,
                        reply: None,
                    },
                );
                if let Some(mut backend) = inner.host.take() {
                    let mut request = bytes.to_vec();
                    Self::put(next_id, &mut request, 8);
                    let completed = backend.complete(&request);
                    let state = backend.state();
                    inner.host = Some(backend);
                    inner.state = state;
                    if let Some(pending) = inner.requests.get_mut(&next_id) {
                        pending.reply = Some(completed);
                    }
                } else {
                    inner.outgoing.push(response.clone());
                }
            }
            4 => {
                let Some(request) = inner.requests.get(&id) else {
                    return None;
                };
                if request.owner != owner {
                    return None;
                }
                if let Some(reply) = request.reply.clone() {
                    inner.requests.remove(&id);
                    return Some(reply);
                }
                Self::put(1, &mut response, 12);
            }
            5 => {
                let Some(request) = inner.requests.get(&id) else {
                    return None;
                };
                if request.owner != owner {
                    return None;
                }
                inner.requests.remove(&id);
                inner
                    .outgoing
                    .retain(|message| Self::word(message, 8) != id);
                if inner.host.is_none() && inner.outgoing.len() < 32 {
                    inner.outgoing.push(response.clone());
                }
            }
            _ => return None,
        }
        // Credentials leave the guest only with the association request.
        response[32..96].fill(0);
        Self::put(0, &mut response, 24);
        Some(response)
    }
}
