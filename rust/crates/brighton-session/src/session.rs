//! One powered-on iOS run, ported from `engine/session/EmulationSession.swift`.
//!
//! Swift drove the guest on a dedicated thread with Foundation locks and
//! C callbacks. This port keeps all session logic synchronous and single
//! threaded: the CPU interpreter, platform devices and hooks share `Rc` state,
//! so the emulation loop runs on the caller's thread. Hosts that need a
//! separate emulation thread can run [`EmulationSession::start`] on one and
//! marshal control calls themselves; the hypervisor/network/GL host sides are
//! behind trait boundaries in this crate.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet, VecDeque};
use std::fmt;
use std::fs;
use std::io::Read;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use brighton_boot::block_disk::{BlockDiskCpu, BrightonBlockDisk};
use brighton_boot::device::BrightonDevice as BootDevice;
use brighton_boot::{
    BootstrapError, ConfigurationError, Firmware, KernelBootstrap, KernelEntries,
    IOSMemoryLayout, PreparationError, SoC,
};
use brighton_cpu::armv7::{Access as CpuAccess, Cpu};
use brighton_cpu_dbt::dbt_engine::{RunResult as DbtRunResult, Statistics as DbtStatistics};
use brighton_display::device::{
    BrightonDevice as DisplayDevice, BrightonFirmware, BrightonSoC,
};
use brighton_display::display::{
    DisplayDart, DisplayScanout, H2PDart, IOSFramebuffer,
};
use brighton_display::gl::BrightonGLBackend;
use brighton_firmware::disk_editor::DiskEditorError;
use brighton_firmware::hfs::{FileVolumeSource, HFSPlusError};
use brighton_firmware::hfs_volume::HFSPlusVolume;
use brighton_firmware::host_files::host_file_info;
use brighton_firmware::rootfs::RootFilesystemBuilder;
use brighton_hooks::{
    Access as HookAccess, AudioDevice, BrightonAudioBuffer, BrightonCydiaLifecycle,
    BrightonDesktopLink, BrightonIOSAudio, BrightonIOSCall, BrightonIOSLaunches,
    BrightonIOSWiFi, BrightonIOS5WiFi,
    BrightonWiFiBridge, BrightonVibration, Cpsr as HookCpsr, GuestMemory, HookContext,
    IOSAccommodations,
};
use brighton_host::{DiskError, HostDisk};
use brighton_input::InputEvent;
use brighton_memory::{
    FastPathRegion, FlatPhysicalMemory, MemoryAccessError, MemoryBus, ReservationError,
    SharedSegmentedMemoryBus,
};
use brighton_platform::device::BrightonDevice as PlatformDevice;
use brighton_platform::{
    PlatformCpu, S5L8922XCPUPower, S5L8930XPlatform, S5L8930XDART, S5L8922XDART,
    SharedMemory, SST25VF080BFlash,
};

use crate::bridge::{
    BridgeHandle, BridgeReceiver, BridgeShared, Command, DisplayInfo, Status,
};
use crate::dbt_session::{CodeWatchBus, DbtSession, DbtShared};
use crate::gl_session::{self, SessionGl};
use crate::network_link::{
    BrightonNetworkError, BrightonNetworkLink, NetworkBackend,
};
use crate::work_timing::BrightonWorkTiming;

/// The developer option "collect data" static flag from Swift's
/// `EmulationSession.collectingData`.
static COLLECTING_DATA: AtomicBool = AtomicBool::new(false);
/// Bring-up runs let iOS time race ahead instead of pacing to the host clock.
static UNPACED: AtomicBool = AtomicBool::new(false);
static CLOCK_ORIGIN: OnceLock<Instant> = OnceLock::new();

pub fn set_collecting_data(enabled: bool) {
    COLLECTING_DATA.store(enabled, Ordering::Relaxed);
}

pub fn collecting_data() -> bool {
    COLLECTING_DATA.load(Ordering::Relaxed)
}

pub fn set_unpaced(enabled: bool) {
    UNPACED.store(enabled, Ordering::Relaxed);
}

pub fn unpaced() -> bool {
    UNPACED.load(Ordering::Relaxed)
}

/// Host monotonic clock in nanoseconds, the equivalent of
/// `DispatchTime.now().uptimeNanoseconds`.
pub fn host_uptime_nanoseconds() -> u64 {
    let origin = CLOCK_ORIGIN.get_or_init(Instant::now);
    origin
        .elapsed()
        .as_nanos()
        .min(u128::from(u64::MAX)) as u64
}

/// Session lifecycle state, matching `EmulationSession.State`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum State {
    Running,
    Stopped,
    /// iOS shut itself down.
    ShutDown,
    /// iOS asked to restart.
    Restarting,
    Panicked(String),
    Halted(String),
}

impl State {
    pub fn is_running(&self) -> bool {
        matches!(self, Self::Running)
    }
}

pub const HALT_FLAG: u32 = 1 << 3;

/// Why a session could not be created or a disk operation failed.
#[derive(Debug)]
pub enum SessionError {
    InvalidDiskSize(u64),
    UnknownDevice,
    InvalidNORSize(u64),
    InvalidDeviceTree,
    Configuration(ConfigurationError),
    Bootstrap(BootstrapError),
    Hfs(HFSPlusError),
    DiskEditor(DiskEditorError),
    Io(std::io::Error),
    Disk(DiskError),
    Reservation(ReservationError),
    Network(BrightonNetworkError),
    Unsupported(String),
}

impl fmt::Display for SessionError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidDiskSize(size) => write!(formatter, "invalid ios disk size: {size}"),
            Self::UnknownDevice => write!(formatter, "unknown ios device"),
            Self::InvalidNORSize(size) => write!(formatter, "invalid ios boot flash size: {size}"),
            Self::InvalidDeviceTree => write!(formatter, "invalid ios device tree"),
            Self::Configuration(error) => write!(formatter, "{error}"),
            Self::Bootstrap(error) => write!(formatter, "{error}"),
            Self::Hfs(error) => write!(formatter, "{error}"),
            Self::DiskEditor(error) => write!(formatter, "{error}"),
            Self::Io(error) => write!(formatter, "{error}"),
            Self::Disk(error) => write!(formatter, "{error}"),
            Self::Reservation(error) => write!(formatter, "{error}"),
            Self::Network(error) => write!(formatter, "{error}"),
            Self::Unsupported(message) => write!(formatter, "{message}"),
        }
    }
}

impl std::error::Error for SessionError {}

impl From<PreparationError> for SessionError {
    fn from(error: PreparationError) -> Self {
        match error {
            PreparationError::InvalidDeviceTree => Self::InvalidDeviceTree,
            other => Self::Bootstrap(BootstrapError::Preparation(other)),
        }
    }
}

impl From<ConfigurationError> for SessionError {
    fn from(error: ConfigurationError) -> Self {
        Self::Configuration(error)
    }
}

impl From<BootstrapError> for SessionError {
    fn from(error: BootstrapError) -> Self {
        Self::Bootstrap(error)
    }
}

impl From<HFSPlusError> for SessionError {
    fn from(error: HFSPlusError) -> Self {
        Self::Hfs(error)
    }
}

impl From<DiskEditorError> for SessionError {
    fn from(error: DiskEditorError) -> Self {
        Self::DiskEditor(error)
    }
}

impl From<std::io::Error> for SessionError {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error)
    }
}

impl From<DiskError> for SessionError {
    fn from(error: DiskError) -> Self {
        Self::Disk(error)
    }
}

impl From<ReservationError> for SessionError {
    fn from(error: ReservationError) -> Self {
        Self::Reservation(error)
    }
}

impl From<BrightonNetworkError> for SessionError {
    fn from(error: BrightonNetworkError) -> Self {
        Self::Network(error)
    }
}

/// A snapshot of the session taken by `snapshot()`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Snapshot {
    pub state: State,
    pub retired_instructions: u64,
    pub virtual_time: u64,
    pub touch_diagnostics: String,
    pub jit_available: bool,
}

/// The result of stopping a session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StopResult {
    pub state: State,
    /// False means the mapped iOS disk could not be durably committed; keep
    /// the session alive so the caller can retry.
    pub storage_flushed: bool,
}

/// One counter of the developer report.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Statistic {
    pub name: String,
    pub level: bool,
    pub value: u64,
}

/// Input buttons tracked for hold-and-release timing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Button {
    Home,
    Power,
    VolumeUp,
    VolumeDown,
}

/// Options for creating a session, replacing the Swift initializer defaults.
pub struct SessionOptions {
    pub persistent: bool,
    pub network: bool,
    pub desktop_link: bool,
    pub ram_bytes: Option<usize>,
    pub boot_arguments: Option<String>,
    pub gl_backend: Option<Box<dyn BrightonGLBackend>>,
    pub network_control: Option<BrightonWiFiBridge>,
    pub network_backend: Option<Box<dyn NetworkBackend>>,
}

impl Default for SessionOptions {
    fn default() -> Self {
        Self {
            persistent: false,
            network: false,
            desktop_link: false,
            ram_bytes: None,
            boot_arguments: None,
            gl_backend: None,
            network_control: None,
            network_backend: None,
        }
    }
}

#[derive(Clone)]
pub struct SharedBus(SharedSegmentedMemoryBus);

impl MemoryBus for SharedBus {
    fn length(&self) -> usize {
        self.0.length_shared()
    }
    fn window(&self) -> Option<(u32, u64)> {
        None
    }
    fn read_byte(&mut self, address: u32) -> Result<u8, MemoryAccessError> {
        self.0.read_byte_shared(address)
    }
    fn read_word16(&mut self, address: u32) -> Result<u16, MemoryAccessError> {
        self.0.read_word16_shared(address)
    }
    fn read_word32(&mut self, address: u32) -> Result<u32, MemoryAccessError> {
        self.0.read_word32_shared(address)
    }
    fn write_byte(&mut self, value: u8, address: u32) -> Result<(), MemoryAccessError> {
        self.0.write_byte_shared(value, address)
    }
    fn write_word16(&mut self, value: u16, address: u32) -> Result<(), MemoryAccessError> {
        self.0.write_word16_shared(value, address)
    }
    fn write_word32(&mut self, value: u32, address: u32) -> Result<(), MemoryAccessError> {
        self.0.write_word32_shared(value, address)
    }
    fn write_bytes(&mut self, bytes: &[u8], address: u32) -> Result<(), MemoryAccessError> {
        self.0.write_bytes_shared(bytes, address)
    }
    fn read_bytes(&mut self, count: usize, address: u32) -> Result<Vec<u8>, MemoryAccessError> {
        self.0.read_bytes_shared(count, address)
    }
    fn fast_path_region(&mut self, address: u32) -> Option<FastPathRegion> {
        self.0.fast_path_region_shared(address)
    }
}

struct ExternalDisk {
    disk: HostDisk,
    base_address: u32,
    length: usize,
}

impl ExternalDisk {
    fn check(&self, address: u32, count: usize) -> Result<usize, MemoryAccessError> {
        if address < self.base_address {
            return Err(MemoryAccessError::UnmappedAddress(address));
        }
        let offset = (address - self.base_address) as usize;
        if offset >= self.length {
            return Err(MemoryAccessError::UnmappedAddress(address));
        }
        if offset + count > self.length {
            return Err(MemoryAccessError::OutOfBounds {
                address,
                length: count,
            });
        }
        Ok(offset)
    }
}

#[derive(Clone)]
struct ExternalDiskRegion(Rc<RefCell<ExternalDisk>>);

