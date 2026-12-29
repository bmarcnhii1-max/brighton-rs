//! Threading helpers mirroring `core/host/brighton_host_threads.h`.
//!
//! The C header supplies a non-poisoning mutex, current/equal thread ids,
//! spawn/join wrappers and a once initializer. Rust's standard library covers
//! the same operations; these wrappers keep the C semantics (notably
//! recovering from a poisoned mutex rather than propagating poisoning) and
//! expose the small API surface the host layer used.

use std::io;
use std::sync::{Mutex, MutexGuard, Once, PoisonError};
use std::thread::{self, JoinHandle, ThreadId};

/// Returns the current thread's identifier.
pub fn thread_current() -> ThreadId {
    thread::current().id()
}

/// Compares two thread identifiers.
pub fn thread_equal(left: ThreadId, right: ThreadId) -> bool {
    left == right
}

/// A mutex equivalent to `brighton_mutex`.
///
/// Unlike [`std::sync::Mutex`], locking never observes poisoning: a panic while
/// holding the lock does not disable future locking, mirroring the raw C
/// SRWLOCK/pthread mutex.
pub struct HostMutex<T: ?Sized> {
    inner: Mutex<T>,
}

impl<T> HostMutex<T> {
    /// Creates a new unlocked mutex.
    pub const fn new(value: T) -> Self {
        Self {
            inner: Mutex::new(value),
        }
    }

    /// Consumes the mutex and returns the protected value.
    pub fn into_inner(self) -> T {
        self.inner
            .into_inner()
            .unwrap_or_else(PoisonError::into_inner)
    }
}

impl<T: ?Sized> HostMutex<T> {
    /// Locks the mutex, recovering the guard if a previous holder panicked.
    pub fn lock(&self) -> MutexGuard<'_, T> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Returns mutable access without locking.
    pub fn get_mut(&mut self) -> &mut T {
        self.inner.get_mut().unwrap_or_else(PoisonError::into_inner)
    }
}

impl<T: Default> Default for HostMutex<T> {
    fn default() -> Self {
        Self::new(T::default())
    }
}

impl<T: std::fmt::Debug + ?Sized> std::fmt::Debug for HostMutex<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.inner.fmt(f)
    }
}

/// A one-time initializer equivalent to `brighton_host_once`.
pub struct HostOnce {
    inner: Once,
}

impl HostOnce {
    /// Creates a new uninitialized once guard.
    pub const fn new() -> Self {
        Self {
            inner: Once::new(),
        }
    }

    /// Runs `entry` exactly once across all callers.
    pub fn call_once<F: FnOnce()>(&self, entry: F) {
        self.inner.call_once(entry);
    }

    /// Whether the initializer has already completed.
    pub fn is_completed(&self) -> bool {
        self.inner.is_completed()
    }
}

impl Default for HostOnce {
    fn default() -> Self {
        Self::new()
    }
}

/// A joinable host thread equivalent to `brighton_host_thread`.
///
/// Dropping the handle detaches the thread, like dropping a
/// [`std::thread::JoinHandle`].
pub struct HostThread {
    handle: Option<JoinHandle<()>>,
}

impl HostThread {
    /// Starts a thread running `entry`.
    ///
    /// Returns the OS spawn error instead of panicking when a thread cannot be
    /// created, matching `brighton_host_thread_start`'s failure return.
    pub fn spawn<F>(entry: F) -> io::Result<Self>
    where
        F: FnOnce() + Send + 'static,
    {
        thread::Builder::new()
            .spawn(entry)
            .map(|handle| Self {
                handle: Some(handle),
            })
    }

    /// Starts a detached thread running `entry`.
    pub fn spawn_detached<F>(entry: F) -> io::Result<()>
    where
        F: FnOnce() + Send + 'static,
    {
        let handle = thread::Builder::new().spawn(entry)?;
        drop(handle);
        Ok(())
    }

    /// Waits for the thread to finish and releases its handle.
    ///
    /// A panic in the thread entry is ignored, matching the C `void` entry
    /// callback and void join.
    pub fn join(mut self) {
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}
