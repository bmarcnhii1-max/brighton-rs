//! Port of `tests/session_abi.c` exercising the exported C ABI of the
//! `brighton-core` library, plus ABI type/layout and link-name checks.

use std::ffi::{c_char, CStr};
use std::mem::{align_of, size_of};
use std::ptr;

use brighton_core::*;

fn expect(actual: i32, expected: i32, operation: &str) {
    assert_eq!(actual, expected, "{operation}");
}

#[test]
fn session_c_abi_validation_matches_header_expectations() {
    let mut width: i32 = 99;
    let mut height: i32 = 99;
    unsafe {
        expect(
            brighton_session_display_size(0, &mut width, &mut height),
            BRIGHTON_SESSION_STALE,
            "display size token",
        );
    }
    assert_eq!((width, height), (0, 0));
    width = 99;
    unsafe {
        expect(
            brighton_session_display_size(0, &mut width, ptr::null_mut()),
            BRIGHTON_SESSION_ARGUMENT,
            "display size output",
        );
    }
    assert_eq!(width, 0);
    expect(
        brighton_session_set_frame_rate(0, 30),
        BRIGHTON_SESSION_STALE,
        "frame rate token",
    );
    expect(
        brighton_session_set_frame_rate(0, 31),
        BRIGHTON_SESSION_ARGUMENT,
        "invalid frame rate",
    );
    expect(
        brighton_session_wait_audio(0, 0),
        BRIGHTON_SESSION_STALE,
        "audio wait token",
    );
    expect(
        brighton_session_wait_audio(0, -1),
        BRIGHTON_SESSION_ARGUMENT,
        "audio wait negative",
    );
    expect(
        brighton_session_wait_audio(0, 251),
        BRIGHTON_SESSION_ARGUMENT,
        "audio wait maximum",
    );
    let mut error = [b'x' as c_char; 128];
    unsafe {
        expect(
            brighton_ios_prepare_for_device(
                ptr::null(),
                0,
                i32::MAX,
                1u64 << 30,
                0,
                ptr::null(),
                0,
                0,
                error.as_mut_ptr(),
                error.len(),
            ),
            BRIGHTON_SESSION_ARGUMENT,
            "unknown preparation device",
        );
    }
    let message = unsafe { CStr::from_ptr(error.as_ptr()) }.to_string_lossy();
    assert!(message.contains("unknown ios device"), "{message}");
    unsafe {
        expect(
            brighton_ios_prepare(
                ptr::null(),
                0,
                error.as_mut_ptr(),
                error.len(),
            ),
            BRIGHTON_SESSION_STORAGE,
            "prepare path",
        );
    }
    assert_ne!(unsafe { *error.as_ptr() }, 0);
    assert!(unsafe { CStr::from_ptr(error.as_ptr()) }.to_str().is_ok());
    unsafe {
        expect(
            brighton_ios_prepare(ptr::null(), 0, ptr::null_mut(), 0),
            BRIGHTON_SESSION_ARGUMENT,
            "prepare error buffer",
        );
    }
    let mut token = unsafe {
        brighton_session_create(
            ptr::null(),
            0,
            ptr::null(),
            0,
            ptr::null(),
            0,
            0,
            error.as_mut_ptr(),
            error.len(),
        )
    };
    assert_eq!(token, 0);
    assert_ne!(error[0], 0);
    assert!(error.contains(&0));
    expect(brighton_session_start(0), BRIGHTON_SESSION_STALE, "start");
    token = unsafe {
        brighton_session_create_with_memory(
            ptr::null(),
            0,
            ptr::null(),
            0,
            ptr::null(),
            0,
            0,
            u32::MAX,
            error.as_mut_ptr(),
            error.len(),
        )
    };
    assert_eq!(token, 0);
    let message = unsafe { CStr::from_ptr(error.as_ptr()) }.to_string_lossy();
    assert!(message.contains("ios RAM"), "{message}");
    assert!(error.contains(&0));
    expect(brighton_session_stop(0), BRIGHTON_SESSION_STALE, "stop");
    expect(
        brighton_session_destroy(0),
        BRIGHTON_SESSION_STALE,
        "destroy",
    );
    let mut state: i32 = -1;
    let mut jit: i32 = -1;
    let mut retired: u64 = 99;
    let mut time: u64 = 99;
    unsafe {
        expect(
            brighton_session_snapshot(
                0,
                &mut state,
                &mut retired,
                &mut time,
                &mut jit,
            ),
            BRIGHTON_SESSION_STALE,
            "snapshot",
        );
    }
    assert_eq!(state, BRIGHTON_IOS_STOPPED);
    assert_eq!(jit, 0);
    assert_eq!(retired, 0);
    assert_eq!(time, 0);
    let mut showing: i32 = 99;
    unsafe {
        expect(
            brighton_session_boot_screen(0, &mut showing),
            BRIGHTON_SESSION_STALE,
            "boot screen",
        );
    }
    assert_eq!(showing, 0);
    unsafe {
        expect(
            brighton_session_boot_screen(0, ptr::null_mut()),
            BRIGHTON_SESSION_ARGUMENT,
            "boot screen output",
        );
    }
    let mut lit: i32 = 99;
    unsafe {
        expect(
            brighton_session_panel_lit(0, &mut lit),
            BRIGHTON_SESSION_STALE,
            "panel lit",
        );
    }
    assert_eq!(lit, 1);
    unsafe {
        expect(
            brighton_session_panel_lit(0, ptr::null_mut()),
            BRIGHTON_SESSION_ARGUMENT,
            "panel lit output",
        );
    }
    let mut pixels = [0xABu8, 0xCD];
    unsafe {
        expect(
            brighton_session_frame(0, pixels.as_mut_ptr(), pixels.len()),
            BRIGHTON_SESSION_CAPACITY,
            "frame",
        );
    }
    assert_eq!(pixels, [0xAB, 0xCD]);
    unsafe {
        expect(
            brighton_session_input(0, 3, 0, 0.0, 0.0, 1),
            BRIGHTON_SESSION_STALE,
            "input",
        );
        expect(
            brighton_session_error(0, error.as_mut_ptr(), error.len()),
            BRIGHTON_SESSION_STALE,
            "error",
        );
        expect(
            brighton_session_messages(0, error.as_mut_ptr(), error.len()),
            BRIGHTON_SESSION_STALE,
            "messages",
        );
    }
    assert_eq!(error[0], 0);
    unsafe {
        expect(
            brighton_session_messages(0, error.as_mut_ptr(), 1),
            BRIGHTON_SESSION_ARGUMENT,
            "message capacity",
        );
        expect(
            brighton_session_orientation(0, 0),
            BRIGHTON_SESSION_STALE,
            "orientation token",
        );
        expect(
            brighton_session_orientation(0, 4),
            BRIGHTON_SESSION_ARGUMENT,
            "orientation range",
        );
        expect(
            brighton_session_orientation(0, -1),
            BRIGHTON_SESSION_ARGUMENT,
            "orientation negative",
        );
        expect(
            brighton_session_acceleration(0, 0, -1000, 0),
            BRIGHTON_SESSION_STALE,
            "acceleration token",
        );
        expect(
            brighton_session_acceleration(0, 8001, 0, 0),
            BRIGHTON_SESSION_ARGUMENT,
            "acceleration range",
        );
        expect(
            brighton_session_acceleration(0, 0, -8001, 0),
            BRIGHTON_SESSION_ARGUMENT,
            "acceleration negative range",
        );
    }
    let mut bound: u16 = 99;
    unsafe {
        expect(
            brighton_session_forward(
                0,
                0,
                0,
                22,
                &mut bound,
                error.as_mut_ptr(),
                error.len(),
            ),
            BRIGHTON_SESSION_STALE,
            "forward token",
        );
    }
    assert_eq!(bound, 0);
    unsafe {
        expect(
            brighton_session_forward(
                0,
                2,
                0,
                22,
                &mut bound,
                error.as_mut_ptr(),
                error.len(),
            ),
            BRIGHTON_SESSION_ARGUMENT,
            "forward flags",
        );
        expect(
            brighton_session_forward(
                0,
                0,
                0,
                0,
                &mut bound,
                error.as_mut_ptr(),
                error.len(),
            ),
            BRIGHTON_SESSION_ARGUMENT,
            "forward ios port",
        );
        expect(
            brighton_session_forward(
                0,
                0,
                0,
                22,
                ptr::null_mut(),
                error.as_mut_ptr(),
                error.len(),
            ),
            BRIGHTON_SESSION_ARGUMENT,
            "forward output",
        );
    }
    let mut wifi = vec![0u8; BRIGHTON_WIFI_MESSAGE_SIZE];
    unsafe {
        expect(
            brighton_session_wifi_request(0, ptr::null_mut(), wifi.len()),
            BRIGHTON_SESSION_ARGUMENT,
            "wifi request output",
        );
        expect(
            brighton_session_wifi_request(0, wifi.as_mut_ptr(), wifi.len() - 1),
            BRIGHTON_SESSION_ARGUMENT,
            "wifi request capacity",
        );
        expect(
            brighton_session_wifi_request(0, wifi.as_mut_ptr(), wifi.len()),
            BRIGHTON_SESSION_STALE,
            "wifi request token",
        );
        expect(
            brighton_session_wifi_reply(0, ptr::null(), wifi.len()),
            BRIGHTON_SESSION_ARGUMENT,
            "wifi reply input",
        );
        expect(
            brighton_session_wifi_reply(0, wifi.as_ptr(), wifi.len() + 1),
            BRIGHTON_SESSION_ARGUMENT,
            "wifi reply length",
        );
        expect(
            brighton_session_wifi_reply(0, wifi.as_ptr(), wifi.len()),
            BRIGHTON_SESSION_STALE,
            "wifi reply token",
        );
        expect(
            brighton_ios_wifi_install(
                ptr::null(),
                0,
                ptr::null(),
                0,
                ptr::null(),
                0,
                error.as_mut_ptr(),
                error.len(),
            ),
            BRIGHTON_SESSION_ARGUMENT,
            "wifi install inputs",
        );
    }
}

