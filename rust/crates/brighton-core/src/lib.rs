//! Brighton core C-ABI library.
//!
//! This crate produces the `cdylib` and `staticlib` artifacts that expose the
//! public C ABI from `core/session/brighton_session.h` (and the supporting
//! types from `brighton_gl_bridge.h` and `brighton_wifi.h`). The session and
//! runtime implementation lives in `brighton-session::runtime`; every
//! `brighton_*` entry point there is `#[no_mangle] pub extern "C"` and is
//! re-exported here unchanged so that the linker exports the exact C symbols
//! with the exact argument and return types.
//!
//! Threading: `brighton_session_start` spawns a dedicated emulation thread
//! and returns immediately; `stop`/`destroy` signal and join it. The C entry
//! points serialize control state on one global `Mutex` owned by
//! `brighton-session::runtime`, while running-session calls use the
//! thread-safe session bridge; `brighton_session_wait_audio` releases that
//! lock before waiting on the audio ring.

#![allow(non_camel_case_types)]

pub mod abi;
pub mod types;

pub use abi::*;
pub use types::*;
