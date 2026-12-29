//! The C session ABI from `core/session/brighton_session.h`, ported from
//! `engine/session/BrightonRuntime.swift`.
//!
//! The Rust session core is synchronous and single threaded because the CPU,
//! platform devices and hooks use `Rc`/`RefCell`. `brighton_session_start`
//! moves the session onto a dedicated emulation thread and returns at once;
//! `stop`/`destroy` signal and join it. Every frontend entry point talks to
//! the running session through the channel/atomic bridge (status, input,
//! frame copies, diagnostic drains and control commands), serialized by one
//! global mutex for control metadata only. The GL host callback table is
//! wrapped into the `BrightonGLBackend` trait boundary.

use std::ffi::{c_char, c_void};
use std::fs;
use std::io::Read;
use std::ops::{Deref, DerefMut};
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::sync::Mutex;
use std::thread::JoinHandle;
use std::time::Duration;

use brighton_boot::block_disk::BrightonBlockDisk;
use brighton_boot::device::BrightonDevice as BootDevice;
use brighton_boot::IOSMemoryLayout;
use brighton_display::gl::{BrightonGLBackend, GLMemoryTransfer};
use brighton_firmware::disk_editor::{BrightonDiskEditor, DiskEditorError, Failure};
use brighton_firmware::disk_options::{BrightonDiskOptions, BrightonDiskResize};
use brighton_firmware::hfs::HFSPlusError;
use brighton_firmware::ios_preparation;
use brighton_firmware::keys::DeviceKind;
use brighton_hooks::{BrightonDesktopLink, BrightonWiFiBridge};
use brighton_input::{InputEvent, TouchPoint};

use crate::bridge::{BridgeHandle, Command, DisplayInfo};
use crate::disk_runtime::{BrightonDiskCommands, BRIGHTON_DISK_JOB_LIMIT};
use crate::session::{
    host_uptime_nanoseconds, set_collecting_data, EmulationSession, SessionOptions, Snapshot,
    State, Statistic, StopResult,
};

pub const BRIGHTON_SESSION_OK: i32 = 0;
pub const BRIGHTON_SESSION_ARGUMENT: i32 = -1;
pub const BRIGHTON_SESSION_STALE: i32 = -2;
pub const BRIGHTON_SESSION_STORAGE: i32 = -3;
pub const BRIGHTON_SESSION_CAPACITY: i32 = -4;
pub const BRIGHTON_SESSION_STATE: i32 = -5;
pub const BRIGHTON_SESSION_NETWORK: i32 = -6;

pub const BRIGHTON_IOS_RUNNING: i32 = 0;
pub const BRIGHTON_IOS_STOPPED: i32 = 1;
pub const BRIGHTON_IOS_SHUT_DOWN: i32 = 2;
pub const BRIGHTON_IOS_RESTARTING: i32 = 3;
pub const BRIGHTON_IOS_PANICKED: i32 = 4;
pub const BRIGHTON_IOS_HALTED: i32 = 5;

pub const BRIGHTON_FORWARD_LAN: u32 = 1;

const BLANK_NANOSECONDS: u64 = 2_500_000_000;

pub type GlMemoryFunction = Option<
    unsafe extern "C" fn(*mut c_void, u32, u32, *mut c_void, u32) -> i32,
>;
pub type GlExecuteFunction = Option<
    unsafe extern "C" fn(
        u32,
        u32,
        *const u32,
        usize,
        GlMemoryFunction,
        *mut c_void,
        *mut u32,
    ) -> i32,
>;
pub type GlCreateFunction = Option<unsafe extern "C" fn(u32, *mut u32) -> i32>;
pub type GlContextFunction = Option<unsafe extern "C" fn(u32) -> i32>;
pub type GlErrorFunction = Option<unsafe extern "C" fn(u32, u32) -> i32>;
pub type GlStringFunction = Option<
    unsafe extern "C" fn(u32, u32, *mut c_char, u32, *mut u32) -> i32,
>;
pub type GlImageBindFunction =
    Option<unsafe extern "C" fn(u32, u32, u32, u32, *mut u32) -> i32>;
pub type GlImageUploadFunction =
    Option<unsafe extern "C" fn(u32, u32, *const u8, u32, u32, u32, i32) -> i32>;
pub type GlImageReadFunction =
    Option<unsafe extern "C" fn(u32, u32, *mut u8, u32, u32, u32, i32) -> i32>;
pub type GlImagePresentFunction = Option<unsafe extern "C" fn(u32, u32) -> i32>;
pub type GlDrawableFunction = Option<unsafe extern "C" fn(u32, u32, u32, u32, u32) -> i32>;

/// Host GL callback table installed by `brighton_set_gl_backend`.
#[derive(Clone, Copy)]
pub struct GlCallbacks {
    create: unsafe extern "C" fn(u32, *mut u32) -> i32,
    destroy: unsafe extern "C" fn(u32) -> i32,
    error: unsafe extern "C" fn(u32, u32) -> i32,
    arity: unsafe extern "C" fn(u32) -> i32,
    string: unsafe extern "C" fn(u32, u32, *mut c_char, u32, *mut u32) -> i32,
    execute: unsafe extern "C" fn(
        u32,
        u32,
        *const u32,
        usize,
        GlMemoryFunction,
        *mut c_void,
        *mut u32,
    ) -> i32,
    image_bind: unsafe extern "C" fn(u32, u32, u32, u32, *mut u32) -> i32,
    image_upload: unsafe extern "C" fn(u32, u32, *const u8, u32, u32, u32, i32) -> i32,
    image_present: unsafe extern "C" fn(u32, u32) -> i32,
    drawable: unsafe extern "C" fn(u32, u32, u32, u32, u32) -> i32,
    image_read: unsafe extern "C" fn(u32, u32, *mut u8, u32, u32, u32, i32) -> i32,
}

struct MemoryBridge<'a> {
    transfer: &'a mut dyn GLMemoryTransfer,
}

