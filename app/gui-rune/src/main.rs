//! Brighton console rebuilt in Rune (anomalyco/rune) — real guest spike.
//!
//! Mirrors the Flutter desktop console: the classic iPod touch frame, the iOS setup
//! flow (preparing the guest through `scripts/prepare_ios.py`, with progress and Logs),
//! and the running console backed by the real `brighton-desktop.exe` runtime:
//! dimensioned RGBA frames from stdout become a Rune `Pixels` texture, touch and
//! hardware buttons go back on stdin.
//!
//! Window:  cargo run
//! Tests:   cargo test

#![forbid(unsafe_code)]

use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStderr, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use rune::tok::{self, motion};
use rune::{
    AppSpec, Color, Cx, Drag, El, Gradient, Phase, Pixels, ScrollSpec, TextStyle, Tx, Waker, col,
    el, row, text,
};

const PI: f32 = std::f32::consts::PI;

const FONTS: &[&[u8]] = &[
    include_bytes!("../assets/Rubik.ttf"),
    include_bytes!("../assets/JetBrainsMono.ttf"),
];
const LOGO_PNG: &[u8] = include_bytes!("../assets/brighton.png");

const GUEST_BUILD: &str = "10B500";
const GUEST_W: f32 = 640.0;
const GUEST_H: f32 = 960.0;

// Wire events: 0 touch down, 1 touch move, 2 touch up, 3 home, 4 sleep, 5 vol+, 6 vol-.
const EVENT_TOUCH_DOWN: u8 = 0;
const EVENT_TOUCH_MOVE: u8 = 1;
const EVENT_TOUCH_UP: u8 = 2;
const EVENT_HOME: u8 = 3;
const EVENT_SLEEP: u8 = 4;
const EVENT_VOL_UP: u8 = 5;
const EVENT_VOL_DOWN: u8 = 6;

// Device frame geometry (from the Flutter desktop_frame.dart, iPod touch 4: 58.9 x 111).
const FRAME_SCALE: f32 = 5.5;
const FRAME_W: f32 = 66.9 * FRAME_SCALE;
const FRAME_H: f32 = 112.4 * FRAME_SCALE;
const BODY_X: f32 = 4.0 * FRAME_SCALE;
const BODY_Y: f32 = 1.4 * FRAME_SCALE;
const BODY_W: f32 = 58.9 * FRAME_SCALE;
const BODY_H: f32 = 111.0 * FRAME_SCALE;
const BODY_R: f32 = 8.6 * FRAME_SCALE;
const SCREEN_W: f32 = 49.4 * FRAME_SCALE;
const SCREEN_H: f32 = SCREEN_W * GUEST_H / GUEST_W;
const SCREEN_X: f32 = (4.0 + (58.9 - 49.4) / 2.0) * FRAME_SCALE;
const SCREEN_Y: f32 = (1.4 + 18.4) * FRAME_SCALE;
const HOME_CX: f32 = (4.0 + 58.9 / 2.0) * FRAME_SCALE;
const HOME_CY: f32 = (1.4 + (18.4 + 49.4 * 960.0 / 640.0 + 111.0) / 2.0) * FRAME_SCALE;

#[derive(Default)]
struct Shared {
    version: u64,
    frame: Option<Pixels>,
    frame_count: u64,
    endpoint: Option<u16>,
    perf: Option<(f32, f32)>,
    running: bool,
    busy: bool,
    preparing: bool,
    downloading: bool,
    disk_ready: bool,
    error: Option<String>,
    logs: Vec<String>,
    stdin: Option<ChildStdin>,
    child: Option<Child>,
    generation: u64,
    /// Every input packet handed to the runtime; kept for tests and debugging.
    sent: Vec<[u8; 5]>,
}

struct State {
    shared: Arc<Mutex<Shared>>,
    perf: bool,
    logs_open: bool,
    logo: Option<Pixels>,
    waker: Option<Waker>,
    seen_version: u64,
    data_root: String,
    guest_dir: String,
}

/// Runtime directory holding `brighton-desktop.exe`, `BrightonIOSPrep.exe` and scripts.
fn runtime_dir() -> PathBuf {
    if let Ok(value) = std::env::var("BRIGHTON_RUNTIME")
        && !value.trim().is_empty()
    {
        return PathBuf::from(value);
    }
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        if dir.join("brighton-desktop.exe").is_file() {
            return dir.to_path_buf();
        }
        let bundled = dir.join("runtime");
        if bundled.join("brighton-desktop.exe").is_file() {
            return bundled;
        }
    }
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("build")
        .join("windows")
        .join("bin")
}

fn data_root() -> String {
    if let Ok(value) = std::env::var("BRIGHTON_DATA_DIR")
        && !value.trim().is_empty()
    {
        return value;
    }
    if let Ok(local) = std::env::var("LOCALAPPDATA") {
        return format!("{local}\\brighton\\guests");
    }
    r"D:\dev\brighton-data\guests".to_string()
}

fn guest_dir(root: &str) -> String {
    format!("{root}\\{GUEST_BUILD}")
}

fn has_guest_files(dir: &str) -> bool {
    let dir = Path::new(dir);
    ["kernel.macho", "tree.bin", "disk.hfs"]
        .iter()
        .all(|name| dir.join(name).is_file())
}

fn init() -> State {
    let logo = rune::image::png_rgba_bytes(LOGO_PNG)
        .and_then(|(w, h, rgba)| (w > 0 && h > 0).then(|| Pixels::from_rgba(w, h, rgba)));
    let root = data_root();
    let dir = guest_dir(&root);
    let ready = has_guest_files(&dir);
    let mut shared = Shared::default();
    shared.disk_ready = ready;
    State {
        shared: Arc::new(Mutex::new(shared)),
        perf: false,
        logs_open: false,
        logo,
        waker: None,
        seen_version: 0,
        data_root: root,
        guest_dir: dir,
    }
}

fn rgb(r: u8, g: u8, b: u8) -> Color {
    Color::srgba_u8(r, g, b, 255)
}

fn rgba(r: u8, g: u8, b: u8, a: u8) -> Color {
    Color::srgba_u8(r, g, b, a)
}

// Warm Material-3-ish dark palette derived from seed #ffa45c / surface #19120e.
struct Paint {
    surface: Color,
    primary_container: Color,
    card: Color,
    card_border: Color,
    text: Color,
    text_secondary: Color,
    accent: Color,
    accent_soft: Color,
    on_accent: Color,
    tonal: Color,
    tonal_text: Color,
    hover: Color,
    press: Color,
    hair: Color,
}

