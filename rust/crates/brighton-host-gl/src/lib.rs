//! Real host EGL/GLES backend for the Rust Brighton engine on Windows.
//!
//! The C ABI callbacks installed through `brighton_set_gl_backend` are the
//! existing `app/native` host GL driver (`brighton_ios_gl.c` and friends),
//! compiled into a static library by `build.rs` and linked with ANGLE's
//! `libEGL` / `libGLESv2`. `HostScreen` is a small consumer ES context on the
//! shared EGL display, mirroring `tools/desktop/main.c`: it acquires the
//! images the guest presents and reads them back for verification.

use std::ffi::{c_char, c_void};

use brighton_core::{
    brighton_set_gl_backend, GlExecuteFunction, GlMemoryFunction,
};

pub const BRIGHTON_GL_BUSY: i32 = -5;
pub const BRIGHTON_GL_STALE: i32 = -2;
pub const BRIGHTON_GL_EGL: i32 = -6;

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct BrightonGlFrame {
    pub lease: u64,
    pub width: u32,
    pub height: u32,
    /// 1 when row zero is the top row, 0 for GL's bottom-left origin.
    pub top_origin: u32,
}

#[cfg(not(brighton_no_native_gl))]
extern "C" {
    pub fn brighton_ios_gl_create(share: u32, output: *mut u32) -> i32;
    pub fn brighton_ios_gl_current(id: u32) -> i32;
    pub fn brighton_ios_gl_destroy(id: u32) -> i32;
    pub fn brighton_ios_gl_execute(
        id: u32,
        slot: u32,
        words: *const u32,
        count: usize,
        memory: GlMemoryFunction,
        owner: *mut c_void,
        output: *mut u32,
    ) -> i32;
    pub fn brighton_ios_gl_error(id: u32, error: u32) -> i32;
    pub fn brighton_ios_gl_arity(slot: u32) -> i32;
    pub fn brighton_ios_gl_string(
        id: u32,
        name: u32,
        output: *mut c_char,
        capacity: u32,
        length: *mut u32,
    ) -> i32;
    pub fn brighton_ios_gl_image_bind(
        id: u32,
        key: u32,
        width: u32,
        height: u32,
        created: *mut u32,
    ) -> i32;
    pub fn brighton_ios_gl_image_upload(
        id: u32,
        key: u32,
        pixels: *const u8,
        stride: u32,
        width: u32,
        height: u32,
        format: i32,
    ) -> i32;
    pub fn brighton_ios_gl_image_read(
        id: u32,
        key: u32,
        pixels: *mut u8,
        stride: u32,
        width: u32,
        height: u32,
        format: i32,
    ) -> i32;
    pub fn brighton_ios_gl_image_present(id: u32, key: u32) -> i32;
    pub fn brighton_ios_gl_image_destroy(key: u32) -> i32;
    pub fn brighton_ios_gl_drawable(
        id: u32,
        operation: u32,
        key: u32,
        width: u32,
        height: u32,
    ) -> i32;
    pub fn brighton_ios_gl_acquire(texture: u32, frame: *mut BrightonGlFrame) -> i32;
    pub fn brighton_ios_gl_release(lease: u64) -> i32;
    pub fn brighton_ios_gl_has_frame() -> i32;
    pub fn brighton_ios_gl_repeat() -> i32;
    pub fn brighton_ios_gl_panel_lit(lit: i32);

    pub fn brighton_egl_acquire() -> *mut c_void;
    pub fn brighton_egl_release(display: *mut c_void) -> i32;

    pub fn brighton_stats_enable(enabled: i32);
    pub fn brighton_stats_count() -> usize;
    pub fn brighton_stats_name(index: usize) -> *const c_char;
    pub fn brighton_stats_read(values: *mut u64, count: usize) -> usize;
}

