//! Bounded, rate-tagged PCM queue ported from `BrightonAudioBuffer.swift`.

use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

const CAPACITY: usize = 65536;

struct State {
    samples: Vec<f32>,
    head: usize,
    count: usize,
    rate: u32,
    dropped: u64,
}

/// Result of draining samples from [`BrightonAudioBuffer::read`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AudioRead {
    pub count: usize,
    pub rate: u32,
    pub dropped: u64,
}

/// Stereo PCM ring buffer shared between the guest audio producer and the
/// host consumer.
#[derive(Clone)]
pub struct BrightonAudioBuffer {
    inner: Arc<(Mutex<State>, Condvar)>,
}

impl Default for BrightonAudioBuffer {
    fn default() -> Self {
        Self::new()
    }
}

impl BrightonAudioBuffer {
    pub fn new() -> Self {
        Self {
            inner: Arc::new((
                Mutex::new(State {
                    samples: vec![0.0; CAPACITY],
                    head: 0,
                    count: 0,
                    rate: 0,
                    dropped: 0,
                }),
                Condvar::new(),
            )),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.inner.0.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    pub fn append(&self, input: &[f32], rate: u32) {
        let (lock, condition) = &*self.inner;
        let mut state = lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        if state.rate != rate {
            state.head = 0;
            state.count = 0;
            state.rate = rate;
        }
        for &sample in input {
            if state.count == CAPACITY {
                state.head = (state.head + 1) % CAPACITY;
                state.count -= 1;
                state.dropped += 1;
            }
            let index = (state.head + state.count) % CAPACITY;
            state.samples[index] = sample;
            state.count += 1;
        }
        if state.count >= 2 {
            condition.notify_all();
        }
    }

    /// Waits up to `milliseconds` for at least one stereo frame.
    pub fn wait(&self, milliseconds: i64) -> bool {
        let (lock, condition) = &*self.inner;
        let mut state = lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        if state.count >= 2 {
            return true;
        }
        if milliseconds <= 0 {
            return false;
        }
        let deadline = Instant::now()
            .checked_add(Duration::from_millis(milliseconds as u64))
            .unwrap_or_else(Instant::now);
        while state.count < 2 {
            let now = Instant::now();
            if now >= deadline {
                return false;
            }
            let remaining = deadline.saturating_duration_since(now);
            let (next, timeout) = condition
                .wait_timeout(state, remaining)
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            state = next;
            if timeout.timed_out() {
                return state.count >= 2;
            }
        }
        true
    }

    /// Drains whole stereo frames into `output`.
    pub fn read(&self, output: &mut [f32]) -> AudioRead {
        let mut state = self.lock();
        let available = output.len().min(state.count) & !1;
        for slot in output.iter_mut().take(available) {
            *slot = state.samples[state.head];
            state.head = (state.head + 1) % CAPACITY;
        }
        state.count -= available;
        let lost = state.dropped;
        state.dropped = 0;
        AudioRead {
            count: available,
            rate: state.rate,
            dropped: lost,
        }
    }
}