unsafe extern "C" fn gl_memory_trampoline(
    owner: *mut c_void,
    access: u32,
    address: u32,
    bytes: *mut c_void,
    count: u32,
) -> i32 {
    if owner.is_null() {
        return -9;
    }
    // SAFETY: the owner pointer is the stack `MemoryBridge` passed by
    // `GlCallbacks::execute` below and stays alive for the callback.
    let bridge = unsafe { &mut *(owner as *mut MemoryBridge<'_>) };
    let slice = if access == 0 || access == 1 {
        if bytes.is_null() {
            return -9;
        }
        // SAFETY: the C callback contract passes `count` writable bytes at
        // `bytes` for READ/WRITE accesses.
        Some(unsafe { std::slice::from_raw_parts_mut(bytes as *mut u8, count as usize) })
    } else if access == 4 {
        if bytes.is_null() {
            return -9;
        }
        // READ_SPAN writes one host pointer into the caller's `bytes` slot
        // (`const void *host`), whose size is pointer-sized (8 bytes on all
        // supported hosts), independent of the guest span `count`.
        Some(unsafe { std::slice::from_raw_parts_mut(bytes as *mut u8, std::mem::size_of::<u64>()) })
    } else {
        None
    };
    bridge.transfer.transfer(access, address, slice, count)
}

impl BrightonGLBackend for GlCallbacks {
    fn create(&mut self, share: u32, id: &mut u32) -> i32 {
        // SAFETY: the caller installed a valid C callback.
        unsafe { (self.create)(share, id as *mut u32) }
    }
    fn destroy(&mut self, context: u32) -> i32 {
        unsafe { (self.destroy)(context) }
    }
    fn error(&mut self, context: u32, error: u32) -> i32 {
        unsafe { (self.error)(context, error) }
    }
    fn arity(&mut self, slot: u32) -> i32 {
        unsafe { (self.arity)(slot) }
    }
    fn string(&mut self, context: u32, name: u32, buffer: &mut [u8], length: &mut u32) -> i32 {
        unsafe {
            (self.string)(
                context,
                name,
                buffer.as_mut_ptr() as *mut c_char,
                buffer.len() as u32,
                length as *mut u32,
            )
        }
    }
    fn execute(
        &mut self,
        context: u32,
        slot: u32,
        arguments: &[u32],
        transfer: &mut dyn GLMemoryTransfer,
        result: &mut u32,
    ) -> i32 {
        let mut bridge = MemoryBridge { transfer };
        let owner = &mut bridge as *mut MemoryBridge<'_> as *mut c_void;
        unsafe {
            (self.execute)(
                context,
                slot,
                arguments.as_ptr(),
                arguments.len(),
                Some(gl_memory_trampoline),
                owner,
                result as *mut u32,
            )
        }
    }
    fn image_bind(
        &mut self,
        context: u32,
        surface_id: u32,
        width: u32,
        height: u32,
        image: &mut u32,
    ) -> i32 {
        unsafe {
            (self.image_bind)(
                context,
                surface_id,
                width,
                height,
                image as *mut u32,
            )
        }
    }
    fn image_upload(
        &mut self,
        context: u32,
        surface_id: u32,
        pixels: &[u8],
        row_bytes: u32,
        width: u32,
        height: u32,
        format: i32,
    ) -> i32 {
        unsafe {
            (self.image_upload)(
                context,
                surface_id,
                pixels.as_ptr(),
                row_bytes,
                width,
                height,
                format,
            )
        }
    }
    fn image_present(&mut self, context: u32, surface_id: u32) -> i32 {
        unsafe { (self.image_present)(context, surface_id) }
    }
    fn drawable(
        &mut self,
        context: u32,
        operation: u32,
        key: u32,
        width: u32,
        height: u32,
    ) -> i32 {
        unsafe { (self.drawable)(context, operation, key, width, height) }
    }
    fn image_read(
        &mut self,
        context: u32,
        surface_id: u32,
        pixels: &mut [u8],
        row_bytes: u32,
        width: u32,
        height: u32,
        format: i32,
    ) -> i32 {
        unsafe {
            (self.image_read)(
                context,
                surface_id,
                pixels.as_mut_ptr(),
                row_bytes,
                width,
                height,
                format,
            )
        }
    }
}

/// Exclusive owner wrapper allowing the `Rc`/`RefCell` based session to be
/// created on the frontend thread and then moved to the dedicated emulation
/// thread (and back when the thread finishes). No other thread holds a handle
/// to the session while it lives on the emulation thread; all cross-thread
/// communication goes through `BridgeHandle`/`BridgeShared`.
struct SendSession(EmulationSession);

// SAFETY: the wrapped session is only ever accessed by its single owning
// thread at a time; hand-off happens through the runtime mutex.
unsafe impl Send for SendSession {}

impl Deref for SendSession {
    type Target = EmulationSession;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl DerefMut for SendSession {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}

struct RunningSession {
    handle: Option<JoinHandle<SendSession>>,
}

enum SessionSlot {
    Idle(SendSession),
    Running(RunningSession),
}

struct SessionInfo {
    width: i32,
    height: i32,
    frame_size: usize,
}

struct RuntimeState {
    session: Option<SessionSlot>,
    info: Option<SessionInfo>,
    bridge: Option<BridgeHandle>,
    gl_backend: Option<GlCallbacks>,
    token: u64,
    generation: u64,
    started: bool,
    sealed: bool,
    blank_deadline: u64,
    messages: Vec<u8>,
    message_offset: usize,
    launches: Vec<u8>,
    launch_offset: usize,
    touch_diagnostics: String,
}

const RUNTIME_INIT: RuntimeState = RuntimeState {
    session: None,
    info: None,
    bridge: None,
    gl_backend: None,
    token: 0,
    generation: 0,
    started: false,
    sealed: false,
    blank_deadline: 0,
    messages: Vec::new(),
    message_offset: 0,
    launches: Vec::new(),
    launch_offset: 0,
    touch_diagnostics: String::new(),
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RequestOutcome {
    NotRunning,
    Timeout,
}

impl RuntimeState {
    fn snapshot(&self) -> Option<Snapshot> {
        match self.session.as_ref()? {
            SessionSlot::Idle(session) => Some(session.snapshot()),
            SessionSlot::Running(_) => {
                let status = self.bridge.as_ref()?.shared.status();
                Some(Snapshot {
                    state: status.state,
                    retired_instructions: status.retired,
                    virtual_time: status.virtual_time,
                    touch_diagnostics: status.touch_diagnostics,
                    jit_available: status.jit_available,
                })
            }
        }
    }

    fn storage_error(&self) -> Option<String> {
        match self.session.as_ref() {
            Some(SessionSlot::Idle(session)) => session.storage_flush_failure_description(),
            Some(SessionSlot::Running(_)) => {
                self.bridge.as_ref().and_then(|bridge| bridge.shared.status().storage_error)
            }
            None => None,
        }
    }

    /// Joins the emulation thread if it already finished on its own.
    fn reap_finished(&mut self) {
        let finished = matches!(
            self.session.as_ref(),
            Some(SessionSlot::Running(running))
                if running.handle.as_ref().map_or(true, |handle| handle.is_finished())
        );
        if !finished {
            return;
        }
        if let Some(SessionSlot::Running(mut running)) = self.session.take() {
            if let Some(handle) = running.handle.take() {
                match handle.join() {
                    Ok(session) => self.session = Some(SessionSlot::Idle(session)),
                    Err(_) => {
                        if let Some(bridge) = &self.bridge {
                            bridge.shared.mark_panicked("emulation thread panicked");
                        }
                    }
                }
            }
        }
    }

    /// Stops and joins a still-running thread, leaving the session idle.
    fn force_idle(&mut self) {
        self.reap_finished();
        if matches!(self.session.as_ref(), Some(SessionSlot::Running(_))) {
            if let Some(bridge) = &self.bridge {
                bridge.request_stop();
            }
            if let Some(SessionSlot::Running(mut running)) = self.session.take() {
                if let Some(handle) = running.handle.take() {
                    match handle.join() {
                        Ok(session) => self.session = Some(SessionSlot::Idle(session)),
                        Err(_) => {
                            if let Some(bridge) = &self.bridge {
                                bridge.shared.mark_panicked("emulation thread panicked");
                            }
                        }
                    }
                }
            }
        }
    }

    fn stop_and_join(&mut self) -> Result<StopResult, i32> {
        self.reap_finished();
        let Some(slot) = self.session.take() else {
            return Err(BRIGHTON_SESSION_STALE);
        };
        match slot {
            SessionSlot::Idle(mut session) => {
                let result = session.0.stop();
                self.session = Some(SessionSlot::Idle(session));
                Ok(result)
            }
            SessionSlot::Running(mut running) => {
                if let Some(bridge) = &self.bridge {
                    bridge.request_stop();
                }
                let joined = running.handle.take().map(|handle| handle.join());
                match joined {
                    Some(Ok(mut session)) => {
                        let result = session.0.stop();
                        self.session = Some(SessionSlot::Idle(session));
                        Ok(result)
                    }
                    _ => {
                        if let Some(bridge) = &self.bridge {
                            bridge.shared.mark_panicked("emulation thread panicked");
                        }
                        Err(BRIGHTON_SESSION_STATE)
                    }
                }
            }
        }
    }

    /// Sends a command to a running emulation thread and waits for its reply.
    /// `NotRunning` means the session is idle or the thread finished; the
    /// caller may use the idle session directly. `Timeout` means the thread is
    /// alive but busy (for example inside a long guest call): the caller must
    /// leave the session running instead of stopping it.
    fn running_request<T>(
        &self,
        make: impl FnOnce(mpsc::Sender<T>) -> Command,
    ) -> Result<T, RequestOutcome> {
        let Some(SessionSlot::Running(running)) = self.session.as_ref() else {
            return Err(RequestOutcome::NotRunning);
        };
        if running.handle.as_ref().map_or(true, |handle| handle.is_finished()) {
            return Err(RequestOutcome::NotRunning);
        }
        let Some(bridge) = self.bridge.as_ref() else {
            return Err(RequestOutcome::NotRunning);
        };
        let (sender, receiver) = mpsc::channel();
        let command = make(sender);
        if bridge.shared.commands.send(command).is_err() {
            return Err(RequestOutcome::NotRunning);
        }
        bridge.signal();
        match receiver.recv_timeout(Duration::from_millis(1_000)) {
            Ok(value) => Ok(value),
            Err(mpsc::RecvTimeoutError::Timeout) => Err(RequestOutcome::Timeout),
            Err(mpsc::RecvTimeoutError::Disconnected) => Err(RequestOutcome::NotRunning),
        }
    }

    fn display_request(&mut self, frame: bool) -> Option<DisplayInfo> {
        self.reap_finished();
        let result = if frame {
            self.running_request(|reply| Command::Frame { reply })
        } else {
            self.running_request(|reply| Command::DisplayState { reply })
        };
        match result {
            Ok(info) => Some(info),
            Err(RequestOutcome::Timeout) => None,
            Err(RequestOutcome::NotRunning) => {
                // Idle session, or a thread that finished: use it directly.
                if matches!(self.session.as_ref(), Some(SessionSlot::Running(_))) {
                    self.force_idle();
                }
                let SessionSlot::Idle(session) = self.session.as_mut()? else {
                    return None;
                };
                if frame {
                    let size = session.device.framebuffer_size() as usize;
                    let mut buffer = vec![0u8; size];
                    session.display.copy_current_frame(&mut buffer);
                    if let Some(bridge) = &self.bridge {
                        bridge.shared.set_frame(&buffer);
                    }
                }
                Some(DisplayInfo {
                    boot_screen: session.display.shows_boot_screen(),
                    panel_lit: session.display.is_lit(),
                })
            }
        }
    }

    fn statistics_snapshot(&mut self) -> Option<Vec<Statistic>> {
        self.reap_finished();
        match self.session.as_ref()? {
            SessionSlot::Idle(session) => Some(session.0.statistics()),
            SessionSlot::Running(_) => Some(self.bridge.as_ref()?.shared.statistics()),
        }
    }

    fn tables_snapshot(&mut self) -> Option<String> {
        self.reap_finished();
        match self.session.as_ref()? {
            SessionSlot::Idle(session) => Some(session.0.tables()),
            SessionSlot::Running(_) => Some(self.bridge.as_ref()?.shared.tables()),
        }
    }
}

static RUNTIME: Mutex<RuntimeState> = Mutex::new(RUNTIME_INIT);

fn lock_runtime() -> std::sync::MutexGuard<'static, RuntimeState> {
    RUNTIME.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn state_code(state: &State) -> i32 {
    match state {
        State::Running => BRIGHTON_IOS_RUNNING,
        State::Stopped => BRIGHTON_IOS_STOPPED,
        State::ShutDown => BRIGHTON_IOS_SHUT_DOWN,
        State::Restarting => BRIGHTON_IOS_RESTARTING,
        State::Panicked(_) => BRIGHTON_IOS_PANICKED,
        State::Halted(_) => BRIGHTON_IOS_HALTED,
    }
}

fn runtime_message(value: &str, buffer: *mut c_char, capacity: usize) -> i32 {
    if buffer.is_null() || capacity == 0 || capacity > 4096 {
        return -1;
    }
    let bytes = value.as_bytes();
    let count = bytes.len().min(capacity - 1);
    // SAFETY: buffer is non-null and capacity >= 1.
    unsafe {
        for index in 0..count {
            *buffer.add(index) = bytes[index] as c_char;
        }
        *buffer.add(count) = 0;
    }
    if bytes.len() < capacity {
        0
    } else {
        -4
    }
}

fn is_absolute_path(path: &str) -> bool {
    if path.starts_with('/') {
        return true;
    }
    let bytes = path.as_bytes();
    if bytes.len() >= 3 {
        let first = bytes[0] | 0x20;
        if (b'a'..=b'z').contains(&first)
            && bytes[1] == b':'
            && (bytes[2] == b'\\' || bytes[2] == b'/')
        {
            return true;
        }
    }
    path.starts_with("\\\\")
}

fn path_from_c(bytes: *const c_char, length: usize) -> Result<PathBuf, String> {
    if bytes.is_null() || length == 0 || length > 4096 {
        return Err("The file name is invalid.".to_owned());
    }
    // SAFETY: the caller promised `length` valid bytes at `bytes`.
    let raw = unsafe { std::slice::from_raw_parts(bytes as *const u8, length) };
    if raw.contains(&0) {
        return Err("The file name is invalid.".to_owned());
    }
    let text = std::str::from_utf8(raw).map_err(|_| "The file name is invalid.".to_owned())?;
    if !is_absolute_path(text) {
        return Err("The file name is invalid.".to_owned());
    }
    Ok(PathBuf::from(text))
}

fn read_file_limited(path: &Path, limit: usize) -> Result<Vec<u8>, String> {
    let mut file = fs::File::open(path).map_err(|error| error.to_string())?;
    let mut data = Vec::new();
    while data.len() <= limit {
        let want = 65_536usize.min(limit + 1 - data.len());
        let mut chunk = vec![0u8; want];
        let count = file.read(&mut chunk).map_err(|error| error.to_string())?;
        if count == 0 {
            break;
        }
        data.extend_from_slice(&chunk[..count]);
    }
    if data.is_empty() || data.len() > limit {
        return Err("The file couldn't be opened because it is too large or empty.".to_owned());
    }
    Ok(data)
}

fn boot_device_by_index(index: i32) -> Option<BootDevice> {
    match index {
        0 => Some(BootDevice::ipod_touch_4()),
        1 => Some(BootDevice::ipad1()),
        2 => Some(BootDevice::ipod_touch_3()),
        _ => None,
    }
}

fn firmware_device_kind(device: &BootDevice) -> DeviceKind {
    match device.identifier {
        "iPad1,1" => DeviceKind::IPad1,
        "iPod3,1" => DeviceKind::IPodTouch3,
        _ => DeviceKind::IPodTouch4,
    }
}

fn create_session_impl(
    kernel: *const c_char,
    kernel_length: usize,
    tree: *const c_char,
    tree_length: usize,
    disk: *const c_char,
    disk_length: usize,
    persistent: i32,
    memory_mib: Option<u32>,
    error: *mut c_char,
    error_capacity: usize,
) -> u64 {
    if runtime_message("", error, error_capacity) != 0 {
        return 0;
    }
    let mut guard = lock_runtime();
    let state = &mut *guard;
    if state.session.is_some() {
        let _ = runtime_message(
            "a ios session already owns the dbt cache",
            error,
            error_capacity,
        );
        return 0;
    }
    let result: Result<u64, String> = (|| {
        let ram_bytes = match memory_mib {
            Some(mib) => {
                let bytes = u64::from(mib) << 20;
                IOSMemoryLayout::validate_ram_size(bytes as i64, IOSMemoryLayout::KERNEL_VIRTUAL_BASE)
                    .map_err(|error| error.to_string())?;
                Some(bytes as usize)
            }
            None => None,
        };
        if (persistent != 0 && persistent != 1) || state.generation == u64::MAX {
            return Err("The file name is invalid.".to_owned());
        }
        let kernel_url = path_from_c(kernel, kernel_length)?;
        let tree_url = path_from_c(tree, tree_length)?;
        let disk_url = path_from_c(disk, disk_length)?;
        let tree_data = read_file_limited(&tree_url, 4 << 20)?;
        let kernel_data = read_file_limited(&kernel_url, 64 << 20)?;
        let helper = match std::env::var_os("BRIGHTON_DESKTOP_NETD") {
            Some(path) => {
                let path = PathBuf::from(path);
                Some(read_file_limited(&path, 1 << 20)?)
            }
            None => None,
        };
        let device = BootDevice::identify(&tree_data);
        if helper.is_some() {
            let is_ipod4 = device
                .as_ref()
                .is_some_and(|device| device.identifier == "iPod4,1");
            let supports = BrightonDesktopLink::supports(&kernel_data, |name| {
                brighton_boot::KernelEntries::symbols(&kernel_data, &[name])
                    .get(name)
                    .copied()
            });
            if !(persistent == 1 && is_ipod4 && supports) {
                return Err(
                    "unsupported HFS+ feature: the desktop link needs the persistent 10B500 iPod touch 4 guest"
                        .to_owned(),
                );
            }
        }
        if persistent == 1 {
            if let Some(device) = device {
                let mut nor_os = disk_url.as_os_str().to_os_string();
                nor_os.push(".nor");
                let nor_path = PathBuf::from(nor_os);
                if device.has_nor_flash && !nor_path.exists() {
                    match BrightonDiskEditor::new(&disk_url) {
                        Ok(editor) => {
                            if editor.exists("/private/var/keybags/systembag.kb") {
                                let _ = runtime_message(
                                    "iOS 5 keybag needs the matching disk.hfs.nor backup",
                                    error,
                                    error_capacity,
                                );
                                return Ok(0);
                            }
                        }
                        Err(DiskEditorError::Failure(Failure::NotHFSPlus)) => {}
                        Err(error) => return Err(error.to_string()),
                    }
                }
                brighton_firmware::cydia_bootstrap::repair_if_needed(
                    &disk_url,
                    firmware_device_kind(&device),
                )
                .map_err(|error| error.to_string())?;
                if device.identifier == "iPod4,1" {
                    match BrightonDiskEditor::new(&disk_url) {
                        Ok(mut editor) => {
                            editor
                                .configure_desktop_link(helper.as_deref())
                                .map_err(|error| error.to_string())?;
                            editor.commit().map_err(|error| error.to_string())?;
                        }
                        Err(DiskEditorError::Failure(Failure::NotHFSPlus))
                            if helper.is_none() => {}
                        Err(error) => return Err(error.to_string()),
                    }
                }
            }
        }
        // The real C lwIP link owns host sockets and the UART SLIP stack.
        // A failure (for example the one-link-per-process limit during a
        // host test that already holds a link) leaves the session booting
        // without a network, matching Swift's non-fatal catch.
        let network_backend = match crate::real_network::CNetworkBackend::new(0) {
            Ok(backend) => Some(Box::new(backend) as Box<dyn crate::network_link::NetworkBackend>),
            Err(_) => None,
        };
        let session = EmulationSession::new_with_options(
            &kernel_data,
            &tree_data,
            &disk_url,
            SessionOptions {
                persistent: persistent == 1,
                network: true,
                desktop_link: helper.is_some(),
                ram_bytes,
                boot_arguments: None,
                gl_backend: state
                    .gl_backend
                    .map(|callbacks| Box::new(callbacks) as Box<dyn BrightonGLBackend>),
                network_control: None,
                network_backend,
            },
        )
        .map_err(|error| error.to_string())?;
        state.generation = state.generation.wrapping_add(1);
        state.token = state.generation;
        state.info = Some(SessionInfo {
            width: session.device.panel_width as i32,
            height: session.device.panel_height as i32,
            frame_size: session.device.framebuffer_size() as usize,
        });
        state.bridge = None;
        state.session = Some(SessionSlot::Idle(SendSession(session)));
        state.messages.clear();
        state.message_offset = 0;
        state.launches.clear();
        state.launch_offset = 0;
        state.touch_diagnostics.clear();
        state.started = false;
        state.sealed = false;
        state.blank_deadline = 0;
        Ok(state.token)
    })();
    match result {
        Ok(token) => token,
        Err(message) => {
            let _ = runtime_message(&message, error, error_capacity);
            0
        }
    }
}

fn emulation_thread_main(thread_session: SendSession) -> SendSession {
    let SendSession(mut session) = thread_session;
    let mut panic_message: Option<String> = None;
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        session.start();
    }));
    if let Err(payload) = outcome {
        let message = if let Some(text) = payload.downcast_ref::<&str>() {
            (*text).to_owned()
        } else if let Some(text) = payload.downcast_ref::<String>() {
            text.clone()
        } else {
            "emulation thread panicked".to_owned()
        };
        session.mark_panicked(message.clone());
        panic_message = Some(message);
    }
    session.finish_bridge(panic_message.as_deref());
    SendSession(session)
}

fn check_token(state: &RuntimeState, token: u64) -> bool {
    state.token == token && state.session.is_some()
}

/// Creates the single live session. Returns 0 on failure and writes a message
/// to `error`.
///
/// # Safety
/// Pointer arguments must be valid for their stated lengths.
#[no_mangle]
pub unsafe extern "C" fn brighton_session_create(
    kernel: *const c_char,
    kernel_length: usize,
    tree: *const c_char,
    tree_length: usize,
    disk: *const c_char,
    disk_length: usize,
    persistent: i32,
    error: *mut c_char,
    error_capacity: usize,
) -> u64 {
    create_session_impl(
        kernel,
        kernel_length,
        tree,
        tree_length,
        disk,
        disk_length,
        persistent,
        None,
        error,
        error_capacity,
    )
}

/// Creates the single live session with an explicit RAM size in MiB.
///
/// # Safety
/// Pointer arguments must be valid for their stated lengths.
#[no_mangle]
pub unsafe extern "C" fn brighton_session_create_with_memory(
    kernel: *const c_char,
    kernel_length: usize,
    tree: *const c_char,
    tree_length: usize,
    disk: *const c_char,
    disk_length: usize,
    persistent: i32,
    memory_mib: u32,
    error: *mut c_char,
    error_capacity: usize,
) -> u64 {
    create_session_impl(
        kernel,
        kernel_length,
        tree,
        tree_length,
        disk,
        disk_length,
        persistent,
        Some(memory_mib),
        error,
        error_capacity,
    )
}

/// # Safety
/// The callback pointers must be valid C function pointers and `error` valid
/// for `error_capacity` bytes.
#[no_mangle]
pub unsafe extern "C" fn brighton_set_gl_backend(
    create: GlCreateFunction,
    destroy: GlContextFunction,
    error: GlErrorFunction,
    arity: GlContextFunction,
    string: GlStringFunction,
    execute: GlExecuteFunction,
    image_bind: GlImageBindFunction,
    image_upload: GlImageUploadFunction,
    image_present: GlImagePresentFunction,
    drawable: GlDrawableFunction,
    image_read: GlImageReadFunction,
) -> i32 {
    let mut guard = lock_runtime();
    let state = &mut *guard;
    if state.session.is_some() {
        return BRIGHTON_SESSION_STATE;
    }
    if create.is_none()
        && destroy.is_none()
        && error.is_none()
        && arity.is_none()
        && string.is_none()
        && execute.is_none()
        && image_bind.is_none()
        && image_upload.is_none()
        && image_present.is_none()
        && drawable.is_none()
        && image_read.is_none()
    {
        state.gl_backend = None;
        return 0;
    }
    match (
        create,
        destroy,
        error,
        arity,
        string,
        execute,
        image_bind,
        image_upload,
        image_present,
        drawable,
        image_read,
    ) {
        (
            Some(create),
            Some(destroy),
            Some(error),
            Some(arity),
            Some(string),
            Some(execute),
            Some(image_bind),
            Some(image_upload),
            Some(image_present),
            Some(drawable),
            Some(image_read),
        ) => {
            state.gl_backend = Some(GlCallbacks {
                create,
                destroy,
                error,
                arity,
                string,
                execute,
                image_bind,
                image_upload,
                image_present,
                drawable,
                image_read,
            });
            0
        }
        _ => -1,
    }
}

/// Enables or disables the developer diagnostics option before creation.
#[no_mangle]
pub extern "C" fn brighton_set_diagnostics(enabled: i32) -> i32 {
    let guard = lock_runtime();
    if guard.session.is_some() {
        return BRIGHTON_SESSION_STATE;
    }
    drop(guard);
    set_collecting_data(enabled != 0);
    0
}

#[no_mangle]
pub extern "C" fn brighton_session_start(token: u64) -> i32 {
    let mut guard = lock_runtime();
    let state = &mut *guard;
    if !check_token(state, token) {
        return BRIGHTON_SESSION_STALE;
    }
    if state.started || state.sealed {
        return BRIGHTON_SESSION_STATE;
    }
    let Some(SessionSlot::Idle(send_session)) = state.session.take() else {
        return BRIGHTON_SESSION_STATE;
    };
    let mut session = send_session.0;
    let bridge = session.attach_bridge();
    let info = SessionInfo {
        width: session.device.panel_width as i32,
        height: session.device.panel_height as i32,
        frame_size: session.device.framebuffer_size() as usize,
    };
    state.info = Some(info);
    state.bridge = Some(bridge);
    state.started = true;
    let thread_session = SendSession(session);
    let spawn = std::thread::Builder::new()
        .name("Brighton emulation".to_owned())
        .stack_size(16 << 20)
        .spawn(move || emulation_thread_main(thread_session));
    match spawn {
        Ok(handle) => {
            state.session = Some(SessionSlot::Running(RunningSession {
                handle: Some(handle),
            }));
            BRIGHTON_SESSION_OK
        }
        Err(_) => {
            state.session = None;
            state.bridge = None;
            state.info = None;
            state.started = false;
            state.token = 0;
            BRIGHTON_SESSION_STATE
        }
    }
}

/// # Safety
/// `bound_port` must be writable; `error` valid for `error_capacity` bytes.
#[no_mangle]
pub unsafe extern "C" fn brighton_session_forward(
    token: u64,
    flags: u32,
    host_port: u16,
    ios_port: u16,
    bound_port: *mut u16,
    error: *mut c_char,
    error_capacity: usize,
) -> i32 {
    if !bound_port.is_null() {
        // SAFETY: caller passes a writable out pointer.
        unsafe { *bound_port = 0; }
    }
    if runtime_message("", error, error_capacity) != 0 {
        return BRIGHTON_SESSION_ARGUMENT;
    }
    if bound_port.is_null()
        || flags & !BRIGHTON_FORWARD_LAN != 0
        || ios_port == 0
    {
        return BRIGHTON_SESSION_ARGUMENT;
    }
    let mut guard = lock_runtime();
    let state = &mut *guard;
    if !check_token(state, token) {
        return BRIGHTON_SESSION_STALE;
    }
    if state.sealed {
        return BRIGHTON_SESSION_STATE;
    }
    state.reap_finished();
    let lan = flags & BRIGHTON_FORWARD_LAN != 0;
    let mut result = state.running_request(|reply| Command::Forward {
        host_port,
        ios_port,
        lan,
        reply,
    });
    if matches!(result, Err(RequestOutcome::Timeout)) {
        let _ = runtime_message("the ios is busy, try again", error, error_capacity);
        return BRIGHTON_SESSION_STATE;
    }
    if matches!(result, Err(RequestOutcome::NotRunning)) {
        result = match state.session.as_mut() {
            Some(SessionSlot::Idle(session)) => {
                Ok(session.open_forward(host_port, ios_port, lan))
            }
            _ => return BRIGHTON_SESSION_STALE,
        };
    }
    let result = result.unwrap();
    match result {
        Ok(port) => {
            // SAFETY: checked non-null above.
            unsafe { *bound_port = port; }
            0
        }
        Err(failure) => {
            let _ = runtime_message(&failure.to_string(), error, error_capacity);
            BRIGHTON_SESSION_NETWORK
        }
    }
}

#[no_mangle]
pub extern "C" fn brighton_session_orientation(token: u64, turns: i32) -> i32 {
    if !(0..=3).contains(&turns) {
        return BRIGHTON_SESSION_ARGUMENT;
    }
    let mut guard = lock_runtime();
    let state = &mut *guard;
    if !check_token(state, token) {
        return BRIGHTON_SESSION_STALE;
    }
    state.reap_finished();
    if matches!(state.session.as_ref(), Some(SessionSlot::Running(_))) {
        let _ = state.running_request(|reply| Command::Orientation { turns, reply });
    }
    if let Some(SessionSlot::Idle(session)) = state.session.as_mut() {
        session.set_orientation(turns);
    }
    0
}

#[no_mangle]
pub extern "C" fn brighton_session_acceleration(
    token: u64,
    x: i32,
    y: i32,
    z: i32,
) -> i32 {
    if x.unsigned_abs() > 8000 || y.unsigned_abs() > 8000 || z.unsigned_abs() > 8000 {
        return BRIGHTON_SESSION_ARGUMENT;
    }
    let mut guard = lock_runtime();
    let state = &mut *guard;
    if !check_token(state, token) {
        return BRIGHTON_SESSION_STALE;
    }
    state.reap_finished();
    let (ax, ay, az) = (
        f64::from(x) / 1000.0,
        f64::from(y) / 1000.0,
        f64::from(z) / 1000.0,
    );
    if matches!(state.session.as_ref(), Some(SessionSlot::Running(_))) {
        let _ = state.running_request(|reply| Command::Acceleration {
            x: ax,
            y: ay,
            z: az,
            reply,
        });
    }
    if let Some(SessionSlot::Idle(session)) = state.session.as_mut() {
        session.set_acceleration(ax, ay, az);
    }
    0
}

#[no_mangle]
pub extern "C" fn brighton_session_set_frame_rate(token: u64, rate: i32) -> i32 {
    if rate != 15 && rate != 30 && rate != 60 {
        return BRIGHTON_SESSION_ARGUMENT;
    }
    let mut guard = lock_runtime();
    let state = &mut *guard;
    if !check_token(state, token) {
        return BRIGHTON_SESSION_STALE;
    }
    state.reap_finished();
    if let Some(bridge) = &state.bridge {
        bridge.set_frame_rate(rate);
    }
    if let Some(SessionSlot::Idle(session)) = state.session.as_mut() {
        session.set_frame_rate(rate);
    }
    0
}

#[no_mangle]
pub extern "C" fn brighton_session_stop(token: u64) -> i32 {
    let mut guard = lock_runtime();
    let state = &mut *guard;
    if !check_token(state, token) {
        return BRIGHTON_SESSION_STALE;
    }
    state.sealed = true;
    match state.stop_and_join() {
        Ok(result) => {
            if result.storage_flushed {
                0
            } else {
                BRIGHTON_SESSION_STORAGE
            }
        }
        Err(code) => code,
    }
}

#[no_mangle]
pub extern "C" fn brighton_session_destroy(token: u64) -> i32 {
    let mut guard = lock_runtime();
    let state = &mut *guard;
    if !check_token(state, token) {
        return BRIGHTON_SESSION_STALE;
    }
    state.sealed = true;
    let flushed = match state.stop_and_join() {
        Ok(result) => result.storage_flushed,
        Err(code) => return code,
    };
    if !flushed {
        return BRIGHTON_SESSION_STORAGE;
    }
    state.session = None;
    state.info = None;
    state.bridge = None;
    state.token = 0;
    0
}

/// # Safety
/// Output pointers must be valid for one value each.
#[no_mangle]
pub unsafe extern "C" fn brighton_session_snapshot(
    token: u64,
    state_out: *mut i32,
    retired: *mut u64,
    virtual_time: *mut u64,
    jit: *mut i32,
) -> i32 {
    if !state_out.is_null() {
        unsafe { *state_out = BRIGHTON_IOS_STOPPED; }
    }
    if !retired.is_null() {
        unsafe { *retired = 0; }
    }
    if !virtual_time.is_null() {
        unsafe { *virtual_time = 0; }
    }
    if !jit.is_null() {
        unsafe { *jit = 0; }
    }
    if state_out.is_null() || retired.is_null() || virtual_time.is_null() || jit.is_null() {
        return BRIGHTON_SESSION_ARGUMENT;
    }
    let mut guard = lock_runtime();
    let state = &mut *guard;
    if !check_token(state, token) {
        return BRIGHTON_SESSION_STALE;
    }
    state.reap_finished();
    let Some(snapshot) = state.snapshot() else {
        return BRIGHTON_SESSION_STALE;
    };
    // SAFETY: all four output pointers are non-null.
    unsafe {
        *state_out = if state.started || state.sealed {
            state_code(&snapshot.state)
        } else {
            BRIGHTON_IOS_STOPPED
        };
        *retired = snapshot.retired_instructions;
        *virtual_time = snapshot.virtual_time;
        *jit = i32::from(snapshot.jit_available);
    }
    0
}

/// # Safety
/// `pixels` must point to `capacity` writable bytes.
#[no_mangle]
pub unsafe extern "C" fn brighton_session_frame(
    token: u64,
    pixels: *mut u8,
    capacity: usize,
) -> i32 {
    if pixels.is_null() {
        return BRIGHTON_SESSION_ARGUMENT;
    }
    let minimum = BootDevice::all()
        .iter()
        .map(|device| device.framebuffer_size() as usize)
        .min()
        .unwrap_or(0);
    if capacity < minimum {
        return BRIGHTON_SESSION_CAPACITY;
    }
    let mut guard = lock_runtime();
    let state = &mut *guard;
    if !check_token(state, token) {
        return BRIGHTON_SESSION_STALE;
    }
    let Some(info) = state.info.as_ref() else {
        return BRIGHTON_SESSION_STALE;
    };
    let size = info.frame_size;
    if capacity < size {
        return BRIGHTON_SESSION_CAPACITY;
    }
    state.reap_finished();
    let running = matches!(state.session.as_ref(), Some(SessionSlot::Running(_)));
    if running && !state.display_request(true).is_some() {
        return BRIGHTON_SESSION_STALE;
    }
    // SAFETY: pixels is non-null and has at least `size` writable bytes.
    let slice = unsafe { std::slice::from_raw_parts_mut(pixels, size) };
    if let Some(bridge) = &state.bridge {
        if bridge.shared.copy_frame_into(slice) {
            return 0;
        }
    }
    match state.session.as_mut() {
        Some(SessionSlot::Idle(session)) => {
            session.display.copy_current_frame(slice);
            0
        }
        _ => BRIGHTON_SESSION_STALE,
    }
}

/// # Safety
/// Width and height must be writable output pointers.
#[no_mangle]
pub unsafe extern "C" fn brighton_session_display_size(
    token: u64,
    width: *mut i32,
    height: *mut i32,
) -> i32 {
    if !width.is_null() {
        unsafe { *width = 0; }
    }
    if !height.is_null() {
        unsafe { *height = 0; }
    }
    if width.is_null() || height.is_null() {
        return BRIGHTON_SESSION_ARGUMENT;
    }
    let mut guard = lock_runtime();
    let state = &mut *guard;
    if !check_token(state, token) {
        return BRIGHTON_SESSION_STALE;
    }
    state.reap_finished();
    let Some(info) = state.info.as_ref() else {
        return BRIGHTON_SESSION_STALE;
    };
    unsafe {
        *width = info.width;
        *height = info.height;
    }
    0
}

/// # Safety
/// `showing` must be writable.
#[no_mangle]
pub unsafe extern "C" fn brighton_session_boot_screen(
    token: u64,
    showing: *mut i32,
) -> i32 {
    let Some(showing) = showing.as_mut() else {
        return BRIGHTON_SESSION_ARGUMENT;
    };
    *showing = 0;
    let mut guard = lock_runtime();
    let state = &mut *guard;
    if !check_token(state, token) {
        return BRIGHTON_SESSION_STALE;
    }
    state.reap_finished();
    let info = match state.session.as_mut() {
        Some(SessionSlot::Running(_)) => {
            state.bridge.as_ref().map(|bridge| bridge.shared.status().display)
        }
        Some(SessionSlot::Idle(session)) => Some(crate::bridge::DisplayInfo {
            boot_screen: session.0.display.shows_boot_screen(),
            panel_lit: session.0.display.is_lit(),
        }),
        None => None,
    };
    let Some(info) = info else {
        return BRIGHTON_SESSION_STALE;
    };
    *showing = i32::from(info.boot_screen);
    0
}

/// # Safety
/// `lit` must be writable.
#[no_mangle]
pub unsafe extern "C" fn brighton_session_panel_lit(token: u64, lit: *mut i32) -> i32 {
    let Some(lit) = lit.as_mut() else {
        return BRIGHTON_SESSION_ARGUMENT;
    };
    *lit = 1;
    let mut guard = lock_runtime();
    let state = &mut *guard;
    if !check_token(state, token) {
        return BRIGHTON_SESSION_STALE;
    }
    state.reap_finished();
    let panel = match state.session.as_mut() {
        Some(SessionSlot::Running(_)) => state
            .bridge
            .as_ref()
            .map(|bridge| bridge.shared.status().display.panel_lit),
        Some(SessionSlot::Idle(session)) => Some(session.0.display.is_lit()),
        None => None,
    };
    let Some(panel) = panel else {
        return BRIGHTON_SESSION_STALE;
    };
    if !panel {
        state.blank_deadline = 0;
    }
    let now = host_uptime_nanoseconds();
    *lit = i32::from(panel && now >= state.blank_deadline);
    0
}

/// # Safety
/// No pointers are dereferenced apart from the validated value arguments.
#[no_mangle]
pub unsafe extern "C" fn brighton_session_input(
    token: u64,
    kind: i32,
    touch_id: i32,
    x: f64,
    y: f64,
    pressed: i32,
) -> i32 {
    if pressed != 0 && pressed != 1 {
        return BRIGHTON_SESSION_ARGUMENT;
    }
    let event: InputEvent;
    let mut touched: Option<TouchPoint> = None;
    match kind {
        0..=2 => {
            if !(0..16).contains(&touch_id) || !x.is_finite() || !y.is_finite() || x < 0.0 || y < 0.0 {
                return BRIGHTON_SESSION_ARGUMENT;
            }
            let point = TouchPoint {
                x,
                y,
                touch_id: i64::from(touch_id),
            };
            touched = Some(point);
            event = match kind {
                0 => InputEvent::TouchBegan(point),
                1 => InputEvent::TouchMoved(point),
                _ => InputEvent::TouchEnded(point),
            };
        }
        3 => event = InputEvent::HomeButton { pressed: pressed != 0 },
        4 => event = InputEvent::PowerButton { pressed: pressed != 0 },
        5 => event = InputEvent::VolumeUp { pressed: pressed != 0 },
        6 => event = InputEvent::VolumeDown { pressed: pressed != 0 },
        _ => return BRIGHTON_SESSION_ARGUMENT,
    }
    let mut guard = lock_runtime();
    let state = &mut *guard;
    if !check_token(state, token) {
        return BRIGHTON_SESSION_STALE;
    }
    state.reap_finished();
    let Some(info) = state.info.as_ref() else {
        return BRIGHTON_SESSION_STALE;
    };
    let panel_width = info.width as f64;
    let panel_height = info.height as f64;
    if let Some(point) = touched {
        if point.x >= panel_width || point.y >= panel_height {
            return BRIGHTON_SESSION_ARGUMENT;
        }
    }
    let running = state
        .snapshot()
        .is_some_and(|snapshot| snapshot.state == State::Running);
    if !state.started || state.sealed || !running {
        return BRIGHTON_SESSION_STATE;
    }
    if matches!(event, InputEvent::PowerButton { pressed: true }) {
        let lit = state
            .display_request(false)
            .map(|info| info.panel_lit)
            .unwrap_or(false);
        let now = host_uptime_nanoseconds();
        state.blank_deadline = if lit && state.blank_deadline <= now {
            now.wrapping_add(BLANK_NANOSECONDS)
        } else {
            0
        };
    }
    if matches!(state.session.as_ref(), Some(SessionSlot::Running(_))) {
        if let Some(bridge) = &state.bridge {
            bridge.push_input(event);
        }
    } else if let Some(SessionSlot::Idle(session)) = state.session.as_mut() {
        session.send(event);
    }
    0
}

/// # Safety
/// `error` must be valid for `capacity` writable bytes.
#[no_mangle]
pub unsafe extern "C" fn brighton_session_error(
    token: u64,
    error: *mut c_char,
    capacity: usize,
) -> i32 {
    if runtime_message("", error, capacity) != 0 {
        return BRIGHTON_SESSION_ARGUMENT;
    }
    let mut guard = lock_runtime();
    let state = &mut *guard;
    if !check_token(state, token) {
        return BRIGHTON_SESSION_STALE;
    }
    state.reap_finished();
    let Some(snapshot) = state.snapshot() else {
        return BRIGHTON_SESSION_STALE;
    };
    let message = if let Some(failure) = state.storage_error() {
        failure
    } else {
        match &snapshot.state {
            State::Panicked(reason) | State::Halted(reason) => reason.clone(),
            _ => String::new(),
        }
    };
    runtime_message(&message, error, capacity)
}

/// # Safety
/// `buffer` must be valid for `capacity` writable bytes.
#[no_mangle]
pub unsafe extern "C" fn brighton_session_messages(
    token: u64,
    buffer: *mut c_char,
    capacity: usize,
) -> i32 {
    if buffer.is_null() || capacity < 2 || capacity > 4096 {
        return BRIGHTON_SESSION_ARGUMENT;
    }
    // SAFETY: buffer is non-null and capacity >= 2.
    unsafe { *buffer = 0; }
    let mut guard = lock_runtime();
    let state = &mut *guard;
    if !check_token(state, token) {
        return BRIGHTON_SESSION_STALE;
    }
    state.reap_finished();
    if matches!(state.session.as_ref(), Some(SessionSlot::Running(_))) {
        let _ = state.running_request(|reply| Command::DrainMessages { reply });
    }
    if state.message_offset == state.messages.len() {
        let Some(snapshot) = state.snapshot() else {
            return BRIGHTON_SESSION_STALE;
        };
        let mut messages = String::new();
        if let Some(bridge) = &state.bridge {
            messages.push_str(&String::from_utf8_lossy(&bridge.shared.take_messages()));
        }
        if let Some(SessionSlot::Idle(session)) = state.session.as_mut() {
            messages.push_str(&session.0.new_diagnostics());
            messages.push_str(&session.0.new_kernel_messages());
        }
        let touch = snapshot.touch_diagnostics;
        if touch != state.touch_diagnostics {
            messages.push_str("\n[brighton] ");
            messages.push_str(&touch);
            messages.push('\n');
            state.touch_diagnostics = touch;
        }
        state.messages = messages.into_bytes();
        state.message_offset = 0;
    }
    let count = (capacity - 1).min(state.messages.len() - state.message_offset);
    // SAFETY: buffer has capacity bytes; count < capacity.
    unsafe {
        for index in 0..count {
            *buffer.add(index) = state.messages[state.message_offset + index] as c_char;
        }
        *buffer.add(count) = 0;
    }
    state.message_offset += count;
    0
}

/// # Safety
/// `values` and `count` must be valid writable outputs.
#[no_mangle]
pub unsafe extern "C" fn brighton_session_statistics(
    token: u64,
    values: *mut u64,
    capacity: usize,
    count: *mut usize,
) -> i32 {
    if !count.is_null() {
        unsafe { *count = 0; }
    }
    if values.is_null() || count.is_null() || capacity == 0 || capacity > 1024 {
        return BRIGHTON_SESSION_ARGUMENT;
    }
    let mut guard = lock_runtime();
    let state = &mut *guard;
    if !check_token(state, token) {
        return BRIGHTON_SESSION_STALE;
    }
    let Some(current) = state.statistics_snapshot() else {
        return BRIGHTON_SESSION_STALE;
    };
    let shown = capacity.min(current.len());
    // SAFETY: values has capacity >= shown slots.
    unsafe {
        for (index, statistic) in current.iter().take(shown).enumerate() {
            *values.add(index) = statistic.value;
        }
        *count = current.len();
    }
    0
}

/// # Safety
/// `buffer` must be valid for `capacity` writable bytes.
#[no_mangle]
pub unsafe extern "C" fn brighton_session_statistic_names(
    token: u64,
    buffer: *mut c_char,
    capacity: usize,
    length: *mut usize,
) -> i32 {
    if !length.is_null() {
        unsafe { *length = 0; }
    }
    if buffer.is_null() || length.is_null() || capacity == 0 || capacity > 65536 {
        return BRIGHTON_SESSION_ARGUMENT;
    }
    // SAFETY: buffer is non-null and capacity >= 1.
    unsafe { *buffer = 0; }
    let mut guard = lock_runtime();
    let state = &mut *guard;
    if !check_token(state, token) {
        return BRIGHTON_SESSION_STALE;
    }
    let Some(current) = state.statistics_snapshot() else {
        return BRIGHTON_SESSION_STALE;
    };
    let mut text = String::new();
    for statistic in current {
        text.push_str(&format!(
            "{}\t{}\n",
            statistic.name,
            i32::from(statistic.level)
        ));
    }
    let bytes = text.as_bytes();
    // SAFETY: length is non-null.
    unsafe { *length = bytes.len(); }
    if bytes.len() >= capacity {
        return BRIGHTON_SESSION_CAPACITY;
    }
    // SAFETY: buffer has capacity > bytes.len() writable bytes.
    unsafe {
        for (index, byte) in bytes.iter().enumerate() {
            *buffer.add(index) = *byte as c_char;
        }
        *buffer.add(bytes.len()) = 0;
    }
    0
}

/// # Safety
/// `buffer` must be valid for `capacity` writable bytes.
#[no_mangle]
pub unsafe extern "C" fn brighton_session_tables(
    token: u64,
    buffer: *mut c_char,
    capacity: usize,
    length: *mut usize,
) -> i32 {
    if !length.is_null() {
        unsafe { *length = 0; }
    }
    if buffer.is_null() || length.is_null() || capacity == 0 || capacity > 65536 {
        return BRIGHTON_SESSION_ARGUMENT;
    }
    // SAFETY: buffer is non-null and capacity >= 1.
    unsafe { *buffer = 0; }
    let mut guard = lock_runtime();
    let state = &mut *guard;
    if !check_token(state, token) {
        return BRIGHTON_SESSION_STALE;
    }
    let Some(text) = state.tables_snapshot() else {
        return BRIGHTON_SESSION_STALE;
    };
    let bytes = text.as_bytes();
    // SAFETY: length is non-null.
    unsafe { *length = bytes.len(); }
    if bytes.len() >= capacity {
        return BRIGHTON_SESSION_CAPACITY;
    }
    unsafe {
        for (index, byte) in bytes.iter().enumerate() {
            *buffer.add(index) = *byte as c_char;
        }
        *buffer.add(bytes.len()) = 0;
    }
    0
}

/// # Safety
/// `buffer` must be valid for `capacity` writable bytes.
#[no_mangle]
pub unsafe extern "C" fn brighton_session_launches(
    token: u64,
    buffer: *mut c_char,
    capacity: usize,
) -> i32 {
    if buffer.is_null() || capacity < 2 || capacity > 4096 {
        return BRIGHTON_SESSION_ARGUMENT;
    }
    // SAFETY: buffer is non-null and capacity >= 2.
    unsafe { *buffer = 0; }
    let mut guard = lock_runtime();
    let state = &mut *guard;
    if !check_token(state, token) {
        return BRIGHTON_SESSION_STALE;
    }
    state.reap_finished();
    if matches!(state.session.as_ref(), Some(SessionSlot::Running(_))) {
        let _ = state.running_request(|reply| Command::DrainMessages { reply });
    }
    if state.launch_offset == state.launches.len() {
        if state.session.is_none() {
            return BRIGHTON_SESSION_STALE;
        }
        let mut launches = Vec::new();
        if let Some(bridge) = &state.bridge {
            launches.extend_from_slice(&bridge.shared.take_launches());
        }
        if let Some(SessionSlot::Idle(session)) = state.session.as_mut() {
            launches.extend_from_slice(session.0.new_launches().as_bytes());
        }
        state.launches = launches;
        state.launch_offset = 0;
    }
    let count = (capacity - 1).min(state.launches.len() - state.launch_offset);
    // SAFETY: buffer has capacity bytes; count < capacity.
    unsafe {
        for index in 0..count {
            *buffer.add(index) =
                state.launches[state.launch_offset + index] as c_char;
        }
        *buffer.add(count) = 0;
    }
    state.launch_offset += count;
    0
}

/// # Safety
/// Output pointers must be valid for the requested arrays.
#[no_mangle]
pub unsafe extern "C" fn brighton_session_vibration(
    token: u64,
    durations: *mut u32,
    amplitudes: *mut u32,
    capacity: usize,
    count: *mut i32,
) -> i32 {
    if !count.is_null() {
        unsafe { *count = -1; }
    }
    if durations.is_null() || amplitudes.is_null() || count.is_null() || capacity != 32 {
        return BRIGHTON_SESSION_ARGUMENT;
    }
    let mut guard = lock_runtime();
    let state = &mut *guard;
    if !check_token(state, token) {
        return BRIGHTON_SESSION_STALE;
    }
    state.reap_finished();
    let request = if let Some(bridge) = &state.bridge {
        let mut queue = bridge
            .vibrations
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if queue.is_empty() {
            None
        } else {
            Some(queue.remove(0))
        }
    } else {
        match state.session.as_mut() {
            Some(SessionSlot::Idle(session)) => session.next_vibration(),
            _ => return BRIGHTON_SESSION_STALE,
        }
    };
    let Some(request) = request else {
        return 0;
    };
    let length = request.durations.len().min(request.amplitudes.len()).min(32);
    // SAFETY: both arrays have 32 slots and length <= 32.
    unsafe {
        for index in 0..length {
            *durations.add(index) = request.durations[index];
            *amplitudes.add(index) = request.amplitudes[index];
        }
        *count = length as i32;
    }
    0
}

/// # Safety
/// Output pointers must be valid and `samples` must have `capacity` floats.
#[no_mangle]
pub unsafe extern "C" fn brighton_session_audio(
    token: u64,
    samples: *mut f32,
    capacity: usize,
    rate: *mut u32,
    count: *mut i32,
    dropped: *mut u64,
) -> i32 {
    if !rate.is_null() {
        unsafe { *rate = 0; }
    }
    if !count.is_null() {
        unsafe { *count = 0; }
    }
    if !dropped.is_null() {
        unsafe { *dropped = 0; }
    }
    if samples.is_null()
        || rate.is_null()
        || count.is_null()
        || dropped.is_null()
        || !(2..=8192).contains(&capacity)
        || capacity % 2 != 0
    {
        return BRIGHTON_SESSION_ARGUMENT;
    }
    let mut guard = lock_runtime();
    let state = &mut *guard;
    if !check_token(state, token) {
        return BRIGHTON_SESSION_STALE;
    }
    state.reap_finished();
    let audio = if let Some(bridge) = &state.bridge {
        bridge.audio.clone()
    } else {
        match state.session.as_mut() {
            Some(SessionSlot::Idle(session)) => session.0.audio.clone(),
            _ => return BRIGHTON_SESSION_STALE,
        }
    };
    // SAFETY: samples has capacity floats.
    let slice = unsafe { std::slice::from_raw_parts_mut(samples, capacity) };
    let result = audio.read(slice);
    unsafe {
        *rate = result.rate;
        *count = result.count as i32;
        *dropped = result.dropped;
    }
    0
}

#[no_mangle]
pub extern "C" fn brighton_session_wait_audio(token: u64, milliseconds: i32) -> i32 {
    if !(0..=250).contains(&milliseconds) {
        return BRIGHTON_SESSION_ARGUMENT;
    }
    let audio = {
        let mut guard = lock_runtime();
        let state = &mut *guard;
        if !check_token(state, token) {
            return BRIGHTON_SESSION_STALE;
        }
        state.reap_finished();
        if let Some(bridge) = &state.bridge {
            Some(bridge.audio.clone())
        } else {
            match state.session.as_ref() {
                Some(SessionSlot::Idle(session)) => Some(session.0.audio.clone()),
                _ => None,
            }
        }
    };
    let Some(audio) = audio else {
        return BRIGHTON_SESSION_STALE;
    };
    i32::from(audio.wait(i64::from(milliseconds)))
}

/// # Safety
/// `bytes` must be valid for `capacity` writable bytes.
#[no_mangle]
pub unsafe extern "C" fn brighton_session_wifi_request(
    token: u64,
    bytes: *mut u8,
    capacity: usize,
) -> i32 {
    if bytes.is_null() || capacity != BrightonWiFiBridge::SIZE {
        return BRIGHTON_SESSION_ARGUMENT;
    }
    let mut guard = lock_runtime();
    let state = &mut *guard;
    if !check_token(state, token) {
        return BRIGHTON_SESSION_STALE;
    }
    state.reap_finished();
    let mut result = state.running_request(|reply| Command::WifiRequest { reply });
    if matches!(result, Err(RequestOutcome::Timeout)) {
        return BRIGHTON_SESSION_STATE;
    }
    if matches!(result, Err(RequestOutcome::NotRunning)) {
        result = match state.session.as_mut() {
            Some(SessionSlot::Idle(session)) => Ok(session.0.wifi.next()),
            _ => return BRIGHTON_SESSION_STALE,
        };
    }
    let Some(request) = result.unwrap() else {
        return 0;
    };
    // SAFETY: capacity == message size, request.len() <= size.
    unsafe {
        std::slice::from_raw_parts_mut(bytes, capacity)
            .copy_from_slice(&request);
    }
    request.len() as i32
}

/// # Safety
/// `bytes` must point to `length` readable bytes.
#[no_mangle]
pub unsafe extern "C" fn brighton_session_wifi_reply(
    token: u64,
    bytes: *const u8,
    length: usize,
) -> i32 {
    if bytes.is_null() || length != BrightonWiFiBridge::SIZE {
        return BRIGHTON_SESSION_ARGUMENT;
    }
    let mut guard = lock_runtime();
    let state = &mut *guard;
    if !check_token(state, token) {
        return BRIGHTON_SESSION_STALE;
    }
    state.reap_finished();
    // SAFETY: bytes has length == message size readable bytes.
    let slice = unsafe { std::slice::from_raw_parts(bytes, length) };
    let owned = slice.to_vec();
    let mut result = state.running_request(|reply| Command::WifiReply {
        bytes: owned.clone(),
        reply,
    });
    if matches!(result, Err(RequestOutcome::Timeout)) {
        return BRIGHTON_SESSION_STATE;
    }
    if matches!(result, Err(RequestOutcome::NotRunning)) {
        result = match state.session.as_mut() {
            Some(SessionSlot::Idle(session)) => Ok(session.0.wifi.reply(&owned)),
            _ => return BRIGHTON_SESSION_STALE,
        };
    }
    if result.unwrap() {
        0
    } else {
        -1
    }
}

fn prepare_ios(
    directory: *const c_char,
    length: usize,
    error: *mut c_char,
    capacity: usize,
    options: Option<&BrightonDiskOptions>,
    device: DeviceKind,
) -> i32 {
    if error.is_null() || capacity <= 1 || capacity > 4096 {
        return BRIGHTON_SESSION_ARGUMENT;
    }
    // SAFETY: error is non-null and capacity <= 4096.
    unsafe { *error = 0; }
    let guard = lock_runtime();
    if guard.session.is_some() {
        let _ = runtime_message("stop the ios before preparing firmware", error, capacity);
        return BRIGHTON_SESSION_STATE;
    }
    let result: Result<(), String> = (|| {
        let root = path_from_c(directory, length)?;
        ios_preparation::prepare(
            &root.join("components"),
            &root.join("resources"),
            &root.join("output"),
            &root.join("cydia"),
            options,
            device,
        )
        .map_err(|error| error.to_string())
    })();
    match result {
        Ok(()) => 0,
        Err(message) => {
            let _ = runtime_message(&message, error, capacity);
            BRIGHTON_SESSION_STORAGE
        }
    }
}

/// # Safety
/// `directory` and `error` must be valid for their stated lengths.
#[no_mangle]
pub unsafe extern "C" fn brighton_ios_prepare(
    directory: *const c_char,
    length: usize,
    error: *mut c_char,
    capacity: usize,
) -> i32 {
    prepare_ios(
        directory,
        length,
        error,
        capacity,
        None,
        DeviceKind::IPodTouch4,
    )
}

/// # Safety
/// `directory`, `time_zone` and `error` must be valid for their lengths.
#[no_mangle]
pub unsafe extern "C" fn brighton_ios_prepare_with_options(
    directory: *const c_char,
    length: usize,
    bytes: u64,
    flags: u32,
    time_zone: *const c_char,
    time_zone_length: usize,
    utc_offset: i32,
    error: *mut c_char,
    capacity: usize,
) -> i32 {
    // SAFETY: forwarding the same validated pointers.
    unsafe {
        brighton_ios_prepare_for_device(
            directory,
            length,
            0,
            bytes,
            flags,
            time_zone,
            time_zone_length,
            utc_offset,
            error,
            capacity,
        )
    }
}

/// # Safety
/// `directory`, `time_zone` and `error` must be valid for their lengths.
#[no_mangle]
pub unsafe extern "C" fn brighton_ios_prepare_for_device(
    directory: *const c_char,
    length: usize,
    device_index: i32,
    bytes: u64,
    flags: u32,
    time_zone: *const c_char,
    time_zone_length: usize,
    utc_offset: i32,
    error: *mut c_char,
    capacity: usize,
) -> i32 {
    if runtime_message("", error, capacity) != 0 {
        return BRIGHTON_SESSION_ARGUMENT;
    }
    let result: Result<i32, String> = (|| {
        let Some(device) = boot_device_by_index(device_index) else {
            return Err(HFSPlusError::unsupported("unknown ios device").to_string());
        };
        if time_zone_length > 64 || (time_zone_length > 0 && time_zone.is_null()) {
            return Err(HFSPlusError::unsupported("disk options, time zone name length").to_string());
        }
        let zone = if time_zone_length == 0 {
            String::new()
        } else {
            // SAFETY: time_zone is non-null and has time_zone_length bytes.
            let raw = unsafe {
                std::slice::from_raw_parts(time_zone as *const u8, time_zone_length)
            };
            String::from_utf8_lossy(raw).into_owned()
        };
        let options = BrightonDiskOptions::new(
            bytes,
            flags,
            zone.clone(),
            if zone.is_empty() {
                None
            } else {
                Some(i64::from(utc_offset))
            },
        )
        .map_err(|error| error.to_string())?;
        let device = firmware_device_kind(&device);
        if error.is_null() || capacity <= 1 || capacity > 4096 {
            return Ok(BRIGHTON_SESSION_ARGUMENT);
        }
        // SAFETY: error is non-null and capacity <= 4096.
        unsafe { *error = 0; }
        let guard = lock_runtime();
        if guard.session.is_some() {
            let _ = runtime_message(
                "stop the ios before preparing firmware",
                error,
                capacity,
            );
            return Ok(BRIGHTON_SESSION_STATE);
        }
        let preparation: Result<(), String> = (|| {
            let root = path_from_c(directory, length)?;
            ios_preparation::prepare(
                &root.join("components"),
                &root.join("resources"),
                &root.join("output"),
                &root.join("cydia"),
                Some(&options),
                device,
            )
            .map_err(|error| error.to_string())
        })();
        Ok(match preparation {
            Ok(()) => 0,
            Err(message) => {
                let _ = runtime_message(&message, error, capacity);
                BRIGHTON_SESSION_STORAGE
            }
        })
    })();
    match result {
        Ok(code) => code,
        Err(message) => {
            let _ = runtime_message(&message, error, capacity);
            BRIGHTON_SESSION_ARGUMENT
        }
    }
}

/// # Safety
/// `directory` and `error` must be valid for their lengths.
#[no_mangle]
pub unsafe extern "C" fn brighton_ios_resize(
    directory: *const c_char,
    length: usize,
    bytes: u64,
    error: *mut c_char,
    capacity: usize,
) -> i32 {
    if runtime_message("", error, capacity) != 0 {
        return BRIGHTON_SESSION_ARGUMENT;
    }
    let guard = lock_runtime();
    if guard.session.is_some() {
        let _ = runtime_message("stop the ios before resizing its disk", error, capacity);
        return BRIGHTON_SESSION_STATE;
    }
    let result: Result<(), String> = (|| {
        let root = path_from_c(directory, length)?;
        let kernel = read_file_limited(&root.join("kernel.macho"), 64 << 20)?;
        if !BrightonBlockDisk::supports(&kernel) {
            return Err(HFSPlusError::unsupported(
                "disk resizing requires the 10B500, 9B206 or 7C145 kernel",
            )
            .to_string());
        }
        BrightonDiskResize::resize(&root.join("disk.hfs"), bytes)
            .map_err(|error| error.to_string())
    })();
    match result {
        Ok(()) => 0,
        Err(message) => {
            let _ = runtime_message(&message, error, capacity);
            BRIGHTON_SESSION_STORAGE
        }
    }
}

/// # Safety
/// `disk`, `report` and `error` must be valid for their lengths.
#[no_mangle]
pub unsafe extern "C" fn brighton_disk_apps(
    disk: *const c_char,
    disk_length: usize,
    report: *const c_char,
    report_length: usize,
    error: *mut c_char,
    error_capacity: usize,
) -> i32 {
    if runtime_message("", error, error_capacity) != 0 {
        return BRIGHTON_SESSION_ARGUMENT;
    }
    let guard = lock_runtime();
    if guard.session.is_some() {
        let _ = runtime_message("stop the ios before editing its disk", error, error_capacity);
        return BRIGHTON_SESSION_STATE;
    }
    let result: Result<(), String> = (|| {
        let report_directory = path_from_c(report, report_length)?;
        let disk_path = path_from_c(disk, disk_length)?;
        let json = BrightonDiskCommands::apps(&disk_path, &report_directory)
            .map_err(|error| error.to_string())?;
        write_runtime_file(&report_directory.join("apps.json"), json.as_bytes())
            .map_err(|error| error.to_string())
    })();
    match result {
        Ok(()) => 0,
        Err(message) => {
            let _ = runtime_message(&message, error, error_capacity);
            BRIGHTON_SESSION_STORAGE
        }
    }
}

fn write_runtime_file(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "brighton".to_owned());
    let temporary = path.with_file_name(format!(".{name}-{nanos}.tmp"));
    fs::write(&temporary, bytes)?;
    match fs::rename(&temporary, path) {
        Ok(()) => Ok(()),
        Err(error) => {
            let _ = fs::remove_file(&temporary);
            Err(error)
        }
    }
}