/// Stub implementations used when `BRIGHTON_GRAPHICS`/`BRIGHTON_ZLIB` are not
/// set (see `build.rs`): every entry point reports an error instead of
/// touching a GPU, so the workspace still builds and tests without the SDKs.
#[cfg(brighton_no_native_gl)]
mod native_stubs {
    use super::*;
    const UNAVAILABLE: i32 = -1;
    pub unsafe extern "C" fn brighton_ios_gl_create(_share: u32, _output: *mut u32) -> i32 { UNAVAILABLE }
    pub unsafe extern "C" fn brighton_ios_gl_current(_id: u32) -> i32 { UNAVAILABLE }
    pub unsafe extern "C" fn brighton_ios_gl_destroy(_id: u32) -> i32 { UNAVAILABLE }
    pub unsafe extern "C" fn brighton_ios_gl_execute(
        _id: u32, _slot: u32, _words: *const u32, _count: usize,
        _memory: GlMemoryFunction, _owner: *mut c_void, _output: *mut u32,
    ) -> i32 { UNAVAILABLE }
    pub unsafe extern "C" fn brighton_ios_gl_error(_id: u32, _error: u32) -> i32 { UNAVAILABLE }
    pub unsafe extern "C" fn brighton_ios_gl_arity(_slot: u32) -> i32 { UNAVAILABLE }
    pub unsafe extern "C" fn brighton_ios_gl_string(
        _id: u32, _name: u32, _output: *mut c_char, _capacity: u32, _length: *mut u32,
    ) -> i32 { UNAVAILABLE }
    pub unsafe extern "C" fn brighton_ios_gl_image_bind(
        _id: u32, _key: u32, _width: u32, _height: u32, _created: *mut u32,
    ) -> i32 { UNAVAILABLE }
    pub unsafe extern "C" fn brighton_ios_gl_image_upload(
        _id: u32, _key: u32, _pixels: *const u8, _stride: u32, _width: u32, _height: u32, _format: i32,
    ) -> i32 { UNAVAILABLE }
    pub unsafe extern "C" fn brighton_ios_gl_image_read(
        _id: u32, _key: u32, _pixels: *mut u8, _stride: u32, _width: u32, _height: u32, _format: i32,
    ) -> i32 { UNAVAILABLE }
    pub unsafe extern "C" fn brighton_ios_gl_image_present(_id: u32, _key: u32) -> i32 { UNAVAILABLE }
    pub unsafe extern "C" fn brighton_ios_gl_image_destroy(_key: u32) -> i32 { UNAVAILABLE }
    pub unsafe extern "C" fn brighton_ios_gl_drawable(
        _id: u32, _operation: u32, _key: u32, _width: u32, _height: u32,
    ) -> i32 { UNAVAILABLE }
    pub unsafe extern "C" fn brighton_ios_gl_acquire(_texture: u32, _frame: *mut BrightonGlFrame) -> i32 { UNAVAILABLE }
    pub unsafe extern "C" fn brighton_ios_gl_release(_lease: u64) -> i32 { UNAVAILABLE }
    pub unsafe extern "C" fn brighton_ios_gl_has_frame() -> i32 { UNAVAILABLE }
    pub unsafe extern "C" fn brighton_ios_gl_repeat() -> i32 { UNAVAILABLE }
    pub unsafe extern "C" fn brighton_ios_gl_panel_lit(_lit: i32) {}
    pub unsafe extern "C" fn brighton_egl_acquire() -> *mut c_void { core::ptr::null_mut() }
    pub unsafe extern "C" fn brighton_egl_release(_display: *mut c_void) -> i32 { UNAVAILABLE }
    pub unsafe extern "C" fn brighton_stats_enable(_enabled: i32) {}
    pub unsafe extern "C" fn brighton_stats_count() -> usize { 0 }
    pub unsafe extern "C" fn brighton_stats_name(_index: usize) -> *const c_char { core::ptr::null() }
    pub unsafe extern "C" fn brighton_stats_read(_values: *mut u64, _count: usize) -> usize { 0 }
}

#[cfg(brighton_no_native_gl)]
pub use native_stubs::*;

