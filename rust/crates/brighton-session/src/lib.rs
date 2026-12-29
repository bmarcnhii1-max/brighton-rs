//! Session layer ported from `engine/session/*.swift` and the C session ABI
//! from `core/session/brighton_session.h`.
//!
//! `EmulationSession` itself is synchronous and single-threaded because the
//! CPU, platform devices and hooks use `Rc`/`RefCell`. The C ABI runtime moves
//! one session onto a dedicated emulation thread and talks to it through the
//! thread-safe bridge in [`bridge`] (commands, shared status, input queue and
//! frame snapshots). Host networking and GL stay behind the `NetworkBackend`
//! and `BrightonGLBackend` trait boundaries: [`real_network::CNetworkBackend`]
//! links the existing C lwIP stack in `core/net` (built by `build.rs`), while
//! [`gl_session`] installs `brighton-display`'s `BrightonIOSGL` into the guest
//! hook table with adapters for the real CPU.

pub(crate) mod bridge;
pub mod dbt_session;
pub mod disk_runtime;
pub mod gl_session;
pub mod host_network;
pub mod network_link;
pub mod real_network;
pub mod runtime;
pub mod session;
pub mod wifi_bridge;
pub mod work_timing;

pub use disk_runtime::{
    BrightonDiskCommands, CrashLog, DiskRuntimeError, BRIGHTON_DISK_JOB_LIMIT,
};
pub use host_network::BrightonHostNetwork;
pub use network_link::{
    BrightonNetworkError, BrightonNetworkLink, BrightonNetStatistics, MemoryNetworkBackend,
    NetworkBackend,
};
pub use real_network::CNetworkBackend;
pub use runtime::{
    brighton_disk_apps, brighton_disk_apply, brighton_ios_cydia_install, brighton_ios_prepare,
    brighton_ios_prepare_for_device, brighton_ios_prepare_with_options, brighton_ios_resize,
    brighton_ios_wifi_install, brighton_session_acceleration, brighton_session_audio,
    brighton_session_boot_screen, brighton_session_create,
    brighton_session_create_with_memory, brighton_session_destroy, brighton_session_display_size,
    brighton_session_error, brighton_session_forward, brighton_session_frame,
    brighton_session_input, brighton_session_launches, brighton_session_messages,
    brighton_session_orientation, brighton_session_panel_lit, brighton_session_set_frame_rate,
    brighton_session_snapshot, brighton_session_start, brighton_session_statistic_names,
    brighton_session_statistics, brighton_session_stop, brighton_session_tables,
    brighton_session_vibration, brighton_session_wait_audio, brighton_session_wifi_reply,
    brighton_session_wifi_request, brighton_set_diagnostics, brighton_set_gl_backend,
    BRIGHTON_FORWARD_LAN, BRIGHTON_IOS_HALTED, BRIGHTON_IOS_PANICKED, BRIGHTON_IOS_RESTARTING,
    BRIGHTON_IOS_RUNNING, BRIGHTON_IOS_SHUT_DOWN, BRIGHTON_IOS_STOPPED, BRIGHTON_SESSION_ARGUMENT,
    BRIGHTON_SESSION_CAPACITY, BRIGHTON_SESSION_NETWORK, BRIGHTON_SESSION_OK,
    BRIGHTON_SESSION_STALE, BRIGHTON_SESSION_STATE, BRIGHTON_SESSION_STORAGE,
};
pub use session::{
    collecting_data, host_uptime_nanoseconds, set_collecting_data, set_unpaced, unpaced, Button,
    EmulationSession, SessionError, SessionOptions, Snapshot, State, Statistic, StopResult,
};
pub use wifi_bridge::{BrightonWiFiBridge, BRIDGE_SIZE};
pub use work_timing::BrightonWorkTiming;
