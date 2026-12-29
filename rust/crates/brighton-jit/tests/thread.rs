use std::ffi::c_void;
use std::ptr;
use std::sync::atomic::{AtomicI32, AtomicUsize, Ordering};
use std::sync::mpsc;

use brighton_jit::thread::{
    begin_thread, brighton_thread_begin, brighton_thread_end, brighton_thread_pause,
    brighton_thread_select_cpus, brighton_thread_work, current_thread_id, hooks, set_hooks,
    spawn, spawn_detached, threads_equal, ThreadHooks,
};

#[test]
fn select_cpus_matches_c_threshold_rules() {
    let mut allowed = [1u8; 8];
    let mut selected = [0u8; 8];
    let mut capacities = [300u32, 300, 300, 300, 800, 800, 1024, 1024];
    assert_eq!(
        brighton_jit::select_cpus(&allowed, &capacities, &mut selected),
        4
    );
    for (i, value) in selected.iter().enumerate() {
        assert_eq!(*value, u8::from(i >= 4));
    }

    allowed[6] = 0;
    allowed[7] = 0;
    assert_eq!(
        brighton_jit::select_cpus(&allowed, &capacities, &mut selected),
        2
    );
    assert!(selected[4] == 1 && selected[5] == 1 && selected[6] == 0 && selected[7] == 0);

    allowed[4] = 0;
    allowed[5] = 0;
    assert_eq!(
        brighton_jit::select_cpus(&allowed, &capacities, &mut selected),
        4
    );

    capacities = [0; 8];
    assert_eq!(
        brighton_jit::select_cpus(&allowed, &capacities, &mut selected),
        0
    );
    assert!(selected.iter().all(|value| *value == 0));

    capacities[0] = u32::MAX;
    capacities[1] = u32::MAX - 1;
    assert_eq!(
        brighton_jit::select_cpus(&allowed, &capacities, &mut selected),
        2
    );
    assert!(selected[0] == 1 && selected[1] == 1);

    allowed = [0; 8];
    assert_eq!(
        brighton_jit::select_cpus(&allowed, &capacities, &mut selected),
        0
    );

    // Phone profile: a 1024 vs 765 capacity gap is below 1.5x, keep all CPUs.
    let phone_allowed = [1u8; 8];
    let phone_capacities = [765u32, 765, 765, 765, 765, 765, 1024, 1024];
    let mut phone_selected = [0u8; 8];
    assert_eq!(
        brighton_jit::select_cpus(&phone_allowed, &phone_capacities, &mut phone_selected),
        8
    );
    assert!(phone_selected.iter().all(|value| *value == 1));

    // Raw pointer API handles null pointers and zero count.
    // SAFETY: raw arrays have 8 elements as passed.
    let raw = unsafe {
        brighton_thread_select_cpus(
            ptr::null(),
            capacities.as_ptr(),
            selected.as_mut_ptr(),
            8,
        )
    };
    assert_eq!(raw, 0);
    assert_eq!(
        brighton_jit::select_cpus(&allowed, &capacities, &mut selected),
        0
    );
    // SAFETY: count zero does not dereference the pointers.
    let empty = unsafe {
        brighton_thread_select_cpus(
            allowed.as_ptr(),
            capacities.as_ptr(),
            selected.as_mut_ptr(),
            0,
        )
    };
    assert_eq!(empty, 0);
}

static BEGIN_CALLS: AtomicI32 = AtomicI32::new(0);
static WORK_CALLS: AtomicI32 = AtomicI32::new(0);
static PAUSE_CALLS: AtomicI32 = AtomicI32::new(0);
static END_CALLS: AtomicI32 = AtomicI32::new(0);
static STATE: AtomicUsize = AtomicUsize::new(0);

fn state_ptr() -> *mut c_void {
    STATE.as_ptr() as *mut c_void
}

extern "C" fn begin_hook(tid: i32, target_ns: i64) -> *mut c_void {
    assert!(tid >= 0);
    assert_eq!(target_ns, 16_666_666);
    #[cfg(any(target_os = "linux", target_os = "android"))]
    assert!(tid > 0);
    BEGIN_CALLS.fetch_add(1, Ordering::SeqCst);
    state_ptr()
}

extern "C" fn work_hook(state: *mut c_void, actual_ns: i64, target_ns: i64) {
    assert_eq!(state, state_ptr());
    assert_eq!(actual_ns, 9_000_000);
    assert_eq!(target_ns, 33_333_333);
    WORK_CALLS.fetch_add(1, Ordering::SeqCst);
}

extern "C" fn pause_hook(state: *mut c_void) {
    assert_eq!(state, state_ptr());
    PAUSE_CALLS.fetch_add(1, Ordering::SeqCst);
}

extern "C" fn end_hook(state: *mut c_void) {
    assert_eq!(state, state_ptr());
    END_CALLS.fetch_add(1, Ordering::SeqCst);
}