/// Registers the native EGL/GLES bridge as the session's host GL backend.
pub fn register_host_gl_backend() -> i32 {
    let create: unsafe extern "C" fn(u32, *mut u32) -> i32 = brighton_ios_gl_create;
    let destroy: unsafe extern "C" fn(u32) -> i32 = brighton_ios_gl_destroy;
    let error: unsafe extern "C" fn(u32, u32) -> i32 = brighton_ios_gl_error;
    let arity: unsafe extern "C" fn(u32) -> i32 = brighton_ios_gl_arity;
    let string: unsafe extern "C" fn(u32, u32, *mut c_char, u32, *mut u32) -> i32 =
        brighton_ios_gl_string;
    let execute: GlExecuteFunction = Some(brighton_ios_gl_execute);
    let image_bind: unsafe extern "C" fn(u32, u32, u32, u32, *mut u32) -> i32 =
        brighton_ios_gl_image_bind;
    let image_upload: unsafe extern "C" fn(u32, u32, *const u8, u32, u32, u32, i32) -> i32 =
        brighton_ios_gl_image_upload;
    let image_present: unsafe extern "C" fn(u32, u32) -> i32 = brighton_ios_gl_image_present;
    let drawable: unsafe extern "C" fn(u32, u32, u32, u32, u32) -> i32 = brighton_ios_gl_drawable;
    let image_read: unsafe extern "C" fn(u32, u32, *mut u8, u32, u32, u32, i32) -> i32 =
        brighton_ios_gl_image_read;
    unsafe {
        brighton_set_gl_backend(
            Some(create),
            Some(destroy),
            Some(error),
            Some(arity),
            Some(string),
            execute,
            Some(image_bind),
            Some(image_upload),
            Some(image_present),
            Some(drawable),
            Some(image_read),
        )
    }
}

/// Enables the native bridge's counters (`gl.*`, `display.*`).
pub fn enable_native_stats() {
    unsafe { brighton_stats_enable(1) }
}

/// Snapshot of the native bridge counters as `(name, value)` pairs.
pub fn native_stats() -> Vec<(String, u64)> {
    unsafe {
        let count = brighton_stats_count().min(256);
        let mut values = vec![0u64; count];
        let read = brighton_stats_read(values.as_mut_ptr(), count);
        let mut result = Vec::with_capacity(read);
        for (index, value) in values.into_iter().take(read).enumerate() {
            let name = brighton_stats_name(index);
            if name.is_null() {
                continue;
            }
            result.push((
                std::ffi::CStr::from_ptr(name)
                    .to_string_lossy()
                    .into_owned(),
                value,
            ));
        }
        result
    }
}

// ---- EGL / GLES consumer screen --------------------------------------------

type EglDisplay = *mut c_void;
type EglConfig = *mut c_void;
type EglContext = *mut c_void;
type EglSurface = *mut c_void;

const EGL_NONE: i32 = 0x3038;
const EGL_SURFACE_TYPE: i32 = 0x3033;
const EGL_PBUFFER_BIT: i32 = 0x0001;
const EGL_RENDERABLE_TYPE: i32 = 0x3040;
const EGL_OPENGL_ES2_BIT: i32 = 0x0004;
const EGL_RED_SIZE: i32 = 0x3024;
const EGL_GREEN_SIZE: i32 = 0x3023;
const EGL_BLUE_SIZE: i32 = 0x3022;
const EGL_ALPHA_SIZE: i32 = 0x3021;
const EGL_CONTEXT_CLIENT_VERSION: i32 = 0x3098;
const EGL_WIDTH: i32 = 0x3057;
const EGL_HEIGHT: i32 = 0x3056;
const EGL_OPENGL_ES_API: u32 = 0x30A0;

const GL_FRAMEBUFFER: u32 = 0x8D40;
const GL_COLOR_ATTACHMENT0: u32 = 0x8CE0;
const GL_TEXTURE_2D: u32 = 0x0DE1;
const GL_FRAMEBUFFER_COMPLETE: u32 = 0x8CD5;
const GL_RGBA: u32 = 0x1908;
const GL_UNSIGNED_BYTE: u32 = 0x1401;
const GL_PACK_ALIGNMENT: u32 = 0x0D05;
const GL_TEXTURE_MIN_FILTER: u32 = 0x2801;
const GL_TEXTURE_MAG_FILTER: u32 = 0x2800;
const GL_TEXTURE_WRAP_S: u32 = 0x2802;
const GL_TEXTURE_WRAP_T: u32 = 0x2803;
const GL_NEAREST: i32 = 0x2600;
const GL_CLAMP_TO_EDGE: i32 = 0x812F;

