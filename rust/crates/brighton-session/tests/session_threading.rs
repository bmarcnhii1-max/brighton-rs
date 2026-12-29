use std::ffi::{c_char, CStr};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use brighton_session::*;

static RUNTIME_LOCK: Mutex<()> = Mutex::new(());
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
            "brighton-session-threading-{}-{nanos}-{id}",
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

fn synthetic_tree() -> Vec<u8> {
    let mut tree = Vec::new();
    tree.extend_from_slice(&word(1));
    tree.extend_from_slice(&word(0));
    let mut name = [0u8; 32];
    name[..5].copy_from_slice(b"model");
    tree.extend_from_slice(&name);
    let mut model = b"iPod4,1".to_vec();
    model.push(0);
    tree.extend_from_slice(&word(model.len() as u32));
    tree.extend_from_slice(&model);
    let padding = (4 - model.len() % 4) % 4;
    tree.extend_from_slice(&vec![0u8; padding]);
    tree
}

/// Synthetic Mach-O whose entry point spins in `b .` forever so the
/// emulation thread stays alive until stopped.
fn looping_kernel() -> Vec<u8> {
    let base = 0x8000_0000u32;
    let payload = word(0xEAFF_FFFE); // b .
    let thread_size = 8 + 8 + 17 * 4;
    let payload_offset = 28 + 56 + thread_size + 24;
    let mut segment = Vec::new();
    segment.extend_from_slice(&word(1));
    segment.extend_from_slice(&word(56));
    segment.extend_from_slice(&vec![0u8; 16]);
    segment.extend_from_slice(&word(base + 0x1000));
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
    thread.extend_from_slice(&word(base + 0x1000));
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
    symbol.extend_from_slice(&word(base + 0x1DF6_E8));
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
    fn new() -> Self {
        let directory = TempDirectory::new();
        let kernel = looping_kernel();
        let tree = synthetic_tree();
        let disk = directory.path().join("disk.hfs");
        fs::write(&disk, vec![0u8; 4096]).expect("disk");
        Self {
            directory,
            kernel,
            tree,
            disk,
        }
    }

    fn paths(&self) -> (Vec<u8>, Vec<u8>, Vec<u8>) {
        let kernel_path = self.directory.path().join("kernel.macho");
        let tree_path = self.directory.path().join("tree.bin");
        fs::write(&kernel_path, &self.kernel).unwrap();
        fs::write(&tree_path, &self.tree).unwrap();
        (
            kernel_path.to_string_lossy().into_owned().into_bytes(),
            tree_path.to_string_lossy().into_owned().into_bytes(),
            self.disk.to_string_lossy().into_owned().into_bytes(),
        )
    }
}

fn create_session(fixture: &Fixture, error: &mut [c_char; 512]) -> u64 {
    let (kernel, tree, disk) = fixture.paths();
    unsafe {
        brighton_session_create_with_memory(
            kernel.as_ptr() as *const c_char,
            kernel.len(),
            tree.as_ptr() as *const c_char,
            tree.len(),
            disk.as_ptr() as *const c_char,
            disk.len(),
            0,
            256,
            error.as_mut_ptr(),
            error.len(),
        )
    }
}

fn expected_jit() -> i32 {
    i32::from(cfg!(all(
        target_arch = "x86_64",
        any(target_os = "windows", target_os = "linux")
    )))
}

fn snapshot(token: u64) -> (i32, u64, u64, i32) {
    let mut state = -1;
    let mut retired = 0;
    let mut virtual_time = 0;
    let mut jit = -1;
    assert_eq!(
        unsafe {
            brighton_session_snapshot(token, &mut state, &mut retired, &mut virtual_time, &mut jit)
        },
        0
    );
    (state, retired, virtual_time, jit)
}

fn input(token: u64, kind: i32, touch_id: i32, x: f64, y: f64, pressed: i32) -> i32 {
    unsafe { brighton_session_input(token, kind, touch_id, x, y, pressed) }
}

fn drain_messages(token: u64) -> String {
    let mut all = String::new();
    for _ in 0..16 {
        let mut buffer = vec![0 as c_char; 4096];
        let code = unsafe { brighton_session_messages(token, buffer.as_mut_ptr(), buffer.len()) };
        if code != 0 {
            break;
        }
        let text = unsafe { CStr::from_ptr(buffer.as_ptr()) }
            .to_string_lossy()
            .into_owned();
        if text.is_empty() {
            break;
        }
        all.push_str(&text);
    }
    all
}

