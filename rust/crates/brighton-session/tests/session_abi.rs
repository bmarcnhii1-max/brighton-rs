use std::ffi::{c_char, CStr};
use std::ptr;

use brighton_session::*;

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
    let mut wifi = vec![0u8; size_of_wifi()];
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

fn size_of_wifi() -> usize {
    2272
}

#[test]
fn diagnostics_and_gl_backend_can_be_set_and_cleared() {
    unsafe {
        // No live session here, so toggling diagnostics is permitted.
        assert_eq!(brighton_set_diagnostics(1), 0);
        assert!(collecting_data());
        assert_eq!(brighton_set_diagnostics(0), 0);
        assert!(!collecting_data());
        // Setting all-nil GL callbacks clears the backend; partial tables fail.
        assert_eq!(
            brighton_set_gl_backend(
                None, None, None, None, None, None, None, None, None, None, None
            ),
            0
        );
        assert_eq!(
            brighton_set_gl_backend(
                Some(gl_create), None, None, None, None, None, None, None, None, None,
                None
            ),
            -1
        );
        assert_eq!(
            brighton_set_gl_backend(
                None, None, None, None, None, None, None, None, None, None, None
            ),
            0
        );
    }
}

unsafe extern "C" fn gl_create(_share: u32, id: *mut u32) -> i32 {
    if !id.is_null() {
        *id = 1;
    }
    0
}