extern "C" {
    fn eglBindAPI(api: u32) -> u32;
    fn eglChooseConfig(
        display: EglDisplay,
        attributes: *const i32,
        configs: *mut EglConfig,
        config_size: i32,
        count: *mut i32,
    ) -> u32;
    fn eglCreateContext(
        display: EglDisplay,
        config: EglConfig,
        share: EglContext,
        attributes: *const i32,
    ) -> EglContext;
    fn eglCreatePbufferSurface(
        display: EglDisplay,
        config: EglConfig,
        attributes: *const i32,
    ) -> EglSurface;
    fn eglMakeCurrent(
        display: EglDisplay,
        draw: EglSurface,
        read: EglSurface,
        context: EglContext,
    ) -> u32;
    fn eglDestroyContext(display: EglDisplay, context: EglContext) -> u32;
    fn eglDestroySurface(display: EglDisplay, surface: EglSurface) -> u32;
    fn eglGetError() -> i32;

    fn glGenTextures(count: i32, textures: *mut u32);
    fn glDeleteTextures(count: i32, textures: *const u32);
    fn glBindTexture(target: u32, texture: u32);
    fn glTexParameteri(target: u32, name: u32, value: i32);
    fn glGenFramebuffers(count: i32, framebuffers: *mut u32);
    fn glDeleteFramebuffers(count: i32, framebuffers: *const u32);
    fn glBindFramebuffer(target: u32, framebuffer: u32);
    fn glFramebufferTexture2D(
        target: u32,
        attachment: u32,
        texture_target: u32,
        texture: u32,
        level: i32,
    );
    fn glCheckFramebufferStatus(target: u32) -> u32;
    fn glReadPixels(
        x: i32,
        y: i32,
        width: i32,
        height: i32,
        format: u32,
        kind: u32,
        pixels: *mut c_void,
    );
    fn glPixelStorei(name: u32, value: i32);
    fn glGetError() -> u32;
}

/// A consumer GLES context on the shared host EGL display.
///
/// `capture` imports the latest presented guest image into a texture and
/// reads it back into `pixels` as tightly packed RGBA rows, top row first.
pub struct HostScreen {
    display: EglDisplay,
    context: EglContext,
    surface: EglSurface,
    texture: u32,
    framebuffer: u32,
    pixels: Vec<u8>,
    width: u32,
    height: u32,
}