impl MemoryBus for ExternalDiskRegion {
    fn length(&self) -> usize {
        self.0.borrow().length
    }
    fn window(&self) -> Option<(u32, u64)> {
        let disk = self.0.borrow();
        Some((disk.base_address, disk.length as u64))
    }
    fn read_byte(&mut self, address: u32) -> Result<u8, MemoryAccessError> {
        let disk = self.0.borrow();
        let index = disk.check(address, 1)?;
        Ok(disk.disk.as_slice()[index])
    }
    fn read_word16(&mut self, address: u32) -> Result<u16, MemoryAccessError> {
        let bytes = self.read_bytes(2, address)?;
        Ok(u16::from_le_bytes([bytes[0], bytes[1]]))
    }
    fn read_word32(&mut self, address: u32) -> Result<u32, MemoryAccessError> {
        let bytes = self.read_bytes(4, address)?;
        Ok(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
    }
    fn write_byte(&mut self, value: u8, address: u32) -> Result<(), MemoryAccessError> {
        let mut disk = self.0.borrow_mut();
        let index = disk.check(address, 1)?;
        disk.disk.as_mut_slice()[index] = value;
        Ok(())
    }
    fn write_word16(&mut self, value: u16, address: u32) -> Result<(), MemoryAccessError> {
        self.write_bytes(&value.to_le_bytes(), address)
    }
    fn write_word32(&mut self, value: u32, address: u32) -> Result<(), MemoryAccessError> {
        self.write_bytes(&value.to_le_bytes(), address)
    }
    fn write_bytes(&mut self, bytes: &[u8], address: u32) -> Result<(), MemoryAccessError> {
        let mut disk = self.0.borrow_mut();
        let index = disk.check(address, bytes.len())?;
        disk.disk.as_mut_slice()[index..index + bytes.len()].copy_from_slice(bytes);
        Ok(())
    }
    fn read_bytes(&mut self, count: usize, address: u32) -> Result<Vec<u8>, MemoryAccessError> {
        let disk = self.0.borrow();
        let index = disk.check(address, count)?;
        Ok(disk.disk.as_slice()[index..index + count].to_vec())
    }
    fn fast_path_region(&mut self, address: u32) -> Option<FastPathRegion> {
        let disk = self.0.borrow();
        let index = disk.check(address, 1).ok()?;
        // The mapped disk memory is stable for the disk's lifetime.
        let pointer = disk.disk.as_ptr() as *mut u8;
        let _ = index;
        Some(FastPathRegion {
            pointer,
            region_base_address: disk.base_address,
            region_length: disk.length,
        })
    }
}

struct SessionGuestMemory {
    cpu: Rc<RefCell<Cpu>>,
}

impl GuestMemory for SessionGuestMemory {
    fn translate(&mut self, virtual_address: u32, access: HookAccess) -> Option<u32> {
        let access = match access {
            HookAccess::Read => CpuAccess::Read,
            HookAccess::Write => CpuAccess::Write,
            HookAccess::Execute => CpuAccess::Execute,
        };
        let mut cpu = self.cpu.borrow_mut();
        cpu.translated_address(virtual_address, access).ok()
    }

    fn is_code_page(&self, _physical_address: u32) -> bool {
        // The Rust interpreter has no DBT code-page invalidation bitmap.
        false
    }

    fn read_physical(&mut self, physical_address: u32, buffer: &mut [u8]) -> bool {
        let mut cpu = self.cpu.borrow_mut();
        match cpu.memory.read_bytes(buffer.len(), physical_address) {
            Ok(bytes) => {
                buffer.copy_from_slice(&bytes);
                true
            }
            Err(_) => false,
        }
    }

    fn write_physical(&mut self, physical_address: u32, bytes: &[u8]) -> bool {
        let mut cpu = self.cpu.borrow_mut();
        cpu.memory.write_bytes(bytes, physical_address).is_ok()
    }

    fn read_data(&mut self, address: u32, width: usize) -> Option<u32> {
        let mut cpu = self.cpu.borrow_mut();
        cpu.read_data(address, width).ok()
    }

    fn write_data(&mut self, address: u32, width: usize, value: u32) -> bool {
        let mut cpu = self.cpu.borrow_mut();
        cpu.write_data(value, address, width).is_ok()
    }
}

#[derive(Clone)]
struct PlatformState {
    virtual_time: Rc<Cell<u64>>,
    irq_asserted: Rc<Cell<bool>>,
    fiq_asserted: Rc<Cell<bool>>,
    next_device_event_at: Rc<Cell<u64>>,
    memory: SharedMemory,
}

struct PlatformCpuAdapter(PlatformState);

impl PlatformCpu for PlatformCpuAdapter {
    fn virtual_time(&self) -> u64 {
        self.0.virtual_time.get()
    }
    fn irq_asserted(&self) -> bool {
        self.0.irq_asserted.get()
    }
    fn fiq_asserted(&self) -> bool {
        self.0.fiq_asserted.get()
    }
    fn next_device_event_at(&self) -> u64 {
        self.0.next_device_event_at.get()
    }
    fn set_irq_asserted(&self, asserted: bool) {
        self.0.irq_asserted.set(asserted);
    }
    fn set_fiq_asserted(&self, asserted: bool) {
        self.0.fiq_asserted.set(asserted);
    }
    fn set_next_device_event_at(&self, virtual_time: u64) {
        self.0.next_device_event_at.set(virtual_time);
    }
    fn memory(&self) -> SharedMemory {
        self.0.memory.clone()
    }
}

pub struct PlatformDisplayDart(Rc<RefCell<S5L8930XDART>>);

impl DisplayDart for PlatformDisplayDart {
    fn has_segments(&self, stream: usize) -> bool {
        self.0.borrow().has_segments(stream)
    }
    fn translate(
        &mut self,
        device_address: u32,
        stream: usize,
        memory: &mut dyn MemoryBus,
    ) -> Option<u32> {
        self.0.borrow().translate(device_address, stream, memory)
    }
}

pub struct PlatformH2PDart(Rc<RefCell<S5L8922XDART>>);

impl H2PDart for PlatformH2PDart {
    fn translate_display(&mut self, address: u32, memory: &mut dyn MemoryBus) -> Option<u32> {
        self.0.borrow().translate_display(address, memory)
    }
}

pub type SessionDisplay = DisplayScanout<
    SharedBus,
    PlatformDisplayDart,
    IOSFramebuffer<SharedBus>,
    PlatformH2PDart,
>;

pub(crate) struct CpuBlockDisk<'a> {
    cpu: &'a mut Cpu,
    ram_base: u32,
    ram_bytes: usize,
}

pub(crate) fn handle_block_disk_stop(
    cpu: &mut Cpu,
    disk: &Rc<RefCell<BrightonBlockDisk>>,
    address: u32,
    ram_bytes: usize,
) -> Result<(), String> {
    let ram_base = IOSMemoryLayout::RAM_PHYSICAL_BASE;
    let mut adapter = CpuBlockDisk {
        cpu,
        ram_base,
        ram_bytes,
    };
    let mut disk = disk.borrow_mut();
    disk.handle(address, &mut adapter)
        .map(|_| ())
        .map_err(|error| error.to_string())
}

impl BlockDiskCpu for CpuBlockDisk<'_> {
    fn register(&self, index: usize) -> u32 {
        self.cpu.registers[index]
    }
    fn set_register(&mut self, index: usize, value: u32) {
        self.cpu.registers[index] = value;
    }
    fn read_data(&mut self, address: u32, width: usize) -> Result<u32, MemoryAccessError> {
        self.cpu.read_data(address, width)
    }
    fn write_data(
        &mut self,
        value: u32,
        address: u32,
        width: usize,
    ) -> Result<(), MemoryAccessError> {
        self.cpu.write_data(value, address, width)
    }
    fn translate_address(
        &mut self,
        address: u32,
        is_write: bool,
    ) -> Result<u32, MemoryAccessError> {
        self.cpu.translated_address(
            address,
            if is_write {
                CpuAccess::Write
            } else {
                CpuAccess::Read
            },
        )
    }
    fn has_physical_ram(&mut self, physical: u32) -> bool {
        physical >= self.ram_base
            && u64::from(physical - self.ram_base) < self.ram_bytes as u64
    }
    fn read_physical_bytes(&mut self, physical: u32, buffer: &mut [u8]) -> bool {
        match self.cpu.memory.read_bytes(buffer.len(), physical) {
            Ok(bytes) => {
                buffer.copy_from_slice(&bytes);
                true
            }
            Err(_) => false,
        }
    }
    fn write_physical_bytes(&mut self, physical: u32, bytes: &[u8]) -> bool {
        self.cpu.memory.write_bytes(bytes, physical).is_ok()
    }
    fn write_physical_byte(&mut self, value: u8, physical: u32) -> Result<(), MemoryAccessError> {
        self.cpu.write_physical8(value, physical)
    }
}

struct LaunchBuffer {
    lines: Vec<String>,
    dropped: u64,
}

/// One emulated iOS run.
pub struct EmulationSession {
    pub cpu: Rc<RefCell<Cpu>>,
    pub device: BootDevice,
    pub entries: KernelEntries,
    pub platform: S5L8930XPlatform,
    pub display: SessionDisplay,
    pub audio: BrightonAudioBuffer,
    pub wifi: BrightonWiFiBridge,
    pub work_timing: BrightonWorkTiming,
    pub memory_bus: SharedMemory,
    pub on_finish: Option<Box<dyn FnMut(&State)>>,

    bus: SharedSegmentedMemoryBus,
    ram_bytes: usize,
    gl_backend: Option<Box<dyn BrightonGLBackend>>,
    gl: Option<Rc<RefCell<SessionGl>>>,
    gl_presented: Rc<Cell<bool>>,
    persistent_root_filesystem: bool,
    nor_flash_url: PathBuf,
    block_disk: Option<Rc<RefCell<BrightonBlockDisk>>>,
    cpu_power: Option<S5L8922XCPUPower>,
    external_disk: Option<Rc<RefCell<ExternalDisk>>>,
    external_disk_size: usize,
    ram_disk_range: Range<usize>,
    message_buffer_offset: Option<usize>,
    messages_read: usize,
    message_search_offset: usize,

    hook_context: Rc<RefCell<HookContext>>,
    hook_addresses: HashSet<u32>,
    ios_call: BrightonIOSCall,
    shared_cache_slide: Option<u32>,

    diagnostics: Rc<RefCell<Vec<String>>>,
    launch_buffer: Rc<RefCell<LaunchBuffer>>,
    pending_vibrations: Arc<Mutex<Vec<BrightonVibration>>>,
    ios_reset: Rc<Cell<bool>>,
    shared_virtual_time: Rc<Cell<u64>>,
    platform_state: PlatformState,

    pending_input: Arc<Mutex<VecDeque<(InputEvent, Instant)>>>,
    buttons_down: HashMap<Button, (Instant, u64)>,
    releases_due: HashMap<Button, u64>,
    stop_requested: Arc<AtomicBool>,
    requested_frame_rate: Arc<AtomicI32>,
    bridge: Option<Arc<BridgeShared>>,
    bridge_receiver: Option<BridgeReceiver>,
    last_bridge_status: u64,
    state: State,
    run_loop_has_started: bool,
    run_loop_has_finished: bool,
    state_before_storage_flush_failure: Option<State>,
    storage_flush_error: Option<String>,
    retired: u64,
    virtual_time: u64,
    network: Option<Rc<RefCell<BrightonNetworkLink>>>,
    statistic_values: Vec<Statistic>,
    table_text: String,
    pace_anchor: Option<(u64, u64)>,
    display_info: DisplayInfo,
    last_display_probe: u64,
    dbt: Option<DbtSession>,
}

enum BreakAction {
    Continue,
    InnerStop,
}

impl fmt::Debug for EmulationSession {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("EmulationSession")
            .field("device", &self.device.identifier)
            .field("state", &self.state)
            .field("retired", &self.retired)
            .field("virtual_time", &self.virtual_time)
            .finish_non_exhaustive()
    }
}

impl EmulationSession {
    pub fn new(
        kernel: &[u8],
        device_tree: &[u8],
        root_filesystem: &Path,
        persistent: bool,
        network: bool,
        desktop_link: bool,
        ram_bytes: Option<usize>,
        boot_arguments: Option<&str>,
        gl_backend: Option<Box<dyn BrightonGLBackend>>,
        network_control: Option<BrightonWiFiBridge>,
    ) -> Result<Self, SessionError> {
        Self::new_with_options(
            kernel,
            device_tree,
            root_filesystem,
            SessionOptions {
                persistent,
                network,
                desktop_link,
                ram_bytes,
                boot_arguments: boot_arguments.map(str::to_owned),
                gl_backend,
                network_control,
                network_backend: None,
            },
        )
    }

