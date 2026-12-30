//! Thread lifecycle hooks, CPU selection and thread helpers ported from
//! `core/jit/brighton_thread.c` and `core/host/brighton_host_threads.h`.

use std::ffi::{c_char, c_void};
use std::io;
use std::ptr;
use std::sync::{Mutex, PoisonError};
use std::thread::{self, JoinHandle as StdJoinHandle};

/// Begin hook installed by the engine (`BrightonThreadBegin`).
pub type ThreadBegin = extern "C" fn(tid: i32, target_ns: i64) -> *mut c_void;
/// Periodic work hook (`BrightonThreadWork`).
pub type ThreadWork = extern "C" fn(state: *mut c_void, actual_ns: i64, target_ns: i64);
/// Pause/end hook (`BrightonThreadEnd`).
pub type ThreadEnd = extern "C" fn(state: *mut c_void);

/// The four engine callbacks installed with [`set_hooks`].
#[derive(Clone, Copy, Default)]
pub struct ThreadHooks {
    pub begin: Option<ThreadBegin>,
    pub work: Option<ThreadWork>,
    pub pause: Option<ThreadEnd>,
    pub end: Option<ThreadEnd>,
}

impl std::fmt::Debug for ThreadHooks {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ThreadHooks")
            .field("begin", &self.begin.map(|_| "fn"))
            .field("work", &self.work.map(|_| "fn"))
            .field("pause", &self.pause.map(|_| "fn"))
            .field("end", &self.end.map(|_| "fn"))
            .finish()
    }
}

/// Global hook table, the Rust counterpart of the file-static callbacks in
/// `brighton_thread.c`.
static HOOKS: Mutex<ThreadHooks> = Mutex::new(ThreadHooks {
    begin: None,
    work: None,
    pause: None,
    end: None,
});

