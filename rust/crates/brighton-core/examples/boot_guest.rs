//! Smoke-boot the real 10B500 guest through the C ABI.
//!
//! Usage: cargo run --release -p brighton-core --example boot_guest [seconds] [guest-dir]
//! The guest directory defaults to `D:\dev\brighton-data\guests\10B500` and
//! `BRIGHTON_BOOT_SECS` overrides the default run time.

use std::ffi::{c_char, c_void, CStr};
use std::fs;
use std::io::Read;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use brighton_core::*;

const STATE_NAMES: [&str; 6] = ["RUNNING", "STOPPED", "SHUT_DOWN", "RESTARTING", "PANICKED", "HALTED"];

// A minimal host GL callback table used by `BRIGHTON_BOOT_GL=stub` to prove
// guest GL hooks and callbacks are wired through the C ABI without a GPU.
unsafe extern "C" fn stub_gl_create(_share: u32, id: *mut u32) -> i32 {
    if !id.is_null() {
        unsafe { *id = 1 };
    }
    0
}
unsafe extern "C" fn stub_gl_destroy(_context: u32) -> i32 {
    0
}
unsafe extern "C" fn stub_gl_error(_context: u32, _error: u32) -> i32 {
    0
}
unsafe extern "C" fn stub_gl_arity(_slot: u32) -> i32 {
    0
}
unsafe extern "C" fn stub_gl_string(
    _context: u32,
    _name: u32,
    output: *mut c_char,
    capacity: u32,
    length: *mut u32,
) -> i32 {
    let text = b"OpenGL ES 2.0 BrightonStub";
    if output.is_null() || capacity <= text.len() as u32 || length.is_null() {
        return -1;
    }
    unsafe {
        std::ptr::copy_nonoverlapping(text.as_ptr(), output as *mut u8, text.len());
        *output.add(text.len()) = 0;
        *length = text.len() as u32;
    }
    0
}
unsafe extern "C" fn stub_gl_execute(
    _context: u32,
    _slot: u32,
    _arguments: *const u32,
    _count: usize,
    _memory: GlMemoryFunction,
    _owner: *mut c_void,
    result: *mut u32,
) -> i32 {
    if !result.is_null() {
        unsafe { *result = 0 };
    }
    0
}
unsafe extern "C" fn stub_gl_image_bind(
    _context: u32,
    _key: u32,
    _width: u32,
    _height: u32,
    created: *mut u32,
) -> i32 {
    if !created.is_null() {
        unsafe { *created = 1 };
    }
    0
}
unsafe extern "C" fn stub_gl_image_upload(
    _context: u32,
    _key: u32,
    _pixels: *const u8,
    _stride: u32,
    _width: u32,
    _height: u32,
    _swap_red_blue: i32,
) -> i32 {
    0
}
unsafe extern "C" fn stub_gl_image_present(_context: u32, _key: u32) -> i32 {
    0
}
unsafe extern "C" fn stub_gl_drawable(
    _context: u32,
    _operation: u32,
    _key: u32,
    _width: u32,
    _height: u32,
) -> i32 {
    0
}
unsafe extern "C" fn stub_gl_image_read(
    _context: u32,
    _key: u32,
    pixels: *mut u8,
    _stride: u32,
    _width: u32,
    _height: u32,
    _format: i32,
) -> i32 {
    if !pixels.is_null() {
        unsafe { *pixels = 0 };
    }
    0
}

fn state_name(code: i32) -> &'static str {
    STATE_NAMES.get(code as usize).copied().unwrap_or("UNKNOWN")
}

fn c_error(token: u64) -> String {
    let mut buffer = vec![0 as c_char; 1024];
    unsafe {
        if brighton_session_error(token, buffer.as_mut_ptr(), buffer.len()) == 0 {
            CStr::from_ptr(buffer.as_ptr()).to_string_lossy().into_owned()
        } else {
            String::new()
        }
    }
}

fn drain_messages(token: u64) -> String {
    let mut all = String::new();
    for _ in 0..64 {
        let mut buffer = vec![0 as c_char; 4096];
        let code = unsafe { brighton_session_messages(token, buffer.as_mut_ptr(), buffer.len()) };
        if code != 0 {
            all.push_str(&format!("[messages code {code}]\n"));
            break;
        }
        let chunk = unsafe { CStr::from_ptr(buffer.as_ptr()) }.to_string_lossy().into_owned();
        if chunk.is_empty() {
            break;
        }
        all.push_str(&chunk);
    }
    all
}