#[test]
fn diagnostics_and_gl_backend_can_be_set_and_cleared() {
    unsafe {
        assert_eq!(brighton_set_diagnostics(1), 0);
        assert_eq!(brighton_set_diagnostics(0), 0);
        // Setting all-nil GL callbacks clears the backend; partial tables fail.
        assert_eq!(
            brighton_set_gl_backend(
                None, None, None, None, None, None, None, None, None, None, None
            ),
            0
        );
        assert_eq!(
            brighton_set_gl_backend(
                Some(gl_create),
                None,
                None,
                None,
                None,
                None,
                None,
                None,
                None,
                None,
                None
            ),
            BRIGHTON_SESSION_ARGUMENT
        );
        assert_eq!(
            brighton_set_gl_backend(
                None, None, None, None, None, None, None, None, None, None, None
            ),
            0
        );
    }
}

#[test]
fn constants_and_wifi_type_layout_match_headers() {
    assert_eq!(BRIGHTON_SESSION_OK, 0);
    assert_eq!(BRIGHTON_SESSION_ARGUMENT, -1);
    assert_eq!(BRIGHTON_SESSION_STALE, -2);
    assert_eq!(BRIGHTON_SESSION_STORAGE, -3);
    assert_eq!(BRIGHTON_SESSION_CAPACITY, -4);
    assert_eq!(BRIGHTON_SESSION_STATE, -5);
    assert_eq!(BRIGHTON_SESSION_NETWORK, -6);
    assert_eq!(BRIGHTON_IOS_RUNNING, 0);
    assert_eq!(BRIGHTON_IOS_STOPPED, 1);
    assert_eq!(BRIGHTON_IOS_SHUT_DOWN, 2);
    assert_eq!(BRIGHTON_IOS_RESTARTING, 3);
    assert_eq!(BRIGHTON_IOS_PANICKED, 4);
    assert_eq!(BRIGHTON_IOS_HALTED, 5);
    assert_eq!(BRIGHTON_FORWARD_LAN, 1);
    assert_eq!(BRIGHTON_PREPARE_CYDIA, 1);
    assert_eq!(BRIGHTON_PREPARE_CERTIFICATES, 2);
    assert_eq!(BRIGHTON_PREPARE_NETWORK, 4);
    assert_eq!(BRIGHTON_PREPARE_FAST_BOOT, 8);
    assert_eq!(BRIGHTON_PREPARE_INTERFACE, 16);
    assert_eq!(BRIGHTON_PREPARE_STATUS_NAME, 32);
    assert_eq!(BRIGHTON_PREPARE_TRIM_ASSETS, 64);
    assert_eq!(BRIGHTON_WIFI_VERSION, 1);
    assert_eq!(BRIGHTON_WIFI_IOCTL, 0xC000_B701);
    assert_eq!(BRIGHTON_WIFI_MAX_NETWORKS, 32);
    assert_eq!(BRIGHTON_WIFI_STATE, 1);
    assert_eq!(BRIGHTON_WIFI_SCAN, 2);
    assert_eq!(BRIGHTON_WIFI_ASSOCIATE, 3);
    assert_eq!(BRIGHTON_WIFI_POLL, 4);
    assert_eq!(BRIGHTON_WIFI_CANCEL, 5);
    assert_eq!(BRIGHTON_WIFI_POWER, 6);
    assert_eq!(BRIGHTON_WIFI_PENDING, 1);
    assert_eq!(BRIGHTON_WIFI_POWERED, 1);
    assert_eq!(BRIGHTON_WIFI_CONNECTED, 2);
    assert_eq!(BRIGHTON_WIFI_OPEN, 0);
    assert_eq!(BRIGHTON_WIFI_WPA2, 1);
    assert_eq!(BRIGHTON_WIFI_WPA3, 2);
    assert_eq!(BRIGHTON_WIFI_UNSUPPORTED, 3);
    assert_eq!(BRIGHTON_WIFI_MESSAGE_SIZE, 2272);

    assert_eq!(BRIGHTON_GL_READ, 0);
    assert_eq!(BRIGHTON_GL_WRITE, 1);
    assert_eq!(BRIGHTON_GL_CHECK_WRITE, 2);
    assert_eq!(BRIGHTON_GL_CHECK_READ, 3);
    assert_eq!(BRIGHTON_GL_READ_SPAN, 4);
    assert_eq!(BRIGHTON_GL_PLANE_BIND, 0x10000);
    assert_eq!(BRIGHTON_GL_PLANE_UPLOAD, 0x10001);
    assert_eq!(BRIGHTON_GL_PLANE_READ, 0x10002);
    assert_eq!(BRIGHTON_GL_COPY_ATTRIBUTES, 0x10003);

    assert_eq!(size_of::<BrightonWiFiNetwork>(), 68);
    assert_eq!(align_of::<BrightonWiFiNetwork>(), 4);
    assert_eq!(size_of::<BrightonWiFiMessage>(), 2272);
    assert_eq!(align_of::<BrightonWiFiMessage>(), 4);
    assert_eq!(size_of::<brighton_wifi_message>(), BRIGHTON_WIFI_MESSAGE_SIZE);
}

