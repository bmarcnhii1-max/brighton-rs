//! The host end of uart2, ported from `engine/session/BrightonNetworkLink.swift`.
//!
//! In Swift this type wraps `core/net`'s C API (`brighton_net_*`), which owns
//! host sockets and a network thread. This crate has no external dependencies
//! and builds on Windows without that native library, so the socket/lwIP side
//! is a host boundary: implement [`NetworkBackend`] (for example over a real
//! socket stack or a test double) and hand it to [`BrightonNetworkLink`].

use std::fmt;

use brighton_platform::SerialLink;

/// Errors reported by the host network link, matching
/// `BrightonNetworkError.description`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BrightonNetworkError {
    Unavailable { status: i32, reason: String },
    Forward { status: i32, reason: String },
}

impl fmt::Display for BrightonNetworkError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unavailable { status, reason } => {
                write!(formatter, "ios network unavailable ({status}): {reason}")
            }
            Self::Forward { status, reason } => {
                write!(formatter, "ios port forward failed ({status}): {reason}")
            }
        }
    }
}

impl std::error::Error for BrightonNetworkError {}

/// Counters matching `brighton_net_stats`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct BrightonNetStatistics {
    pub packets_from_ios: u64,
    pub packets_to_ios: u64,
    pub dropped_from_ios: u64,
    pub dropped_to_ios: u64,
    pub tcp_opened: u64,
    pub tcp_refused: u64,
    pub dns_queries: u64,
    pub tcp_active: u32,
    pub udp_active: u32,
    pub forward_opened: u64,
    pub forward_refused: u64,
}

/// Host socket/network boundary behind [`BrightonNetworkLink`].
///
/// `write` accepts bytes the iOS transmitted (returning how many were taken),
/// `read` returns bytes queued for the iOS receiver, and `open_forward` opens
/// a host TCP listener that reaches an iOS port until the link is dropped.
pub trait NetworkBackend {
    fn write(&mut self, bytes: &[u8]) -> usize;
    fn read(&mut self, buffer: &mut [u8]) -> usize;
    fn open_forward(
        &mut self,
        host_port: u16,
        ios_port: u16,
        lan: bool,
    ) -> Result<u16, BrightonNetworkError>;
    fn statistics(&self) -> BrightonNetStatistics;

    /// Called on the network thread when bytes for the iOS arrive on an empty
    /// link. The default does nothing; a real backend can call this through
    /// its own waker.
    fn set_wake(&mut self, _wake: Box<dyn FnMut()>) {}
}

/// A `NetworkBackend` with two in-memory byte queues, useful for hosts and
/// tests that exercise the link without opening sockets.
#[derive(Debug, Default)]
pub struct MemoryNetworkBackend {
    from_ios: Vec<u8>,
    to_ios: Vec<u8>,
    forwards: Vec<(u16, u16, bool)>,
    next_port: u16,
    statistics: BrightonNetStatistics,
}

impl MemoryNetworkBackend {
    pub fn new() -> Self {
        Self {
            next_port: 40_000,
            ..Self::default()
        }
    }

    /// Bytes accepted from the iOS so far.
    pub fn written(&self) -> &[u8] {
        &self.from_ios
    }

    /// Queue bytes for the iOS receiver.
    pub fn push_incoming(&mut self, bytes: &[u8]) {
        self.to_ios.extend_from_slice(bytes);
        self.statistics.packets_to_ios =
            self.statistics.packets_to_ios.wrapping_add(1);
    }

    /// Port forwards opened through this backend.
    pub fn forwards(&self) -> &[(u16, u16, bool)] {
        &self.forwards
    }
}

impl NetworkBackend for MemoryNetworkBackend {
    fn write(&mut self, bytes: &[u8]) -> usize {
        self.from_ios.extend_from_slice(bytes);
        self.statistics.packets_from_ios = self
            .statistics
            .packets_from_ios
            .wrapping_add(1);
        bytes.len()
    }

    fn read(&mut self, buffer: &mut [u8]) -> usize {
        let count = buffer.len().min(self.to_ios.len());
        buffer[..count].copy_from_slice(&self.to_ios[..count]);
        self.to_ios.drain(..count);
        count
    }

    fn open_forward(
        &mut self,
        host_port: u16,
        ios_port: u16,
        lan: bool,
    ) -> Result<u16, BrightonNetworkError> {
        if self.forwards.len() >= 4 {
            return Err(BrightonNetworkError::Forward {
                status: -2,
                reason: "no free forward slots".to_owned(),
            });
        }
        let bound = if host_port == 0 {
            self.next_port = self.next_port.wrapping_add(1);
            self.next_port
        } else {
            host_port
        };
        self.forwards.push((bound, ios_port, lan));
        Ok(bound)
    }

    fn statistics(&self) -> BrightonNetStatistics {
        self.statistics
    }
}

/// The host end of the iOS serial network link.
pub struct BrightonNetworkLink {
    backend: Box<dyn NetworkBackend>,
    waker: Option<Box<dyn FnMut()>>,
}

impl BrightonNetworkLink {
    /// Builds a link over a host backend. `wake` runs when bytes for the iOS
    /// arrive on an empty link; it is given to the backend through
    /// [`NetworkBackend::set_wake`] so the backend can call it from whatever
    /// thread owns its sockets.
    pub fn new<B: NetworkBackend + 'static>(
        mut backend: B,
        wake: impl FnMut() + 'static,
    ) -> Self {
        let mut waker = Some(Box::new(wake) as Box<dyn FnMut()>);
        backend.set_wake(Box::new(move || {
            if let Some(callback) = waker.as_mut() {
                callback();
            }
        }));
        Self {
            backend: Box::new(backend),
            waker: None,
        }
    }

    /// Builds a link with a backend that does not need the wake callback.
    pub fn with_backend(
        backend: Box<dyn NetworkBackend>,
        wake: impl FnMut() + 'static,
    ) -> Self {
        Self {
            backend,
            waker: Some(Box::new(wake)),
        }
    }

    /// Bytes the iOS transmitted; returns how many the host took.
    pub fn transmit(&mut self, bytes: &[u8]) -> usize {
        if bytes.is_empty() {
            return 0;
        }
        self.backend.write(bytes)
    }

    /// Bytes for the iOS receiver, up to `buffer.len()`.
    pub fn receive(&mut self, buffer: &mut [u8]) -> usize {
        if buffer.is_empty() {
            return 0;
        }
        self.backend.read(buffer)
    }

    /// Opens a host TCP port that reaches `ios_port` in the iOS. Listens on
    /// loopback unless `lan` is set. Returns the bound host port.
    pub fn open_forward(
        &mut self,
        host_port: u16,
        ios_port: u16,
        lan: bool,
    ) -> Result<u16, BrightonNetworkError> {
        self.backend.open_forward(host_port, ios_port, lan)
    }

    pub fn statistics(&self) -> BrightonNetStatistics {
        self.backend.statistics()
    }

    /// Wakes the emulation thread from an idle wait.
    pub fn wake(&mut self) {
        if let Some(waker) = self.waker.as_mut() {
            waker();
        }
    }
}

impl SerialLink for BrightonNetworkLink {
    fn transmit(&mut self, bytes: &[u8]) -> usize {
        BrightonNetworkLink::transmit(self, bytes)
    }

    fn receive(&mut self, buffer: &mut [u8]) -> usize {
        BrightonNetworkLink::receive(self, buffer)
    }
}
