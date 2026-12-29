//! Host GL backend boundary, ported from `BrightonGLBackend.swift` and the
//! `BrightonGLExecuteFunction`/`BrightonGLMemoryFunction` C callbacks.
//!
//! Swift's backend is a table of C function pointers into `brighton_ios_gl`.
//! Here it is a trait so the driver's dispatch, memory sync and surface logic
//! can be tested without EGL or a GPU.

use super::memory::GLMemoryTransfer;

/// Host implementation of iOS's OpenGL ES calls.
pub trait BrightonGLBackend {
    /// `brighton_ios_gl_create(share, &id)`.
    fn create(&mut self, share: u32, id: &mut u32) -> i32;
    fn destroy(&mut self, context: u32) -> i32;
    fn error(&mut self, context: u32, error: u32) -> i32;
    /// Number of arguments for a dispatch slot, or a negative value when the
    /// slot has no OpenGL ES 2 call.
    fn arity(&mut self, slot: u32) -> i32;
    /// `brighton_ios_gl_string`: writes into `buffer` (NUL terminated) and
    /// stores the length in `length`.
    fn string(&mut self, context: u32, name: u32, buffer: &mut [u8], length: &mut u32) -> i32;
    /// `brighton_ios_gl_execute`: invoke one GLES call. `transfer` is the
    /// guest-memory callback the host uses for pointer arguments.
    fn execute(
        &mut self,
        context: u32,
        slot: u32,
        arguments: &[u32],
        transfer: &mut dyn GLMemoryTransfer,
        result: &mut u32,
    ) -> i32;
    fn image_bind(
        &mut self,
        context: u32,
        surface_id: u32,
        width: u32,
        height: u32,
        image: &mut u32,
    ) -> i32;
    fn image_upload(
        &mut self,
        context: u32,
        surface_id: u32,
        pixels: &[u8],
        row_bytes: u32,
        width: u32,
        height: u32,
        format: i32,
    ) -> i32;
    fn image_present(&mut self, context: u32, surface_id: u32) -> i32;
    fn drawable(
        &mut self,
        context: u32,
        operation: u32,
        key: u32,
        width: u32,
        height: u32,
    ) -> i32;
    fn image_read(
        &mut self,
        context: u32,
        surface_id: u32,
        pixels: &mut [u8],
        row_bytes: u32,
        width: u32,
        height: u32,
        format: i32,
    ) -> i32;
}

impl<B: BrightonGLBackend + ?Sized> BrightonGLBackend for Box<B> {
    fn create(&mut self, share: u32, id: &mut u32) -> i32 {
        (**self).create(share, id)
    }
    fn destroy(&mut self, context: u32) -> i32 {
        (**self).destroy(context)
    }
    fn error(&mut self, context: u32, error: u32) -> i32 {
        (**self).error(context, error)
    }
    fn arity(&mut self, slot: u32) -> i32 {
        (**self).arity(slot)
    }
    fn string(&mut self, context: u32, name: u32, buffer: &mut [u8], length: &mut u32) -> i32 {
        (**self).string(context, name, buffer, length)
    }
    fn execute(
        &mut self,
        context: u32,
        slot: u32,
        arguments: &[u32],
        transfer: &mut dyn GLMemoryTransfer,
        result: &mut u32,
    ) -> i32 {
        (**self).execute(context, slot, arguments, transfer, result)
    }
    fn image_bind(
        &mut self,
        context: u32,
        surface_id: u32,
        width: u32,
        height: u32,
        image: &mut u32,
    ) -> i32 {
        (**self).image_bind(context, surface_id, width, height, image)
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
        (**self).image_upload(context, surface_id, pixels, row_bytes, width, height, format)
    }
    fn image_present(&mut self, context: u32, surface_id: u32) -> i32 {
        (**self).image_present(context, surface_id)
    }
    fn drawable(
        &mut self,
        context: u32,
        operation: u32,
        key: u32,
        width: u32,
        height: u32,
    ) -> i32 {
        (**self).drawable(context, operation, key, width, height)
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
        (**self).image_read(context, surface_id, pixels, row_bytes, width, height, format)
    }
}