fn paint() -> Paint {
    Paint {
        surface: rgb(25, 18, 14),
        primary_container: rgb(74, 42, 21),
        card: rgba(40, 29, 23, 232),
        card_border: rgba(96, 78, 66, 130),
        text: rgb(242, 223, 211),
        text_secondary: rgb(216, 194, 179),
        accent: rgb(255, 183, 126),
        accent_soft: rgba(255, 183, 126, 36),
        on_accent: rgb(72, 33, 5),
        tonal: rgb(58, 42, 32),
        tonal_text: rgb(255, 216, 184),
        hover: rgba(255, 255, 255, 16),
        press: rgba(255, 255, 255, 30),
        hair: rgba(255, 255, 255, 20),
    }
}

fn label(s: &str, size: f32, weight: f32, color: Color) -> El {
    text(s).font(TextStyle::new(size, weight)).color(color)
}

fn mono(s: &str, size: f32, weight: f32, color: Color) -> El {
    text(s).font(TextStyle::new(size, weight).mono()).color(color)
}

fn short_log(line: &str, max: usize) -> String {
    let clean: String = line.chars().filter(|c| !c.is_control()).collect();
    if clean.chars().count() <= max {
        clean
    } else {
        let mut out: String = clean.chars().take(max.saturating_sub(1)).collect();
        out.push('…');
        out
    }
}

fn push_log(sh: &mut Shared, line: impl Into<String>) {
    sh.logs.push(line.into());
    if sh.logs.len() > 800 {
        sh.logs.remove(0);
    }
}

// ---------------------------------------------------------------- wire codecs

fn encode_input(kind: u8, x: u16, y: u16) -> [u8; 5] {
    let bx = x.to_le_bytes();
    let by = y.to_le_bytes();
    [kind, bx[0], bx[1], by[0], by[1]]
}

fn map_touch(x: f32, y: f32, w: f32, h: f32) -> (u16, u16) {
    let w = if w > 0.0 { w } else { 1.0 };
    let h = if h > 0.0 { h } else { 1.0 };
    let px = (x / w).clamp(0.0, 0.999) * GUEST_W;
    let py = (y / h).clamp(0.0, 0.999) * GUEST_H;
    (px as u16, py as u16)
}

fn send_input(shared: &Arc<Mutex<Shared>>, kind: u8, x: u16, y: u16) {
    let packet = encode_input(kind, x, y);
    let mut sh = shared.lock().unwrap();
    sh.sent.push(packet);
    if sh.sent.len() > 256 {
        sh.sent.remove(0);
    }
    if let Some(stdin) = sh.stdin.as_mut() {
        let _ = stdin.write_all(&packet);
        let _ = stdin.flush();
    }
}

fn send_key(shared: &Arc<Mutex<Shared>>, kind: u8) {
    send_input(shared, kind, 1, 0);
    send_input(shared, kind, 0, 0);
}

fn hidden_console(cmd: &mut Command) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    #[cfg(not(windows))]
    let _ = cmd;
}

// -------------------------------------------------------------- install flow

fn begin_flow(shared: &Arc<Mutex<Shared>>, waker: Waker, root: String, dir: String) {
    let ready = has_guest_files(&dir);
    {
        let mut sh = shared.lock().unwrap();
        if sh.busy || sh.running {
            return;
        }
        sh.disk_ready = ready;
        sh.version += 1;
    }
    if ready {
        start_session(shared, waker, dir);
    } else {
        start_prepare(shared, waker, root, dir);
    }
}

