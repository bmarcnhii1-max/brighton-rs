//! Smoke-boot the real guest with the real host EGL/GLES bridge.
//!
//! Usage:
//!   cargo run --release -p brighton-host-gl --bin boot_guest_gl -- [seconds] [guest-dir] [output-dir]
//! The guest directory can also come from `BRIGHTON_GUEST_DIR`.
//!
//! Requires `libEGL.dll` / `libGLESv2.dll` next to the executable or on PATH
//! (the ANGLE SDK `bin/` directory).

use std::ffi::{c_char, CStr};
use std::fs;
use std::io::Read;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use brighton_core::*;
use brighton_host_gl::{
    enable_native_stats, native_stats, register_host_gl_backend, HostScreen,
};

const STATE_NAMES: [&str; 6] = [
    "RUNNING",
    "STOPPED",
    "SHUT_DOWN",
    "RESTARTING",
    "PANICKED",
    "HALTED",
];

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
        let chunk = unsafe { CStr::from_ptr(buffer.as_ptr()) }
            .to_string_lossy()
            .into_owned();
        if chunk.is_empty() {
            break;
        }
        all.push_str(&chunk);
    }
    all
}

fn frame_stats(pixels: &[u8]) -> (usize, u64) {
    let mut nonblack = 0usize;
    let mut hash = 0xcbf29ce484222325u64;
    for pixel in pixels.chunks_exact(4) {
        if pixel[0] != 0 || pixel[1] != 0 || pixel[2] != 0 {
            nonblack += 1;
        }
        for &byte in pixel {
            hash ^= u64::from(byte);
            hash = hash.wrapping_mul(0x100000001b3);
        }
    }
    (nonblack, hash)
}

fn write_ppm(path: &PathBuf, width: usize, height: usize, rgba: &[u8]) -> std::io::Result<()> {
    let mut out = Vec::with_capacity(width * height * 3 + 32);
    out.extend_from_slice(format!("P6\n{width} {height}\n255\n").as_bytes());
    for pixel in rgba.chunks_exact(4) {
        out.extend_from_slice(&pixel[..3]);
    }
    fs::write(path, out)
}

fn print_gl_stats(token: u64) {
    let mut names = vec![0 as c_char; 65536];
    let mut name_len = 0usize;
    let names_code = unsafe {
        brighton_session_statistic_names(token, names.as_mut_ptr(), names.len(), &mut name_len)
    };
    if names_code == 0 && name_len > 0 {
        let text = unsafe { CStr::from_ptr(names.as_ptr()) }
            .to_string_lossy()
            .into_owned();
        let lines: Vec<&str> = text.lines().collect();
        let mut values = vec![0u64; lines.len()];
        let mut count_out = 0usize;
        let code = unsafe {
            brighton_session_statistics(token, values.as_mut_ptr(), values.len(), &mut count_out)
        };
        if code == 0 {
            println!("session statistics ({count_out}):");
            for (index, value) in values.iter().take(lines.len().min(count_out)).enumerate() {
                let name = lines[index].split('\t').next().unwrap_or("");
                if name.starts_with("hook.") || name == "engine.panel_lit" {
                    println!("  {name}={value}");
                }
            }
        }
    }
    let stats = native_stats();
    println!("native gl/display statistics ({}):", stats.len());
    for (name, value) in stats {
        if value != 0 {
            println!("  {name}={value}");
        }
    }
}