impl HostScreen {
    pub fn open() -> Result<Self, String> {
        unsafe {
            let display = brighton_egl_acquire();
            if display.is_null() {
                return Err("brighton_egl_acquire returned no display".to_owned());
            }
            if eglBindAPI(EGL_OPENGL_ES_API) == 0 {
                let error = eglGetError();
                brighton_egl_release(display);
                return Err(format!("eglBindAPI failed: 0x{error:x}"));
            }
            let attributes = [
                EGL_SURFACE_TYPE,
                EGL_PBUFFER_BIT,
                EGL_RENDERABLE_TYPE,
                EGL_OPENGL_ES2_BIT,
                EGL_RED_SIZE,
                8,
                EGL_GREEN_SIZE,
                8,
                EGL_BLUE_SIZE,
                8,
                EGL_ALPHA_SIZE,
                8,
                EGL_NONE,
            ];
            let mut config: EglConfig = std::ptr::null_mut();
            let mut count = 0;
            if eglChooseConfig(display, attributes.as_ptr(), &mut config, 1, &mut count) == 0
                || count != 1
            {
                let error = eglGetError();
                brighton_egl_release(display);
                return Err(format!("eglChooseConfig failed: 0x{error:x}"));
            }
            let client = [EGL_CONTEXT_CLIENT_VERSION, 2, EGL_NONE];
            let context = eglCreateContext(display, config, std::ptr::null_mut(), client.as_ptr());
            let size = [EGL_WIDTH, 1, EGL_HEIGHT, 1, EGL_NONE];
            let surface = eglCreatePbufferSurface(display, config, size.as_ptr());
            if context.is_null()
                || surface.is_null()
                || eglMakeCurrent(display, surface, surface, context) == 0
            {
                let error = eglGetError();
                if !context.is_null() {
                    eglDestroyContext(display, context);
                }
                if !surface.is_null() {
                    eglDestroySurface(display, surface);
                }
                brighton_egl_release(display);
                return Err(format!("consumer ES2 context failed: 0x{error:x}"));
            }
            let mut texture = 0u32;
            glGenTextures(1, &mut texture);
            glBindTexture(GL_TEXTURE_2D, texture);
            glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MIN_FILTER, GL_NEAREST);
            glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MAG_FILTER, GL_NEAREST);
            glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_WRAP_S, GL_CLAMP_TO_EDGE);
            glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_WRAP_T, GL_CLAMP_TO_EDGE);
            let mut framebuffer = 0u32;
            glGenFramebuffers(1, &mut framebuffer);
            if texture == 0 || framebuffer == 0 {
                if texture != 0 {
                    glDeleteTextures(1, &texture);
                }
                if framebuffer != 0 {
                    glDeleteFramebuffers(1, &framebuffer);
                }
                eglMakeCurrent(
                    display,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                );
                eglDestroyContext(display, context);
                eglDestroySurface(display, surface);
                brighton_egl_release(display);
                return Err("consumer GL objects could not be created".to_owned());
            }
            Ok(Self {
                display,
                context,
                surface,
                texture,
                framebuffer,
                pixels: Vec::new(),
                width: 0,
                height: 0,
            })
        }
    }

    pub fn pixels(&self) -> &[u8] {
        &self.pixels
    }

    pub fn size(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    /// Imports and reads back the newest presented image.
    ///
    /// Returns `Ok(None)` when the bridge is busy or has no new frame,
    /// `Ok(Some((width, height)))` when `pixels()` holds a fresh frame, or
    /// the bridge error code.
    pub fn capture(&mut self) -> Result<Option<(u32, u32)>, i32> {
        unsafe {
            let mut frame = BrightonGlFrame::default();
            let status = brighton_ios_gl_acquire(self.texture, &mut frame);
            if status == BRIGHTON_GL_BUSY || status == BRIGHTON_GL_STALE {
                return Ok(None);
            }
            if status != 0 {
                return Err(status);
            }
            let width = frame.width;
            let height = frame.height;
            if width == 0
                || height == 0
                || width > 4096
                || height > 4096
                || (width as usize) * (height as usize) * 4 > 64 << 20
            {
                let _ = brighton_ios_gl_release(frame.lease);
                return Err(-1);
            }
            let mut read = Err(-7);
            glBindFramebuffer(GL_FRAMEBUFFER, self.framebuffer);
            glFramebufferTexture2D(
                GL_FRAMEBUFFER,
                GL_COLOR_ATTACHMENT0,
                GL_TEXTURE_2D,
                self.texture,
                0,
            );
            if glCheckFramebufferStatus(GL_FRAMEBUFFER) == GL_FRAMEBUFFER_COMPLETE {
                self.pixels.resize((width as usize) * (height as usize) * 4, 0);
                glPixelStorei(GL_PACK_ALIGNMENT, 4);
                glReadPixels(
                    0,
                    0,
                    width as i32,
                    height as i32,
                    GL_RGBA,
                    GL_UNSIGNED_BYTE,
                    self.pixels.as_mut_ptr() as *mut c_void,
                );
                if glGetError() == 0 {
                    read = Ok(());
                }
            }
            let released = brighton_ios_gl_release(frame.lease);
            if released != 0 {
                return Err(released);
            }
            read?;
            if frame.top_origin == 0 {
                let row = (width as usize) * 4;
                let mut swap = vec![0u8; row];
                for y in 0..(height as usize) / 2 {
                    let top = y * row;
                    let bottom = (height as usize - y - 1) * row;
                    swap.copy_from_slice(&self.pixels[top..top + row]);
                    self.pixels.copy_within(bottom..bottom + row, top);
                    self.pixels[bottom..bottom + row].copy_from_slice(&swap);
                }
            }
            self.width = width;
            self.height = height;
            Ok(Some((width, height)))
        }
    }

    pub fn close(mut self) {
        unsafe {
            if self.framebuffer != 0 {
                glDeleteFramebuffers(1, &self.framebuffer);
                self.framebuffer = 0;
            }
            if self.texture != 0 {
                glDeleteTextures(1, &self.texture);
                self.texture = 0;
            }
            eglMakeCurrent(
                self.display,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            );
            if !self.context.is_null() {
                eglDestroyContext(self.display, self.context);
            }
            if !self.surface.is_null() {
                eglDestroySurface(self.display, self.surface);
            }
            brighton_egl_release(self.display);
        }
    }
}