/// # Safety
/// `disk`, `job` and `error` must be valid for their lengths.
#[no_mangle]
pub unsafe extern "C" fn brighton_disk_apply(
    disk: *const c_char,
    disk_length: usize,
    job: *const c_char,
    job_length: usize,
    error: *mut c_char,
    error_capacity: usize,
) -> i32 {
    if runtime_message("", error, error_capacity) != 0 {
        return BRIGHTON_SESSION_ARGUMENT;
    }
    let guard = lock_runtime();
    if guard.session.is_some() {
        let _ = runtime_message("stop the ios before editing its disk", error, error_capacity);
        return BRIGHTON_SESSION_STATE;
    }
    let result: Result<(), String> = (|| {
        if job.is_null() || job_length == 0 || job_length > BRIGHTON_DISK_JOB_LIMIT {
            return Err("The file name is invalid.".to_owned());
        }
        let disk_path = path_from_c(disk, disk_length)?;
        // SAFETY: job is non-null and job_length bytes are readable.
        let bytes = unsafe {
            std::slice::from_raw_parts(job as *const u8, job_length)
        };
        BrightonDiskCommands::apply(&disk_path, bytes).map_err(|error| error.to_string())
    })();
    match result {
        Ok(()) => 0,
        Err(message) => {
            let _ = runtime_message(&message, error, error_capacity);
            BRIGHTON_SESSION_STORAGE
        }
    }
}

