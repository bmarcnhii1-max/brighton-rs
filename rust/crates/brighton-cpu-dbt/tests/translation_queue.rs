use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc;
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use brighton_cpu_dbt::dbt_engine::DBTEngine;
use brighton_cpu_dbt::translated_block::{TranslationSettings, TranslatedBlock};
use brighton_cpu_dbt::translation_queue::{TranslationQueue, TranslationRequest};

fn settings() -> TranslationSettings {
    TranslationSettings::new(
        HashSet::new(),
        HashMap::new(),
        0x10,
        0x20,
        0x30,
        0x40,
        Vec::new(),
    )
}

fn request(page: Vec<u8>, settings: Arc<TranslationSettings>) -> TranslationRequest {
    TranslationRequest {
        key: 0x0000_0001_0000_0000,
        virtual_address: 0,
        thumb: false,
        page,
        epoch: 0,
        generation: 0,
        settings,
    }
}

fn page() -> Vec<u8> {
    let mut bytes = vec![0u8; 4096];
    bytes[0..4].copy_from_slice(&0xE3A0_0001u32.to_le_bytes());
    bytes[4..8].copy_from_slice(&0xEAFF_FFFEu32.to_le_bytes());
    bytes
}

fn compile(request: &TranslationRequest) -> Option<TranslatedBlock> {
    DBTEngine::make_block(
        request.virtual_address,
        request.thumb,
        &request.page,
        &request.settings,
        None,
        None,
    )
}

#[test]
fn snapshot_outlives_guest_buffer_and_ignores_later_guest_writes() {
    let bytes = page();
    let work_settings = Arc::new(settings());
    let work = request(bytes.clone(), work_settings);
    let expected = compile(&work).expect("compiles");
    let (entered_tx, entered_rx) = mpsc::channel::<()>();
    let (release_tx, release_rx) = mpsc::channel::<()>();
    let page_for_worker = bytes.clone();
    let queue_settings = work.settings.clone();
    let queue = TranslationQueue::new(Box::new(move |request| {
        let _ = entered_tx.send(());
        if release_rx.recv_timeout(Duration::from_secs(10)).is_err() {
            panic!("snapshot worker was not released");
        }
        assert_eq!(request.page, page_for_worker);
        compile(&TranslationRequest {
            settings: queue_settings.clone(),
            ..request
        })
    }));
    queue.submit(work);
    entered_rx.recv_timeout(Duration::from_secs(5)).expect("worker entered");
    let mut guest = bytes;
    guest[0..4].copy_from_slice(&0xE3A0_0002u32.to_le_bytes());
    let _ = release_tx.send(());
    queue.wait_until_idle();
    let result = queue.take_results().into_iter().next().expect("result");
    assert_eq!(result.block.expect("block").words, expected.words);
    assert_eq!(queue.pending(), 0);
    assert!(!queue.has_results());
    queue.shutdown();
}

#[test]
fn speculation_runs_on_worker_and_ready_results_are_consumed_once() {
    let caller = thread::current().id();
    let work = request(page(), Arc::new(settings()));
    let calls = Arc::new(AtomicUsize::new(0));
    let calls_for_worker = calls.clone();
    let queue = TranslationQueue::new(Box::new(move |request| {
        assert_ne!(thread::current().id(), caller);
        calls_for_worker.fetch_add(1, Ordering::SeqCst);
        compile(&request)
    }));
    assert!(queue.take_ready(&work).is_none());
    assert_eq!(queue.pending(), 0);
    queue.submit(work.clone());
    queue.wait_until_idle();
    let first = queue.take_ready(&work).expect("first result");
    assert!(first.block.is_some());
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert_eq!(queue.pending(), 0);
    queue.submit(work.clone());
    queue.wait_until_idle();
    assert!(queue.has_results());
    let reused = queue.take_ready(&work).expect("second result");
    assert_eq!(reused.block.unwrap().words, first.block.unwrap().words);
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    assert_eq!(queue.pending(), 0);
    assert!(!queue.has_results());
    assert!(queue.take_ready(&work).is_none());
    queue.shutdown();
}