fn load_hooks() -> ThreadHooks {
    *HOOKS.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Installs the engine callbacks used by the `brighton_thread_*` lifecycle.
pub fn set_hooks(hooks: ThreadHooks) {
    *HOOKS.lock().unwrap_or_else(PoisonError::into_inner) = hooks;
}

/// Returns the currently installed hook table.
pub fn hooks() -> ThreadHooks {
    load_hooks()
}

/// Raw C-compatible hook installer.
#[no_mangle]
pub extern "C" fn brighton_thread_set_hooks(
    begin: Option<ThreadBegin>,
    work: Option<ThreadWork>,
    pause: Option<ThreadEnd>,
    end: Option<ThreadEnd>,
) {
    set_hooks(ThreadHooks {
        begin,
        work,
        pause,
        end,
    });
}

/// Returns the native thread id used by the begin hook.
///
/// Linux/Android report the kernel TID (`gettid`, always positive), matching
/// the C implementation. Other hosts report `0`, as the C code does when it
/// has no `SYS_gettid`.
fn begin_tid() -> i32 {
    #[cfg(any(target_os = "linux", target_os = "android"))]
    {
        linux::gettid()
    }
    #[cfg(not(any(target_os = "linux", target_os = "android")))]
    {
        0
    }
}

/// Current native thread identifier (positive on Linux/Android, Win32 thread
/// id on Windows, and a stable hash elsewhere).
pub fn current_thread_id() -> u64 {
    #[cfg(windows)]
    {
        extern "system" {
            fn GetCurrentThreadId() -> u32;
        }
        // SAFETY: GetCurrentThreadId has no arguments and cannot fail.
        unsafe { GetCurrentThreadId() as u64 }
    }
    #[cfg(any(target_os = "linux", target_os = "android"))]
    {
        linux::gettid() as u64
    }
    #[cfg(all(unix, not(any(target_os = "linux", target_os = "android"))))]
    {
        use std::hash::{Hash, Hasher};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        thread::current().id().hash(&mut hasher);
        hasher.finish()
    }
    #[cfg(not(any(windows, unix)))]
    {
        use std::hash::{Hash, Hasher};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        thread::current().id().hash(&mut hasher);
        hasher.finish()
    }
}

/// Compares two identifiers returned by [`current_thread_id`].
pub fn threads_equal(left: u64, right: u64) -> bool {
    left == right
}

/// Raw C-compatible thread begin. Clears `diagnostic[0]` before doing
/// anything, rejects non-positive `target_ns`, runs the Android thread
/// configuration when applicable, and invokes the begin hook if installed.
///
/// # Safety
/// `diagnostic`, when non-null and `capacity` non-zero, must point to
/// `capacity` writable bytes.
#[no_mangle]
pub unsafe extern "C" fn brighton_thread_begin(
    target_ns: i64,
    diagnostic: *mut c_char,
    capacity: usize,
) -> *mut c_void {
    if !diagnostic.is_null() && capacity != 0 {
        // SAFETY: capacity is non-zero and caller promises writable storage.
        unsafe { *diagnostic = 0 };
    }
    if target_ns <= 0 {
        return ptr::null_mut();
    }
    #[cfg(target_os = "android")]
    {
        // SAFETY: diagnostic/capacity follow the same contract as this
        // function's safety comment.
        unsafe { configure_thread(diagnostic, capacity) };
    }
    let tid = begin_tid();
    match load_hooks().begin {
        Some(begin) => begin(tid, target_ns),
        None => ptr::null_mut(),
    }
}

/// Raw C-compatible work report.
///
/// # Safety
/// `state`, when non-null, must be the pointer previously returned by the
/// installed begin hook and remain valid.
#[no_mangle]
pub unsafe extern "C" fn brighton_thread_work(
    state: *mut c_void,
    actual_ns: i64,
    target_ns: i64,
) {
    if !state.is_null() && actual_ns > 0 && target_ns > 0 {
        if let Some(work) = load_hooks().work {
            work(state, actual_ns, target_ns);
        }
    }
}

/// Raw C-compatible pause notification.
///
/// # Safety
/// Same state requirements as [`brighton_thread_work`].
#[no_mangle]
pub unsafe extern "C" fn brighton_thread_pause(state: *mut c_void) {
    if !state.is_null() {
        if let Some(pause) = load_hooks().pause {
            pause(state);
        }
    }
}

/// Raw C-compatible end notification.
///
/// # Safety
/// Same state requirements as [`brighton_thread_work`].
#[no_mangle]
pub unsafe extern "C" fn brighton_thread_end(state: *mut c_void) {
    if !state.is_null() {
        if let Some(end) = load_hooks().end {
            end(state);
        }
    }
}

/// Safe wrapper around [`brighton_thread_begin`] taking a diagnostic buffer.
///
/// Returns the opaque session pointer produced by the begin hook, or `None`
/// when `target_ns <= 0` or no begin hook is installed.
pub fn begin_thread(
    target_ns: i64,
    diagnostic: &mut [u8],
) -> Option<std::ptr::NonNull<c_void>> {
    // SAFETY: diagnostic slice gives `len` writable bytes for the call.
    let state = unsafe {
        brighton_thread_begin(
            target_ns,
            diagnostic.as_mut_ptr() as *mut c_char,
            diagnostic.len(),
        )
    };
    std::ptr::NonNull::new(state)
}

/// Safe wrapper around [`brighton_thread_work`].
///
/// # Safety
/// `state` must be the live session pointer returned by the begin hook.
pub unsafe fn work_thread(state: std::ptr::NonNull<c_void>, actual_ns: i64, target_ns: i64) {
    // SAFETY: caller passes a live session pointer contract.
    unsafe { brighton_thread_work(state.as_ptr(), actual_ns, target_ns) };
}

/// Safe wrapper around [`brighton_thread_pause`].
///
/// # Safety
/// `state` must be the live session pointer returned by the begin hook.
pub unsafe fn pause_thread(state: std::ptr::NonNull<c_void>) {
    // SAFETY: caller passes a live session pointer contract.
    unsafe { brighton_thread_pause(state.as_ptr()) };
}

/// Safe wrapper around [`brighton_thread_end`].
///
/// # Safety
/// `state` must be the live session pointer returned by the begin hook.
pub unsafe fn end_thread(state: std::ptr::NonNull<c_void>) {
    // SAFETY: caller passes a live session pointer contract.
    unsafe { brighton_thread_end(state.as_ptr()) };
}

/// Selects CPUs allowed by capacity data.
///
/// Mirrors `brighton_thread_select_cpus`: little CPUs are separated only at
/// a clear capacity gap (at least a 1.5x ratio and the widest distinct gap),
/// otherwise every allowed CPU is kept. `selected` is filled with 0/1 values
/// and the number of selected CPUs is returned. Empty inputs return 0.
pub fn select_cpus(allowed: &[u8], capacities: &[u32], selected: &mut [u8]) -> usize {
    let count = allowed.len().min(capacities.len()).min(selected.len());
    if count == 0 {
        return 0;
    }
    let mut smallest = u32::MAX;
    for i in 0..count {
        let capacity = capacities[i];
        if allowed[i] != 0 && capacity != 0 && capacity < smallest {
            smallest = capacity;
        }
    }
    let mut threshold = smallest;
    let mut previous = smallest;
    let mut gap_low: u32 = 0;
    let mut gap_high: u32 = 0;
    while previous != u32::MAX {
        let mut next = u32::MAX;
        let mut found = false;
        for i in 0..count {
            let capacity = capacities[i];
            if allowed[i] != 0 && capacity > previous && (!found || capacity < next) {
                next = capacity;
                found = true;
            }
        }
        if !found {
            break;
        }
        // Prime cores alone are not a separate performance class on the S25.
        if (next as u64) * 2 >= (previous as u64) * 3
            && (gap_low == 0
                || (next as u64) * (gap_low as u64) > (gap_high as u64) * (previous as u64))
        {
            gap_low = previous;
            gap_high = next;
            threshold = next;
        }
        previous = next;
    }
    let mut chosen = 0;
    for i in 0..count {
        let is_selected = allowed[i] != 0 && capacities[i] != 0 && capacities[i] >= threshold;
        selected[i] = u8::from(is_selected);
        if is_selected {
            chosen += 1;
        }
    }
    chosen
}

/// Raw C-compatible CPU selector.
///
/// # Safety
/// All pointers must be non-null (or the function returns 0) and point to at
/// least `count` elements. If `selected` is non-null it must be writable.
#[no_mangle]
pub unsafe extern "C" fn brighton_thread_select_cpus(
    allowed: *const u8,
    capacities: *const u32,
    selected: *mut u8,
    count: usize,
) -> usize {
    if allowed.is_null() || capacities.is_null() || selected.is_null() {
        return 0;
    }
    if count == 0 {
        return 0;
    }
    // SAFETY: caller promises the pointers cover `count` elements; the
    // selected buffer is only written, so create a mutable slice for it.
    let allowed_slice = unsafe { std::slice::from_raw_parts(allowed, count) };
    // SAFETY: as above.
    let capacities_slice = unsafe { std::slice::from_raw_parts(capacities, count) };
    // SAFETY: as above.
    let selected_slice = unsafe { std::slice::from_raw_parts_mut(selected, count) };
    select_cpus(allowed_slice, capacities_slice, selected_slice)
}

/// A joinable Rust thread returned by [`spawn`].
#[derive(Debug)]
pub struct ThreadHandle<T> {
    handle: Option<StdJoinHandle<T>>,
}

/// Alias matching the conventional Rust name.
pub type JoinHandle<T> = ThreadHandle<T>;

impl<T> ThreadHandle<T> {
    /// Waits for the thread to finish and returns its value.
    ///
    /// Propagates thread panics as `Err`, like `std::thread::JoinHandle`.
    pub fn join(mut self) -> thread::Result<T> {
        match self.handle.take() {
            Some(handle) => handle.join(),
            None => panic!("thread handle already joined"),
        }
    }

    /// Waits for the thread to finish and discards its value/panic.
    pub fn join_ignore(mut self) {
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

/// Spawns a thread returning its result, surfacing OS spawn errors instead of
/// panicking (the Rust equivalent of `brighton_host_thread_start`).
pub fn spawn<F, T>(entry: F) -> io::Result<ThreadHandle<T>>
where
    F: FnOnce() -> T + Send + 'static,
    T: Send + 'static,
{
    thread::Builder::new()
        .spawn(entry)
        .map(|handle| ThreadHandle {
            handle: Some(handle),
        })
}

/// Spawns a detached thread and returns the OS spawn error on failure.
pub fn spawn_detached<F>(entry: F) -> io::Result<()>
where
    F: FnOnce() + Send + 'static,
{
    let handle = thread::Builder::new().spawn(entry)?;
    drop(handle);
    Ok(())
}

/// Blocks until `handle` finishes, discarding its return value.
pub fn join<T>(handle: ThreadHandle<T>) {
    handle.join_ignore();
}

#[cfg(any(target_os = "linux", target_os = "android"))]
mod linux {
    use std::ffi::c_long;

    #[cfg(target_arch = "x86_64")]
    const SYS_GETTID: c_long = 186;
    #[cfg(target_arch = "x86")]
    const SYS_GETTID: c_long = 224;
    #[cfg(target_arch = "aarch64")]
    const SYS_GETTID: c_long = 178;
    #[cfg(target_arch = "arm")]
    const SYS_GETTID: c_long = 224;
    #[cfg(target_arch = "riscv64")]
    const SYS_GETTID: c_long = 178;
    #[cfg(target_arch = "loongarch64")]
    const SYS_GETTID: c_long = 178;
    #[cfg(not(any(
        target_arch = "x86_64",
        target_arch = "x86",
        target_arch = "aarch64",
        target_arch = "arm",
        target_arch = "riscv64",
        target_arch = "loongarch64"
    )))]
    const SYS_GETTID: c_long = 178;

    extern "C" {
        fn syscall(number: c_long, ...) -> c_long;
    }

    pub(super) fn gettid() -> i32 {
        // SAFETY: SYS_gettid takes no arguments and returns the thread id.
        unsafe { syscall(SYS_GETTID) as i32 }
    }
}