fn main() {
    let mut args = std::env::args().skip(1);
    let seconds: u64 = args
        .next()
        .and_then(|value| value.parse().ok())
        .or_else(|| {
            std::env::var("BRIGHTON_BOOT_SECS")
                .ok()
                .and_then(|value| value.parse().ok())
        })
        .unwrap_or(420);
    let guest = args
        .next()
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("BRIGHTON_GUEST_DIR").map(PathBuf::from))
        .unwrap_or_else(|| {
            eprintln!("usage: boot_guest_gl [seconds] <guest-dir> [output-dir] (or set BRIGHTON_GUEST_DIR)");
            std::process::exit(2);
        });
    let output = args
        .next()
        .map(PathBuf::from)
        .unwrap_or_else(|| std::env::temp_dir().join("brighton-gl-smoke"));
    let _ = fs::create_dir_all(&output);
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
    println!("output: {}", output.display());

    let mut screen = match HostScreen::open() {
        Ok(screen) => screen,
        Err(message) => {
            eprintln!("EGL consumer setup failed: {message}");
            std::process::exit(1);
        }
    };
    println!("host EGL/GLES consumer context ready");
    enable_native_stats();
    println!("set_diagnostics: {}", brighton_set_diagnostics(1));
    let registered = register_host_gl_backend();
    println!("set_gl_backend(real EGL/GLES): {registered}");
    if registered != 0 {
        eprintln!("could not register the real host GL backend");
        screen.close();
        std::process::exit(1);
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
        screen.close();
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
    let start_at = Instant::now();
    let start_code = brighton_session_start(token);
    println!("start code={start_code} returned in {:?}", start_at.elapsed());
    if start_code != 0 {
        println!("error: {}", c_error(token));
        brighton_session_destroy(token);
        screen.close();
        std::process::exit(1);
    }

    let frame_size = (width as usize) * (height as usize) * 4;
    let mut session_frame = vec![0u8; frame_size];
    let mut frames_sampled = 0u64;
    let mut boot_max_nonblack = 0usize;
    let mut boot_last_hash = 0u64;
    let mut boot_saved = false;
    let mut last_snapshot = Instant::now();
    let mut last_frame_at = Instant::now() - Duration::from_secs(10);
    let mut last_ui_at = Instant::now() - Duration::from_secs(10);
    let mut last_capture_at = Instant::now() - Duration::from_secs(10);
    let ui_frames = 0u64;
    let mut ui_acquired = 0u64;
    let mut ui_busy = 0u64;
    let mut ui_stale = 0u64;
    let mut ui_errors = 0u64;
    let mut ui_changes = 0u64;
    let mut ui_last_hash = 0u64;
    let mut ui_max_nonblack = 0usize;
    let mut ui_last_size = (0u32, 0u32);
    let mut last_acquire_status = 0i32;
    let mut last_mode = -1i32;
    let mut forward_checked = false;
    let mut forward_reported = false;
    let mut forward_retry = Instant::now() - Duration::from_secs(2);
    let mut forward_bound = 0u16;
    let mut banner: Option<String> = None;
    let mut banner_attempts = 0u32;
    let mut next_banner_attempt = Instant::now();
    let mut final_state = state;
    let mut boot_showing = 1i32;
    let mut panel_lit = 1i32;
    let deadline = Instant::now() + Duration::from_secs(seconds);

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
        let elapsed = start_at.elapsed().as_secs_f64();

        let mut bit = -1i32;
        let mut lit = -1i32;
        unsafe {
            brighton_session_boot_screen(token, &mut bit);
            brighton_session_panel_lit(token, &mut lit);
        }
        boot_showing = bit;
        panel_lit = lit;
        // Mirror the desktop host: tell the bridge about panel/boot mode
        // changes so its visibility sequence matches what is shown.
        let mode = if bit != 0 { 1 } else { 2 };
        if lit == 0 {
            // keep mode handling below simple: dark panels use mode 0
        }
        let effective_mode = if lit == 0 { 0 } else { mode };
        if effective_mode != last_mode {
            unsafe {
                brighton_host_gl::brighton_ios_gl_panel_lit(i32::from(lit != 0));
            }
            last_mode = effective_mode;
            println!(
                "  display mode -> {effective_mode} at {:.2}s (boot_screen={bit} panel_lit={lit})",
                elapsed
            );
        }

        if last_snapshot.elapsed() >= Duration::from_secs(2) {
            last_snapshot = Instant::now();
            println!(
                "t={:6.2}s state={} retired={retired} virtual_time={virtual_time} jit={jit} boot_screen={bit} panel_lit={lit} ui_frames={ui_frames} ui_acquired={ui_acquired}",
                elapsed,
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
        if forward_reported && banner.is_none() && Instant::now() >= next_banner_attempt {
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
                let text = String::from_utf8_lossy(&buffer[..count]);
                let first = text.lines().next().unwrap_or("").trim().to_owned();
                if first.starts_with("SSH-") {
                    Some(first)
                } else {
                    Some(format!("unexpected banner: {first}"))
                }
            })();
            if let Some(text) = read {
                println!(
                    "  ssh banner t={:.2}s after {} attempt(s): {text}",
                    elapsed, banner_attempts
                );
                banner = Some(text);
            }
        }

        if last_frame_at.elapsed() >= Duration::from_secs(1) {
            last_frame_at = Instant::now();
            let code = unsafe {
                brighton_session_frame(token, session_frame.as_mut_ptr(), session_frame.len())
            };
            if code == 0 {
                frames_sampled += 1;
                let (nonblack, hash) = frame_stats(&session_frame);
                if nonblack > boot_max_nonblack {
                    boot_max_nonblack = nonblack;
                }
                if hash != boot_last_hash {
                    boot_last_hash = hash;
                    println!(
                        "  session_frame t={:.2}s nonblack={nonblack} of {} (boot_screen={bit})",
                        elapsed,
                        frame_size / 4
                    );
                }
                if nonblack > 0 && !boot_saved && elapsed >= 1.0 {
                    let raw_path = output.join("brighton-session-frame-bgra.raw");
                    if fs::write(&raw_path, &session_frame).is_ok() {
                        println!("  saved session_frame raw BGRA to {}", raw_path.display());
                        boot_saved = true;
                    }
                }
            } else {
                println!("  session_frame error code={code}");
            }
        }

        // Capture real presented GL frames once the boot screen is gone (or
        // whenever the bridge has something newer than what we last read).
        if last_capture_at.elapsed() >= Duration::from_millis(250) {
            last_capture_at = Instant::now();
            match screen.capture() {
                Ok(Some((w, h))) => {
                    ui_acquired += 1;
                    let (nonblack, hash) = frame_stats(screen.pixels());
                    if nonblack > ui_max_nonblack {
                        ui_max_nonblack = nonblack;
                    }
                    ui_last_size = (w, h);
                    if hash != ui_last_hash {
                        ui_last_hash = hash;
                        ui_changes += 1;
                        println!(
                            "  GL frame t={:.2}s {w}x{h} nonblack={nonblack} of {}",
                            elapsed,
                            w * h
                        );
                        let raw_path = output.join("brighton-ui-frame.rgba");
                        let _ = fs::write(&raw_path, screen.pixels());
                        let ppm_path = output.join("brighton-ui-frame.ppm");
                        if let Err(error) = write_ppm(&ppm_path, w as usize, h as usize, screen.pixels()) {
                            println!("  could not write {}: {error}", ppm_path.display());
                        }
                    }
                    last_ui_at = Instant::now();
                }
                Ok(None) => {
                    ui_busy += 1;
                }
                Err(status) => {
                    if status == -2 {
                        ui_stale += 1;
                    } else {
                        if ui_errors == 0 || status != last_acquire_status {
                            println!("  GL acquire failed with {status} at t={elapsed:.2}s");
                        }
                        ui_errors += 1;
                    }
                    last_acquire_status = status;
                }
            }
            if last_ui_at.elapsed() >= Duration::from_secs(10) && effective_mode == 2 {
                println!(
                    "  no GL frame acquired for {:.1}s (acquire attempts: busy={ui_busy} stale={ui_stale} errors={ui_errors})",
                    last_ui_at.elapsed().as_secs_f64()
                );
                last_ui_at = Instant::now();
            }
        }
    }

    if final_state == BRIGHTON_IOS_RUNNING {
        println!("window elapsed while still RUNNING");
        let mut bit = -1i32;
        let mut lit = -1i32;
        unsafe {
            brighton_session_boot_screen(token, &mut bit);
            brighton_session_panel_lit(token, &mut lit);
        }
        boot_showing = bit;
        panel_lit = lit;
        println!("  final boot_screen={bit} panel_lit={lit}");
    }
    let messages = drain_messages(token);
    if !messages.is_empty() {
        for line in messages.lines() {
            println!("  {line}");
        }
    }

    // One last chance at a UI frame before stopping.
    for _ in 0..8 {
        if screen.capture().is_ok_and(|frame| frame.is_some()) {
            ui_acquired += 1;
            let (nonblack, hash) = frame_stats(screen.pixels());
            if nonblack > ui_max_nonblack {
                ui_max_nonblack = nonblack;
            }
            ui_last_size = screen.size();
            if hash != ui_last_hash {
                ui_changes += 1;
                let _ = fs::write(output.join("brighton-ui-frame.rgba"), screen.pixels());
                let _ = write_ppm(
                    &output.join("brighton-ui-frame.ppm"),
                    ui_last_size.0 as usize,
                    ui_last_size.1 as usize,
                    screen.pixels(),
                );
            }
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }

    println!(
        "session_frame samples={frames_sampled} max_nonblack={boot_max_nonblack} of {}",
        frame_size / 4
    );
    println!(
        "GL frames acquired={ui_acquired} changes={ui_changes} max_nonblack={ui_max_nonblack} last={}x{} busy={ui_busy} stale={ui_stale} errors={ui_errors}",
        ui_last_size.0, ui_last_size.1
    );
    println!("final boot_screen={boot_showing} panel_lit={panel_lit}");
    println!("forward opened={forward_reported} bound={forward_bound}");
    match &banner {
        Some(text) => println!("ssh banner={text} attempts={banner_attempts}"),
        None => println!("ssh banner=<none> attempts={banner_attempts}"),
    }
    let error_message = c_error(token);
    if !error_message.is_empty() {
        println!("session error: {error_message}");
    }
    print_gl_stats(token);

    let stop_started = Instant::now();
    let stop_code = brighton_session_stop(token);
    println!("stop code={stop_code} joined in {:?}", stop_started.elapsed());
    let final_messages = drain_messages(token);
    if !final_messages.is_empty() {
        for line in final_messages.lines() {
            println!("  {line}");
        }
    }
    let destroy_code = brighton_session_destroy(token);
    println!("destroy code={destroy_code}");
    screen.close();
}