// Compile-time struct layout checks mirroring the C typedefs.
const _: () = {
    use core::mem::offset_of;
    assert!(offset_of!(BrightonWiFiNetwork, security) == 0);
    assert!(offset_of!(BrightonWiFiNetwork, rssi) == 4);
    assert!(offset_of!(BrightonWiFiNetwork, frequency) == 8);
    assert!(offset_of!(BrightonWiFiNetwork, ssid_length) == 12);
    assert!(offset_of!(BrightonWiFiNetwork, ssid) == 16);
    assert!(offset_of!(BrightonWiFiNetwork, bssid) == 48);
    assert!(offset_of!(BrightonWiFiMessage, version) == 0);
    assert!(offset_of!(BrightonWiFiMessage, operation) == 4);
    assert!(offset_of!(BrightonWiFiMessage, identity) == 8);
    assert!(offset_of!(BrightonWiFiMessage, status) == 12);
    assert!(offset_of!(BrightonWiFiMessage, flags) == 16);
    assert!(offset_of!(BrightonWiFiMessage, count) == 20);
    assert!(offset_of!(BrightonWiFiMessage, password_length) == 24);
    assert!(offset_of!(BrightonWiFiMessage, reserved) == 28);
    assert!(offset_of!(BrightonWiFiMessage, password) == 32);
    assert!(offset_of!(BrightonWiFiMessage, networks) == 96);
};