#[cfg(target_os = "android")]
mod android {
    use super::select_cpus;
    use std::ffi::{c_char, c_int};

    const CPU_SETSIZE: usize = 1024;
    const PRIO_PROCESS: c_int = 0;
    const WORDS: usize = CPU_SETSIZE / 64;

    #[repr(C)]
    struct CpuSet {
        bits: [u64; WORDS],
    }

    impl CpuSet {
        fn new() -> Self {
            Self { bits: [0; WORDS] }
        }

        fn set(&mut self, cpu: usize) {
            if cpu < CPU_SETSIZE {
                self.bits[cpu / 64] |= 1u64 << (cpu % 64);
            }
        }

        fn is_set(&self, cpu: usize) -> bool {
            cpu < CPU_SETSIZE && (self.bits[cpu / 64] & (1u64 << (cpu % 64))) != 0
        }
    }

    extern "C" {
        fn sched_getaffinity(pid: c_int, cpusetsize: usize, mask: *mut CpuSet) -> c_int;
        fn sched_setaffinity(pid: c_int, cpusetsize: usize, mask: *const CpuSet) -> c_int;
        fn getpriority(which: c_int, who: u32) -> c_int;
        fn setpriority(which: c_int, who: u32, prio: c_int) -> c_int;
        fn __errno() -> *mut c_int;
    }

