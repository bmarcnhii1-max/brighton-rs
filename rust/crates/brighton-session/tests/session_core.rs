use std::cell::Cell;
use std::ffi::{c_char, CStr};
use std::fs;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};

use brighton_boot::device::BrightonDevice;
use brighton_boot::IOSMemoryLayout;
use brighton_input::{InputEvent, TouchPoint};
use brighton_session::*;
use brighton_session::session::{
    Button, EmulationSession, SessionOptions, State,
};

static UNIQUE: AtomicU64 = AtomicU64::new(0);

struct TempDirectory(PathBuf);

impl TempDirectory {
    fn new() -> Self {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        let id = UNIQUE.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "brighton-session-test-{}-{nanos}-{id}",
            std::process::id()
        ));
        fs::create_dir_all(&path).expect("temp directory");
        Self(path)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDirectory {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn word(value: u32) -> [u8; 4] {
    value.to_le_bytes()
}

fn synthetic_tree(device: BrightonDevice) -> Vec<u8> {
    let mut tree = Vec::new();
    tree.extend_from_slice(&word(1));
    tree.extend_from_slice(&word(0));
    let mut name = [0u8; 32];
    name[..5].copy_from_slice(b"model");
    tree.extend_from_slice(&name);
    let model = device.identifier.as_bytes();
    let mut model_with_nul = model.to_vec();
    model_with_nul.push(0);
    tree.extend_from_slice(&word(model_with_nul.len() as u32));
    tree.extend_from_slice(&model_with_nul);
    let padding = (4 - model_with_nul.len() % 4) % 4;
    tree.extend_from_slice(&vec![0u8; padding]);
    tree
}

fn synthetic_kernel(device: &BrightonDevice) -> Vec<u8> {
    let mut payload = Vec::new();
    payload.extend_from_slice(&word(0xE3A0_1008));
    payload.extend_from_slice(&word(0xE51F_F004));
    payload.extend_from_slice(&word(device.kernel_virtual_base() + 0x1DF6E8));
    let thread_size = 8 + 8 + 17 * 4;
    let payload_offset = 28 + 56 + thread_size + 24;
    let mut segment = Vec::new();
    segment.extend_from_slice(&word(1));
    segment.extend_from_slice(&word(56));
    segment.extend_from_slice(&vec![0u8; 16]);
    segment.extend_from_slice(&word(device.kernel_virtual_base() + 0x1000));
    segment.extend_from_slice(&word(payload.len() as u32));
    segment.extend_from_slice(&word(payload_offset as u32));
    segment.extend_from_slice(&word(payload.len() as u32));
    segment.extend_from_slice(&word(7));
    segment.extend_from_slice(&word(7));
    segment.extend_from_slice(&word(0));
    segment.extend_from_slice(&word(0));
    let mut thread = Vec::new();
    thread.extend_from_slice(&word(5));
    thread.extend_from_slice(&word(thread_size as u32));
    thread.extend_from_slice(&word(1));
    thread.extend_from_slice(&word(17));
    for _ in 0..15 {
        thread.extend_from_slice(&word(0));
    }
    thread.extend_from_slice(&word(device.kernel_virtual_base() + 0x1000));
    thread.extend_from_slice(&word(0));
    let symbols_offset = payload_offset + payload.len();
    let strings = b"\0_boot\0";
    let mut symtab = Vec::new();
    symtab.extend_from_slice(&word(2));
    symtab.extend_from_slice(&word(24));
    symtab.extend_from_slice(&word(symbols_offset as u32));
    symtab.extend_from_slice(&word(1));
    symtab.extend_from_slice(&word((symbols_offset + 12) as u32));
    symtab.extend_from_slice(&word(strings.len() as u32));
    let mut symbol = Vec::new();
    symbol.extend_from_slice(&word(1));
    symbol.extend_from_slice(&[0x0F, 1, 0, 0]);
    symbol.extend_from_slice(&word(device.kernel_virtual_base() + 0x1DF6E8));
    let mut header = Vec::new();
    header.extend_from_slice(&word(0xFEED_FACE));
    header.extend_from_slice(&word(12));
    header.extend_from_slice(&word(0));
    header.extend_from_slice(&word(2));
    header.extend_from_slice(&word(3));
    header.extend_from_slice(&word((56 + thread_size + 24) as u32));
    header.extend_from_slice(&word(0));
    let mut kernel = Vec::new();
    kernel.extend_from_slice(&header);
    kernel.extend_from_slice(&segment);
    kernel.extend_from_slice(&thread);
    kernel.extend_from_slice(&symtab);
    kernel.extend_from_slice(&payload);
    kernel.extend_from_slice(&symbol);
    kernel.extend_from_slice(strings);
    kernel
}

struct Fixture {
    directory: TempDirectory,
    kernel: Vec<u8>,
    tree: Vec<u8>,
    disk: PathBuf,
}

impl Fixture {
    fn new(device: BrightonDevice) -> Self {
        let directory = TempDirectory::new();
        let kernel = synthetic_kernel(&device);
        let tree = synthetic_tree(device);
        let disk = directory.path().join("disk.hfs");
        fs::write(&disk, vec![0u8; 4096]).expect("disk");
        Self {
            directory,
            kernel,
            tree,
            disk,
        }
    }

    fn session(&self, options: SessionOptions) -> Result<EmulationSession, brighton_session::SessionError> {
        EmulationSession::new_with_options(
            &self.kernel,
            &self.tree,
            &self.disk,
            SessionOptions {
                ram_bytes: Some(256 << 20),
                ..options
            },
        )
    }
}

#[test]
fn session_lifecycle_runs_synthetic_kernel_and_shuts_down() {
    let fixture = Fixture::new(BrightonDevice::ipod_touch_4());
    let mut session = fixture.session(SessionOptions::default()).expect("session");
    assert_eq!(session.snapshot().state, State::Running);
    assert_eq!(session.device.identifier, "iPod4,1");
    let expected_jit = cfg!(all(
        target_arch = "x86_64",
        any(target_os = "windows", target_os = "linux")
    ));
    assert_eq!(session.snapshot().jit_available, expected_jit);
    let finished = Rc::new(Cell::new(0u32));
    let finished_handle = finished.clone();
    session.on_finish = Some(Box::new(move |state| {
        assert_eq!(*state, State::ShutDown);
        finished_handle.set(finished_handle.get() + 1);
    }));
    session.start();
    assert_eq!(finished.get(), 1);
    let snapshot = session.snapshot();
    assert_eq!(snapshot.state, State::ShutDown);
    assert_eq!(snapshot.retired_instructions, 2);
    let diagnostics = session.new_diagnostics();
    for field in ["ios boot()", "howto=00000008", "r2=", "lr=", "sp="] {
        assert!(diagnostics.contains(field), "{diagnostics}");
    }
    assert!(session.stop().storage_flushed);
    assert_eq!(session.stop().state, State::ShutDown);
    // A started session cannot restart after it has ended.
    session.start();
    assert_eq!(session.snapshot().state, State::ShutDown);
}

#[test]
fn session_stop_before_start_flushes_external_disk_and_seals() {
    let fixture = Fixture::new(BrightonDevice::ipod_touch_4());
    let mut session = fixture
        .session(SessionOptions {
            persistent: true,
            ..SessionOptions::default()
        })
        .expect("session");
    {
        let mut bus = session.memory_bus.borrow_mut();
        bus.write_byte(0x5A, IOSMemoryLayout::EXTERNAL_DISK_BASE)
            .expect("write external disk");
    }
    let stopped = session.stop();
    assert_eq!(stopped.state, State::Stopped);
    assert!(stopped.storage_flushed);
    let bytes = fs::read(&fixture.disk).expect("disk read");
    assert_eq!(bytes[0], 0x5A);
    session.start();
    assert_eq!(session.snapshot().state, State::Stopped);
}

#[test]
fn session_diagnostics_and_kernel_messages_are_incremental() {
    let fixture = Fixture::new(BrightonDevice::ipod_touch_4());
    let mut session = fixture.session(SessionOptions::default()).expect("session");
    // The synthetic zero disk cannot carry the boot logo.
    let diagnostics = session.new_diagnostics();
    assert!(diagnostics.contains("boot logo unreadable"), "{diagnostics}");
    assert_eq!(session.new_diagnostics(), "");

    let header: u32 = 0x4008_0000;
    let buffer: u32 = 0x4009_0000;
    {
        let mut bus = session.memory_bus.borrow_mut();
        bus.write_word32(0x63061, header).unwrap();
        bus.write_word32(4096, header + 4).unwrap();
        bus.write_word32(3, header + 8).unwrap();
        bus.write_word32(0x8009_0000, header + 16).unwrap();
        for (index, byte) in b"abc".iter().enumerate() {
            bus.write_byte(*byte, buffer + index as u32).unwrap();
        }
    }
    assert_eq!(session.new_kernel_messages(), "abc");
    assert_eq!(session.new_kernel_messages(), "");
    {
        let mut bus = session.memory_bus.borrow_mut();
        bus.write_byte(100, buffer + 3).unwrap();
        bus.write_word32(4, header + 8).unwrap();
    }
    assert_eq!(session.new_kernel_messages(), "d");
    {
        let mut bus = session.memory_bus.borrow_mut();
        bus.write_word32(4096, header + 8).unwrap();
    }
    assert_eq!(session.new_kernel_messages(), "");
    assert!(session.stop().storage_flushed);
}

#[test]
fn session_pacing_forgives_lag_without_animation_burst() {
    let fixture = Fixture::new(BrightonDevice::ipod_touch_4());
    let mut session = fixture.session(SessionOptions::default()).expect("session");
    let start: u64 = 1_000_000_000;
    assert_eq!(session.pace_limit(start), 0);
    session.cpu.borrow_mut().retired_instruction_count = 384_000;
    let virtual_time = session.cpu.borrow().virtual_time();
    assert_eq!(session.pace_limit(start + 1_000_000_000), virtual_time);
    assert_eq!(session.work_timing.forgiven_lags(), 1);
    assert_eq!(session.work_timing.forgiven_lag_nanoseconds(), 999_000_000);
    assert_eq!(session.pace_limit(start + 1_000_000_000), virtual_time);
    assert_eq!(
        session.pace_limit(start + 1_010_000_000),
        virtual_time + 3_840_000
    );
    assert_eq!(session.work_timing.forgiven_lags(), 1);
    assert_eq!(session.pace_limit(start + 2_000_000_000), virtual_time);
    assert_eq!(session.work_timing.forgiven_lags(), 2);
}

#[test]
fn session_pacing_uses_elapsed_time_within_the_lag_bound() {
    let fixture = Fixture::new(BrightonDevice::ipod_touch_4());
    let mut session = fixture.session(SessionOptions::default()).expect("session");
    let start: u64 = 1_000_000_000;
    assert_eq!(session.pace_limit(start), 0);
    session.cpu.borrow_mut().retired_instruction_count = 384_000;
    assert_eq!(session.pace_limit(start + 100_000_000), 38_400_000);
    assert_eq!(session.pace_limit(start + 100_000_000), 38_400_000);
    assert_eq!(session.pace_limit(start + 200_000_000), 76_800_000);
    assert_eq!(session.work_timing.forgiven_lags(), 0);
    assert_eq!(session.work_timing.forgiven_lag_nanoseconds(), 0);
    // Past the 250 ms lag bound the clock is pinned and the lag is forgiven.
    assert_eq!(session.pace_limit(start + 300_000_000), 384_000);
    assert_eq!(session.work_timing.forgiven_lags(), 1);
}

#[test]
fn session_input_queue_and_button_helpers() {
    let fixture = Fixture::new(BrightonDevice::ipod_touch_4());
    let mut session = fixture.session(SessionOptions::default()).expect("session");
    assert_eq!(session.pending_input_len(), 0);
    let touch = TouchPoint {
        x: 10.0,
        y: 20.0,
        touch_id: 1,
    };
    session.send(InputEvent::TouchBegan(touch));
    session.send(InputEvent::HomeButton { pressed: true });
    session.send(InputEvent::PowerButton { pressed: false });
    assert_eq!(session.pending_input_len(), 3);
    // Running the synthetic kernel applies and drains the pending input.
    session.start();
    assert_eq!(session.pending_input_len(), 0);
    assert_eq!(session.snapshot().state, State::ShutDown);
    assert_eq!(Button::Home, Button::Home);
}

#[test]
fn session_validation_rejects_bad_device_tree_ram_disk_and_nor() {
    let directory = TempDirectory::new();
    let disk = directory.path().join("disk.hfs");
    fs::write(&disk, vec![0u8; 4096]).unwrap();
    let kernel = synthetic_kernel(&BrightonDevice::ipod_touch_4());
    let mut malformed = vec![0u8; 8];
    malformed[..4].copy_from_slice(&word(1));
    let error = EmulationSession::new(
        &kernel,
        &malformed,
        &disk,
        false,
        false,
        false,
        Some(256 << 20),
        None,
        None,
        None,
    )
    .expect_err("malformed tree");
    assert!(error.to_string().contains("invalid ios device tree"));

    let mut unknown = synthetic_tree(BrightonDevice::ipad1());
    if let Some(position) = unknown
        .windows(8)
        .position(|window| window == b"iPad1,1\0")
    {
        unknown[position..position + 8].copy_from_slice(b"iPad2,1\0");
    }
    let error = EmulationSession::new(
        &kernel,
        &unknown,
        &disk,
        false,
        false,
        false,
        Some(256 << 20),
        None,
        None,
        None,
    )
    .expect_err("unknown device");
    assert!(matches!(error, brighton_session::SessionError::UnknownDevice));

    let tree = synthetic_tree(BrightonDevice::ipod_touch_4());
    let error = EmulationSession::new(
        &kernel,
        &tree,
        &disk,
        false,
        false,
        false,
        Some(128 << 20),
        None,
        None,
        None,
    )
    .expect_err("bad RAM");
    assert!(error.to_string().contains("ios RAM"));

    fs::write(&disk, Vec::new()).unwrap();
    let error = EmulationSession::new(
        &kernel,
        &tree,
        &disk,
        false,
        false,
        false,
        Some(256 << 20),
        None,
        None,
        None,
    )
    .expect_err("zero disk");
    assert!(matches!(
        error,
        brighton_session::SessionError::InvalidDiskSize(0)
    ));

    // iPad persistent session with a truncated .nor must reject it.
    let ipad_tree = synthetic_tree(BrightonDevice::ipad1());
    let ipad_kernel = synthetic_kernel(&BrightonDevice::ipad1());
    fs::write(&disk, vec![0u8; 4096]).unwrap();
    let nor = directory.path().join("disk.hfs.nor");
    fs::write(&nor, [0u8]).unwrap();
    let error = EmulationSession::new(
        &ipad_kernel,
        &ipad_tree,
        &disk,
        true,
        false,
        false,
        Some(256 << 20),
        None,
        None,
        None,
    )
    .expect_err("bad NOR");
    assert!(matches!(
        error,
        brighton_session::SessionError::InvalidNORSize(1)
    ));
    assert_eq!(fs::read(&nor).unwrap(), vec![0]);
}

#[test]
fn runtime_abi_creates_starts_snapshots_and_destroys_synthetic_session() {
    let fixture = Fixture::new(BrightonDevice::ipod_touch_4());
    let kernel_path = fixture.directory.path().join("kernel.macho");
    let tree_path = fixture.directory.path().join("tree.bin");
    fs::write(&kernel_path, &fixture.kernel).unwrap();
    fs::write(&tree_path, &fixture.tree).unwrap();
    let kernel = kernel_path.to_string_lossy().into_owned().into_bytes();
    let tree = tree_path.to_string_lossy().into_owned().into_bytes();
    let disk_bytes = fixture.disk.to_string_lossy().into_owned().into_bytes();
    let mut error = [0 as c_char; 512];
    let create = |memory: Option<u32>, error: &mut [c_char; 512]| -> u64 {
        unsafe {
            match memory {
                Some(mib) => brighton_session_create_with_memory(
                    kernel.as_ptr() as *const c_char,
                    kernel.len(),
                    tree.as_ptr() as *const c_char,
                    tree.len(),
                    disk_bytes.as_ptr() as *const c_char,
                    disk_bytes.len(),
                    0,
                    mib,
                    error.as_mut_ptr(),
                    error.len(),
                ),
                None => brighton_session_create(
                    kernel.as_ptr() as *const c_char,
                    kernel.len(),
                    tree.as_ptr() as *const c_char,
                    tree.len(),
                    disk_bytes.as_ptr() as *const c_char,
                    disk_bytes.len(),
                    0,
                    error.as_mut_ptr(),
                    error.len(),
                ),
            }
        }
    };
    let original = fs::read(&fixture.disk).unwrap();
    for invalid in [0u32, 255, 257, 2048, u32::MAX] {
        let token = create(Some(invalid), &mut error);
        assert_eq!(token, 0);
        let message = unsafe { CStr::from_ptr(error.as_ptr()) }.to_string_lossy();
        assert!(message.contains("ios RAM"), "{invalid}: {message}");
        assert_eq!(fs::read(&fixture.disk).unwrap(), original);
    }

    let token = create(Some(256), &mut error);
    assert_ne!(token, 0, "{}", unsafe { CStr::from_ptr(error.as_ptr()) }.to_string_lossy());
    // A second live session is refused.
    let mut duplicate_error = [0 as c_char; 512];
    assert_eq!(create(Some(256), &mut duplicate_error), 0);
    let duplicate_message =
        unsafe { CStr::from_ptr(duplicate_error.as_ptr()) }.to_string_lossy();
    assert!(duplicate_message.contains("already owns"), "{duplicate_message}");

    let mut width = 0i32;
    let mut height = 0i32;
    unsafe {
        assert_eq!(brighton_session_display_size(token, &mut width, &mut height), 0);
    }
    assert_eq!((width, height), (640, 960));
    let mut frame = vec![0xABu8; 640 * 960 * 4];
    unsafe {
        assert_eq!(
            brighton_session_frame(token, frame.as_mut_ptr(), frame.len() - 4),
            BRIGHTON_SESSION_CAPACITY
        );
        assert_eq!(
            brighton_session_frame(token, frame.as_mut_ptr(), frame.len()),
            0
        );
    }
    assert_eq!(brighton_session_start(token), 0);
    let mut state = -1i32;
    let mut jit = -1i32;
    let mut retired = 0u64;
    let mut virtual_time = 0u64;
    let start = std::time::Instant::now();
    loop {
        unsafe {
            assert_eq!(
                brighton_session_snapshot(
                    token,
                    &mut state,
                    &mut retired,
                    &mut virtual_time,
                    &mut jit
                ),
                0
            );
        }
        if state != BRIGHTON_IOS_RUNNING || start.elapsed() > std::time::Duration::from_secs(5) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    assert_eq!(state, BRIGHTON_IOS_SHUT_DOWN);
    assert_eq!(retired, 2);
    let expected_jit = i32::from(cfg!(all(
        target_arch = "x86_64",
        any(target_os = "windows", target_os = "linux")
    )));
    assert_eq!(jit, expected_jit);
    unsafe {
        assert_eq!(
            brighton_session_snapshot(token + 1, &mut state, &mut retired, &mut virtual_time, &mut jit),
            BRIGHTON_SESSION_STALE
        );
        assert_eq!(state, BRIGHTON_IOS_STOPPED);
        assert_eq!(brighton_session_input(token, 0, 0, 1.0, 1.0, 0), BRIGHTON_SESSION_STATE);
        assert_eq!(brighton_session_wait_audio(token, 0), 0);
        let mut samples = [0f32; 4];
        let mut rate = 0u32;
        let mut count = 0i32;
        let mut dropped = 0u64;
        assert_eq!(
            brighton_session_audio(
                token,
                samples.as_mut_ptr(),
                samples.len(),
                &mut rate,
                &mut count,
                &mut dropped
            ),
            0
        );
        assert_eq!((rate, count, dropped), (0, 0, 0));
        let mut wifi = vec![0u8; BRIDGE_SIZE];
        assert_eq!(
            brighton_session_wifi_request(token, wifi.as_mut_ptr(), wifi.len()),
            0
        );
        assert_eq!(
            brighton_session_wifi_reply(token, wifi.as_ptr(), wifi.len()),
            -1
        );
        let mut names = vec![0 as c_char; 1024];
        let mut length = 0usize;
        assert_eq!(
            brighton_session_statistic_names(
                token,
                names.as_mut_ptr(),
                names.len(),
                &mut length
            ),
            0
        );
        assert_eq!(length, 0);
        let mut messages = vec![0 as c_char; 2048];
        assert_eq!(
            brighton_session_messages(token, messages.as_mut_ptr(), messages.len()),
            0
        );
        let text = CStr::from_ptr(messages.as_ptr()).to_string_lossy();
        assert!(text.contains("boot logo unreadable"), "{text}");
        assert_eq!(brighton_session_destroy(token), 0);
        assert_eq!(brighton_session_destroy(token), BRIGHTON_SESSION_STALE);
        assert_eq!(brighton_session_stop(token), BRIGHTON_SESSION_STALE);
    }
    let second = create(Some(256), &mut error);
    assert_ne!(second, 0);
    assert_ne!(second, token);
    assert_eq!(brighton_session_destroy(second), 0);
}