// Verify the exported C symbol names resolve through normal C linkage too.
mod c_linkage {
    use std::ffi::c_char;

    extern "C" {
        pub fn brighton_session_set_frame_rate(token: u64, rate: i32) -> i32;
        pub fn brighton_session_display_size(
            token: u64,
            width: *mut i32,
            height: *mut i32,
        ) -> i32;
        pub fn brighton_session_wifi_request(
            token: u64,
            bytes: *mut u8,
            capacity: usize,
        ) -> i32;
        pub fn brighton_ios_prepare(
            directory: *const c_char,
            length: usize,
            error: *mut c_char,
            capacity: usize,
        ) -> i32;
    }
}

#[test]
fn exported_c_symbols_resolve() {
    use std::ffi::c_char;
    unsafe {
        assert_eq!(
            c_linkage::brighton_session_set_frame_rate(0, 30),
            BRIGHTON_SESSION_STALE
        );
        let mut width = 9;
        let mut height = 9;
        assert_eq!(
            c_linkage::brighton_session_display_size(0, &mut width, &mut height),
            BRIGHTON_SESSION_STALE
        );
        assert_eq!((width, height), (0, 0));
        let mut bytes = [0u8; BRIGHTON_WIFI_MESSAGE_SIZE];
        assert_eq!(
            c_linkage::brighton_session_wifi_request(0, bytes.as_mut_ptr(), bytes.len()),
            BRIGHTON_SESSION_STALE
        );
        let mut error = [0 as c_char; 128];
        assert_eq!(
            c_linkage::brighton_ios_prepare(
                std::ptr::null(),
                0,
                error.as_mut_ptr(),
                error.len()
            ),
            BRIGHTON_SESSION_STORAGE
        );
    }
}

unsafe extern "C" fn gl_create(_share: u32, id: *mut u32) -> i32 {
    if !id.is_null() {
        *id = 1;
    }
    0
}