#[test]
fn demand_does_not_wait_for_speculation_being_compiled() {
    let work = request(page(), Arc::new(settings()));
    let (entered_tx, entered_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let calls = Arc::new(AtomicUsize::new(0));
    let calls_for_worker = calls.clone();
    let queue = TranslationQueue::new(Box::new(move |request| {
        calls_for_worker.fetch_add(1, Ordering::SeqCst);
        let _ = entered_tx.send(());
        if release_rx.recv_timeout(Duration::from_secs(10)).is_err() {
            panic!("speculative worker was not released");
        }
        compile(&request)
    }));
    queue.submit(work.clone());
    entered_rx.recv_timeout(Duration::from_secs(5)).expect("entered");
    assert!(queue.take_ready(&work).is_none());
    assert!(queue.take_ready(&work).is_none());
    assert_eq!(queue.pending(), 1);
    let _ = release_tx.send(());
    queue.wait_until_idle();
    let done = queue.take_ready(&work).expect("done");
    assert!(done.block.is_some());
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert_eq!(queue.pending(), 0);
    assert!(queue.take_results().is_empty());
    queue.shutdown();
}

#[test]
fn changed_snapshot_epoch_generation_and_settings_are_separate_requests() {
    let original = request(page(), Arc::new(settings()));
    let mut changed_page = original.page.clone();
    changed_page[0] = 2;
    let changed = [
        request(changed_page, original.settings.clone()),
        TranslationRequest { epoch: 1, ..original.clone() },
        TranslationRequest { generation: 1, ..original.clone() },
        request(original.page.clone(), Arc::new(settings())),
    ];
    for work in changed {
        let calls = Arc::new(AtomicUsize::new(0));
        let calls_for_worker = calls.clone();
        let queue = TranslationQueue::new(Box::new(move |request| {
            calls_for_worker.fetch_add(1, Ordering::SeqCst);
            compile(&request)
        }));
        queue.submit(original.clone());
        queue.wait_until_idle();
        assert!(queue.take_ready(&work).is_none());
        assert!(queue.has_results());
        assert_eq!(queue.pending(), 1);
        queue.submit(work.clone());
        queue.wait_until_idle();
        let done = queue.take_ready(&work).expect("done");
        assert!(done.block.is_some());
        assert_eq!(calls.load(Ordering::SeqCst), 2);
        assert!(queue.has_results());
        assert_eq!(queue.pending(), 1);
        let first = queue.take_ready(&original).expect("original");
        assert_eq!(first.request.epoch, 0);
        assert_eq!(queue.pending(), 0);
        assert!(!queue.has_results());
        queue.shutdown();
    }
}

#[test]
fn shutdown_waits_for_an_active_compiler_and_can_be_called_again() {
    let (entered_tx, entered_rx) = mpsc::channel();
    let (completed_tx, completed_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel::<()>();
    let queue = TranslationQueue::new(Box::new(move |request| {
        let _ = entered_tx.send(());
        if release_rx.recv_timeout(Duration::from_secs(10)).is_err() {
            panic!("shutdown worker was not released");
        }
        let block = compile(&request);
        let _ = completed_tx.send(());
        block
    }));
    queue.submit(request(page(), Arc::new(settings())));
    entered_rx.recv_timeout(Duration::from_secs(5)).expect("entered");
    let releaser = thread::spawn(move || {
        let _ = release_tx.send(());
    });
    queue.shutdown();
    releaser.join().unwrap();
    completed_rx.recv_timeout(Duration::from_secs(5)).expect("completed");
    assert!(queue.take_results().first().and_then(|r| r.block.as_ref()).is_some());
    queue.shutdown();
}

#[test]
fn queued_cancellation_leaves_active_compilation_alone() {
    let active = request(page(), Arc::new(settings()));
    let queued = TranslationRequest {
        key: active.key | 4,
        virtual_address: 4,
        ..active.clone()
    };
    let (entered_tx, entered_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel::<()>();
    let active_key = active.key;
    let queue = TranslationQueue::new(Box::new(move |request| {
        assert_eq!(request.key, active_key);
        let _ = entered_tx.send(());
        if release_rx.recv_timeout(Duration::from_secs(10)).is_err() {
            panic!("active worker was not released");
        }
        compile(&request)
    }));
    queue.submit(active.clone());
    entered_rx.recv_timeout(Duration::from_secs(5)).expect("entered");
    queue.submit(queued.clone());
    assert_eq!(queue.cancel_queued(queued.key), 1);
    assert_eq!(queue.cancel_queued(queued.key), 0);
    assert_eq!(queue.cancel_queued(active.key), 0);
    assert_eq!(queue.pending(), 1);
    let _ = release_tx.send(());
    queue.wait_until_idle();
    let keys: Vec<u64> = queue.take_results().into_iter().map(|r| r.request.key).collect();
    assert_eq!(keys, vec![active.key]);
    assert_eq!(queue.pending(), 0);
    queue.shutdown();
}