    fn errno() -> i32 {
        // SAFETY: Android bionic exposes the thread-local errno pointer.
        unsafe { *__errno() }
    }

    fn set_errno(value: i32) {
        // SAFETY: as above.
        unsafe { *__errno() = value };
    }

    fn error_text(code: i32) -> String {
        if code == 0 {
            return "success".to_string();
        }
        std::io::Error::from_raw_os_error(code).to_string()
    }

    /// Writes `message` to a C-style diagnostic buffer, NUL-terminated and
    /// truncated to `capacity - 1` bytes like `snprintf`.
    ///
    /// # Safety
    /// `diagnostic` must be null or point to `capacity` writable bytes.
    unsafe fn write_diagnostic(
        diagnostic: *mut c_char,
        capacity: usize,
        message: &str,
    ) {
        if diagnostic.is_null() || capacity == 0 {
            return;
        }
        let bytes = message.as_bytes();
        let count = bytes.len().min(capacity - 1);
        // SAFETY: diagnostic has `capacity` writable bytes and count < capacity.
        unsafe {
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), diagnostic as *mut u8, count);
            *(diagnostic as *mut u8).add(count) = 0;
        }
    }

    /// Ports the Android-only `configure_thread` in `brighton_thread.c`.
    ///
    /// # Safety
    /// `diagnostic` must be null or point to `capacity` writable bytes.
    pub(super) unsafe fn configure_thread(diagnostic: *mut c_char, capacity: usize) {
        let mut allowed_mask = CpuSet::new();
        let mut affinity = String::new();
        // SAFETY: allowed_mask is a valid cpu_set_t-sized buffer.
        let status = unsafe { sched_getaffinity(0, std::mem::size_of::<CpuSet>(), &mut allowed_mask) };
        if status != 0 {
            affinity = format!("affinity unavailable: {}", error_text(errno()));
        } else {
            let mut allowed = [0u8; CPU_SETSIZE];
            let mut selected = [0u8; CPU_SETSIZE];
            let mut capacities = [0u32; CPU_SETSIZE];
            let mut unknown = false;
            let mut available = 0usize;
            for cpu in 0..CPU_SETSIZE {
                if !allowed_mask.is_set(cpu) {
                    continue;
                }
                allowed[cpu] = 1;
                available += 1;
                let path = format!("/sys/devices/system/cpu/cpu{}/cpu_capacity", cpu);
                let capacity = std::fs::read_to_string(path)
                    .ok()
                    .and_then(|text| text.trim().parse::<u32>().ok())
                    .filter(|value| *value != 0);
                match capacity {
                    Some(value) => capacities[cpu] = value,
                    None => unknown = true,
                }
            }
            // Partial capacity data could exclude an unknown faster CPU.
            let chosen = if unknown {
                0
            } else {
                select_cpus(&allowed, &capacities, &mut selected)
            };
            if chosen == 0 {
                affinity = format!(
                    "cpu capacity unavailable, keeping {} allowed cpus",
                    available
                );
            } else {
                let mut selected_mask = CpuSet::new();
                for cpu in 0..CPU_SETSIZE {
                    if selected[cpu] != 0 {
                        selected_mask.set(cpu);
                    }
                }
                // SAFETY: selected_mask is a valid cpu_set_t-sized buffer.
                let result = unsafe {
                    sched_setaffinity(0, std::mem::size_of::<CpuSet>(), &selected_mask)
                };
                if result != 0 {
                    affinity = format!("affinity rejected: {}", error_text(errno()));
                } else {
                    affinity = format!(
                        "affinity: {} of {} allowed cpus",
                        chosen, available
                    );
                }
            }
        }

        set_errno(0);
        // SAFETY: PRIO_PROCESS with who 0 addresses the calling thread.
        let mut priority = unsafe { getpriority(PRIO_PROCESS, 0) };
        let mut priority_error = errno();
        if priority_error == 0 && priority > -4 {
            // SAFETY: as above.
            if unsafe { setpriority(PRIO_PROCESS, 0, -4) } != 0 {
                priority_error = errno();
            }
        }
        let message = if priority_error != 0 {
            format!(
                "{}; priority unavailable: {}",
                affinity,
                error_text(priority_error)
            )
        } else {
            // SAFETY: as above.
            priority = unsafe { getpriority(PRIO_PROCESS, 0) };
            format!("{}; priority: {}", affinity, priority)
        };
        // SAFETY: diagnostic/capacity contract is documented above.
        unsafe { write_diagnostic(diagnostic, capacity, &message) };
    }
}

#[cfg(target_os = "android")]
use android::configure_thread;