/// # Safety
/// `disk`, `stage` and `error` must be valid for their lengths.
#[no_mangle]
pub unsafe extern "C" fn brighton_ios_cydia_install(
    disk: *const c_char,
    disk_length: usize,
    stage: *const c_char,
    stage_length: usize,
    error: *mut c_char,
    capacity: usize,
) -> i32 {
    if runtime_message("", error, capacity) != 0 {
        return BRIGHTON_SESSION_ARGUMENT;
    }
    let guard = lock_runtime();
    if guard.session.is_some() {
        return BRIGHTON_SESSION_STORAGE;
    }
    let result: Result<(), String> = (|| {
        let disk_path = path_from_c(disk, disk_length)?;
        let stage_path = path_from_c(stage, stage_length)?;
        let mut editor = BrightonDiskEditor::new(&disk_path).map_err(|error| error.to_string())?;
        editor
            .install_cydia(&stage_path)
            .map_err(|error| error.to_string())?;
        editor.commit().map_err(|error| error.to_string())?;
        Ok(())
    })();
    match result {
        Ok(()) => 0,
        Err(message) => {
            let _ = runtime_message(&message, error, capacity);
            -4
        }
    }
}

/// # Safety
/// `disk`, `daemon`, `driver` and `error` must be valid for their lengths.
#[no_mangle]
pub unsafe extern "C" fn brighton_ios_wifi_install(
    disk: *const c_char,
    disk_length: usize,
    daemon: *const u8,
    daemon_length: usize,
    driver: *const u8,
    driver_length: usize,
    error: *mut c_char,
    capacity: usize,
) -> i32 {
    if runtime_message("", error, capacity) != 0
        || daemon.is_null()
        || driver.is_null()
        || !(128..=1_048_576).contains(&daemon_length)
        || !(128..=1_048_576).contains(&driver_length)
    {
        return BRIGHTON_SESSION_ARGUMENT;
    }
    let guard = lock_runtime();
    if guard.session.is_some() {
        return BRIGHTON_SESSION_STORAGE;
    }
    let daemon_bytes = unsafe {
        std::slice::from_raw_parts(daemon, daemon_length)
    }
    .to_vec();
    let driver_bytes = unsafe {
        std::slice::from_raw_parts(driver, driver_length)
    }
    .to_vec();
    let result: Result<(), String> = (|| {
        let disk_path = path_from_c(disk, disk_length)?;
        let mut editor = BrightonDiskEditor::new(&disk_path).map_err(|error| error.to_string())?;
        editor
            .install_ios5_network(&daemon_bytes, &driver_bytes)
            .map_err(|error| error.to_string())?;
        editor
            .skip_ios5_activation()
            .map_err(|error| error.to_string())?;
        editor.commit().map_err(|error| error.to_string())?;
        Ok(())
    })();
    match result {
        Ok(()) => 0,
        Err(message) => {
            let _ = runtime_message(&message, error, capacity);
            -4
        }
    }
}