    pub fn new_with_options(
        kernel: &[u8],
        device_tree: &[u8],
        root_filesystem: &Path,
        options: SessionOptions,
    ) -> Result<Self, SessionError> {
        let SessionOptions {
            persistent,
            network,
            desktop_link,
            ram_bytes,
            boot_arguments,
            mut gl_backend,
            network_control,
            network_backend,
        } = options;
        let wifi = network_control.unwrap_or_else(|| BrightonWiFiBridge::new(true));
        if brighton_firmware::dt_map::nodes(device_tree).is_empty() {
            return Err(SessionError::from(PreparationError::InvalidDeviceTree));
        }
        let device = BootDevice::identify(device_tree).ok_or(SessionError::UnknownDevice)?;
        let ram_bytes = ram_bytes.unwrap_or_else(|| device.preferred_ram_bytes());
        let entries = KernelEntries::new(kernel);
        IOSMemoryLayout::validate_ram_size(ram_bytes as i64, device.kernel_virtual_base())?;

        let ram = FlatPhysicalMemory::try_new(ram_bytes, IOSMemoryLayout::RAM_PHYSICAL_BASE)?;
        let low_sram = FlatPhysicalMemory::new(
            IOSMemoryLayout::LOW_SRAM_SIZE,
            IOSMemoryLayout::LOW_SRAM_BASE,
        );
        let mut bus = SharedSegmentedMemoryBus::new(vec![
            Box::new(ram),
            Box::new(low_sram),
        ]);
        let shared_memory: SharedMemory = Rc::new(RefCell::new(bus.clone()));
        let shared_bus = SharedBus(bus.clone());
        let dbt_shared = if crate::dbt_session::dbt_requested() {
            let ram_base = IOSMemoryLayout::RAM_PHYSICAL_BASE;
            let ram_pointer = bus
                .fast_path_region_shared(ram_base)
                .map(|region| region.pointer as u64)
                .unwrap_or(0);
            Some(Rc::new(RefCell::new(DbtShared::new(
                ram_base,
                ram_bytes as u32,
                ram_pointer,
            ))))
        } else {
            None
        };
        let cpu_memory: Box<dyn MemoryBus> = match &dbt_shared {
            Some(shared) => Box::new(CodeWatchBus::new(bus.clone(), shared.clone())),
            None => Box::new(shared_bus.clone()),
        };
        let cpu = Cpu::new(cpu_memory);
        let cpu = Rc::new(RefCell::new(cpu));

        let diagnostics: Rc<RefCell<Vec<String>>> = Rc::new(RefCell::new(Vec::new()));
        let launch_buffer = Rc::new(RefCell::new(LaunchBuffer {
            lines: Vec::new(),
            dropped: 0,
        }));
        let pending_vibrations = Arc::new(Mutex::new(Vec::new()));
        let ios_reset = Rc::new(Cell::new(false));
        let shared_virtual_time = Rc::new(Cell::new(0u64));

        let mut nor_flash_url = root_filesystem.as_os_str().to_os_string();
        nor_flash_url.push(".nor");
        let nor_flash_url = PathBuf::from(nor_flash_url);
        let mut nor_contents: Option<Vec<u8>> = None;
        if persistent && device.has_nor_flash {
            match fs::metadata(&nor_flash_url) {
                Ok(metadata) => {
                    let size = metadata.len();
                    if size != SST25VF080BFlash::SIZE as u64 {
                        return Err(SessionError::InvalidNORSize(size));
                    }
                    let mut data = Vec::new();
                    let mut input = fs::File::open(&nor_flash_url)?;
                    let mut buffer = vec![0u8; SST25VF080BFlash::SIZE];
                    if let Err(error) = input.read_exact(&mut buffer) {
                        if error.kind() == std::io::ErrorKind::UnexpectedEof {
                            return Err(SessionError::InvalidNORSize(buffer.len() as u64));
                        }
                        return Err(error.into());
                    }
                    data.extend_from_slice(&buffer);
                    nor_contents = Some(data);
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(error.into()),
            }
        }

        let platform_device = platform_device(&device);
        let platform_state = PlatformState {
            virtual_time: shared_virtual_time.clone(),
            irq_asserted: Rc::new(Cell::new(false)),
            fiq_asserted: Rc::new(Cell::new(false)),
            next_device_event_at: Rc::new(Cell::new(
                S5L8930XPlatform::FRAME_TICKS
                    * S5L8930XPlatform::INSTRUCTIONS_PER_TIMEBASE_TICK,
            )),
            memory: shared_memory.clone(),
        };
        let platform_cpu: Rc<dyn PlatformCpu> =
            Rc::new(PlatformCpuAdapter(platform_state.clone()));
        let platform = S5L8930XPlatform::new(
            platform_cpu,
            platform_device,
            nor_contents.as_deref(),
        );
        for region in platform.regions() {
            bus.add_region(region);
        }

        let audio = BrightonAudioBuffer::new();
        let audio_for_i2s = audio.clone();
        platform
            .i2s0
            .set_output(move |samples, rate| audio_for_i2s.append(samples, rate));
        {
            let diagnostics = diagnostics.clone();
            platform.i2s0.set_report(move |message| {
                record_diagnostic(&diagnostics, message);
            });
        }
        {
            let diagnostics = diagnostics.clone();
            platform.cdma.borrow_mut().log = Some(Box::new(move |message: &str| {
                if message.contains("not modeled") || message.contains("failed") {
                    record_diagnostic(&diagnostics, message);
                }
            }));
        }
        {
            let ios_reset = ios_reset.clone();
            platform.watchdog.borrow_mut().on_reset =
                Some(Box::new(move || ios_reset.set(true)));
        }
        {
            let diagnostics = diagnostics.clone();
            let reset_pin = device.touch_pins().reset;
            platform.gpio.set_trace_pin_write(move |pin, previous, value| {
                if pin == reset_pin {
                    record_diagnostic(
                        &diagnostics,
                        format!("touch reset gpio {pin}: {previous:x} -> {value:x}"),
                    );
                }
            });
        }

        let disk_size = host_file_info(root_filesystem)?.size;
        if disk_size == 0 || disk_size > BrightonBlockDisk::MAXIMUM_BYTES {
            return Err(SessionError::InvalidDiskSize(disk_size));
        }
        let mut block_disk: Option<Rc<RefCell<BrightonBlockDisk>>> = None;
        let mut external_disk: Option<Rc<RefCell<ExternalDisk>>> = None;
        let mut external_disk_size = 0usize;
        if let Some(profile) = BrightonBlockDisk::profile_for(kernel) {
            block_disk = Some(Rc::new(RefCell::new(BrightonBlockDisk::open(
                root_filesystem,
                persistent,
                *profile,
            )?)));
        } else {
            if device.services.firmware == Firmware::Ios3 {
                return Err(HFSPlusError::unsupported(
                    "iPhone OS 3 kernel does not match the file-backed disk profile",
                )
                .into());
            }
            if disk_size > IOSMemoryLayout::EXTERNAL_DISK_LIMIT as u64 {
                return Err(SessionError::InvalidDiskSize(disk_size));
            }
            let disk = HostDisk::open(root_filesystem, persistent)?;
            let external = Rc::new(RefCell::new(ExternalDisk {
                disk,
                base_address: IOSMemoryLayout::EXTERNAL_DISK_BASE,
                length: disk_size as usize,
            }));
            bus.add_region(Box::new(ExternalDiskRegion(external.clone())));
            external_disk = Some(external);
            external_disk_size = disk_size as usize;
        }

        let device_kind = device_kind(&device);
        let keys = brighton_firmware::keys::keys(device_kind);
        let mut logo_problem: Option<String> = None;
        let boot_logo = match load_boot_logo(root_filesystem, &keys.apple_logo) {
            Ok(logo) => logo,
            Err(error) => {
                logo_problem = Some(format!("boot logo unreadable: {error}"));
                None
            }
        };
        let prepared = KernelBootstrap::prepare(
            kernel,
            Some(device_tree),
            &mut bus,
            Some(BrightonBlockDisk::SCRATCH_BYTES as i64),
            boot_arguments.as_deref(),
            boot_logo.as_ref(),
            ram_bytes,
            &device,
            |memory| Box::new(memory),
        )?;
        let cpu_power = S5L8922XCPUPower::new(
            kernel,
            platform_device,
            &mut bus,
        );
        if device.soc == SoC::S5L8922 && cpu_power.is_none() {
            return Err(HFSPlusError::unsupported(
                "iPhone OS 3 kernel does not match the CPU sleep profile",
            )
            .into());
        }
        let framebuffer_address = IOSMemoryLayout::framebuffer_address(ram_bytes, &device);
        let display_device = display_device(&device);
        let display = DisplayScanout::new_with_h2p(
            shared_bus.clone(),
            PlatformDisplayDart(platform.dart2.clone()),
            IOSFramebuffer::new(
                shared_bus.clone(),
                framebuffer_address,
                device.panel_width,
                device.panel_height,
            ),
            display_device,
            platform
                .h2p_dart
                .as_ref()
                .map(|dart| PlatformH2PDart(dart.clone())),
        );
        let mut ram_disk_range = 0..0;
        if let Some(address) = prepared.ram_disk_address {
            if let Some(disk) = block_disk.as_ref() {
                disk.borrow_mut().set_scratch(address);
            }
            let start = address.wrapping_sub(IOSMemoryLayout::RAM_PHYSICAL_BASE) as usize;
            ram_disk_range = start..start.saturating_add(BrightonBlockDisk::SCRATCH_BYTES);
        }
        {
            let mut cpu = cpu.borrow_mut();
            cpu.reset();
            cpu.load_initial_registers(prepared.initial_registers);
            cpu.breakpoints = entries.breakpoints();
            if let Some(power) = cpu_power.as_ref() {
                cpu.breakpoints.insert(power.sleep_loop());
            }
            if let Some(disk) = block_disk.as_ref() {
                cpu.breakpoints.extend(disk.borrow().profile.stops());
            }
        }
        // A disk prepared for the desktop adapter launches brighton_netd_desktop,
        // which reserves utun control unit 64 and expects the ifnet allocator to
        // name it en0. Without the allocator hook that daemon exits at startup and
        // never opens the UART, even when the stock daemon is not selected; the
        // hook only matches unit 64, so it is harmless for the stock daemon too.
        let desktop_link_hook = desktop_link
            || (network
                && device.identifier == "iPod4,1"
                && BrightonDesktopLink::supports(kernel, |name| {
                    KernelEntries::symbols(kernel, &[name]).get(name).copied()
                }));
        let hook_context = Rc::new(RefCell::new(HookContext::with_memory(
            SessionGuestMemory { cpu: cpu.clone() },
        )));
        let ios_call = {
            let mut ctx = hook_context.borrow_mut();
            IOSAccommodations::install(&mut ctx);
            let call = BrightonIOSCall::install(&mut ctx);
            if desktop_link_hook {
                let diagnostics = diagnostics.clone();
                BrightonDesktopLink::install(&mut ctx, move |message| {
                    record_diagnostic(&diagnostics, message);
                });
            }
            if collecting_data() {
                let launches: Vec<brighton_hooks::Launch> = entries
                    .launches
                    .iter()
                    .map(|launch| brighton_hooks::Launch {
                        address: launch.address,
                        kind: launch.kind.clone(),
                        path_offset: launch.path_offset,
                    })
                    .collect();
                let launch_buffer = launch_buffer.clone();
                let virtual_time = shared_virtual_time.clone();
                BrightonIOSLaunches::install(&mut ctx, &launches, move |kind, path| {
                    let seconds = virtual_time.get() as f64 / virtual_time_per_host_second();
                    let mut buffer = launch_buffer.borrow_mut();
                    if buffer.lines.len() < 4096 {
                        buffer
                            .lines
                            .push(format!("{seconds:.3}\t{kind}\t{path}"));
                    } else {
                        buffer.dropped += 1;
                    }
                });
            }
            let audio_device = match device.identifier {
                "iPod3,1" => AudioDevice::IPodTouch3,
                "iPad1,1" => AudioDevice::IPad1,
                _ => AudioDevice::IPodTouch4,
            };
            let i2s0 = platform.i2s0.clone();
            let diagnostics_audio = diagnostics.clone();
            BrightonIOSAudio::install(
                &mut ctx,
                audio_device,
                move |rate| i2s0.set_sample_rate(rate),
                move |message| record_diagnostic(&diagnostics_audio, message),
            );
            let diagnostics_cydia = diagnostics.clone();
            BrightonCydiaLifecycle::install(&mut ctx, move |message| {
                record_diagnostic(&diagnostics_cydia, message);
            });
            call
        };
        let gl_presented = Rc::new(Cell::new(false));
        let mut gl_driver: Option<Rc<RefCell<SessionGl>>> = None;
        let mut gl_addresses: Vec<u32> = Vec::new();
        if device.services.firmware == Firmware::Ios3 && device.services.hooks_eagl() {
            if let Some(backend) = gl_backend.take() {
                let report_diagnostics = diagnostics.clone();
                let (driver, addresses) = gl_session::install_gl_hooks(
                    &mut hook_context.borrow_mut(),
                    cpu.clone(),
                    display_device,
                    0,
                    backend,
                    move |message| record_diagnostic(&report_diagnostics, message),
                    gl_presented.clone(),
                    block_disk.clone(),
                    ram_bytes,
                );
                gl_driver = Some(driver);
                gl_addresses = addresses;
            }
        }
        let mut hook_addresses: HashSet<u32> = HashSet::new();
        hook_addresses.insert(brighton_hooks::RETURN_ADDRESS);
        for address in &gl_addresses {
            hook_addresses.insert(*address);
        }
        {
            let mut cpu = cpu.borrow_mut();
            cpu.breakpoints.insert(brighton_hooks::RETURN_ADDRESS);
        }
        if desktop_link_hook {
            hook_addresses.insert(BrightonDesktopLink::ALLOCATOR);
        }
        if collecting_data() {
            for launch in &entries.launches {
                hook_addresses.insert(launch.address);
            }
        }
        match device.identifier {
            "iPod3,1" => {
                hook_addresses.insert(BrightonIOSAudio::IOS3_CLOCK_ADDRESS);
            }
            "iPad1,1" => {
                hook_addresses.insert(BrightonIOSAudio::IPAD_CLOCK_ADDRESS);
            }
            _ => {
                hook_addresses.insert(BrightonIOSAudio::CLOCK_ADDRESS);
            }
        }
        hook_addresses.insert(BrightonCydiaLifecycle::BRANCH);
        {
            let mut cpu = cpu.borrow_mut();
            for address in &hook_addresses {
                cpu.breakpoints.insert(*address);
            }
            let hook_ctx = hook_context.clone();
            cpu.user_supervisor_call_filter = Some(Box::new(move |cpu: &mut Cpu| {
                let mut ctx = hook_ctx.borrow_mut();
                sync_cpu_to_hook(&mut ctx, cpu);
                let result = ctx.run_supervisor_call_filter();
                sync_hook_to_cpu(&ctx, cpu);
                result
            }));
        }
        if let Some(problem) = logo_problem {
            record_diagnostic(&diagnostics, problem);
        }

        let network_link = if network {
            if let Some(backend) = network_backend {
                let link = BrightonNetworkLink::with_backend(backend, || {});
                let link = Rc::new(RefCell::new(link));
                platform
                    .network_uart
                    .borrow_mut()
                    .set_link(link.clone());
                Some(link)
            } else {
                record_diagnostic(
                    &diagnostics,
                    "ios network unavailable (-1): host network is not linked",
                );
                None
            }
        } else {
            None
        };
        let dbt = match dbt_shared {
            Some(shared) => DbtSession::new(cpu.clone(), shared, None),
            None => None,
        };

        Ok(Self {
            cpu,
            device,
            entries,
            platform,
            display,
            audio,
            wifi,
            work_timing: BrightonWorkTiming::new(host_uptime_nanoseconds()),
            memory_bus: shared_memory,
            on_finish: None,
            bus,
            ram_bytes,
            gl_backend,
            gl: gl_driver,
            gl_presented,
            persistent_root_filesystem: persistent,
            nor_flash_url,
            block_disk,
            cpu_power,
            external_disk,
            external_disk_size,
            ram_disk_range,
            message_buffer_offset: None,
            messages_read: 0,
            message_search_offset: 0,
            hook_context,
            hook_addresses,
            ios_call,
            shared_cache_slide: None,
            diagnostics,
            launch_buffer,
            pending_vibrations,
            ios_reset,
            shared_virtual_time,
            platform_state,
            pending_input: Arc::new(Mutex::new(VecDeque::new())),
            buttons_down: HashMap::new(),
            releases_due: HashMap::new(),
            stop_requested: Arc::new(AtomicBool::new(false)),
            requested_frame_rate: Arc::new(AtomicI32::new(60)),
            bridge: None,
            bridge_receiver: None,
            last_bridge_status: 0,
            state: State::Running,
            run_loop_has_started: false,
            run_loop_has_finished: false,
            state_before_storage_flush_failure: None,
            storage_flush_error: None,
            retired: 0,
            virtual_time: 0,
            network: network_link,
            statistic_values: Vec::new(),
            table_text: String::new(),
            pace_anchor: None,
            display_info: DisplayInfo::default(),
            last_display_probe: 0,
            dbt,
        })
    }

    pub fn state(&self) -> &State {
        &self.state
    }

    pub fn set_orientation(&mut self, turns: i32) {
        self.platform
            .accelerometer
            .borrow_mut()
            .set_orientation(turns);
    }

    pub fn set_acceleration(&mut self, x: f64, y: f64, z: f64) {
        self.platform
            .accelerometer
            .borrow_mut()
            .set_acceleration(x, y, z);
    }

    pub fn open_forward(
        &mut self,
        host_port: u16,
        ios_port: u16,
        lan: bool,
    ) -> Result<u16, BrightonNetworkError> {
        let Some(network) = self.network.as_ref() else {
            return Err(BrightonNetworkError::Unavailable {
                status: -1,
                reason: "the ios has no network link".to_owned(),
            });
        };
        network
            .borrow_mut()
            .open_forward(host_port, ios_port, lan)
    }

    pub fn set_frame_rate(&mut self, rate: i32) {
        self.requested_frame_rate.store(rate, Ordering::Relaxed);
        if let Some(bridge) = &self.bridge {
            bridge.signal();
        }
    }

    pub fn next_vibration(&mut self) -> Option<BrightonVibration> {
        let mut vibrations = self
            .pending_vibrations
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if vibrations.is_empty() {
            None
        } else {
            Some(vibrations.remove(0))
        }
    }

    pub fn send(&mut self, event: InputEvent) {
        self.pending_input
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .push_back((event, Instant::now()));
        if let Some(bridge) = &self.bridge {
            bridge.signal();
        }
    }

    /// Number of host input events waiting for the emulation loop.
    pub fn pending_input_len(&self) -> usize {
        self.pending_input
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .len()
    }

    /// Attaches the cross-thread bridge and returns the frontend handles.
    /// Called once before the session is moved to the emulation thread.
    pub(crate) fn attach_bridge(&mut self) -> BridgeHandle {
        let (command_sender, command_receiver) = mpsc::channel();
        let width = self.device.framebuffer_size() as usize;
        let mut frame = vec![0u8; width];
        self.display.copy_current_frame(&mut frame);
        let touch = self.platform.touch.borrow().diagnostics();
        let status = Status {
            state: self.state.clone(),
            retired: self.retired,
            virtual_time: self.virtual_time,
            touch_diagnostics: touch,
            storage_error: self.storage_flush_error.clone(),
            jit_available: self.dbt.is_some(),
            display: crate::bridge::DisplayInfo {
                boot_screen: self.display.shows_boot_screen(),
                panel_lit: self.display.is_lit(),
            },
        };
        let shared = Arc::new(BridgeShared::new(command_sender, status, frame));
        self.bridge = Some(shared.clone());
        self.bridge_receiver = Some(BridgeReceiver {
            receiver: command_receiver,
        });
        BridgeHandle {
            shared,
            input: self.pending_input.clone(),
            stop: self.stop_requested.clone(),
            frame_rate: self.requested_frame_rate.clone(),
            vibrations: self.pending_vibrations.clone(),
            audio: self.audio.clone(),
        }
    }

    fn update_status(&mut self) {
        let Some(bridge) = &self.bridge else {
            return;
        };
        let (retired, virtual_time, touch) = {
            let cpu = self.cpu.borrow();
            (
                cpu.retired_instruction_count,
                cpu.virtual_time(),
                self.platform.touch.borrow().diagnostics(),
            )
        };
        let now = host_uptime_nanoseconds();
        if now.wrapping_sub(self.last_display_probe) >= 50_000_000 {
            self.last_display_probe = now;
            self.display_info = DisplayInfo {
                boot_screen: self.display.shows_boot_screen(),
                panel_lit: self.display.is_lit(),
            };
        }
        bridge.publish_status(Status {
            state: self.state.clone(),
            retired,
            virtual_time,
            touch_diagnostics: touch,
            storage_error: self.storage_flush_error.clone(),
            jit_available: self.dbt.is_some(),
            display: self.display_info.clone(),
        });
    }

    fn drain_messages_into_bridge(&mut self) {
        let Some(bridge) = self.bridge.clone() else {
            return;
        };
        let mut text = self.new_diagnostics();
        text.push_str(&self.new_kernel_messages());
        bridge.append_messages(&text);
        let launches = self.new_launches();
        bridge.append_launches(&launches);
    }

    /// Serviced by the emulation thread at chunk boundaries.
    fn service_bridge(&mut self) {
        self.sync_gl_presentation();
        let Some(bridge) = self.bridge.clone() else {
            return;
        };
        let commands: Vec<Command> = {
            let receiver = self
                .bridge_receiver
                .as_mut()
                .expect("bridge receiver is attached with the bridge");
            let mut commands = Vec::new();
            while let Ok(command) = receiver.receiver.try_recv() {
                commands.push(command);
            }
            commands
        };
        let had_commands = !commands.is_empty();
        for command in commands {
            match command {
                Command::Forward {
                    host_port,
                    ios_port,
                    lan,
                    reply,
                } => {
                    let result = self.open_forward(host_port, ios_port, lan);
                    let _ = reply.send(result);
                }
                Command::WifiRequest { reply } => {
                    let _ = reply.send(self.wifi.next());
                }
                Command::WifiReply { bytes, reply } => {
                    let _ = reply.send(self.wifi.reply(&bytes));
                }
                Command::Orientation { turns, reply } => {
                    self.set_orientation(turns);
                    let _ = reply.send(());
                }
                Command::Acceleration { x, y, z, reply } => {
                    self.set_acceleration(x, y, z);
                    let _ = reply.send(());
                }
                Command::Frame { reply } => {
                    let size = self.device.framebuffer_size() as usize;
                    let info = {
                        let mut frame = bridge
                            .frame
                            .lock()
                            .unwrap_or_else(|poisoned| poisoned.into_inner());
                        if frame.len() != size {
                            frame.resize(size, 0);
                        }
                        self.fill_display_frame(&mut frame);
                        DisplayInfo {
                            boot_screen: self.display.shows_boot_screen(),
                            panel_lit: self.display.is_lit(),
                        }
                    };
                    let _ = reply.send(info);
                }
                Command::DisplayState { reply } => {
                    let info = DisplayInfo {
                        boot_screen: self.display.shows_boot_screen(),
                        panel_lit: self.display.is_lit(),
                    };
                    let _ = reply.send(info);
                }
                Command::DrainMessages { reply } => {
                    self.drain_messages_into_bridge();
                    let _ = reply.send(());
                }
            }
        }
        let now = host_uptime_nanoseconds();
        if had_commands || now.wrapping_sub(self.last_bridge_status) >= 1_000_000 {
            self.update_status();
            self.last_bridge_status = now;
        }
    }

    /// Publishes the final status, frame and queued diagnostics before the
    /// emulation thread returns the session.
    pub(crate) fn finish_bridge(&mut self, panic_message: Option<&str>) {
        let Some(bridge) = self.bridge.clone() else {
            return;
        };
        self.drain_messages_into_bridge();
        let size = self.device.framebuffer_size() as usize;
        let mut frame = vec![0u8; size];
        self.display.copy_current_frame(&mut frame);
        bridge.set_frame(&frame);
        let (retired, virtual_time, touch) = {
            let cpu = self.cpu.borrow();
            (
                cpu.retired_instruction_count,
                cpu.virtual_time(),
                self.platform.touch.borrow().diagnostics(),
            )
        };
        let state = match panic_message {
            Some(message) => State::Panicked(message.to_owned()),
            None => self.state.clone(),
        };
        let statistics = self.statistics();
        let tables = self.tables();
        if collecting_data() {
            bridge.set_statistics(statistics);
            bridge.set_tables(tables);
        }
        bridge.publish_status(Status {
            state,
            retired,
            virtual_time,
            touch_diagnostics: touch,
            storage_error: self.storage_flush_failure_description(),
            jit_available: self.dbt.is_some(),
            display: crate::bridge::DisplayInfo {
                boot_screen: self.display.shows_boot_screen(),
                panel_lit: self.display.is_lit(),
            },
        });
    }

    pub(crate) fn mark_panicked(&mut self, message: impl Into<String>) {
        let message = message.into();
        self.state = State::Panicked(message);
        self.run_loop_has_started = true;
        self.run_loop_has_finished = true;
    }

    pub fn snapshot(&self) -> Snapshot {
        Snapshot {
            state: self.state.clone(),
            retired_instructions: self.retired,
            virtual_time: self.virtual_time,
            touch_diagnostics: self.platform.touch.borrow().diagnostics(),
            jit_available: self.dbt.is_some(),
        }
    }

    pub fn shared_cache_slide(&self) -> Option<u32> {
        self.shared_cache_slide
    }

    pub fn start(&mut self) {
        if self.run_loop_has_started || self.run_loop_has_finished {
            return;
        }
        self.run_loop_has_started = true;
        self.run_loop();
    }

    pub fn stop(&mut self) -> StopResult {
        if self.run_loop_has_finished {
            if let Some(previous_state) = self.state_before_storage_flush_failure.take() {
                match self.flush_storage() {
                    Ok(()) => {
                        self.storage_flush_error = None;
                        self.state = previous_state;
                    }
                    Err(error) => {
                        let message = format!("{error}");
                        self.storage_flush_error = Some(message.clone());
                        self.state =
                            State::Halted(format!("couldn't flush persistent ios storage: {message}"));
                    }
                }
            }
            return StopResult {
                state: self.state.clone(),
                storage_flushed: self.storage_flush_error.is_none(),
            };
        }
        if !self.run_loop_has_started {
            self.run_loop_has_started = true;
            let mut final_state = State::Stopped;
            if self.persistent_root_filesystem {
                if let Err(error) = self.flush_storage() {
                    final_state =
                        State::Halted(format!("couldn't flush persistent ios storage: {error}"));
                }
            }
            if let State::Halted(message) = &final_state {
                if message.starts_with("couldn't flush persistent ios storage:") {
                    self.state_before_storage_flush_failure = Some(State::Stopped);
                    self.storage_flush_error = Some(message.clone());
                }
            }
            self.state = final_state.clone();
            self.run_loop_has_finished = true;
            return StopResult {
                state: final_state,
                storage_flushed: self.storage_flush_error.is_none(),
            };
        }
        // The loop is running on another thread; flip the shared flag.
        self.stop_requested.store(true, Ordering::SeqCst);
        if let Some(bridge) = &self.bridge {
            bridge.signal();
        }
        StopResult {
            state: self.state.clone(),
            storage_flushed: self.storage_flush_error.is_none(),
        }
    }

    pub fn has_storage_flush_failure(&self) -> bool {
        self.storage_flush_error.is_some()
    }

    pub fn storage_flush_failure_description(&self) -> Option<String> {
        self.storage_flush_error.clone()
    }

    pub fn idle_nanoseconds(&self) -> u64 {
        self.work_timing.idle_nanoseconds()
    }

    pub fn virtual_time_per_host_second(&self) -> f64 {
        virtual_time_per_host_second()
    }

    pub fn pace_limit(&mut self, now: u64) -> u64 {
        if unpaced() {
            return u64::MAX;
        }
        let virtual_time = self.cpu.borrow().virtual_time();
        let Some(anchor) = self.pace_anchor else {
            self.pace_anchor = Some((now, virtual_time));
            return virtual_time;
        };
        let elapsed = now.wrapping_sub(anchor.0);
        let allowance = ((elapsed as f64) / 1e9 * virtual_time_per_host_second())
            .min(u64::MAX as f64) as u64;
        let allowed = anchor.1.wrapping_add(allowance);
        let lag = if allowed > virtual_time {
            (allowed - virtual_time) as f64 / virtual_time_per_host_second()
        } else {
            0.0
        };
        if lag > 0.25 {
            self.work_timing
                .forgave((lag * 1e9).min(u64::MAX as f64) as u64);
            self.pace_anchor = Some((now, virtual_time));
            return virtual_time;
        }
        allowed
    }

    pub fn flush_storage(&mut self) -> Result<(), SessionError> {
        self.flush_nor()?;
        if let Some(disk) = self.block_disk.as_ref() {
            disk.borrow_mut().flush().map_err(SessionError::Hfs)?;
        }
        if let Some(disk) = self.external_disk.as_ref() {
            disk.borrow()
                .disk
                .flush()
                .map_err(SessionError::Disk)?;
        }
        // The RAM allocation is anonymous; there are no shared file mappings
        // to flush for the RAM disk.
        Ok(())
    }

    pub fn flush_nor(&mut self) -> Result<(), SessionError> {
        let Some(flash) = self.platform.nor_flash.as_ref() else {
            return Ok(());
        };
        let dirty = flash.borrow().dirty();
        if !dirty {
            return Ok(());
        }
        let storage = flash.borrow().storage().to_vec();
        write_atomic(&self.nor_flash_url, &storage)?;
        flash.borrow_mut().mark_clean();
        Ok(())
    }

    pub fn new_diagnostics(&mut self) -> String {
        let messages = std::mem::take(&mut *self.diagnostics.borrow_mut());
        let joined = messages
            .into_iter()
            .map(|message| format!("[brighton] {message}"))
            .collect::<Vec<_>>()
            .join("\n");
        if joined.is_empty() {
            String::new()
        } else {
            format!("{joined}\n")
        }
    }

    pub fn new_launches(&mut self) -> String {
        let mut buffer = self.launch_buffer.borrow_mut();
        let mut text = buffer.lines.drain(..).collect::<Vec<_>>().join("\n");
        if !text.is_empty() {
            text.push('\n');
        }
        if buffer.dropped > 0 {
            text.push_str(&format!("\t\tlaunches dropped: {}\n", buffer.dropped));
            buffer.dropped = 0;
        }
        text
    }

    pub fn statistics(&self) -> Vec<Statistic> {
        self.statistic_values.clone()
    }

    pub fn tables(&self) -> String {
        self.table_text.clone()
    }

    /// The counters of the developer report in the order understood by
    /// `brighton_session_statistic_names`.
    pub fn statistic_list(
        retired: u64,
        virtual_time: u64,
        idle_nanoseconds: u64,
        pacing_nanoseconds: u64,
        awaiting_nanoseconds: u64,
        busy_nanoseconds: u64,
        forgiven_lags: u64,
        forgiven_lag_nanoseconds: u64,
        dbt: Option<&DbtStatistics>,
        panel_lit: bool,
        hook: &[Statistic],
    ) -> Vec<Statistic> {
        let empty = DbtStatistics::default();
        let stats = dbt.unwrap_or(&empty);
        let total = |name: &str, value: u64| Statistic {
            name: name.to_owned(),
            level: false,
            value,
        };
        let mut list = vec![
            Statistic {
                name: "engine.retired".to_owned(),
                level: false,
                value: retired,
            },
            Statistic {
                name: "engine.virtual_time".to_owned(),
                level: false,
                value: virtual_time,
            },
            Statistic {
                name: "engine.idle_ns".to_owned(),
                level: false,
                value: idle_nanoseconds,
            },
            Statistic {
                name: "engine.pacing_ns".to_owned(),
                level: false,
                value: pacing_nanoseconds,
            },
            Statistic {
                name: "engine.wfi_wait_ns".to_owned(),
                level: false,
                value: awaiting_nanoseconds,
            },
            Statistic {
                name: "engine.busy_ns".to_owned(),
                level: false,
                value: busy_nanoseconds,
            },
            Statistic {
                name: "engine.lag_forgiven".to_owned(),
                level: false,
                value: forgiven_lags,
            },
            Statistic {
                name: "engine.lag_forgiven_ns".to_owned(),
                level: false,
                value: forgiven_lag_nanoseconds,
            },
            total("engine.blocks", stats.blocks_translated),
            total("engine.instructions_translated", stats.ios_instructions_translated),
            total("engine.code_bytes", stats.code_bytes),
            Statistic {
                name: "engine.translate_ns".to_owned(),
                level: false,
                value: stats.translate_nanoseconds,
            },
            total("engine.rust_blocks", stats.rust_blocks_translated),
            Statistic {
                name: "engine.rust_translate_ns".to_owned(),
                level: false,
                value: stats.rust_translate_nanoseconds,
            },
            total("engine.retranslated", stats.retranslated),
            total("engine.retranslated_bytes", stats.retranslated_bytes),
            total("engine.flushes", stats.flushes),
            total("engine.cache_evictions", stats.cache_evictions),
            total("engine.entries", stats.entries),
            total("engine.deopts", stats.deopts),
            total("engine.interpreted", stats.interpreted_in_place),
            total("engine.rust_interpreted", stats.rust_interpreted_in_place),
            Statistic {
                name: "engine.interpreted_ns".to_owned(),
                level: false,
                value: stats.interpreted_nanoseconds,
            },
            total("engine.interpreted_exits", stats.interpreted_exits),
            total("engine.interpreted_device", stats.interpreted_device),
            total("engine.interpreted_walks", stats.interpreted_walks),
            total("engine.interpreted_splits", stats.interpreted_splits),
            total("engine.tlb_refilled", stats.tlb_refilled),
            total("engine.tlb_declined", stats.tlb_declined),
            total("engine.async_requests", stats.async_requests),
            total("engine.async_installed", stats.async_installed),
            total("engine.async_dropped", stats.async_dropped),
            Statistic {
                name: "engine.async_queue_peak".to_owned(),
                level: true,
                value: stats.async_queue_peak,
            },
            total("engine.exit.interpreted", stats.exit_reasons[0]),
            total("engine.exit.limit", stats.exit_reasons[1]),
            total("engine.exit.tlb", stats.exit_reasons[2]),
            total("engine.exit.table", stats.exit_reasons[3]),
            total("engine.exit.link", stats.exit_reasons[4]),
            total("engine.links", stats.links),
            total("engine.snippets", stats.snippets_run),
            total("engine.pages_invalidated", stats.pages_invalidated),
            total("engine.evicted_blocks", stats.evicted_blocks),
            total("engine.invalidated_blocks", stats.invalidated_blocks),
            total("engine.not_translated_arm", stats.not_translated_arm),
            total("engine.not_translated_thumb", stats.not_translated_thumb),
            Statistic {
                name: "engine.panel_lit".to_owned(),
                level: true,
                value: u64::from(panel_lit),
            },
        ];
        list.extend(hook.iter().cloned());
        list
    }

    pub fn memory_bus_mut<R>(&self, f: impl FnOnce(&mut dyn MemoryBus) -> R) -> R {
        f(&mut *self.memory_bus.borrow_mut())
    }

    fn record_diagnostic(&self, message: impl Into<String>) {
        record_diagnostic(&self.diagnostics, message);
    }

    pub fn record_diagnostic_message(&self, message: impl Into<String>) {
        self.record_diagnostic(message);
    }

    /// Whether a host GL backend was configured for this session.
    pub fn has_gl_backend(&self) -> bool {
        self.gl_backend.is_some() || self.gl.is_some()
    }

    fn publish_statistics(&mut self, _now: u64, _final_publication: bool) {
        let (retired, virtual_time) = {
            let cpu = self.cpu.borrow();
            (cpu.retired_instruction_count, cpu.virtual_time())
        };
        let panel_lit = self.display.is_lit();
        let hook_statistics: Vec<Statistic> = match self.gl.as_ref() {
            Some(gl) => gl
                .borrow()
                .counters()
                .into_iter()
                .map(|(name, level, value)| Statistic {
                    name: name.to_owned(),
                    level,
                    value,
                })
                .collect(),
            None => Vec::new(),
        };
        let list = Self::statistic_list(
            retired,
            virtual_time,
            self.work_timing.idle_nanoseconds(),
            self.work_timing.pacing_nanoseconds(),
            self.work_timing.awaiting_nanoseconds(),
            self.work_timing.busy_nanoseconds(),
            self.work_timing.forgiven_lags(),
            self.work_timing.forgiven_lag_nanoseconds(),
            self.dbt.as_ref().map(|dbt| dbt.statistics()),
            panel_lit,
            &hook_statistics,
        );
        self.statistic_values = list;
        if let Some(bridge) = &self.bridge {
            bridge.set_statistics(self.statistic_values.clone());
            bridge.set_tables(self.table_text.clone());
        }
    }

    fn update_snapshot_from_cpu(&mut self) {
        let (retired, virtual_time) = {
            let cpu = self.cpu.borrow();
            (cpu.retired_instruction_count, cpu.virtual_time())
        };
        self.retired = retired;
        self.virtual_time = virtual_time;
    }

    fn apply_input(&mut self, input: &[(InputEvent, Instant)]) {
        for (event, sent) in input {
            let Some((button, pressed)) = button_of(event) else {
                self.platform.handle(*event);
                continue;
            };
            if pressed {
                if (button == Button::Home || button == Button::Power)
                    && self
                        .cpu_power
                        .as_ref()
                        .is_some_and(|power| power.sleeping())
                {
                    if let Some(power) = self.cpu_power.as_mut() {
                        let mut cpu = self.cpu.borrow_mut();
                        power.wake(&mut CpuPowerAdapter(&mut cpu));
                    }
                    self.record_diagnostic("S5L8922 CPU wake through the kernel reset vector");
                }
                if self.releases_due.remove(&button).is_some() {
                    self.platform.handle(release_event(button));
                }
                self.platform.handle(*event);
                let landed = self.cpu.borrow().virtual_time();
                self.buttons_down.insert(button, (*sent, landed));
            } else if let Some((down_sent, landed)) = self.buttons_down.remove(&button) {
                let elapsed = sent.duration_since(down_sent).as_secs_f64();
                let held = elapsed.clamp(0.12, 3.0);
                let due = landed.wrapping_add(
                    (held * virtual_time_per_host_second()).min(u64::MAX as f64) as u64,
                );
                self.releases_due.insert(button, due);
            } else {
                self.platform.handle(*event);
            }
        }
        let virtual_time = self.cpu.borrow().virtual_time();
        let due_buttons: Vec<Button> = self
            .releases_due
            .iter()
            .filter(|(_, due)| virtual_time >= **due)
            .map(|(button, _)| *button)
            .collect();
        for button in due_buttons {
            self.releases_due.remove(&button);
            self.platform.handle(release_event(button));
        }
    }

    fn wait_while_idle(&mut self, next: u64, limit: u64) {
        let seconds = if next == u64::MAX {
            0.05
        } else {
            (next.saturating_sub(next.min(limit)) as f64 / virtual_time_per_host_second())
                .min(0.05)
        };
        let duration = Duration::from_secs_f64(seconds.max(0.001));
        let started = Instant::now();
        let has_input = !self
            .pending_input
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .is_empty();
        if !has_input {
            match &self.bridge {
                Some(bridge) => bridge.wait_timeout(duration),
                None => std::thread::sleep(duration),
            }
        }
        let elapsed = started
            .elapsed()
            .as_nanos()
            .min(u128::from(u64::MAX)) as u64;
        self.work_timing.waited(elapsed, next != u64::MAX);
    }

    fn run_loop(&mut self) {
        let mut final_state = State::Stopped;
        let mut last_statistics = host_uptime_nanoseconds();
        let mut last_published: u64 = 0;
        self.work_timing = BrightonWorkTiming::new(last_statistics);
        loop {
            self.service_bridge();
            if self.stop_requested.load(Ordering::SeqCst) {
                break;
            }
            let work_started = host_uptime_nanoseconds();
            let waited_before = self.work_timing.idle_nanoseconds();
            let frame_rate = self.requested_frame_rate.load(Ordering::Relaxed);
            let input: Vec<(InputEvent, Instant)> = {
                let mut queue = self
                    .pending_input
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                queue.drain(..).collect()
            };
            let target = 1_000_000_000u64 / frame_rate.max(1) as u64;
            let mut suspended = false;
            self.apply_input(&input);
            self.platform.set_frame_rate(frame_rate);
            self.platform.network_uart.borrow_mut().service();
            if self
                .cpu_power
                .as_ref()
                .is_some_and(|power| power.sleeping())
            {
                suspended = true;
                let waiting = host_uptime_nanoseconds();
                let has_input = !self
                    .pending_input
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .is_empty();
                if !has_input {
                    match &self.bridge {
                        Some(bridge) => bridge.wait_timeout(Duration::from_millis(50)),
                        None => std::thread::sleep(Duration::from_millis(50)),
                    }
                }
                let waited = host_uptime_nanoseconds().wrapping_sub(waiting);
                self.work_timing.waited(waited, false);
                let finished = host_uptime_nanoseconds();
                self.work_timing.finish(
                    finished.wrapping_sub(work_started),
                    self.work_timing.idle_nanoseconds().wrapping_sub(waited_before),
                    finished,
                    target,
                    suspended,
                );
                continue;
            }
            let limit = self.pace_limit(host_uptime_nanoseconds());
            let release = self
                .releases_due
                .values()
                .min()
                .copied()
                .unwrap_or(u64::MAX);
            let deadline = limit.min(release);
            let outcome = self.run_cpu(1_000_000, deadline);
            match outcome {
                Err(state) => {
                    final_state = state;
                    break;
                }
                Ok(_ran) => {}
            }
            let now = host_uptime_nanoseconds();
            if collecting_data() && now.wrapping_sub(last_published) >= 100_000_000 {
                last_published = now;
                self.publish_statistics(now, false);
            }
            if now.wrapping_sub(last_statistics) >= 5_000_000_000 {
                last_statistics = now;
                let (retired, pc, thumb) = {
                    let cpu = self.cpu.borrow();
                    (
                        cpu.retired_instruction_count,
                        cpu.registers[15],
                        cpu.cpsr.thumb_state(),
                    )
                };
                let message = match self.dbt.as_ref() {
                    Some(dbt) => {
                        let stats = dbt.statistics();
                        format!(
                            "jit totals: retired={} pc={pc:08x} thumb={} blocks={} rust_blocks={} flushes={} evictions={} deopts={} interpreted={} tlb_refilled={} tlb_declined={}",
                            retired,
                            u8::from(thumb),
                            stats.blocks_translated,
                            stats.rust_blocks_translated,
                            stats.flushes,
                            stats.cache_evictions,
                            stats.deopts,
                            stats.interpreted_in_place,
                            stats.tlb_refilled,
                            stats.tlb_declined
                        )
                    }
                    None => format!("jit totals: retired={retired} pc={pc:08x} thumb={} (interpreter)", u8::from(thumb)),
                };
                self.record_diagnostic(message);
            }
            let (virtual_time, idle_blocked) = {
                let cpu = self.cpu.borrow();
                (cpu.virtual_time(), cpu.idle_blocked)
            };
            let release = self
                .releases_due
                .values()
                .min()
                .copied()
                .unwrap_or(u64::MAX);
            if release > virtual_time {
                if idle_blocked {
                    let next = self.platform.next_device_event_at().min(release);
                    suspended = next == u64::MAX;
                    let current_limit = self.pace_limit(host_uptime_nanoseconds());
                    if next == u64::MAX || next > current_limit {
                        self.wait_while_idle(next, current_limit);
                    }
                } else if virtual_time >= limit {
                    let current_limit = self.pace_limit(host_uptime_nanoseconds());
                    if virtual_time >= current_limit {
                        self.wait_while_idle(limit, limit);
                    }
                }
            }
            let finished = host_uptime_nanoseconds();
            if idle_blocked {
                let waited = self
                    .work_timing
                    .idle_nanoseconds()
                    .wrapping_sub(waited_before);
                if let Some(actual) = self.work_timing.finish(
                    finished.wrapping_sub(work_started),
                    waited,
                    finished,
                    target,
                    suspended,
                ) {
                    let _ = actual;
                }
            } else {
                let waited = self
                    .work_timing
                    .idle_nanoseconds()
                    .wrapping_sub(waited_before);
                let _ = self.work_timing.finish(
                    finished.wrapping_sub(work_started),
                    waited,
                    finished,
                    target,
                    suspended,
                );
            }
            self.update_snapshot_from_cpu();
        }
        self.sync_gl_presentation();
        if let Some(gl) = self.gl.as_ref() {
            gl.borrow_mut().stop();
        }
        if collecting_data() {
            if let Some(network) = self.network.as_ref() {
                let stats = network.borrow().statistics();
                let message = format!(
                    "ios net: from_ios={} to_ios={} dropped_from_ios={} dropped_to_ios={} tcp_opened={} tcp_refused={} dns={} tcp_active={} udp_active={} forward_opened={} forward_refused={}",
                    stats.packets_from_ios,
                    stats.packets_to_ios,
                    stats.dropped_from_ios,
                    stats.dropped_to_ios,
                    stats.tcp_opened,
                    stats.tcp_refused,
                    stats.dns_queries,
                    stats.tcp_active,
                    stats.udp_active,
                    stats.forward_opened,
                    stats.forward_refused,
                );
                self.record_diagnostic(message);
            }
        }
        self.platform.network_uart.borrow_mut().clear_link();
        self.network = None;
        let state_before_flush = final_state.clone();
        if self.persistent_root_filesystem {
            if let Err(error) = self.flush_storage() {
                let message = format!("{error}");
                final_state =
                    State::Halted(format!("couldn't flush persistent ios storage: {message}"));
                self.state_before_storage_flush_failure = Some(state_before_flush);
                self.storage_flush_error = Some(message);
            }
        }
        if collecting_data() {
            self.publish_statistics(host_uptime_nanoseconds(), true);
        }
        self.state = final_state.clone();
        self.update_snapshot_from_cpu();
        self.run_loop_has_finished = true;
        if let Some(callback) = self.on_finish.as_mut() {
            callback(&final_state);
        }
    }

    fn sync_gl_presentation(&mut self) {
        if self.gl_presented.replace(false) {
            self.display.ios_frame_presented();
        }
    }

    /// Copies the frame most recently presented by the guest. With a host GL
    /// driver that is the real UI image read back from the host GL bridge;
    /// before any presentation it is the guest display scanout (boot logo).
    fn fill_display_frame(&mut self, frame: &mut [u8]) {
        let latest = match self.gl.as_ref() {
            Some(gl) => gl.borrow_mut().read_latest_frame(),
            None => None,
        };
        if let Some((width, height, pixels)) = latest {
            if width as usize == self.device.panel_width
                && height as usize == self.device.panel_height
                && frame.len() >= pixels.len()
            {
                frame[..pixels.len()].copy_from_slice(&pixels);
                return;
            }
        }
        self.display.copy_current_frame(frame);
    }

    fn sync_cpu_from_platform(&mut self) {
        let irq = self.platform_state.irq_asserted.get();
        let fiq = self.platform_state.fiq_asserted.get();
        let next = self.platform.next_device_event_at();
        let mut cpu = self.cpu.borrow_mut();
        cpu.irq_asserted = irq;
        cpu.fiq_asserted = fiq;
        cpu.next_device_event_at = next;
    }

    /// Runs translated blocks when the CPU state allows it. `None` asks the
    /// caller to interpret this chunk (no engine, MMU off, IT block, ... or
    /// the first instruction is not translatable).
    fn refresh_dbt_stops(&mut self) {
        if let Some(dbt) = self.dbt.as_mut() {
            dbt.refresh_stop_addresses();
        }
    }

    fn sync_cpu_tlb(&mut self) {
        if let Some(dbt) = self.dbt.as_mut() {
            dbt.sync_cpu_tlb();
        }
    }

    fn try_dbt(&mut self, chunk: usize, deadline: u64) -> Option<usize> {
        if self.dbt.is_none() {
            return None;
        }
        self.cpu.borrow_mut().hit_breakpoint = None;
        let eligible = {
            let cpu = self.cpu.borrow();
            cpu.it_state == 0
                && cpu.mmu_enabled()
                && !cpu.idle_blocked
                && cpu.last_error.is_none()
        };
        if !eligible {
            return None;
        }
        {
            let mut cpu = self.cpu.borrow_mut();
            cpu.service_devices_and_interrupts();
        }
        let eligible = {
            let cpu = self.cpu.borrow();
            cpu.it_state == 0
                && cpu.mmu_enabled()
                && !cpu.idle_blocked
                && cpu.last_error.is_none()
        };
        if !eligible {
            return None;
        }
        let at_stop = {
            let cpu = self.cpu.borrow();
            let pc = cpu.registers.pc();
            cpu.breakpoints.contains(&pc) || cpu.native_functions.contains_key(&pc)
        };
        if at_stop {
            return None;
        }
        let before = self.cpu.borrow().retired_instruction_count;
        let result = self.dbt.as_mut()?.run(chunk as u64);
        match result {
            DbtRunResult::NotTranslated => None,
            DbtRunResult::Ran => {
                let mut cpu = self.cpu.borrow_mut();
                let delta = cpu.retired_instruction_count.wrapping_sub(before) as usize;
                let pc = cpu.registers.pc();
                if cpu.breakpoints.contains(&pc) {
                    cpu.hit_breakpoint = Some(pc);
                }
                Some(delta.max(1))
            }
            DbtRunResult::Deopted => {
                let mut delta = self.cpu.borrow().retired_instruction_count.wrapping_sub(before) as usize;
                let run_instruction = {
                    let cpu = self.cpu.borrow();
                    cpu.virtual_time() < deadline && cpu.last_error.is_none()
                };
                if run_instruction {
                    self.sync_cpu_tlb();
                    let mut cpu = self.cpu.borrow_mut();
                    cpu.step();
                    cpu.retired_instruction_count =
                        cpu.retired_instruction_count.wrapping_add(1);
                    delta += 1;
                    let pc = cpu.registers.pc();
                    if cpu.breakpoints.contains(&pc) {
                        cpu.hit_breakpoint = Some(pc);
                    }
                }
                Some(delta)
            }
        }
    }

    fn run_cpu(&mut self, max_units: usize, deadline: u64) -> Result<usize, State> {
        const CHUNK_UNITS: usize = 32_768;
        const FALLBACK_UNITS: usize = 64;
        const SERVICE_UNITS: usize = 65_536;
        let mut fallback_units = FALLBACK_UNITS;
        let mut next_service = SERVICE_UNITS;
        let mut units = 0usize;
        while units < max_units {
            if units >= next_service {
                self.service_bridge();
                next_service = units.saturating_add(SERVICE_UNITS);
            }
            if self.stop_requested.load(Ordering::SeqCst) {
                break;
            }
            let virtual_time = self.cpu.borrow().virtual_time();
            if virtual_time >= deadline {
                break;
            }
            self.shared_virtual_time.set(virtual_time);
            let next_event = self.platform.next_device_event_at();
            if virtual_time >= next_event {
                self.platform.device_event_due(virtual_time);
                self.shared_virtual_time.set(self.cpu.borrow().virtual_time());
            }
            self.sync_cpu_from_platform();
            let virtual_time = self.cpu.borrow().virtual_time();
            if virtual_time >= deadline {
                break;
            }
            let next_event = self.platform.next_device_event_at();
            let to_event = next_event.saturating_sub(virtual_time);
            let to_deadline = deadline.saturating_sub(virtual_time);
            let chunk = (max_units - units)
                .min(CHUNK_UNITS)
                .min(usize::try_from(to_event).unwrap_or(usize::MAX))
                .min(usize::try_from(to_deadline).unwrap_or(usize::MAX))
                .max(1);
            let dbt_result = self.try_dbt(chunk, deadline);
            let started = match dbt_result {
                Some(started) => {
                    fallback_units = FALLBACK_UNITS;
                    started
                }
                None => {
                    self.sync_cpu_tlb();
                    // When a block cannot be translated or the CPU is briefly
                    // ineligible (for example inside an IT block or at a page
                    // boundary), interpret a short slice so the next chunk can
                    // go back to translated code. If the CPU stays ineligible
                    // (MMU off, untranslatable region), grow the slice back to
                    // the full chunk so fallback execution stays amortized.
                    let slice = chunk.min(fallback_units);
                    let ran = {
                        let mut cpu = self.cpu.borrow_mut();
                        cpu.run_for(slice, deadline)
                    };
                    if ran >= slice && slice < chunk {
                        fallback_units = (fallback_units * 2).min(chunk);
                    }
                    ran
                }
            };
            if started > 0 {
                units += started;
            }
            if self.ios_reset.get() {
                self.sync_cpu_tlb();
                let (pc, lr, sp) = {
                    let cpu = self.cpu.borrow();
                    (cpu.registers[15], cpu.registers[14], cpu.registers[13])
                };
                let stack: Vec<u32> = {
                    let mut cpu = self.cpu.borrow_mut();
                    (0..256)
                        .filter_map(|index| {
                            cpu.read_data(sp.wrapping_add((index * 4) as u32), 4)
                                .ok()
                        })
                        .collect()
                };
                let mut message = format!(
                    "ios watchdog reset at pc={pc:08x} lr={lr:08x} sp={sp:08x} stack"
                );
                for word in stack {
                    message.push_str(&format!(" {word:08x}"));
                }
                self.record_diagnostic(message);
                return Err(State::ShutDown);
            }
            let (hit, last_error) = {
                let cpu = self.cpu.borrow();
                (cpu.hit_breakpoint, cpu.last_error.clone())
            };
            if let Some(address) = hit {
                self.sync_cpu_tlb();
                let is_hook = self.hook_context.borrow().has_native(address);
                if is_hook {
                    let pc_before = self.cpu.borrow().registers[15];
                    if let Some(handled) = self.invoke_native_hook(address) {
                        if !self.hook_context.borrow().has_native(address)
                            && self.hook_addresses.remove(&address)
                        {
                            self.cpu.borrow_mut().breakpoints.remove(&address);
                            self.refresh_dbt_stops();
                        }
                        self.sync_gl_presentation();
                        if handled {
                            let lr = self.cpu.borrow().registers[14];
                            {
                                let mut cpu = self.cpu.borrow_mut();
                                cpu.cpsr.set_thumb_state(lr & 1 != 0);
                                cpu.registers.set_pc(lr & !1);
                                cpu.retired_instruction_count =
                                    cpu.retired_instruction_count.wrapping_add(1);
                            }
                            units += 1;
                        } else if self.cpu.borrow().registers[15] == pc_before {
                            // The native hook declined this instruction. Keep
                            // its breakpoint and stop address in place and run
                            // just this instruction directly instead of
                            // dropping/re-adding the breakpoint (which would
                            // invalidate the page's translated blocks).
                            let mut cpu = self.cpu.borrow_mut();
                            cpu.hit_breakpoint = None;
                            cpu.step();
                            cpu.retired_instruction_count =
                                cpu.retired_instruction_count.wrapping_add(1);
                            units += 1;
                        }
                    } else {
                        self.cpu.borrow_mut().breakpoints.remove(&address);
                        self.refresh_dbt_stops();
                    }
                } else {
                    match self.handle_kernel_breakpoint(address)? {
                        BreakAction::Continue => {}
                        BreakAction::InnerStop => break,
                    }
                }
                continue;
            }
            if let Some(error) = last_error {
                return Err(State::Halted(format!("{error}")));
            }
            if started == 0 {
                let (virtual_time, idle_blocked) = {
                    let cpu = self.cpu.borrow();
                    (cpu.virtual_time(), cpu.idle_blocked)
                };
                if virtual_time >= deadline || idle_blocked {
                    break;
                }
                return Err(State::Halted("the CPU stopped making progress".to_owned()));
            }
        }
        self.update_snapshot_from_cpu();
        Ok(units)
    }

    fn handle_kernel_breakpoint(&mut self, address: u32) -> Result<BreakAction, State> {
        self.sync_cpu_tlb();
        if let Some(cpu_power) = self.cpu_power.as_mut() {
            if address == cpu_power.sleep_loop() {
                cpu_power.enter_sleep();
                self.record_diagnostic("S5L8922 CPU asleep");
                self.update_snapshot_from_cpu();
                return Ok(BreakAction::InnerStop);
            }
        }
        if let Some(block_disk) = self.block_disk.as_ref() {
            if block_disk.borrow().profile.stops().contains(&address) {
                let ram_bytes = self.ram_bytes;
                let mut cpu = self.cpu.borrow_mut();
                match handle_block_disk_stop(&mut cpu, block_disk, address, ram_bytes) {
                    Ok(_) => {}
                    Err(error) => {
                        return Err(State::Halted(format!("ios disk I/O failed: {error}")));
                    }
                }
                return Ok(BreakAction::Continue);
            }
        }
        if self.entries.memory_device_add == Some(address) {
            self.cpu.borrow_mut().breakpoints.remove(&address);
            self.refresh_dbt_stops();
            self.redirect_memory_device();
            return Ok(BreakAction::Continue);
        }
        if self.entries.shared_region == Some(address) {
            self.cpu.borrow_mut().breakpoints.remove(&address);
            self.refresh_dbt_stops();
            self.handle_shared_region();
            return Ok(BreakAction::Continue);
        }
        if self.entries.shutdown == Some(address) {
            let (r0, r1, r2, lr, sp) = {
                let cpu = self.cpu.borrow();
                (
                    cpu.registers[0],
                    cpu.registers[1],
                    cpu.registers[2],
                    cpu.registers[14],
                    cpu.registers[13],
                )
            };
            let command = if r2 >= self.device.kernel_virtual_base() {
                self.read_c_string(r2)
            } else {
                String::new()
            };
            let detail = if command.is_empty() {
                String::new()
            } else {
                format!(" command={command}")
            };
            self.record_diagnostic(format!(
                "ios boot(): paniced={r0} howto={r1:08x} r2={r2:08x} lr={lr:08x} sp={sp:08x}{detail}"
            ));
            let messages = self.new_kernel_messages();
            if !messages.is_empty() {
                let tail: String = {
                    let chars: Vec<char> = messages.chars().collect();
                    let start = chars.len().saturating_sub(512);
                    chars[start..].iter().collect()
                };
                let tail = tail.replace('\r', "").replace('\n', " | ");
                self.record_diagnostic(format!("ios boot() msgbuf: {tail}"));
            }
            return Err(if r1 & HALT_FLAG != 0 {
                State::ShutDown
            } else {
                State::Restarting
            });
        }
        if let Some(&register) = self.entries.panic.get(&address) {
            let format = self.cpu.borrow().registers[register];
            let message = self.read_c_string(format);
            self.record_diagnostic(format!("kernel panic: {message}"));
            let (r0, r1, r2, r3, sp, lr) = {
                let cpu = self.cpu.borrow();
                (
                    cpu.registers[0],
                    cpu.registers[1],
                    cpu.registers[2],
                    cpu.registers[3],
                    cpu.registers[13],
                    cpu.registers[14],
                )
            };
            self.record_diagnostic(format!(
                "panic arguments r0={r0:08x} r1={r1:08x} r2={r2:08x} r3={r3:08x} sp={sp:08x} lr={lr:08x}"
            ));
            if register == 2 {
                let state: Vec<u32> = {
                    let mut cpu = self.cpu.borrow_mut();
                    (0..19)
                        .filter_map(|index| {
                            cpu.read_data(r1.wrapping_add((index * 4) as u32), 4)
                                .ok()
                        })
                        .collect()
                };
                let mut line = "panic context".to_owned();
                for word in state {
                    line.push_str(&format!(" {word:08x}"));
                }
                self.record_diagnostic(line);
            }
            return Err(State::Panicked(message));
        }
        self.cpu.borrow_mut().breakpoints.remove(&address);
        self.refresh_dbt_stops();
        Ok(BreakAction::Continue)
    }

    fn redirect_memory_device(&mut self) {
        if self.external_disk_size == 0 {
            return;
        }
        let result = {
            let mut cpu = self.cpu.borrow_mut();
            cpu.registers[1] = IOSMemoryLayout::EXTERNAL_DISK_BASE >> 12;
            cpu.registers[2] = 0;
            cpu.registers[3] = ((self.external_disk_size + 4095) / 4096) as u32;
            let sp = cpu.registers[13];
            cpu.write_data(1, sp, 4)
        };
        if let Err(error) = result {
            self.record_diagnostic(format!("memory device redirect failed: {error}"));
        }
    }

    fn handle_shared_region(&mut self) {
        let slide = {
            let mut cpu = self.cpu.borrow_mut();
            let address = cpu.registers[1].wrapping_add(0x0C);
            cpu.read_data(address, 4).ok()
        };
        if let Some(slide) = slide {
            self.shared_cache_slide = Some(slide);
            self.install_guest_hooks(slide);
        }
    }

    fn install_guest_hooks(&mut self, slide: u32) {
        let services = self.device.services;
        let firmware = self.device.services.firmware;
        let ios_call = self.ios_call.clone();
        let wifi = self.wifi.clone();
        let diagnostics = self.diagnostics.clone();
        let pending_vibrations = self.pending_vibrations.clone();
        let vibrate_diagnostics = self.diagnostics.clone();
        let report_diagnostics = diagnostics.clone();
        {
            let mut ctx = self.hook_context.borrow_mut();
            let vibrate = move |request: BrightonVibration| {
                let cancel = request == BrightonVibration::cancel();
                let mut queue = pending_vibrations
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                let full = queue.len() >= 16;
                if cancel {
                    queue.clear();
                }
                if !full || cancel {
                    queue.push(request);
                }
                drop(queue);
                if full && !cancel {
                    record_diagnostic(
                        &vibrate_diagnostics,
                        "ios vibration queue full, request dropped",
                    );
                }
            };
            let report = move |message: &str| {
                record_diagnostic(&report_diagnostics, message);
            };
            services.install_hooks(&mut ctx, slide, ios_call, wifi, vibrate, report);
        }
        let mut addresses: Vec<u32> = Vec::new();
        if let Some(backend) = self.gl_backend.take() {
            if self.device.services.hooks_eagl() {
                let cpu = self.cpu.clone();
                let presented = self.gl_presented.clone();
                let gl_diagnostics = self.diagnostics.clone();
                let show_device = display_device(&self.device);
                let (driver, gl_addresses) = {
                    let mut ctx = self.hook_context.borrow_mut();
                    gl_session::install_gl_hooks(
                        &mut ctx,
                        cpu,
                        show_device,
                        slide,
                        backend,
                        move |message| record_diagnostic(&gl_diagnostics, message),
                        presented,
                        self.block_disk.clone(),
                        self.ram_bytes,
                    )
                };
                self.gl = Some(driver);
                addresses.extend(gl_addresses);
            } else {
                self.gl_backend = Some(backend);
            }
        }
        match firmware {
            Firmware::Ios5 => {
                for entry in BrightonIOS5WiFi::ENTRIES {
                    addresses.push(entry.address.wrapping_add(slide));
                }
                addresses.push(BrightonIOS5WiFi::IOCTL_ADDRESS.wrapping_add(slide));
            }
            Firmware::Ios6 => {
                addresses.push(brighton_hooks::BrightonIOSHaptics::PLAY_ADDRESS.wrapping_add(slide));
                addresses.push(brighton_hooks::BrightonIOSHaptics::STOP_ADDRESS.wrapping_add(slide));
                addresses.push(BrightonIOSWiFi::IOCTL_ADDRESS.wrapping_add(slide));
                addresses.push(brighton_hooks::ios_symbols::STUB_ENTRY_ADDRESS.wrapping_add(slide));
                for index in 0..brighton_hooks::BrightonIOSSymbols::FUNCTIONS.len() {
                    addresses.push(
                        brighton_hooks::ios_symbols::FUNCTION_BASE
                            + (index as u32) * 4,
                    );
                    addresses.push(
                        brighton_hooks::ios_symbols::RESOLVER_BASE
                            + (index as u32) * 4,
                    );
                }
            }
            Firmware::Ios3 => {}
        }
        {
            let mut cpu = self.cpu.borrow_mut();
            for address in addresses {
                self.hook_addresses.insert(address);
                cpu.breakpoints.insert(address);
            }
        }
        self.refresh_dbt_stops();
    }

    fn invoke_native_hook(&mut self, address: u32) -> Option<bool> {
        let mut ctx = self.hook_context.borrow_mut();
        {
            let cpu = self.cpu.borrow();
            sync_cpu_to_hook(&mut ctx, &cpu);
        }
        let result = ctx.invoke_native(address);
        {
            let mut cpu = self.cpu.borrow_mut();
            sync_hook_to_cpu(&ctx, &mut cpu);
        }
        result
    }

    fn read_c_string(&self, address: u32) -> String {
        let mut bytes = Vec::new();
        let mut cursor = self.device.physical_from_kernel_virtual(address);
        while bytes.len() < 512 {
            let byte = {
                let mut cpu = self.cpu.borrow_mut();
                match cpu.read_physical8(cursor) {
                    Ok(byte) => byte,
                    Err(_) => break,
                }
            };
            if byte == 0 {
                break;
            }
            bytes.push(byte);
            cursor = cursor.wrapping_add(1);
        }
        String::from_utf8_lossy(&bytes).into_owned()
    }

    fn ram_word(&self, offset: usize) -> Option<u32> {
        self.bus
            .read_word32_shared(IOSMemoryLayout::RAM_PHYSICAL_BASE.wrapping_add(offset as u32))
            .ok()
    }

    fn ram_bytes_slice(&self, offset: usize, count: usize) -> Option<Vec<u8>> {
        self.bus
            .read_bytes_shared(
                count,
                IOSMemoryLayout::RAM_PHYSICAL_BASE.wrapping_add(offset as u32),
            )
            .ok()
    }

    /// Kernel messages logged since the last call, read from the kernel's
    /// `msgbuf` ring in iOS RAM.
    pub fn new_kernel_messages(&mut self) -> String {
        let raw_count = self.ram_bytes;
        let ring = |this: &Self, offset: usize| -> Option<(usize, usize, usize)> {
            if offset + 20 > raw_count {
                return None;
            }
            if this.ram_word(offset)? != 0x63061 {
                return None;
            }
            let size = this.ram_word(offset + 4)? as usize;
            let next = this.ram_word(offset + 8)? as usize;
            let buffer = this.ram_word(offset + 16)?;
            if !(0x1000..=0x10_0000).contains(&size)
                || next >= size
                || buffer < this.device.kernel_virtual_base()
            {
                return None;
            }
            let physical = this.device.physical_from_kernel_virtual(buffer);
            if physical < IOSMemoryLayout::RAM_PHYSICAL_BASE {
                return None;
            }
            let start = (physical - IOSMemoryLayout::RAM_PHYSICAL_BASE) as usize;
            if start + size > raw_count {
                return None;
            }
            Some((start, size, next))
        };
        if self.message_buffer_offset.is_none() {
            let mut offset = self.message_search_offset;
            let end = raw_count.min(offset + (1 << 20));
            while offset + 20 <= end {
                if self.ram_disk_range.contains(&offset) {
                    offset = self.ram_disk_range.end;
                    continue;
                }
                let word = self.ram_word(offset).unwrap_or(0);
                if word == 0x63061 && ring(self, offset).is_some() {
                    self.message_buffer_offset = Some(offset);
                    break;
                }
                offset += 4;
            }
            self.message_search_offset = if offset + 20 >= raw_count { 0 } else { offset };
        }
        let Some(offset) = self.message_buffer_offset else {
            return String::new();
        };
        let Some((start, size, next)) = ring(self, offset) else {
            return String::new();
        };
        let last = if self.messages_read < size {
            self.messages_read
        } else {
            0
        };
        self.messages_read = next;
        if next == last {
            return String::new();
        }
        let bytes = if next > last {
            self.ram_bytes_slice(start + last, next - last).unwrap_or_default()
        } else if start + size >= start + last {
            let mut joined = self
                .ram_bytes_slice(start + last, size - last)
                .unwrap_or_default();
            joined.extend(self.ram_bytes_slice(start, next).unwrap_or_default());
            joined
        } else {
            Vec::new()
        };
        let filtered: Vec<u8> = bytes.into_iter().filter(|byte| *byte != 0).collect();
        String::from_utf8_lossy(&filtered).into_owned()
    }
}

struct CpuPowerAdapter<'a>(&'a mut Cpu);