#[test]
fn start_returns_immediately_and_stop_joins_while_commands_remain_safe() {
    let _guard = RUNTIME_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    set_unpaced(true);
    let fixture = Fixture::new();
    let mut error = [0 as c_char; 512];
    let token = create_session(&fixture, &mut error);
    assert_ne!(
        token,
        0,
        "{}",
        unsafe { CStr::from_ptr(error.as_ptr()) }.to_string_lossy()
    );
    assert_eq!(snapshot(token).0, BRIGHTON_IOS_STOPPED);
    let _ = &mut error;

    let started = Instant::now();
    assert_eq!(brighton_session_start(token), 0);
    assert!(
        started.elapsed() < Duration::from_millis(500),
        "start blocked for {:?}",
        started.elapsed()
    );
    assert_eq!(brighton_session_start(token), BRIGHTON_SESSION_STATE);

    let (state, _, _, jit) = snapshot(token);
    assert_eq!(state, BRIGHTON_IOS_RUNNING);
    assert_eq!(jit, expected_jit());
    std::thread::sleep(Duration::from_millis(30));
    let (state, retired, virtual_time, jit) = snapshot(token);
    assert_eq!(state, BRIGHTON_IOS_RUNNING);
    assert!(retired > 0, "emulation thread did not run");
    assert!(virtual_time >= retired);
    assert_eq!(jit, expected_jit());

    // Input queued from the frontend while the thread runs and delivered to
    // the platform (the touch diagnostics report the received touch).
    assert_eq!(input(token, 0, 1, 10.0, 20.0, 1), 0);
    assert_eq!(input(token, 1, 1, 11.0, 21.0, 1), 0);
    assert_eq!(input(token, 2, 1, 11.0, 21.0, 0), 0);
    assert_eq!(
        input(token, 0, 1, 640.0, 20.0, 1),
        BRIGHTON_SESSION_ARGUMENT
    );
    assert_eq!(input(token, 9, 0, 1.0, 1.0, 1), BRIGHTON_SESSION_ARGUMENT);
    let mut seen_touch = false;
    let wait = Instant::now();
    while wait.elapsed() < Duration::from_secs(5) {
        let messages = drain_messages(token);
        if messages.contains("touch controller:") && messages.contains("input 3") {
            seen_touch = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(seen_touch, "queued touch was not delivered to the platform");

    // Every frontend call is safe while the emulation thread is running.
    assert_eq!(brighton_session_orientation(token, 1), 0);
    assert_eq!(brighton_session_acceleration(token, 0, -1000, 0), 0);
    assert_eq!(brighton_session_set_frame_rate(token, 30), 0);
    let mut width = 0;
    let mut height = 0;
    unsafe {
        assert_eq!(brighton_session_display_size(token, &mut width, &mut height), 0);
    }
    assert_eq!((width, height), (640, 960));
    let mut frame = vec![0u8; (width as usize) * (height as usize) * 4];
    assert_eq!(
        unsafe { brighton_session_frame(token, frame.as_mut_ptr(), frame.len()) },
        0
    );
    let mut showing = -1;
    let mut lit = -1;
    unsafe {
        assert_eq!(brighton_session_boot_screen(token, &mut showing), 0);
        assert_eq!(brighton_session_panel_lit(token, &mut lit), 0);
    }
    assert!(showing == 0 || showing == 1);
    assert!(lit == 0 || lit == 1);
    let mut err = vec![0 as c_char; 256];
    unsafe {
        assert_eq!(brighton_session_error(token, err.as_mut_ptr(), err.len()), 0);
    }
    let mut names = vec![0 as c_char; 4096];
    let mut length = 0usize;
    unsafe {
        assert_eq!(
            brighton_session_statistic_names(token, names.as_mut_ptr(), names.len(), &mut length),
            0
        );
    }
    let mut tables = vec![0 as c_char; 1024];
    let mut table_length = 0usize;
    unsafe {
        assert_eq!(
            brighton_session_tables(token, tables.as_mut_ptr(), tables.len(), &mut table_length),
            0
        );
    }
    let mut wifi = vec![0u8; 2272];
    assert_eq!(
        unsafe { brighton_session_wifi_request(token, wifi.as_mut_ptr(), wifi.len()) },
        0
    );
    let mut bound = 0u16;
    let code = unsafe {
        brighton_session_forward(
            token,
            0,
            0,
            22,
            &mut bound,
            err.as_mut_ptr(),
            err.len(),
        )
    };
    assert_eq!(code, BRIGHTON_SESSION_NETWORK);
    assert_eq!(bound, 0);

    // stop signals and joins cleanly; the token stays usable until destroy.
    let stop_started = Instant::now();
    assert_eq!(brighton_session_stop(token), 0);
    assert!(
        stop_started.elapsed() < Duration::from_secs(2),
        "stop took {:?}",
        stop_started.elapsed()
    );
    let (state, _, _, jit) = snapshot(token);
    assert_eq!(state, BRIGHTON_IOS_STOPPED);
    assert_eq!(jit, expected_jit());
    assert_eq!(
        input(token, 3, 0, 0.0, 0.0, 1),
        BRIGHTON_SESSION_STATE
    );
    assert_eq!(brighton_session_start(token), BRIGHTON_SESSION_STATE);
    let _ = drain_messages(token);

    // Stopping again is idempotent; destroying releases the token.
    assert_eq!(brighton_session_stop(token), 0);
    assert_eq!(brighton_session_destroy(token), 0);
    set_unpaced(false);
    assert_eq!(brighton_session_destroy(token), BRIGHTON_SESSION_STALE);
    assert_eq!(brighton_session_stop(token), BRIGHTON_SESSION_STALE);
    let mut state = -1;
    let mut retired = 0;
    let mut time = 0;
    let mut jit = -1;
    unsafe {
        assert_eq!(
            brighton_session_snapshot(token, &mut state, &mut retired, &mut time, &mut jit),
            BRIGHTON_SESSION_STALE
        );
    }
    assert_eq!(state, BRIGHTON_IOS_STOPPED);
}

#[test]
fn statistics_messages_and_errors_are_available_under_a_running_thread() {
    let _guard = RUNTIME_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    set_unpaced(true);
    assert_eq!(brighton_set_diagnostics(1), 0);
    let fixture = Fixture::new();
    let mut error = [0 as c_char; 512];
    let token = create_session(&fixture, &mut error);
    assert_ne!(
        token,
        0,
        "{}",
        unsafe { CStr::from_ptr(error.as_ptr()) }.to_string_lossy()
    );
    assert_eq!(brighton_session_start(token), 0);

    // Wait for a published 100 ms statistics snapshot while the guest loops.
    let started = Instant::now();
    let mut names = vec![0 as c_char; 65536];
    let mut names_length = 0usize;
    let mut values = vec![0u64; 64];
    let mut count = 0usize;
    let mut published = false;
    let mut seen_messages = String::new();
    while started.elapsed() < Duration::from_secs(10) {
        let names_code = unsafe {
            brighton_session_statistic_names(
                token,
                names.as_mut_ptr(),
                names.len(),
                &mut names_length,
            )
        };
        if names_code == 0 && names_length > 0 {
            let stats_code = unsafe {
                brighton_session_statistics(
                    token,
                    values.as_mut_ptr(),
                    values.len(),
                    &mut count,
                )
            };
            if stats_code == 0 && count > 0 {
                let text = unsafe { CStr::from_ptr(names.as_ptr()) }.to_string_lossy();
                let found = text.lines().zip(values.iter()).any(|(line, value)| {
                    line.starts_with("engine.retired\t") && *value > 0
                });
                if found {
                    published = true;
                    break;
                }
            }
        }
        seen_messages.push_str(&drain_messages(token));
        let mut err = vec![0 as c_char; 256];
        let err_code = unsafe { brighton_session_error(token, err.as_mut_ptr(), err.len()) };
        assert_eq!(err_code, 0);
        assert_eq!(err[0], 0);
        let mut table = vec![0 as c_char; 1024];
        let mut table_length = 0usize;
        unsafe {
            assert_eq!(
                brighton_session_tables(
                    token,
                    table.as_mut_ptr(),
                    table.len(),
                    &mut table_length
                ),
                0
            );
        }
        assert_eq!(brighton_session_orientation(token, 0), 0);
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(published, "statistics were not published while running");
    let (state, retired, _, jit) = snapshot(token);
    assert_eq!(state, BRIGHTON_IOS_RUNNING);
    assert!(retired > 0);
    assert_eq!(jit, expected_jit());
    let mut frame = vec![0u8; 640 * 960 * 4];
    assert_eq!(
        unsafe { brighton_session_frame(token, frame.as_mut_ptr(), frame.len()) },
        0
    );
    seen_messages.push_str(&drain_messages(token));
    assert!(
        seen_messages.contains("boot logo unreadable"),
        "diagnostics were not readable: {seen_messages:?}"
    );
    assert_eq!(brighton_session_stop(token), 0);
    assert_eq!(brighton_session_destroy(token), 0);
    assert_eq!(brighton_set_diagnostics(0), 0);
    set_unpaced(false);
}

#[test]
fn invalid_tokens_and_states_are_rejected_before_start() {
    let _guard = RUNTIME_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    set_unpaced(true);
    let fixture = Fixture::new();
    let mut error = [0 as c_char; 512];
    let token = create_session(&fixture, &mut error);
    assert_ne!(token, 0);
    let (state, retired, virtual_time, jit) = snapshot(token);
    assert_eq!(state, BRIGHTON_IOS_STOPPED);
    assert_eq!((retired, virtual_time, jit), (0, 0, expected_jit()));
    assert_eq!(brighton_session_start(token + 1), BRIGHTON_SESSION_STALE);
    assert_eq!(
        input(token, 0, 0, 1.0, 1.0, 0),
        BRIGHTON_SESSION_STATE
    );
    assert_eq!(brighton_session_stop(token + 1), BRIGHTON_SESSION_STALE);
    assert_eq!(brighton_session_destroy(token + 1), BRIGHTON_SESSION_STALE);
    // Stopping before start seals the session and flushes without a thread.
    assert_eq!(brighton_session_stop(token), 0);
    assert_eq!(snapshot(token).0, BRIGHTON_IOS_STOPPED);
    assert_eq!(brighton_session_start(token), BRIGHTON_SESSION_STATE);
    assert_eq!(brighton_session_orientation(token, 0), 0);
    assert_eq!(brighton_session_destroy(token), 0);
    let mut width = 0;
    let mut height = 0;
    unsafe {
        assert_eq!(
            brighton_session_display_size(token, &mut width, &mut height),
            BRIGHTON_SESSION_STALE
        );
    }
    assert_eq!((width, height), (0, 0));
    set_unpaced(false);
}
