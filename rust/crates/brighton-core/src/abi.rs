//! Public C ABI entry points and constants from
//! `core/session/brighton_session.h`.
//!
//! The functions are defined in `brighton-session::runtime` with
//! `#[no_mangle] pub extern "C"`, matching the C declarations in the header.
//! Re-exporting them from the final `cdylib`/`staticlib` crate keeps their C
//! linkage names and layouts intact.

pub use brighton_session::{
    BRIGHTON_FORWARD_LAN, BRIGHTON_IOS_HALTED, BRIGHTON_IOS_PANICKED,
    BRIGHTON_IOS_RESTARTING, BRIGHTON_IOS_RUNNING, BRIGHTON_IOS_SHUT_DOWN, BRIGHTON_IOS_STOPPED,
    BRIGHTON_SESSION_ARGUMENT, BRIGHTON_SESSION_CAPACITY, BRIGHTON_SESSION_NETWORK,
    BRIGHTON_SESSION_OK, BRIGHTON_SESSION_STALE, BRIGHTON_SESSION_STATE,
    BRIGHTON_SESSION_STORAGE,
};

// JIT/thread helpers from `brighton_jit.h`, linked by the desktop and JNI
// hosts (the Swift core exported them from the C objects in `core/jit`).
pub use brighton_jit::{
    brighton_flag_load, brighton_flag_store, brighton_jit_allocate, brighton_jit_debugger_attached,
    brighton_jit_invalidate, brighton_jit_release, brighton_thread_begin, brighton_thread_end,
    brighton_thread_pause, brighton_thread_select_cpus, brighton_thread_set_hooks,
    brighton_thread_work,
};

// `brighton_ios_prepare_with_options` / `brighton_ios_prepare_for_device` flags.
pub const BRIGHTON_PREPARE_CYDIA: u32 = 1;
pub const BRIGHTON_PREPARE_CERTIFICATES: u32 = 2;
pub const BRIGHTON_PREPARE_NETWORK: u32 = 4;
pub const BRIGHTON_PREPARE_FAST_BOOT: u32 = 8;
pub const BRIGHTON_PREPARE_INTERFACE: u32 = 16;
pub const BRIGHTON_PREPARE_STATUS_NAME: u32 = 32;
pub const BRIGHTON_PREPARE_TRIM_ASSETS: u32 = 64;

// GL bridge enum values from `core/session/brighton_gl_bridge.h`.
pub const BRIGHTON_GL_READ: u32 = 0;
pub const BRIGHTON_GL_WRITE: u32 = 1;
pub const BRIGHTON_GL_CHECK_WRITE: u32 = 2;
pub const BRIGHTON_GL_CHECK_READ: u32 = 3;
pub const BRIGHTON_GL_READ_SPAN: u32 = 4;

pub const BRIGHTON_GL_PLANE_BIND: u32 = 0x10000;
pub const BRIGHTON_GL_PLANE_UPLOAD: u32 = 0x10001;
pub const BRIGHTON_GL_PLANE_READ: u32 = 0x10002;
pub const BRIGHTON_GL_COPY_ATTRIBUTES: u32 = 0x10003;

// Fixed Wi-Fi control message constants from `core/session/brighton_wifi.h`.
pub const BRIGHTON_WIFI_VERSION: u32 = 1;
pub const BRIGHTON_WIFI_IOCTL: u32 = 0xC000_B701;
pub const BRIGHTON_WIFI_MAX_NETWORKS: usize = 32;
pub const BRIGHTON_WIFI_STATE: u32 = 1;
pub const BRIGHTON_WIFI_SCAN: u32 = 2;
pub const BRIGHTON_WIFI_ASSOCIATE: u32 = 3;
pub const BRIGHTON_WIFI_POLL: u32 = 4;
pub const BRIGHTON_WIFI_CANCEL: u32 = 5;
pub const BRIGHTON_WIFI_POWER: u32 = 6;
pub const BRIGHTON_WIFI_PENDING: i32 = 1;
pub const BRIGHTON_WIFI_POWERED: u32 = 1;
pub const BRIGHTON_WIFI_CONNECTED: u32 = 2;
pub const BRIGHTON_WIFI_OPEN: u32 = 0;
pub const BRIGHTON_WIFI_WPA2: u32 = 1;
pub const BRIGHTON_WIFI_WPA3: u32 = 2;
pub const BRIGHTON_WIFI_UNSUPPORTED: u32 = 3;
pub const BRIGHTON_WIFI_MESSAGE_SIZE: usize = 2272;

// Session lifecycle and device preparation entry points.
pub use brighton_session::{
    brighton_disk_apps, brighton_disk_apply, brighton_ios_cydia_install, brighton_ios_prepare,
    brighton_ios_prepare_for_device, brighton_ios_prepare_with_options, brighton_ios_resize,
    brighton_ios_wifi_install, brighton_set_diagnostics, brighton_set_gl_backend,
};
pub use brighton_session::{
    brighton_session_acceleration, brighton_session_audio, brighton_session_boot_screen,
    brighton_session_create, brighton_session_create_with_memory, brighton_session_destroy,
    brighton_session_display_size, brighton_session_error, brighton_session_forward,
    brighton_session_frame, brighton_session_input, brighton_session_launches,
    brighton_session_messages, brighton_session_orientation, brighton_session_panel_lit,
    brighton_session_set_frame_rate, brighton_session_snapshot, brighton_session_start,
    brighton_session_statistic_names, brighton_session_statistics, brighton_session_stop,
    brighton_session_tables, brighton_session_vibration, brighton_session_wait_audio,
    brighton_session_wifi_reply, brighton_session_wifi_request,
};