impl brighton_platform::s5l8922x_cpu_power::ArmV7CpuPower for CpuPowerAdapter<'_> {
    fn reset(&mut self) {
        self.0.reset();
    }
    fn reset_cp15(&mut self) {
        self.0.cp15 = Default::default();
    }
    fn set_cpsr_raw(&mut self, raw: u32) {
        self.0.cpsr.raw_value = raw;
    }
    fn set_pc(&mut self, pc: u32) {
        self.0.registers.set_pc(pc);
    }
}

fn sync_cpu_to_hook(ctx: &mut HookContext, cpu: &Cpu) {
    for index in 0..13 {
        ctx.registers.r[index] = cpu.registers[index];
    }
    ctx.registers.sp = cpu.registers[13];
    ctx.registers.lr = cpu.registers[14];
    ctx.registers.pc = cpu.registers[15];
    ctx.cpsr = HookCpsr::from_raw(cpu.cpsr.raw_value);
    ctx.context_id = cpu.cp15.context_id;
    ctx.ttbr0 = cpu.cp15.ttbr0;
}

fn sync_hook_to_cpu(ctx: &HookContext, cpu: &mut Cpu) {
    for index in 0..13 {
        cpu.registers[index] = ctx.registers.r[index];
    }
    cpu.registers[13] = ctx.registers.sp;
    cpu.registers[14] = ctx.registers.lr;
    cpu.registers[15] = ctx.registers.pc;
    cpu.cpsr.raw_value = ctx.cpsr.raw();
}

