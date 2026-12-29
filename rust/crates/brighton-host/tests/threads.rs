use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{mpsc, Arc, Barrier};
use std::time::Duration;

use brighton_host::threads::{self, HostMutex, HostOnce, HostThread};

#[test]
fn thread_identity_helpers_match_current_thread() {
    let current = threads::thread_current();
    assert!(threads::thread_equal(current, threads::thread_current()));

    let (sender, receiver) = mpsc::channel();
    let handle = HostThread::spawn(move || {
        sender
            .send((threads::thread_current(), threads::thread_equal(
                threads::thread_current(),
                threads::thread_current(),
            )))
            .unwrap();
    })
    .expect("spawn identity thread");
    handle.join();

    let (spawned, equal_to_self) = receiver.recv().unwrap();
    assert!(equal_to_self);
    assert!(!threads::thread_equal(current, spawned));
}

#[test]
fn host_thread_spawn_join_and_detached() {
    let counter = Arc::new(AtomicUsize::new(0));
    let worker_counter = Arc::clone(&counter);
    let handle = HostThread::spawn(move || {
        worker_counter.fetch_add(1, Ordering::SeqCst);
    })
    .expect("spawn thread");
    handle.join();
    assert_eq!(counter.load(Ordering::SeqCst), 1);

    let (sender, receiver) = mpsc::channel();
    HostThread::spawn_detached(move || {
        sender.send(42u32).unwrap();
    })
    .expect("spawn detached thread");
    assert_eq!(receiver.recv_timeout(Duration::from_secs(5)).unwrap(), 42);
}

#[test]
fn host_mutex_counts_and_recovers_from_poison() {
    let mutex = Arc::new(HostMutex::new(0u32));
    let barrier = Arc::new(Barrier::new(8));
    let mut handles = Vec::new();
    for _ in 0..8 {
        let mutex = Arc::clone(&mutex);
        let barrier = Arc::clone(&barrier);
        handles.push(
            HostThread::spawn(move || {
                barrier.wait();
                for _ in 0..100 {
                    *mutex.lock() += 1;
                }
            })
            .expect("spawn counter thread"),
        );
    }
    for handle in handles {
        handle.join();
    }
    assert_eq!(*mutex.lock(), 800);

    // The C mutex has no poisoning: a panicking holder must not break locking.
    let poisoned = Arc::new(HostMutex::new(String::from("state")));
    let worker = Arc::clone(&poisoned);
    let handle = HostThread::spawn(move || {
        let mut guard = worker.lock();
        guard.push_str(" changed");
        panic!("intentional panic while holding host mutex");
    })
    .expect("spawn panicking thread");
    handle.join();
    assert_eq!(*poisoned.lock(), "state changed");
}

#[test]
fn host_once_runs_initializer_exactly_once_across_threads() {
    let once = Arc::new(HostOnce::new());
    assert!(!once.is_completed());
    let count = Arc::new(AtomicUsize::new(0));
    let barrier = Arc::new(Barrier::new(6));

    let mut handles = Vec::new();
    for _ in 0..6 {
        let once = Arc::clone(&once);
        let count = Arc::clone(&count);
        let barrier = Arc::clone(&barrier);
        handles.push(
            HostThread::spawn(move || {
                barrier.wait();
                once.call_once(|| {
                    count.fetch_add(1, Ordering::SeqCst);
                    std::thread::sleep(Duration::from_millis(10));
                });
            })
            .expect("spawn once thread"),
        );
    }
    for handle in handles {
        handle.join();
    }

    assert!(once.is_completed());
    assert_eq!(count.load(Ordering::SeqCst), 1);

    // Subsequent calls do not rerun the initializer.
    once.call_once(|| {
        count.fetch_add(1, Ordering::SeqCst);
    });
    assert_eq!(count.load(Ordering::SeqCst), 1);
}