#[test]
fn hooks_lifecycle_filters_and_diagnostics() {
    BEGIN_CALLS.store(0, Ordering::SeqCst);
    WORK_CALLS.store(0, Ordering::SeqCst);
    PAUSE_CALLS.store(0, Ordering::SeqCst);
    END_CALLS.store(0, Ordering::SeqCst);

    set_hooks(ThreadHooks {
        begin: Some(begin_hook),
        work: Some(work_hook),
        pause: Some(pause_hook),
        end: Some(end_hook),
    });
    assert!(hooks().begin.is_some());

    let mut diagnostic = [b'o' as u8; 256];
    // Non-positive target rejects without invoking the begin hook, but still
    // clears the first diagnostic byte.
    // SAFETY: diagnostic is a valid 256-byte writable buffer.
    let rejected = unsafe {
        brighton_thread_begin(
            0,
            diagnostic.as_mut_ptr() as *mut std::ffi::c_char,
            diagnostic.len(),
        )
    };
    assert!(rejected.is_null());
    assert_eq!(diagnostic[0], 0);
    assert_eq!(BEGIN_CALLS.load(Ordering::SeqCst), 0);

    let session = begin_thread(16_666_666, &mut diagnostic).expect("begin hook state");
    assert_eq!(session.as_ptr(), state_ptr());
    assert_eq!(BEGIN_CALLS.load(Ordering::SeqCst), 1);

    // Work ignores null state and non-positive timestamps.
    // SAFETY: null state is explicitly ignored by the C API.
    unsafe { brighton_thread_work(ptr::null_mut(), 9_000_000, 33_333_333) };
    // SAFETY: session pointer is valid; zero actual is ignored.
    unsafe { brighton_thread_work(session.as_ptr(), 0, 33_333_333) };
    // SAFETY: session pointer is valid; negative target is ignored.
    unsafe { brighton_thread_work(session.as_ptr(), 9_000_000, -1) };
    assert_eq!(WORK_CALLS.load(Ordering::SeqCst), 0);

    // SAFETY: session pointer is the live hook state.
    unsafe {
        brighton_thread_work(session.as_ptr(), 9_000_000, 33_333_333);
        brighton_thread_pause(session.as_ptr());
        brighton_thread_end(session.as_ptr());
        // Null state is ignored for pause/end as well.
        brighton_thread_pause(ptr::null_mut());
        brighton_thread_end(ptr::null_mut());
    }
    assert_eq!(WORK_CALLS.load(Ordering::SeqCst), 1);
    assert_eq!(PAUSE_CALLS.load(Ordering::SeqCst), 1);
    assert_eq!(END_CALLS.load(Ordering::SeqCst), 1);

    set_hooks(ThreadHooks::default());
    assert!(hooks().begin.is_none());
    // No hook installed returns null.
    // SAFETY: null diagnostic with zero capacity is accepted.
    let none = unsafe { brighton_thread_begin(16_666_666, ptr::null_mut(), 0) };
    assert!(none.is_null());
    assert_eq!(BEGIN_CALLS.load(Ordering::SeqCst), 1);

    // Safe begin wrapper with an empty diagnostic buffer also works.
    let mut empty: [u8; 0] = [];
    assert!(begin_thread(16_666_666, &mut empty).is_none());
}

#[test]
fn thread_spawn_join_and_identity() {
    let main_id = current_thread_id();
    assert!(threads_equal(main_id, current_thread_id()));
    if cfg!(any(windows, target_os = "linux", target_os = "android")) {
        assert_ne!(main_id, 0);
    }

    let (sender, receiver) = mpsc::channel();
    let handle = spawn(move || {
        let id = current_thread_id();
        assert!(threads_equal(id, current_thread_id()));
        assert_ne!(id, main_id);
        sender.send(id).unwrap();
        id
    })
    .expect("spawn thread");
    let from_channel = receiver.recv().unwrap();
    let joined = handle.join().expect("thread result");
    assert_eq!(from_channel, joined);
    assert_ne!(joined, main_id);

    // Two concurrently live threads have distinct identities.
    let barrier = std::sync::Arc::new(std::sync::Barrier::new(3));
    let mut handles = Vec::new();
    for _ in 0..2 {
        let barrier = barrier.clone();
        handles.push(
            spawn(move || {
                let id = current_thread_id();
                barrier.wait();
                id
            })
            .expect("spawn thread"),
        );
    }
    barrier.wait();
    let first = handles.remove(0).join().expect("first result");
    let second = handles.remove(0).join().expect("second result");
    assert_ne!(first, second);
    assert_ne!(first, main_id);
    assert_ne!(second, main_id);
}

#[test]
fn detached_thread_runs_to_completion() {
    let (sender, receiver) = mpsc::channel();
    spawn_detached(move || {
        sender.send(current_thread_id()).unwrap();
    })
    .expect("spawn detached");
    let id = receiver.recv().unwrap();
    assert_ne!(id, 0);
}