fn record_diagnostic(messages: &Rc<RefCell<Vec<String>>>, message: impl Into<String>) {
    let mut messages = messages.borrow_mut();
    if messages.len() == 64 {
        messages.remove(0);
    }
    messages.push(message.into());
}

fn virtual_time_per_host_second() -> f64 {
    24_000_000.0 * S5L8930XPlatform::INSTRUCTIONS_PER_TIMEBASE_TICK as f64
}

fn button_of(event: &InputEvent) -> Option<(Button, bool)> {
    match event {
        InputEvent::HomeButton { pressed } => Some((Button::Home, *pressed)),
        InputEvent::PowerButton { pressed } => Some((Button::Power, *pressed)),
        InputEvent::VolumeUp { pressed } => Some((Button::VolumeUp, *pressed)),
        InputEvent::VolumeDown { pressed } => Some((Button::VolumeDown, *pressed)),
        InputEvent::TouchBegan(_)
        | InputEvent::TouchMoved(_)
        | InputEvent::TouchEnded(_) => None,
    }
}

fn release_event(button: Button) -> InputEvent {
    match button {
        Button::Home => InputEvent::HomeButton { pressed: false },
        Button::Power => InputEvent::PowerButton { pressed: false },
        Button::VolumeUp => InputEvent::VolumeUp { pressed: false },
        Button::VolumeDown => InputEvent::VolumeDown { pressed: false },
    }
}