/// Runs the same preparation the Flutter console runs:
/// `prepare_ios.py --download <build> --cache ... --executable BrightonIOSPrep.exe`.
fn start_prepare(shared: &Arc<Mutex<Shared>>, waker: Waker, root: String, dir: String) {
    {
        let mut sh = shared.lock().unwrap();
        if sh.busy || sh.running {
            return;
        }
        sh.busy = true;
        sh.preparing = true;
        sh.downloading = false;
        sh.error = None;
        sh.logs.clear();
        sh.version += 1;
    }
    waker();

    let runtime = runtime_dir();
    let script = runtime.join("scripts").join("prepare_ios.py");
    let prep = runtime.join("BrightonIOSPrep.exe");
    let resources = runtime.join("ios-tools").join("prebuilt");
    let cache = Path::new(&root).join("firmware");
    let cydia = std::env::var("BRIGHTON_CYDIA_CACHE")
        .unwrap_or_else(|_| Path::new(&root).join("cydia").to_string_lossy().into_owned());

    let mut cmd = if let Ok(python) = std::env::var("BRIGHTON_PYTHON") {
        Command::new(python)
    } else if cfg!(windows) {
        let mut c = Command::new("py");
        c.arg("-3");
        c
    } else {
        Command::new("python3")
    };
    cmd.arg("-B")
        .arg(&script)
        .arg("--download")
        .arg(GUEST_BUILD)
        .arg("--cache")
        .arg(&cache)
        .arg("--executable")
        .arg(&prep)
        .arg("--resources")
        .arg(&resources)
        .arg(&dir)
        .env("BRIGHTON_CYDIA_CACHE", cydia)
        .env("PYTHONUTF8", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    hidden_console(&mut cmd);

    match cmd.spawn() {
        Ok(mut child) => {
            let stdout = child.stdout.take();
            let stderr = child.stderr.take();
            if let Some(out) = stdout {
                spawn_prep_stdout(shared.clone(), waker.clone(), out);
            }
            if let Some(err) = stderr {
                spawn_prep_stderr(shared.clone(), waker.clone(), err);
            }
            spawn_prep_wait(shared.clone(), waker.clone(), child, dir);
        }
        Err(error) => {
            let mut sh = shared.lock().unwrap();
            sh.busy = false;
            sh.preparing = false;
            sh.downloading = false;
            sh.error = Some(format!("cannot start prepare_ios.py: {error}"));
            sh.version += 1;
            drop(sh);
            waker();
        }
    }
}

fn spawn_prep_stdout(shared: Arc<Mutex<Shared>>, waker: Waker, out: ChildStdout) {
    std::thread::spawn(move || {
        let reader = BufReader::new(out);
        for line in reader.lines().map_while(Result::ok) {
            let mut changed = false;
            match line.trim() {
                "brighton-prepare download" => {
                    let mut sh = shared.lock().unwrap();
                    sh.downloading = true;
                    sh.version += 1;
                    changed = true;
                }
                "brighton-prepare disk" => {
                    let mut sh = shared.lock().unwrap();
                    sh.downloading = false;
                    sh.version += 1;
                    changed = true;
                }
                other => {
                    if !other.is_empty() {
                        let mut sh = shared.lock().unwrap();
                        push_log(&mut sh, other.to_string());
                        sh.version += 1;
                        changed = true;
                    }
                }
            }
            if changed {
                waker();
            }
        }
    });
}

fn spawn_prep_stderr(shared: Arc<Mutex<Shared>>, waker: Waker, err: ChildStderr) {
    std::thread::spawn(move || {
        let reader = BufReader::new(err);
        for line in reader.lines().map_while(Result::ok) {
            if line.trim().is_empty() {
                continue;
            }
            {
                let mut sh = shared.lock().unwrap();
                push_log(&mut sh, line);
                sh.version += 1;
            }
            waker();
        }
    });
}

fn spawn_prep_wait(
    shared: Arc<Mutex<Shared>>,
    waker: Waker,
    mut child: Child,
    dir: String,
) {
    std::thread::spawn(move || {
        let status = child.wait();
        let ok = matches!(&status, Ok(s) if s.success());
        let ready = ok && has_guest_files(&dir);
        {
            let mut sh = shared.lock().unwrap();
            sh.preparing = false;
            sh.busy = false;
            sh.downloading = false;
            if ready {
                sh.disk_ready = true;
                push_log(&mut sh, "[brighton] guest disk ready");
            } else if ok {
                sh.disk_ready = false;
                sh.error = Some("preparation finished without guest files".into());
            } else {
                sh.error = Some(match &status {
                    Ok(s) => format!("BrightonIOSPrep exited with {}", s),
                    Err(e) => format!("BrightonIOSPrep failed: {e}"),
                });
            }
            sh.version += 1;
        }
        waker();
        if ready {
            start_session(&shared, waker, dir);
        }
    });
}

// ------------------------------------------------------------ emulator bridge

fn start_session(shared: &Arc<Mutex<Shared>>, waker: Waker, dir: String) {
    let session = {
        let mut sh = shared.lock().unwrap();
        if sh.busy || sh.running {
            return;
        }
        if let Some(child) = sh.child.as_mut() {
            let _ = child.kill();
            let _ = child.wait();
        }
        sh.child = None;
        sh.stdin = None;
        sh.generation += 1;
        let session = sh.generation;
        sh.frame = None;
        sh.frame_count = 0;
        sh.endpoint = None;
        sh.perf = None;
        sh.error = None;
        sh.logs.clear();
        sh.sent.clear();
        sh.busy = true;
        sh.version += 1;
        session
    };
    waker();

    let runtime = runtime_dir();
    let exe = runtime.join("brighton-desktop.exe");
    let kernel = Path::new(&dir).join("kernel.macho");
    let tree = Path::new(&dir).join("tree.bin");
    let disk = Path::new(&dir).join("disk.hfs");
    let netd = runtime.join("ios-tools").join("prebuilt").join("brighton_netd_desktop.bin");
    let mut cmd = Command::new(&exe);
    cmd.arg(&kernel).arg(&tree).arg(&disk);
    if netd.is_file() {
        cmd.arg(&netd);
    }
    cmd.env("BRIGHTON_DESKTOP_FRAMES", "1")
        .env("BRIGHTON_DESKTOP_PERFORMANCE", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    hidden_console(&mut cmd);

    match cmd.spawn() {
        Ok(mut child) => {
            let stdin = child.stdin.take();
            let stdout = child.stdout.take();
            let stderr = child.stderr.take();
            let accepted = {
                let mut sh = shared.lock().unwrap();
                if sh.generation == session {
                    sh.stdin = stdin;
                    sh.child = Some(child);
                    sh.running = true;
                    sh.busy = false;
                    sh.version += 1;
                    true
                } else {
                    false
                }
            };
            if !accepted {
                if let Some(mut child) = shared.lock().unwrap().child.take() {
                    let _ = child.kill();
                    let _ = child.wait();
                }
                return;
            }
            if let Some(out) = stdout {
                spawn_stdout_reader(shared.clone(), waker.clone(), session, out);
            }
            if let Some(err) = stderr {
                spawn_stderr_reader(shared.clone(), waker.clone(), session, err);
            }
            spawn_monitor(shared.clone(), waker.clone(), session);
            waker();
        }
        Err(error) => {
            let mut sh = shared.lock().unwrap();
            if sh.generation == session {
                sh.busy = false;
                sh.running = false;
                sh.error = Some(format!("cannot start brighton-desktop: {error}"));
                sh.version += 1;
            }
            drop(sh);
            waker();
        }
    }
}

fn stop_session(shared: &Arc<Mutex<Shared>>) {
    let mut sh = shared.lock().unwrap();
    if !sh.running || sh.busy {
        return;
    }
    // Closing stdin asks brighton-desktop to shut the guest down cleanly.
    sh.stdin.take();
    sh.busy = true;
    sh.version += 1;
}

fn spawn_stdout_reader(shared: Arc<Mutex<Shared>>, waker: Waker, session: u64, mut out: ChildStdout) {
    std::thread::spawn(move || {
        let mut head = [0u8; 6];
        if out.read_exact(&mut head).is_err() {
            return;
        }
        let endpoint = u16::from_le_bytes([head[0], head[1]]);
        if &head[2..6] != b"BW\x02\x00" {
            let mut sh = shared.lock().unwrap();
            if sh.generation == session {
                sh.error = Some("runtime does not speak dimensioned frames".into());
                sh.version += 1;
            }
            drop(sh);
            waker();
            return;
        }
        {
            let mut sh = shared.lock().unwrap();
            if sh.generation != session {
                return;
            }
            sh.endpoint = Some(endpoint);
            sh.version += 1;
        }
        waker();
        loop {
            let mut hdr = [0u8; 4];
            if out.read_exact(&mut hdr).is_err() {
                break;
            }
            let width = u16::from_le_bytes([hdr[0], hdr[1]]);
            let height = u16::from_le_bytes([hdr[2], hdr[3]]);
            if width == 0xFFFF || width == 0xFFFE {
                // clipboard text / install answer
                let mut skip = vec![0u8; height as usize];
                if out.read_exact(&mut skip).is_err() {
                    break;
                }
                continue;
            }
            if width == 0 || height == 0 || width > 4096 || height > 4096 {
                break;
            }
            let mut pixels = vec![0u8; width as usize * height as usize * 4];
            if out.read_exact(&mut pixels).is_err() {
                break;
            }
            let frame = Pixels::from_rgba(width as u32, height as u32, pixels);
            {
                let mut sh = shared.lock().unwrap();
                if sh.generation != session {
                    break;
                }
                sh.frame = Some(frame);
                sh.frame_count += 1;
                sh.version += 1;
            }
            waker();
        }
    });
}

fn spawn_stderr_reader(shared: Arc<Mutex<Shared>>, waker: Waker, session: u64, err: ChildStderr) {
    std::thread::spawn(move || {
        let mut reader = BufReader::new(err);
        let mut line = String::new();
        loop {
            line.clear();
            let n = match reader.read_line(&mut line) {
                Ok(n) => n,
                Err(_) => break,
            };
            if n == 0 {
                break;
            }
            let clean = line.trim_end_matches(['\r', '\n']);
            if let Some(rest) = clean.strip_prefix("brighton-performance ") {
                let mut parts = rest.split_whitespace();
                if let (Some(mips), Some(cpu)) = (parts.next(), parts.next()) {
                    if let (Ok(mips), Ok(cpu)) = (mips.parse::<f32>(), cpu.parse::<f32>()) {
                        let mut sh = shared.lock().unwrap();
                        if sh.generation != session {
                            break;
                        }
                        sh.perf = Some((mips, cpu));
                        sh.version += 1;
                        drop(sh);
                        waker();
                    }
                }
                continue;
            }
            if !clean.is_empty() {
                let mut sh = shared.lock().unwrap();
                if sh.generation != session {
                    break;
                }
                push_log(&mut sh, clean.to_string());
                sh.version += 1;
                drop(sh);
                waker();
            }
        }
    });
}

fn spawn_monitor(shared: Arc<Mutex<Shared>>, waker: Waker, session: u64) {
    std::thread::spawn(move || loop {
        std::thread::sleep(Duration::from_millis(120));
        let status = {
            let mut sh = shared.lock().unwrap();
            if sh.generation != session {
                break;
            }
            sh.child.as_mut().and_then(|child| child.try_wait().ok().flatten())
        };
        if let Some(status) = status {
            let mut sh = shared.lock().unwrap();
            if sh.generation != session {
                break;
            }
            sh.child = None;
            sh.stdin = None;
            sh.running = false;
            sh.busy = false;
            sh.frame = None;
            sh.frame_count = 0;
            sh.endpoint = None;
            sh.perf = None;
            push_log(&mut sh, format!("[brighton] guest {status}"));
            if !status.success() {
                sh.error = Some(format!("guest exited ({status})"));
            }
            sh.version += 1;
            drop(sh);
            waker();
            break;
        }
    });
}

// ------------------------------------------------------------------- widgets

fn base_card(p: &Paint) -> El {
    col().key("console-card")
        .w_full()
        .padding(20.0)
        .gap(16.0)
        .radius(32.0)
        .fill(p.card)
        .border(1.0, p.card_border)
        .shadow(16.0, 40.0, rgba(0, 0, 0, 120))
        .shadow(2.0, 6.0, rgba(0, 0, 0, 80))
}

fn wordmark(s: &State) -> El {
    let mut r = row().key("wordmark").gap(12.0).items_center();
    if let Some(logo) = s.logo.clone() {
        r = r.child(
            el().key("logo")
                .size(54.0, 54.0)
                .radius(15.0)
                .pixels(&logo)
                .shadow(4.0, 12.0, rgba(0, 0, 0, 110)),
        );
    }
    r.child(
        col().gap(1.0)
            .child(
                text("brighton")
                    .font(TextStyle::new(31.0, 560.0).tracking(-0.62))
                    .text_gradient(Gradient::vertical(rgb(255, 194, 122), rgb(255, 138, 31))),
            )
            .child(label("by sqmrak :3", 12.0, 600.0, rgba(208, 208, 208, 200))),
    )
}

fn badge(glyph: &str, size: f32, bg: Color, fg: Color, font_size: f32) -> El {
    el().key("badge")
        .size(size, size)
        .radius(size * 0.28)
        .fill(bg)
        .center()
        .child(label(glyph, font_size, 650.0, fg))
}

fn round_button(
    key: &str,
    glyph: &str,
    tip: &str,
    p: &Paint,
    shared: &Arc<Mutex<Shared>>,
    kind: u8,
) -> El {
    let shared = shared.clone();
    el().key(key)
        .role("button")
        .label(tip)
        .focusable(true)
        .size(46.0, 46.0)
        .radius(23.0)
        .fill(p.tonal)
        .center()
        .hover(p.hover)
        .press(p.press)
        .motion(motion::SNAPPY)
        .on_press(move |_s: &mut State| send_key(&shared, kind))
        .child(label(glyph, 18.0, 600.0, p.tonal_text))
}

fn progress_bar(fraction: f32, p: &Paint) -> El {
    let f = fraction.clamp(0.02, 1.0);
    row().key("progress")
        .w_full()
        .h(8.0)
        .radius(4.0)
        .clip_rounded(4.0)
        .fill(rgb(73, 53, 40))
        .child(el().grow(f).h_full().fill(p.accent))
        .child(el().grow(1.0 - f).h_full().fill(Color::TRANSPARENT))
}

struct Snapshot {
    frame: Option<Pixels>,
    endpoint: Option<u16>,
    running: bool,
    busy: bool,
    downloading: bool,
    disk_ready: bool,
    error: Option<String>,
    logs: Vec<String>,
    perf: Option<(f32, f32)>,
}

fn snapshot(s: &State) -> Snapshot {
    let sh = s.shared.lock().unwrap();
    Snapshot {
        frame: sh.frame.clone(),
        endpoint: sh.endpoint,
        running: sh.running,
        busy: sh.busy,
        downloading: sh.downloading,
        disk_ready: sh.disk_ready,
        error: sh.error.clone(),
        logs: sh.logs.clone(),
        perf: sh.perf,
    }
}

/// Real guest framebuffer drawn into the panel; maps pointer gestures to panel touches.
fn guest_screen(s: &State, frame: Pixels) -> El {
    let shared = s.shared.clone();
    el().key("guest-screen")
        .size(SCREEN_W, SCREEN_H)
        .clip_rounded(2.0)
        .fill(rgb(0, 0, 0))
        .child(el().size(SCREEN_W, SCREEN_H).pixels(&frame))
        .on_drag(move |_s: &mut State, d: &mut Drag, _tx: &mut Tx| {
            let kind = match d.phase {
                Phase::Down => EVENT_TOUCH_DOWN,
                Phase::Move => EVENT_TOUCH_MOVE,
                Phase::Up => EVENT_TOUCH_UP,
            };
            let (x, y) = map_touch(d.x, d.y, d.w, d.h);
            send_input(&shared, kind, x, y);
        })
        .drag_threshold(0.0)
        .touch_drags_at_once()
}

/// Empty black panel before the first guest frame, as in the Flutter console.
fn boot_screen() -> El {
    el().key("guest-screen")
        .size(SCREEN_W, SCREEN_H)
        .clip_rounded(2.0)
        .fill(rgb(0, 0, 0))
}

/// Classic iPod touch body, matching the Flutter `_DeviceBody` painter.
fn phone(s: &State, snap: &Snapshot) -> El {
    let screen = if let Some(frame) = snap.frame.clone() {
        guest_screen(s, frame)
    } else {
        boot_screen()
    };

    // Home button: ring, glass face and the small rounded-square glyph.
    let home = el().key("home-face")
        .role("button")
        .label("Home button")
        .focusable(true)
        .absolute(HOME_CX - 32.0, HOME_CY - 32.0)
        .size(64.0, 64.0)
        .center()
        .on_press(|s: &mut State| send_key(&s.shared, EVENT_HOME))
        .child(
            el().size(2.0 * 5.3 * FRAME_SCALE, 2.0 * 5.3 * FRAME_SCALE)
                .radius(5.3 * FRAME_SCALE)
                .fill(rgb(66, 70, 77))
                .center()
                .child(
                    el().size(2.0 * 4.95 * FRAME_SCALE, 2.0 * 4.95 * FRAME_SCALE)
                        .radius(4.95 * FRAME_SCALE)
                        .gradient(rgb(8, 9, 11), rgb(34, 37, 43))
                        .center()
                        .child(
                            el().size(3.6 * FRAME_SCALE, 3.6 * FRAME_SCALE)
                                .radius(0.65 * FRAME_SCALE)
                                .border(0.35 * FRAME_SCALE, rgb(157, 161, 168)),
                        ),
                ),
        );

    let volume = |key: &str, tip: &str, y: f32, kind: u8| -> El {
        el().key(key)
            .role("button")
            .label(tip)
            .focusable(true)
            .absolute(2.0, y - 5.0)
            .size(34.0, 43.0)
            .on_press(move |s: &mut State| send_key(&s.shared, kind))
            .child(
                el().absolute(12.85, 5.0)
                    .size(2.8 * FRAME_SCALE, 6.0 * FRAME_SCALE)
                    .radius(1.0 * FRAME_SCALE)
                    .linear_gradient(PI, [
                        (0.0, rgb(230, 233, 237)),
                        (0.5, rgb(155, 162, 172)),
                        (1.0, rgb(74, 79, 87)),
                    ]),
            )
    };

    el().key("phone-frame")
        .size(FRAME_W, FRAME_H)
        // Sleep / wake button on the top edge.
        .child(
            el().key("sleep-button")
                .role("button")
                .label("Sleep / wake")
                .focusable(true)
                .absolute((37.0 + 4.0 - 2.0) * FRAME_SCALE, 0.0)
                .size(14.0 * FRAME_SCALE, 7.4 * FRAME_SCALE)
                .on_press(|s: &mut State| send_key(&s.shared, EVENT_SLEEP))
                .child(
                    el().absolute(2.0 * FRAME_SCALE, 0.0)
                        .size(10.0 * FRAME_SCALE, 2.4 * FRAME_SCALE)
                        .radius(0.6 * FRAME_SCALE)
                        .linear_gradient(PI / 2.0, [
                            (0.0, rgb(115, 119, 124)),
                            (0.5, rgb(230, 233, 237)),
                            (1.0, rgb(86, 91, 98)),
                        ]),
                ),
        )
        // Volume rockers on the left edge.
        .child(volume("phone-vol-up", "Volume up", (29.0 + 1.4) * FRAME_SCALE, EVENT_VOL_UP))
        .child(volume("phone-vol-down", "Volume down", (40.0 + 1.4) * FRAME_SCALE, EVENT_VOL_DOWN))
        // Body: chrome rim, dark seam, front glass.
        .child(
            el().key("phone-body")
                .absolute(BODY_X, BODY_Y)
                .size(BODY_W, BODY_H)
                .radius(BODY_R)
                .linear_gradient(3.0 * PI / 4.0, [
                    (0.0, rgb(244, 245, 247)),
                    (0.22, rgb(117, 124, 133)),
                    (0.48, rgb(225, 228, 232)),
                    (0.74, rgb(77, 83, 92)),
                    (1.0, rgb(215, 218, 222)),
                ])
                .child(
                    el().absolute(0.8 * FRAME_SCALE, 0.8 * FRAME_SCALE)
                        .size((58.9 - 1.6) * FRAME_SCALE, (111.0 - 1.6) * FRAME_SCALE)
                        .radius((8.6 - 0.8) * FRAME_SCALE)
                        .fill(rgb(5, 6, 8))
                        .child(
                            el().absolute(0.6 * FRAME_SCALE, 0.6 * FRAME_SCALE)
                                .size((58.9 - 2.8) * FRAME_SCALE, (111.0 - 2.8) * FRAME_SCALE)
                                .radius((8.6 - 1.4) * FRAME_SCALE)
                                .gradient(rgb(36, 38, 42), rgb(1, 2, 3)),
                        ),
                ),
        )
        // Front camera.
        .child(
            el().absolute((4.0 + 58.9 / 2.0 - 1.15) * FRAME_SCALE, (1.4 + 9.0 - 1.15) * FRAME_SCALE)
                .size(2.3 * FRAME_SCALE, 2.3 * FRAME_SCALE)
                .radius(1.15 * FRAME_SCALE)
                .fill(rgb(59, 63, 71))
                .center()
                .child(
                    el().size(1.6 * FRAME_SCALE, 1.6 * FRAME_SCALE)
                        .radius(0.8 * FRAME_SCALE)
                        .fill(rgb(5, 8, 16))
                        .child(
                            el().absolute(0.25 * FRAME_SCALE, 0.35 * FRAME_SCALE)
                                .size(0.5 * FRAME_SCALE, 0.5 * FRAME_SCALE)
                                .radius(0.25 * FRAME_SCALE)
                                .fill(rgb(37, 62, 96)),
                        ),
                ),
        )
        // Screen panel.
        .child(el().absolute(SCREEN_X, SCREEN_Y).child(screen))
        // Home button.
        .child(home)
}

// --------------------------------------------------------------- console card

fn dropdown(p: &Paint) -> El {
    col().key("guest-picker")
        .w_full()
        .gap(2.0)
        .px(16.0)
        .py(9.0)
        .radius(20.0)
        .fill(rgb(47, 41, 36))
        .border(1.0, rgba(255, 255, 255, 10))
        .child(label("Guest systems", 10.5, 500.0, p.text_secondary))
        .child(
            row().w_full().items_center().justify_between()
                .child(label("iOS 6.1.6 · 10B500", 14.5, 600.0, p.text))
                .child(label("▾", 13.0, 600.0, p.text_secondary)),
        )
}

fn setup_heading(desc: &str, p: &Paint) -> El {
    col().key("setup-heading")
        .w_full()
        .gap(10.0)
        .child(
            row().items_center().gap(12.0)
                .child(
                    el().size(42.0, 42.0)
                        .radius(13.0)
                        .fill(rgb(107, 60, 27))
                        .center()
                        .child(label("↓", 21.0, 700.0, rgb(255, 236, 220))),
                )
                .child(label("iOS setup", 20.0, 650.0, p.text)),
        )
        .child(label(desc, 13.5, 450.0, p.text_secondary))
}

fn info_row(ready: bool, p: &Paint) -> El {
    row().key("disk-info")
        .w_full()
        .items_center()
        .gap(12.0)
        .child(
            el().size(42.0, 42.0)
                .radius(21.0)
                .fill(p.accent_soft)
                .center()
                .child(label(if ready { "✓" } else { "!" }, 17.0, 700.0, p.accent)),
        )
        .child(
            col().grow(1.0).gap(2.0)
                .child(label(if ready { "Ready to start" } else { "Disk not prepared" }, 15.5, 600.0, p.text))
                .child(label("640 × 960 · armv7", 12.5, 450.0, p.text_secondary)),
        )
}

fn logs_button(p: &Paint) -> El {
    row().key("logs-button")
        .role("button")
        .label("Logs")
        .focusable(true)
        .w_full()
        .h(34.0)
        .radius(17.0)
        .justify_center()
        .items_center()
        .gap(8.0)
        .hover(p.hover)
        .press(p.press)
        .on_press(|s: &mut State| s.logs_open = true)
        .child(label("☰", 13.0, 600.0, p.accent))
        .child(label("Logs", 14.0, 600.0, p.accent))
}

fn start_button(busy: bool, p: &Paint) -> El {
    if busy {
        row().key("action")
            .role("button")
            .label("Start")
            .aria_disabled(true)
            .w_full()
            .h(48.0)
            .radius(24.0)
            .center()
            .gap(10.0)
            .fill(rgb(57, 47, 40))
            .child(label("▶", 11.0, 600.0, rgba(216, 194, 179, 100)))
            .child(label("Start", 15.0, 600.0, rgba(216, 194, 179, 100)))
    } else {
        row().key("action")
            .role("button")
            .label("Start")
            .focusable(true)
            .w_full()
            .h(48.0)
            .radius(24.0)
            .center()
            .gap(10.0)
            .fill(p.accent)
            .hover(rgba(255, 255, 255, 28))
            .press(rgba(0, 0, 0, 22))
            .motion(motion::SNAPPY)
            .on_press(|s: &mut State| {
                if let Some(waker) = s.waker.clone() {
                    begin_flow(
                        &s.shared,
                        waker,
                        s.data_root.clone(),
                        s.guest_dir.clone(),
                    );
                }
            })
            .child(label("▶", 11.0, 700.0, p.on_accent))
            .child(label("Start", 15.0, 650.0, p.on_accent))
    }
}

fn setup_card(snap: &Snapshot, p: &Paint) -> El {
    let busy = snap.busy;
    let mut card = base_card(p);
    if busy {
        card = card.child(progress_bar(if snap.downloading { 0.3 } else { 0.55 }, p));
    }
    if busy || !snap.disk_ready {
        let desc = if busy {
            if snap.downloading { "Downloading firmware" } else { "Preparing disk" }
        } else {
            "Disk not prepared"
        };
        card = card.child(setup_heading(desc, p));
    }
    card = card.child(dropdown(p));
    if !busy {
        card = card.child(info_row(snap.disk_ready, p));
    }
    if busy || snap.error.is_some() {
        card = card.child(logs_button(p));
    }
    card = card.child(start_button(busy, p));
    if let Some(error) = &snap.error {
        card = card.child(label(&short_log(error, 64), 11.5, 500.0, rgb(255, 150, 136)).max_w(360.0));
    }
    card
}

fn perf_block(p: &Paint, perf: Option<(f32, f32)>) -> El {
    let (mips, cpu) = perf.unwrap_or((0.0, 0.0));
    let mips_text = if perf.is_some() { format!("CPU  {mips:.1} MIPS") } else { "CPU  — MIPS".to_string() };
    let cpu_text = if perf.is_some() { format!("host  {cpu:.1}%") } else { "host  —".to_string() };
    col().key("perf")
        .w_full()
        .gap(10.0)
        .padding(14.0)
        .radius(20.0)
        .fill(rgba(0, 0, 0, 50))
        .border(1.0, p.hair)
        .child(
            row().w_full().justify_between().items_center()
                .child(mono(&mips_text, 12.0, 500.0, p.text))
                .child(mono(&cpu_text, 12.0, 500.0, p.accent)),
        )
        .child(progress_bar(if perf.is_some() { (mips / 300.0).clamp(0.02, 1.0) } else { 0.02 }, p))
        .child(
            row().w_full().justify_between().items_center()
                .child(mono("real guest · 640 × 960", 12.0, 500.0, p.text_secondary))
                .child(mono("60 fps", 12.0, 500.0, p.text_secondary)),
        )
}

fn running_card(s: &State, snap: &Snapshot, p: &Paint) -> El {
    let (w, h, k) = (44.0, 26.0, 20.0);
    let inset = (h - k) / 2.0;
    let toggle = el().key("perf-switch")
        .role("switch")
        .label("Performance overlay")
        .checked(s.perf)
        .focusable(true)
        .size(w, h)
        .radius(h / 2.0)
        .fill(if s.perf { p.accent } else { rgb(58, 44, 35) })
        .motion(motion::SNAPPY)
        .on_press(|s: &mut State| s.perf = !s.perf)
        .child(
            el().key("perf-knob")
                .size(k, k)
                .radius(k / 2.0)
                .fill(rgb(255, 250, 244))
                .shadow(1.0, 4.0, rgba(0, 0, 0, 90))
                .absolute(if s.perf { w - k - inset } else { inset }, inset),
        );

    let ssh = match snap.endpoint {
        Some(port) => format!("ssh -p {port} root@127.0.0.1"),
        None => "ssh -p … root@127.0.0.1".to_string(),
    };

    let stop = if snap.busy {
        row().key("action")
            .role("button")
            .label("Stop")
            .w_full()
            .h(48.0)
            .radius(24.0)
            .center()
            .gap(10.0)
            .fill(p.tonal)
            .child(el().size(11.0, 11.0).radius(2.5).fill(p.text_secondary))
            .child(label("Stopping…", 15.0, 600.0, p.text_secondary))
    } else {
        row().key("action")
            .role("button")
            .label("Stop")
            .focusable(true)
            .w_full()
            .h(48.0)
            .radius(24.0)
            .center()
            .gap(10.0)
            .fill(p.tonal)
            .hover(p.hover)
            .press(p.press)
            .motion(motion::SNAPPY)
            .on_press(|s: &mut State| stop_session(&s.shared))
            .child(el().size(11.0, 11.0).radius(2.5).fill(p.tonal_text))
            .child(label("Stop", 15.0, 600.0, p.tonal_text))
    };

    let mut card = base_card(p)
        .child(
            row().w_full().items_center().gap(12.0)
                .child(badge("iOS", 42.0, p.accent_soft, p.accent, 11.0))
                .child(
                    col().grow(1.0).gap(2.0)
                        .child(label("iOS 6.1.6 · 10B500", 16.0, 600.0, p.text))
                        .child(label("iPod touch 4 · 640 × 960 · armv7", 12.5, 450.0, p.text_secondary)),
                ),
        )
        .child(el().w_full().h(1.0).fill(p.hair))
        .child(
            row().w_full().justify_center().gap(10.0)
                .child(round_button("home", "⌂", "Home button", p, &s.shared, EVENT_HOME))
                .child(round_button("sleep", "⏻", "Sleep / wake", p, &s.shared, EVENT_SLEEP))
                .child(round_button("vol-up", "+", "Volume up", p, &s.shared, EVENT_VOL_UP))
                .child(round_button("vol-down", "−", "Volume down", p, &s.shared, EVENT_VOL_DOWN)),
        )
        .child(
            row().key("ssh").w_full().h(44.0).radius(22.0).center().gap(8.0)
                .fill(rgb(31, 22, 17))
                .border(1.0, rgba(96, 78, 66, 110))
                .hover(p.hover)
                .focusable(true)
                .role("button")
                .label("Copy SSH address")
                .child(mono(&ssh, 12.5, 500.0, p.text))
                .child(label("copy", 12.0, 600.0, p.accent)),
        )
        .child(stop)
        .child(
            row().key("perf-row").w_full().items_center().justify_between().gap(12.0)
                .child(
                    col().grow(1.0).gap(2.0)
                        .child(label("Performance overlay", 14.0, 500.0, p.text))
                        .child(label("MIPS and host load from the real session", 11.5, 450.0, p.text_secondary)),
                )
                .child(toggle),
        );
    if s.perf {
        card = card.child(perf_block(p, snap.perf));
    }
    if let Some(error) = &snap.error {
        card = card.child(label(&short_log(error, 64), 11.5, 500.0, rgb(255, 150, 136)).max_w(360.0));
    }
    card
}

fn status_pill(text: &str, p: &Paint) -> El {
    row().key("status-pill")
        .w_full()
        .h(34.0)
        .radius(17.0)
        .center()
        .fill(rgba(62, 53, 46, 225))
        .border(1.0, p.hair)
        .child(label(text, 13.0, 600.0, p.text))
}

fn panel(s: &State, snap: &Snapshot, p: &Paint) -> El {
    let mut panel = col().key("panel")
        .w(400.0)
        .gap(16.0)
        .child(wordmark(s))
        .child(if snap.running { running_card(s, snap, p) } else { setup_card(snap, p) });
    if snap.busy {
        panel = panel.child(status_pill("Operation in progress", p));
    } else if let Some(error) = &snap.error {
        panel = panel.child(status_pill(&short_log(error, 48), p));
    }
    panel
}

fn logs_modal(snap: &Snapshot, p: &Paint) -> El {
    let mut list = col().key("logs-list").w_full().grow(1.0).min_h(0.0).gap(2.0)
        .scroll(ScrollSpec::default());
    if snap.logs.is_empty() {
        list = list.child(mono("(no logs yet)", 11.5, 450.0, p.text_secondary));
    } else {
        for line in &snap.logs {
            list = list.child(mono(&short_log(line, 150), 11.0, 450.0, p.text_secondary).max_w(680.0));
        }
    }
    let card = col().key("logs-dialog")
        .size(760.0, 540.0)
        .padding(20.0)
        .gap(12.0)
        .radius(32.0)
        .fill(rgb(38, 29, 24))
        .border(1.0, p.card_border)
        .shadow(24.0, 60.0, rgba(0, 0, 0, 150))
        .child(
            row().w_full().items_center().justify_between()
                .child(label("Logs", 20.0, 650.0, p.text))
                .child(
                    el().key("logs-close")
                        .role("button")
                        .label("Close logs")
                        .focusable(true)
                        .size(36.0, 36.0)
                        .radius(18.0)
                        .fill(p.tonal)
                        .center()
                        .hover(p.hover)
                        .press(p.press)
                        .on_press(|s: &mut State| s.logs_open = false)
                        .child(label("✕", 14.0, 600.0, p.text)),
                ),
        )
        .child(el().w_full().h(1.0).fill(p.hair))
        .child(list);

    el().key("logs-overlay")
        .absolute(0.0, 0.0)
        .size(1280.0, 760.0)
        .fill(rgba(0, 0, 0, 160))
        .center()
        .child(card)
}

fn top_bar(p: &Paint) -> El {
    row().key("top-bar")
        .w_full()
        .h(56.0)
        .px(28.0)
        .items_center()
        .justify_between()
        .child(label("Brighton console", 13.0, 500.0, p.text_secondary))
        .child(
            row().gap(8.0).items_center()
                .child(badge("?", 36.0, rgba(255, 255, 255, 14), p.text_secondary, 14.0).key("help"))
                .child(badge("⚙", 36.0, rgba(255, 255, 255, 14), p.text_secondary, 15.0).key("settings")),
        )
}

fn view(s: &State, _: &mut Cx<State>) -> El {
    let _ = tok::theme(true);
    let p = paint();
    let snap = snapshot(s);

    let mut root = col().key("window")
        .w_full()
        .h_full()
        .fill(p.surface)
        .linear_gradient(2.25, [
            (0.0, p.primary_container),
            (0.42, rgb(33, 23, 18)),
            (1.0, p.surface),
        ])
        .child(top_bar(&p))
        .child(
            row().key("content")
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .px(40.0)
                .pb(24.0)
                .gap(40.0)
                .items_center()
                .child(
                    col().key("stage").grow(1.0).h_full().center()
                        .child(phone(s, &snap)),
                )
                .child(panel(s, &snap, &p)),
        );
    if s.logs_open {
        root = root.child(logs_modal(&snap, &p));
    }
    root
}

fn setup(s: &mut State, waker: Waker) {
    s.waker = Some(waker.clone());
    // Like the Flutter console's startOnLaunch: prepare the disk if needed, then boot.
    begin_flow(
        &s.shared,
        waker,
        s.data_root.clone(),
        s.guest_dir.clone(),
    );
}

fn poll(s: &mut State, _t: f64, _tx: &mut Tx) -> bool {
    use std::hash::{Hash, Hasher};
    let signature = {
        let sh = s.shared.lock().unwrap();
        let mut h = std::collections::hash_map::DefaultHasher::new();
        sh.frame_count.hash(&mut h);
        sh.running.hash(&mut h);
        sh.busy.hash(&mut h);
        sh.preparing.hash(&mut h);
        sh.downloading.hash(&mut h);
        sh.disk_ready.hash(&mut h);
        sh.endpoint.hash(&mut h);
        sh.error.hash(&mut h);
        if s.perf {
            sh.perf.map(|(m, c)| (m.to_bits(), c.to_bits())).hash(&mut h);
        }
        if s.logs_open {
            sh.logs.hash(&mut h);
        }
        h.finish()
    };
    if signature != s.seen_version {
        s.seen_version = signature;
        true
    } else {
        false
    }
}

fn main() {
    rune::set_app_id("dev.brighton.app");
    rune::run(AppSpec {
        fonts: FONTS,
        families: ("Rubik", "JetBrainsMono Nerd Font Mono"),
        setup: Some(setup),
        poll: Some(poll),
        scenes: &[
            ("default", |_: &mut State| {}),
            ("perf", |s: &mut State| s.perf = true),
            ("logs", |s: &mut State| s.logs_open = true),
        ],
        ..AppSpec::new("brighton", (1280.0, 760.0), init, view)
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::{Env, Runtime};

    #[test]
    fn input_packets_match_the_runtime_wire_format() {
        // 5 bytes: kind u8, x u16 LE, y u16 LE
        assert_eq!(encode_input(EVENT_TOUCH_DOWN, 0x1234, 0xABCD), [0, 0x34, 0x12, 0xCD, 0xAB]);
        assert_eq!(encode_input(EVENT_HOME, 1, 0), [3, 1, 0, 0, 0]);
        assert_eq!(encode_input(EVENT_VOL_DOWN, 0, 0), [6, 0, 0, 0, 0]);
    }

    #[test]
    fn touch_positions_map_into_the_guest_panel() {
        assert_eq!(map_touch(0.0, 0.0, 360.0, 540.0), (0, 0));
        assert_eq!(map_touch(360.0, 540.0, 360.0, 540.0), (639, 959));
        assert_eq!(map_touch(180.0, 270.0, 360.0, 540.0), (320, 480));
        assert_eq!(map_touch(f32::NAN.clamp(0.0, 1.0), 10.0, 360.0, 540.0), (0, 17));
    }

    #[test]
    fn logo_png_decodes_for_the_wordmark() {
        let s = init();
        let logo = s.logo.expect("embedded logo decodes");
        assert_eq!(logo.size(), (128, 128));
    }

    fn running_state() -> State {
        let state = init();
        {
            let mut sh = state.shared.lock().unwrap();
            sh.running = true;
            sh.disk_ready = true;
        }
        state
    }

    #[test]
    fn performance_switch_toggles_overlay() {
        let env = Env { system_dark: true, scale: 2.0 };
        let mut rt = Runtime::new(running_state(), view, (1280.0, 760.0), env);
        rt.frame(0.0);
        assert!(rt.find("perf").is_none(), "overlay hidden by default");

        let (x, y) = rt.find("perf-switch").expect("switch mounted");
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        for _ in 0..60 {
            rt.frame(1.0 / 60.0);
        }
        assert!(rt.state.perf, "switch flips state");
        assert!(rt.find("perf").is_some(), "overlay mounts when enabled");

        // Click the knob itself (a filled child): it must still toggle the switch.
        let (kx, ky) = rt.find("perf-knob").expect("knob mounted");
        rt.pointer_move(kx, ky);
        rt.frame(1.0 / 60.0);
        rt.pointer_down(kx, ky);
        rt.frame(1.0 / 60.0);
        rt.pointer_up(kx, ky);
        for _ in 0..20 {
            rt.frame(1.0 / 60.0);
        }
        assert!(!rt.state.perf, "clicking the knob toggles the switch");
    }

    #[test]
    fn hardware_and_phone_buttons_send_press_and_release() {
        let env = Env { system_dark: true, scale: 2.0 };
        let mut rt = Runtime::new(running_state(), view, (1280.0, 760.0), env);
        rt.frame(0.0);
        for (key, kind) in [
            ("home", EVENT_HOME),
            ("sleep", EVENT_SLEEP),
            ("vol-up", EVENT_VOL_UP),
            ("vol-down", EVENT_VOL_DOWN),
            ("home-face", EVENT_HOME),
            ("sleep-button", EVENT_SLEEP),
            ("phone-vol-up", EVENT_VOL_UP),
            ("phone-vol-down", EVENT_VOL_DOWN),
        ] {
            rt.state.shared.lock().unwrap().sent.clear();
            let (x, y) = rt.find(key).unwrap_or_else(|| panic!("{key} mounted"));
            rt.pointer_move(x, y);
            rt.frame(1.0 / 60.0);
            rt.pointer_down(x, y);
            rt.frame(1.0 / 60.0);
            rt.pointer_up(x, y);
            for _ in 0..10 {
                rt.frame(1.0 / 60.0);
            }
            let sent = rt.state.shared.lock().unwrap().sent.clone();
            let expected = vec![encode_input(kind, 1, 0), encode_input(kind, 0, 0)];
            assert_eq!(sent, expected, "{key} should send press+release for kind {kind}");
        }
    }

    #[test]
    fn dragging_the_guest_screen_sends_touch_down_move_up() {
        let env = Env { system_dark: true, scale: 2.0 };
        let state = init();
        state.shared.lock().unwrap().frame = Some(Pixels::from_rgba(2, 2, vec![255; 16]));
        let mut rt = Runtime::new(state, view, (1280.0, 760.0), env);
        rt.frame(0.0);
        let (x, y) = rt.find("guest-screen").expect("real screen mounted");
        rt.pointer_move(x, y);
        rt.frame(1.0 / 60.0);
        rt.pointer_down(x, y);
        rt.frame(1.0 / 60.0);
        rt.pointer_move(x + 20.0, y - 10.0);
        rt.frame(1.0 / 60.0);
        rt.pointer_up(x + 20.0, y - 10.0);
        for _ in 0..10 {
            rt.frame(1.0 / 60.0);
        }
        let sent = rt.state.shared.lock().unwrap().sent.clone();
        let kinds: Vec<u8> = sent.iter().map(|p| p[0]).collect();
        assert!(kinds.contains(&EVENT_TOUCH_DOWN), "touch down sent: {sent:?}");
        assert!(kinds.contains(&EVENT_TOUCH_MOVE), "touch move sent: {sent:?}");
        assert!(kinds.contains(&EVENT_TOUCH_UP), "touch up sent: {sent:?}");
    }

    #[test]
    fn setup_card_matches_busy_state_controls() {
        let env = Env { system_dark: true, scale: 2.0 };
        let state = init();
        {
            let mut sh = state.shared.lock().unwrap();
            sh.busy = true;
            sh.preparing = true;
            sh.disk_ready = false;
            sh.downloading = false;
        }
        let mut rt = Runtime::new(state, view, (1280.0, 760.0), env);
        rt.frame(0.0);
        for key in ["setup-heading", "guest-picker", "logs-button", "action", "status-pill", "guest-screen"] {
            assert!(rt.find(key).is_some(), "{key} should be mounted in the setup state");
        }
        // Logs opens the modal; close hides it.
        let (x, y) = rt.find("logs-button").unwrap();
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        for _ in 0..10 {
            rt.frame(1.0 / 60.0);
        }
        assert!(rt.state.logs_open, "logs modal opens");
        assert!(rt.find("logs-dialog").is_some(), "modal mounted");
        let (x, y) = rt.find("logs-close").unwrap();
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        for _ in 0..10 {
            rt.frame(1.0 / 60.0);
        }
        assert!(!rt.state.logs_open, "logs modal closes");
    }
}
