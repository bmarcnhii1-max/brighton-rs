//! Real host network backend over the existing C `core/net` lwIP stack.
//!
//! `brighton_net_*` in `core/net/net.c` owns the network thread, SLIP framing,
//! lwIP TCP endpoint, UDP forwarding, DNS and host port forwards. This module
//! only translates the C API into the [`NetworkBackend`] trait used by
//! [`crate::network_link::BrightonNetworkLink`].

use std::ffi::{c_char, c_void, CStr};

use crate::network_link::{BrightonNetStatistics, BrightonNetworkError, NetworkBackend};

const BRIGHTON_NET_OK: i32 = 0;
const BRIGHTON_NET_FORWARD_ANY: u32 = 1;
const BRIGHTON_NET_ALLOW_LOOPBACK: u32 = 1;

#[repr(C)]
struct BrightonNet {
    _private: [u8; 0],
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
struct CBrightonNetStats {
    packets_from_ios: u64,
    packets_to_ios: u64,
    dropped_from_ios: u64,
    dropped_to_ios: u64,
    tcp_opened: u64,
    tcp_refused: u64,
    dns_queries: u64,
    tcp_active: u32,
    udp_active: u32,
    forward_opened: u64,
    forward_refused: u64,
}

type WakeFunction = Option<unsafe extern "C" fn(*mut c_void)>;

extern "C" {
    fn brighton_net_create(
        net: *mut *mut BrightonNet,
        flags: u32,
        wake: WakeFunction,
        context: *mut c_void,
        error: *mut c_char,
        error_capacity: usize,
    ) -> i32;
    fn brighton_net_destroy(net: *mut BrightonNet);
    fn brighton_net_write(net: *mut BrightonNet, bytes: *const u8, length: usize) -> usize;
    fn brighton_net_read(net: *mut BrightonNet, bytes: *mut u8, capacity: usize) -> usize;
    fn brighton_net_forward_open(
        net: *mut BrightonNet,
        flags: u32,
        host_port: u16,
        ios_port: u16,
        bound_port: *mut u16,
        error: *mut c_char,
        error_capacity: usize,
    ) -> i32;
    fn brighton_net_get_stats(net: *mut BrightonNet, stats: *mut CBrightonNetStats);
}

fn error_text(buffer: &[c_char]) -> String {
    // SAFETY: the C API always NUL terminates the error buffer it is given.
    let text = unsafe { CStr::from_ptr(buffer.as_ptr()) }
        .to_string_lossy()
        .into_owned();
    if text.is_empty() {
        "no details".to_owned()
    } else {
        text
    }
}

/// Real host backend built on `core/net` (`brighton_net_*`).
pub struct CNetworkBackend {
    net: *mut BrightonNet,
    _waker: Option<Box<dyn FnMut()>>,
}

impl CNetworkBackend {
    /// Creates the host link. `flags` is `0` for a session (guest loopback is
    /// refused, matching Swift); `BRIGHTON_NET_ALLOW_LOOPBACK` is only for
    /// host tests.
    pub fn new(flags: u32) -> Result<Self, BrightonNetworkError> {
        let mut net: *mut BrightonNet = std::ptr::null_mut();
        let mut error = [0 as c_char; 256];
        // SAFETY: `net` and `error` point to valid writable storage for the
        // duration of the call. No wake callback is passed because the
        // emulation loop polls the UART at frame cadence; the C network thread
        // still runs and fills the ring buffers.
        let status = unsafe {
            brighton_net_create(
                &mut net,
                flags,
                None,
                std::ptr::null_mut(),
                error.as_mut_ptr(),
                error.len(),
            )
        };
        if status != BRIGHTON_NET_OK || net.is_null() {
            return Err(BrightonNetworkError::Unavailable {
                status,
                reason: error_text(&error),
            });
        }
        Ok(Self { net, _waker: None })
    }

    /// Creates a link that also accepts destinations on the host loopback
    /// network. Tests use this; sessions never do.
    pub fn new_allow_loopback() -> Result<Self, BrightonNetworkError> {
        Self::new(BRIGHTON_NET_ALLOW_LOOPBACK)
    }
}

impl NetworkBackend for CNetworkBackend {
    fn write(&mut self, bytes: &[u8]) -> usize {
        if bytes.is_empty() || self.net.is_null() {
            return 0;
        }
        // SAFETY: `self.net` is a live link and `bytes` is readable for its length.
        unsafe { brighton_net_write(self.net, bytes.as_ptr(), bytes.len()) }
    }

    fn read(&mut self, buffer: &mut [u8]) -> usize {
        if buffer.is_empty() || self.net.is_null() {
            return 0;
        }
        // SAFETY: `self.net` is live and `buffer` is writable for its length.
        unsafe { brighton_net_read(self.net, buffer.as_mut_ptr(), buffer.len()) }
    }

    fn open_forward(
        &mut self,
        host_port: u16,
        ios_port: u16,
        lan: bool,
    ) -> Result<u16, BrightonNetworkError> {
        if self.net.is_null() {
            return Err(BrightonNetworkError::Unavailable {
                status: -1,
                reason: "the ios network link is closed".to_owned(),
            });
        }
        let mut bound = 0u16;
        let mut error = [0 as c_char; 256];
        let flags = if lan { BRIGHTON_NET_FORWARD_ANY } else { 0 };
        // SAFETY: `self.net` is live, `bound` is writable and the error buffer
        // has the stated capacity.
        let status = unsafe {
            brighton_net_forward_open(
                self.net,
                flags,
                host_port,
                ios_port,
                &mut bound,
                error.as_mut_ptr(),
                error.len(),
            )
        };
        if status != BRIGHTON_NET_OK {
            return Err(BrightonNetworkError::Forward {
                status,
                reason: error_text(&error),
            });
        }
        Ok(bound)
    }

    fn statistics(&self) -> BrightonNetStatistics {
        let mut stats = CBrightonNetStats::default();
        if !self.net.is_null() {
            // SAFETY: `self.net` is live and `stats` is a valid out pointer.
            unsafe { brighton_net_get_stats(self.net, &mut stats) };
        }
        BrightonNetStatistics {
            packets_from_ios: stats.packets_from_ios,
            packets_to_ios: stats.packets_to_ios,
            dropped_from_ios: stats.dropped_from_ios,
            dropped_to_ios: stats.dropped_to_ios,
            tcp_opened: stats.tcp_opened,
            tcp_refused: stats.tcp_refused,
            dns_queries: stats.dns_queries,
            tcp_active: stats.tcp_active,
            udp_active: stats.udp_active,
            forward_opened: stats.forward_opened,
            forward_refused: stats.forward_refused,
        }
    }

    fn set_wake(&mut self, wake: Box<dyn FnMut()>) {
        // Kept so a host frontend can supply a wake callback. The C network
        // link itself is driven by its own thread and polled by the UART
        // service on the emulation thread, so no cross-thread call is made.
        self._waker = Some(wake);
    }
}

impl Drop for CNetworkBackend {
    fn drop(&mut self) {
        if !self.net.is_null() {
            // SAFETY: destroys this backend's link and joins its network thread.
            unsafe { brighton_net_destroy(self.net) };
            self.net = std::ptr::null_mut();
        }
    }
}
