//! Thread-safe bridge between the frontend and a dedicated emulation thread.
//!
//! The CPU, platform devices and hooks are `Rc`/`RefCell` based and therefore
//! live on a single thread. The runtime creates the session on the frontend
//! thread, attaches this bridge, and then moves the session into the emulation
//! thread. The frontend only ever touches the `Arc`/atomic/channel state in this
//! module.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::sync::mpsc::{Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use brighton_hooks::{BrightonAudioBuffer, BrightonVibration};
use brighton_input::InputEvent;

use crate::network_link::BrightonNetworkError;
use crate::session::{State, Statistic};

/// State published by the emulation thread for lock-free-ish frontend reads.
#[derive(Debug, Clone)]
pub struct Status {
    pub state: State,
    pub retired: u64,
    pub virtual_time: u64,
    pub touch_diagnostics: String,
    pub storage_error: Option<String>,
    pub jit_available: bool,
    pub display: DisplayInfo,
}

#[derive(Debug, Clone, Default)]
pub struct DisplayInfo {
    pub boot_screen: bool,
    pub panel_lit: bool,
}

#[derive(Debug, Default)]
pub struct Inbox {
    pub messages: Vec<u8>,
    pub launches: Vec<u8>,
    pub statistics: Vec<Statistic>,
    pub tables: String,
}

/// Commands serviced by the emulation thread at chunk boundaries.
pub enum Command {
    Forward {
        host_port: u16,
        ios_port: u16,
        lan: bool,
        reply: Sender<Result<u16, BrightonNetworkError>>,
    },
    WifiRequest {
        reply: Sender<Option<Vec<u8>>>,
    },
    WifiReply {
        bytes: Vec<u8>,
        reply: Sender<bool>,
    },
    Orientation {
        turns: i32,
        reply: Sender<()>,
    },
    Acceleration {
        x: f64,
        y: f64,
        z: f64,
        reply: Sender<()>,
    },
    Frame {
        reply: Sender<DisplayInfo>,
    },
    DisplayState {
        reply: Sender<DisplayInfo>,
    },
    DrainMessages {
        reply: Sender<()>,
    },
}

/// Shared communication state. Lives for the whole session (also after the
/// emulation thread has returned) so queued diagnostics and statistics stay
/// readable from the frontend.
pub struct BridgeShared {
    pub commands: Sender<Command>,
    pub status: Mutex<Status>,
    pub inbox: Mutex<Inbox>,
    pub frame: Mutex<Vec<u8>>,
    wake: (Mutex<bool>, Condvar),
}

impl BridgeShared {
    pub fn new(commands: Sender<Command>, initial_status: Status, initial_frame: Vec<u8>) -> Self {
        Self {
            commands,
            status: Mutex::new(initial_status),
            inbox: Mutex::new(Inbox::default()),
            frame: Mutex::new(initial_frame),
            wake: (Mutex::new(false), Condvar::new()),
        }
    }

    fn lock_status(&self) -> std::sync::MutexGuard<'_, Status> {
        self.status.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn lock_inbox(&self) -> std::sync::MutexGuard<'_, Inbox> {
        self.inbox.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    pub fn status(&self) -> Status {
        self.lock_status().clone()
    }

    pub fn publish_status(&self, status: Status) {
        *self.lock_status() = status;
    }

    pub fn mark_panicked(&self, message: &str) {
        let mut status = self.lock_status();
        status.state = State::Panicked(message.to_owned());
        status.storage_error = None;
    }

    pub fn set_statistics(&self, statistics: Vec<Statistic>) {
        self.lock_inbox().statistics = statistics;
    }

    pub fn statistics(&self) -> Vec<Statistic> {
        self.lock_inbox().statistics.clone()
    }

    pub fn set_tables(&self, tables: String) {
        self.lock_inbox().tables = tables;
    }

    pub fn tables(&self) -> String {
        self.lock_inbox().tables.clone()
    }

    pub fn append_messages(&self, text: &str) {
        if !text.is_empty() {
            let mut inbox = self.lock_inbox();
            inbox.messages.extend_from_slice(text.as_bytes());
        }
    }

    pub fn take_messages(&self) -> Vec<u8> {
        let mut inbox = self.lock_inbox();
        std::mem::take(&mut inbox.messages)
    }

    pub fn append_launches(&self, text: &str) {
        if !text.is_empty() {
            let mut inbox = self.lock_inbox();
            inbox.launches.extend_from_slice(text.as_bytes());
        }
    }

    pub fn take_launches(&self) -> Vec<u8> {
        let mut inbox = self.lock_inbox();
        std::mem::take(&mut inbox.launches)
    }

    pub fn copy_frame_into(&self, output: &mut [u8]) -> bool {
        let frame = self.frame.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        if frame.len() < output.len() {
            return false;
        }
        output.copy_from_slice(&frame[..output.len()]);
        true
    }

    pub fn set_frame(&self, bytes: &[u8]) {
        let mut frame = self.frame.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        frame.clear();
        frame.extend_from_slice(bytes);
    }

    pub fn signal(&self) {
        let (lock, condition) = &self.wake;
        let mut notified = lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        *notified = true;
        condition.notify_all();
    }

    /// Sleeps up to `duration` unless the frontend signalled input, a command
    /// or a stop request.
    pub fn wait_timeout(&self, duration: Duration) {
        if duration.is_zero() {
            return;
        }
        let (lock, condition) = &self.wake;
        let mut notified = lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        if *notified {
            *notified = false;
            return;
        }
        let (mut guard, _) = condition
            .wait_timeout(notified, duration)
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *guard = false;
    }
}

/// Sender-side handles for the frontend.
#[derive(Clone)]
pub struct BridgeHandle {
    pub shared: Arc<BridgeShared>,
    pub input: Arc<Mutex<VecDeque<(InputEvent, Instant)>>>,
    pub stop: Arc<AtomicBool>,
    pub frame_rate: Arc<AtomicI32>,
    pub vibrations: Arc<Mutex<Vec<BrightonVibration>>>,
    pub audio: BrightonAudioBuffer,
}

impl BridgeHandle {
    pub fn signal(&self) {
        self.shared.signal();
    }

    pub fn request_stop(&self) {
        self.stop.store(true, Ordering::SeqCst);
        self.shared.signal();
    }

    pub fn push_input(&self, event: InputEvent) {
        self.input
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .push_back((event, Instant::now()));
        self.shared.signal();
    }

    pub fn set_frame_rate(&self, rate: i32) {
        self.frame_rate.store(rate, Ordering::SeqCst);
        self.shared.signal();
    }
}

/// Receiver-side state owned by the emulation thread (through the session).
pub struct BridgeReceiver {
    pub receiver: Receiver<Command>,
}
