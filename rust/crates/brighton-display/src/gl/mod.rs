//! Guest-side GLES driver and host backend boundary ported from `engine/gl/**`.

pub mod backend;
pub mod driver;
pub mod firmware;
pub mod memory;
pub mod slots;
pub mod surface_hash;

pub use backend::BrightonGLBackend;
pub use driver::{
    fingerprint, ios3_extensions, BrightonIOSGL, IOSCall, Routines, CALLBACK_BASE, FAILURE,
    IO3_STUB_BASE, IOS3_SLOT_BASE, SLOT_BASE, TOKEN_BASE,
};
pub use firmware::{ios3_compositor, BrightonIOSGLFirmware, Engine, Function};
pub use memory::{
    Access, BrightonIOSGLMemory, GLCPU, GLMemoryTransfer, SLOT_COUNT, TRANSFER_LIMIT,
};
pub use slots::EXECUTOR as IOS3_GL_EXECUTOR;
pub use surface_hash::{fingerprint_of_bytes, BrightonSurfaceHash};