fn main() {
    let mut args = std::env::args().skip(1);
    let seconds: u64 = args
        .next()
        .and_then(|value| value.parse().ok())
        .or_else(|| std::env::var("BRIGHTON_BOOT_SECS").ok().and_then(|v| v.parse().ok()))
        .unwrap_or(60);
    let guest = args
        .next()
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"D:\dev\brighton-data\guests\10B500"));
    let kernel_path = guest.join("kernel.macho");
    let tree_path = guest.join("tree.bin");
    let disk_path = guest.join("disk.hfs");
    for path in [&kernel_path, &tree_path, &disk_path] {
        if !path.exists() {
            eprintln!("missing guest file: {}", path.display());
            std::process::exit(2);
        }
    }
    let kernel = kernel_path.to_string_lossy().into_owned().into_bytes();
    let tree = tree_path.to_string_lossy().into_owned().into_bytes();
    let disk = disk_path.to_string_lossy().into_owned().into_bytes();
    println!("guest: {}", guest.display());
    println!("window: {seconds}s");

    if std::env::var("BRIGHTON_COLLECT_DATA").is_ok() {
        println!("set_diagnostics: {}", brighton_set_diagnostics(1));
    }
    if std::env::var("BRIGHTON_BOOT_GL").is_ok() {
        let code = unsafe {
            brighton_set_gl_backend(
                Some(stub_gl_create),
                Some(stub_gl_destroy),
                Some(stub_gl_error),
                Some(stub_gl_arity),
                Some(stub_gl_string),
                Some(stub_gl_execute),
                Some(stub_gl_image_bind),
                Some(stub_gl_image_upload),
                Some(stub_gl_image_present),
                Some(stub_gl_drawable),
                Some(stub_gl_image_read),
            )
        };
        println!("set_gl_backend(stub): {code}");
    }

    let mut error = vec![0 as c_char; 1024];
    let create_started = Instant::now();
    let token = unsafe {
        brighton_session_create(
            kernel.as_ptr() as *const c_char,
            kernel.len(),
            tree.as_ptr() as *const c_char,
            tree.len(),
            disk.as_ptr() as *const c_char,
            disk.len(),
            0,
            error.as_mut_ptr(),
            error.len(),
        )
    };
    let create_elapsed = create_started.elapsed();
    if token == 0 {
        let message = unsafe { CStr::from_ptr(error.as_ptr()) }.to_string_lossy();
        eprintln!("create failed after {create_elapsed:?}: {message}");
        std::process::exit(1);
    }
    println!("created token={token} in {create_elapsed:?}");

    let mut width = 0i32;
    let mut height = 0i32;
    unsafe {
        let code = brighton_session_display_size(token, &mut width, &mut height);
        println!("display_size code={code} {width}x{height}");
    }
    let mut state = -1i32;
    let mut retired = 0u64;
    let mut virtual_time = 0u64;
    let mut jit = -1i32;
    unsafe {
        let code = brighton_session_snapshot(
            token,
            &mut state,
            &mut retired,
            &mut virtual_time,
            &mut jit,
        );
        println!(
            "pre-start snapshot code={code} state={} retired={retired} virtual_time={virtual_time} jit={jit}",
            state_name(state)
        );
    }

    let start_at = Instant::now();
    let start_code = brighton_session_start(token);
    let start_elapsed = start_at.elapsed();
    println!("start code={start_code} returned in {start_elapsed:?}");
    if start_code != 0 {
        println!("error: {}", c_error(token));
        brighton_session_destroy(token);
        std::process::exit(1);
    }

    let frame_size = (width as usize) * (height as usize) * 4;
    let mut frame = vec![0u8; frame_size];
    let mut frames_sampled = 0u64;
    let mut max_nonblack = 0usize;
    let mut last_frame_hash = 0u64;
    let mut last_snapshot = Instant::now();
    let mut last_frame_at = Instant::now() - Duration::from_secs(10);
    let mut forward_checked = false;
    let mut forward_reported = false;
    let mut forward_retry = Instant::now() - Duration::from_secs(2);
    let mut forward_bound = 0u16;
    let mut banner: Option<String> = None;
    let mut banner_attempts = 0u32;
    let mut next_banner_attempt = Instant::now() + Duration::from_secs(75);
    let mut saved_frame = false;
    let deadline = Instant::now() + Duration::from_secs(seconds);
    let mut final_state = state;

    while Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(250));
        let code = unsafe {
            brighton_session_snapshot(
                token,
                &mut state,
                &mut retired,
                &mut virtual_time,
                &mut jit,
            )
        };
        if code == 0 && state != BRIGHTON_IOS_RUNNING {
            println!(
                "state transition at {:.3}s: {} (code={state}) retired={retired} virtual_time={virtual_time}",
                start_at.elapsed().as_secs_f64(),
                state_name(state),
            );
            final_state = state;
            break;
        }
        final_state = state;
        if last_snapshot.elapsed() >= Duration::from_secs(2) {
            last_snapshot = Instant::now();
            let mut showing = -1i32;
            let mut lit = -1i32;
            unsafe {
                brighton_session_boot_screen(token, &mut showing);
                brighton_session_panel_lit(token, &mut lit);
            }
            println!(
                "t={:6.2}s state={} retired={retired} virtual_time={virtual_time} jit={jit} boot_screen={showing} panel_lit={lit}",
                start_at.elapsed().as_secs_f64(),
                state_name(state),
            );
        }
        let messages = drain_messages(token);
        if !messages.is_empty() {
            for line in messages.lines() {
                println!("  {line}");
            }
        }
        if start_at.elapsed() >= Duration::from_secs(3)
            && !forward_reported
            && forward_retry.elapsed() >= Duration::from_secs(1)
        {
            forward_retry = Instant::now();
            let mut bound = 0u16;
            let mut forward_error = vec![0 as c_char; 512];
            let code = unsafe {
                brighton_session_forward(
                    token,
                    0,
                    0,
                    22,
                    &mut bound,
                    forward_error.as_mut_ptr(),
                    forward_error.len(),
                )
            };
            if code == 0 {
                forward_reported = true;
                forward_bound = bound;
                println!("forward tcp 127.0.0.1:22 -> bound={bound} code=0");
            } else if !forward_checked {
                let message = unsafe { CStr::from_ptr(forward_error.as_ptr()) }.to_string_lossy();
                println!(
                    "forward tcp 127.0.0.1:22 -> bound={bound} code={code} message={message}"
                );
            }
            forward_checked = true;
        }
        if forward_reported
            && banner.is_none()
            && Instant::now() >= next_banner_attempt
        {
            next_banner_attempt = Instant::now() + Duration::from_secs(4);
            banner_attempts += 1;
            let read = (|| -> Option<String> {
                use std::net::{SocketAddr, TcpStream};
                let address = SocketAddr::from(([127, 0, 0, 1], forward_bound));
                let mut stream =
                    TcpStream::connect_timeout(&address, Duration::from_millis(400)).ok()?;
                let _ = stream.set_read_timeout(Some(Duration::from_millis(600)));
                let mut buffer = [0u8; 128];
                let count = stream.read(&mut buffer).ok()?;
                if count == 0 {
                    return None;
                }
                let text = String::from_utf8_lossy(&buffer[..count]).trim().to_owned();
                if text.starts_with("SSH-") {
                    Some(text)
                } else {
                    Some(format!("unexpected banner: {text}"))
                }
            })();
            if let Some(text) = read {
                println!(
                    "  ssh banner t={:.2}s after {} attempt(s): {text}",
                    start_at.elapsed().as_secs_f64(),
                    banner_attempts
                );
                banner = Some(text);
            }
        }
        if last_frame_at.elapsed() >= Duration::from_secs(1) {
            last_frame_at = Instant::now();
            let code = unsafe {
                brighton_session_frame(token, frame.as_mut_ptr(), frame.len())
            };
            if code == 0 {
                frames_sampled += 1;
                let mut nonblack = 0usize;
                let mut hash = 0xcbf29ce484222325u64;
                for pixel in frame.chunks_exact(4) {
                    if pixel[0] != 0 || pixel[1] != 0 || pixel[2] != 0 {
                        nonblack += 1;
                    }
                    for &byte in pixel {
                        hash ^= u64::from(byte);
                        hash = hash.wrapping_mul(0x100000001b3);
                    }
                }
                if nonblack > max_nonblack {
                    max_nonblack = nonblack;
                }
                if hash != last_frame_hash {
                    last_frame_hash = hash;
                    println!(
                        "  frame t={:.2}s nonblack={nonblack} of {}",
                        start_at.elapsed().as_secs_f64(),
                        frame.len() / 4
                    );
                }
                if nonblack > 0 && !saved_frame && start_at.elapsed() >= Duration::from_secs(1) {
                    let path = std::env::temp_dir().join("brighton-boot-frame.raw");
                    if fs::write(&path, &frame).is_ok() {
                        println!("  saved raw BGRA frame to {}", path.display());
                        saved_frame = true;
                    }
                }
            } else {
                println!("  frame error code={code}");
            }
        }
    }

    if final_state == BRIGHTON_IOS_RUNNING {
        println!("window elapsed while still RUNNING");
        let mut showing = -1i32;
        let mut lit = -1i32;
        unsafe {
            brighton_session_boot_screen(token, &mut showing);
            brighton_session_panel_lit(token, &mut lit);
        }
        println!("  final boot_screen={showing} panel_lit={lit}");
    }
    let messages = drain_messages(token);
    if !messages.is_empty() {
        for line in messages.lines() {
            println!("  {line}");
        }
    }
    println!("frames sampled={frames_sampled} max_nonblack={max_nonblack} of {}", frame.len() / 4);
    println!("forward opened={forward_reported} bound={forward_bound}");
    match &banner {
        Some(text) => println!("ssh banner={text} attempts={banner_attempts}"),
        None => println!("ssh banner=<none> attempts={banner_attempts}"),
    }
    let error_message = c_error(token);
    if !error_message.is_empty() {
        println!("session error: {error_message}");
    }
    let mut launches = vec![0 as c_char; 4096];
    let launch_code = unsafe { brighton_session_launches(token, launches.as_mut_ptr(), launches.len()) };
    if launch_code == 0 {
        let text = unsafe { CStr::from_ptr(launches.as_ptr()) }.to_string_lossy();
        if !text.is_empty() {
            println!("launches:\n{text}");
        }
    }
    let mut names = vec![0 as c_char; 65536];
    let mut name_len = 0usize;
    let names_code = unsafe {
        brighton_session_statistic_names(token, names.as_mut_ptr(), names.len(), &mut name_len)
    };
    if names_code == 0 && name_len > 0 {
        let text = unsafe { CStr::from_ptr(names.as_ptr()) }.to_string_lossy();
        let count = text.lines().count();
        let mut values = vec![0u64; count.min(1024)];
        let mut count_out = 0usize;
        let code = unsafe {
            brighton_session_statistics(token, values.as_mut_ptr(), values.len(), &mut count_out)
        };
        if code == 0 {
            let lines: Vec<&str> = text.lines().collect();
            println!("statistics ({count_out}):");
            for (index, value) in values.iter().take(lines.len().min(count_out)).enumerate() {
                let name = lines[index].split('\t').next().unwrap_or("");
                if matches!(
                    name,
                    "engine.retired"
                        | "engine.virtual_time"
                        | "engine.panel_lit"
                        | "engine.blocks"
                        | "engine.idle_ns"
                        | "engine.busy_ns"
                ) || name.starts_with("hook.")
                {
                    println!("  {name}={value}");
                }
            }
        }
    }

    let stop_started = Instant::now();
    let stop_code = brighton_session_stop(token);
    let stop_elapsed = stop_started.elapsed();
    println!("stop code={stop_code} joined in {stop_elapsed:?}");
    let mut final_error = c_error(token);
    if !final_error.is_empty() {
        final_error = format!("session error: {final_error}");
        println!("{final_error}");
    }
    unsafe {
        let code = brighton_session_snapshot(
            token,
            &mut state,
            &mut retired,
            &mut virtual_time,
            &mut jit,
        );
        println!(
            "post-stop snapshot code={code} state={} retired={retired} virtual_time={virtual_time}",
            state_name(state)
        );
    }
    let messages = drain_messages(token);
    if !messages.is_empty() {
        for line in messages.lines() {
            println!("  {line}");
        }
    }
    let destroy_code = brighton_session_destroy(token);
    println!("destroy code={destroy_code}");
}