fn platform_device(device: &BootDevice) -> PlatformDevice {
    match device.identifier {
        "iPad1,1" => PlatformDevice::IPad1,
        "iPod3,1" => PlatformDevice::IPodTouch3,
        _ => PlatformDevice::IPodTouch4,
    }
}

fn display_device(device: &BootDevice) -> DisplayDevice {
    let firmware = match device.services.firmware {
        Firmware::Ios3 => BrightonFirmware::IOS3,
        Firmware::Ios5 => BrightonFirmware::IOS5,
        Firmware::Ios6 => BrightonFirmware::IOS6,
    };
    let soc = match device.soc {
        SoC::S5L8922 => BrightonSoC::S5L8922,
        SoC::A4 => BrightonSoC::A4,
    };
    DisplayDevice {
        identifier: device.identifier,
        soc,
        firmware,
        panel_width: device.panel_width,
        panel_height: device.panel_height,
    }
}

fn device_kind(device: &BootDevice) -> brighton_firmware::keys::DeviceKind {
    match device.identifier {
        "iPad1,1" => brighton_firmware::keys::DeviceKind::IPad1,
        "iPod3,1" => brighton_firmware::keys::DeviceKind::IPodTouch3,
        _ => brighton_firmware::keys::DeviceKind::IPodTouch4,
    }
}

