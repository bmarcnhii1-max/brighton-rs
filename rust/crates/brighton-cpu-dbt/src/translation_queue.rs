//! `TranslationRequest`, `TranslationResult` and `TranslationQueue`,
//! ported from `engine/cpu/dbt/TranslationQueue.swift`.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Instant;

use crate::translated_block::{TranslatedBlock, TranslationSettings};

#[derive(Clone)]
pub struct TranslationRequest {
    pub key: u64,
    pub virtual_address: u32,
    pub thumb: bool,
    /// snapshot of the guest page, safe to read while the guest writes
    pub page: Vec<u8>,
    /// the page's count of writes at the time of the request, the engine's count of flushes
    pub epoch: u32,
    pub generation: i64,
    pub settings: Arc<TranslationSettings>,
}

impl TranslationRequest {
    pub fn matches(&self, other: &TranslationRequest) -> bool {
        self.key == other.key
            && self.epoch == other.epoch
            && self.generation == other.generation
            && Arc::ptr_eq(&self.settings, &other.settings)
            && self.page == other.page
    }
}

pub struct TranslationResult {
    pub request: TranslationRequest,
    /// None when nothing at the address can be translated
    pub block: Option<TranslatedBlock>,
    pub nanoseconds: u64,
}

/// a flag one thread sets and another reads without a lock
pub struct ManagedAtomicFlag {
    storage: AtomicBool,
}

impl ManagedAtomicFlag {
    pub fn new() -> Self {
        Self { storage: AtomicBool::new(false) }
    }

    pub fn is_set(&self) -> bool {
        self.storage.load(Ordering::SeqCst)
    }

    pub fn set(&self) {
        self.storage.store(true, Ordering::SeqCst);
    }

    pub fn clear(&self) {
        self.storage.store(false, Ordering::SeqCst);
    }
}

impl Default for ManagedAtomicFlag {
    fn default() -> Self {
        Self::new()
    }
}

struct QueueState {
    requests: VecDeque<TranslationRequest>,
    results: Vec<TranslationResult>,
    stopping: bool,
    finished: bool,
    /// requests made and not yet taken back as results
    outstanding: usize,
    active: bool,
}

struct QueueInner {
    state: Mutex<QueueState>,
    condition: Condvar,
    results_ready: ManagedAtomicFlag,
}

/// translates blocks off the emulation thread using request snapshots
pub struct TranslationQueue {
    inner: Arc<QueueInner>,
    handle: Mutex<Option<JoinHandle<()>>>,
}

impl TranslationQueue {
    pub fn new(make: Box<dyn FnMut(TranslationRequest) -> Option<TranslatedBlock> + Send>) -> Self {
        let inner = Arc::new(QueueInner {
            state: Mutex::new(QueueState {
                requests: VecDeque::new(),
                results: Vec::new(),
                stopping: false,
                finished: false,
                outstanding: 0,
                active: false,
            }),
            condition: Condvar::new(),
            results_ready: ManagedAtomicFlag::new(),
        });
        let thread_inner = Arc::clone(&inner);
        let handle = thread::Builder::new()
            .name("brighton-translation".to_string())
            .spawn(move || run(thread_inner, make))
            .expect("failed to spawn translation worker");
        Self { inner, handle: Mutex::new(Some(handle)) }
    }

    pub fn pending(&self) -> usize {
        self.inner.state.lock().unwrap().outstanding
    }

    pub fn has_results(&self) -> bool {
        self.inner.results_ready.is_set()
    }

    pub fn submit(&self, request: TranslationRequest) {
        let mut state = self.inner.state.lock().unwrap();
        state.requests.push_back(request);
        state.outstanding += 1;
        self.inner.condition.notify_one();
    }

    pub fn take_results(&self) -> Vec<TranslationResult> {
        let mut state = self.inner.state.lock().unwrap();
        let taken = std::mem::take(&mut state.results);
        state.outstanding -= taken.len();
        self.inner.results_ready.clear();
        taken
    }

    /// demand uses finished speculation when available, without waiting for the worker
    pub fn take_ready(&self, request: &TranslationRequest) -> Option<TranslationResult> {
        if !self.inner.results_ready.is_set() {
            return None;
        }
        let mut state = self.inner.state.lock().unwrap();
        let index = state.results.iter().position(|result| result.request.matches(request))?;
        let result = state.results.remove(index);
        state.outstanding -= 1;
        if state.results.is_empty() {
            self.inner.results_ready.clear();
        }
        Some(result)
    }

    /// discard work a synchronous demand already covers, leaving the active snapshot alone
    pub fn cancel_queued(&self, key: u64) -> usize {
        let mut state = self.inner.state.lock().unwrap();
        let before = state.requests.len();
        state.requests.retain(|request| request.key != key);
        let cancelled = before - state.requests.len();
        state.outstanding -= cancelled;
        if cancelled != 0 {
            self.inner.condition.notify_all();
        }
        cancelled
    }

    pub fn wait_until_idle(&self) {
        let mut state = self.inner.state.lock().unwrap();
        while !state.finished && (state.active || !state.requests.is_empty()) {
            state = self.inner.condition.wait(state).unwrap();
        }
    }

    pub fn shutdown(&self) {
        {
            let mut state = self.inner.state.lock().unwrap();
            state.stopping = true;
            self.inner.condition.notify_all();
            while !state.finished {
                state = self.inner.condition.wait(state).unwrap();
            }
        }
        let mut handle = self.handle.lock().unwrap();
        if let Some(handle) = handle.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for TranslationQueue {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn run(inner: Arc<QueueInner>, mut make: Box<dyn FnMut(TranslationRequest) -> Option<TranslatedBlock> + Send>) {
    loop {
        let request = {
            let mut state = inner.state.lock().unwrap();
            while state.requests.is_empty() && !state.stopping {
                state = inner.condition.wait(state).unwrap();
            }
            if state.stopping {
                state.finished = true;
                inner.condition.notify_all();
                return;
            }
            let request = state.requests.pop_front().unwrap();
            state.active = true;
            request
        };
        let started = Instant::now();
        let block = make(request.clone());
        let spent = started.elapsed().as_nanos() as u64;
        {
            let mut state = inner.state.lock().unwrap();
            state.results.push(TranslationResult { request, block, nanoseconds: spent });
            state.active = false;
            inner.results_ready.set();
            inner.condition.notify_all();
        }
    }
}