fn load_boot_logo(
    root_filesystem: &Path,
    key: &brighton_firmware::keys::ComponentKey,
) -> Result<Option<brighton_firmware::boot_logo::BootLogoImage>, String> {
    let source = FileVolumeSource::open(root_filesystem).map_err(|error| error.to_string())?;
    let volume = HFSPlusVolume::open(Box::new(source)).map_err(|error| error.to_string())?;
    let mut builder = RootFilesystemBuilder::new(volume).map_err(|error| error.to_string())?;
    let path = brighton_firmware::boot_logo::PATH;
    if builder.index_of(path).is_none() {
        return Ok(None);
    }
    let bytes = builder.contents(path).map_err(|error| error.to_string())?;
    brighton_firmware::boot_logo::decode_img3(&bytes, key)
        .map(Some)
        .map_err(|error| error.to_string())
}

fn unique_temporary_name(path: &Path) -> PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "brighton".to_owned());
    path.with_file_name(format!(".{name}-{nanos}.tmp"))
}

fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), SessionError> {
    let temporary = unique_temporary_name(path);
    fs::write(&temporary, bytes)?;
    match fs::rename(&temporary, path) {
        Ok(()) => Ok(()),
        Err(error) => {
            let _ = fs::remove_file(&temporary);
            Err(error.into())
        }
    }
}

