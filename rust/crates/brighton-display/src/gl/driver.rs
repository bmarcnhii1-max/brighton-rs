//! iOS OpenGL ES driver core, ported from `BrightonIOSGL.swift`.
//!
//! The guest CPU, EGL/host GL backend and the ability to run one guest function
//! (`BrightonIOSCall`) are trait boundaries. All dispatch, context/table state,
//! IOSurface description/aliasing, texture tracking, readback and firmware
//! hook logic is ported here as synchronous pure Rust.

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use crate::device::{BrightonDevice, BrightonFirmware};

use super::backend::BrightonGLBackend;
use super::firmware::{ios3_compositor, BrightonIOSGLFirmware, Function};
use super::memory::{Access, BrightonIOSGLMemory, GLCPU};
use super::surface_hash::{fingerprint_of_bytes, BrightonSurfaceHash};

pub const FAILURE: u32 = 10002;
pub const TOKEN_BASE: u32 = 0xB160_0000;
pub const SLOT_BASE: u32 = 0x1000;
pub const IOS3_SLOT_BASE: u32 = 0xBFF0_0000;

const GL_INVALID_ENUM: u32 = 0x500;
const GL_INVALID_OPERATION: u32 = 0x502;
const GL_OUT_OF_MEMORY: u32 = 0x505;
const GL_TEXTURE_2D: u32 = 0xDE1;
const GL_WRITE_ONLY_OES: u32 = 0x88B9;
const GL_INVALID_VALUE: u32 = 0x501;
const BUFFER_MAP_POINTER: u32 = 0x88BD;
const MAP_READ: u32 = 1;
const MAP_WRITE: u32 = 2;
const MAP_INVALIDATE_RANGE: u32 = 4;
const MAP_INVALIDATE_BUFFER: u32 = 8;
const MAP_FLUSH_EXPLICIT: u32 = 0x10;
#[allow(dead_code)]
const MAP_UNSYNCHRONIZED: u32 = 0x20;
const MAP_ACCESS_MASK: u32 = 0x3F;
const SET_IOSURFACE_TEXTURE: u32 = 0x38E;
const FINISH_IOSURFACE_TEXTURE: u32 = 0x399;
const SET_UNKNOWN_608: u32 = 0x260;
const PIXEL_FORMAT_BGRA: u32 = 0x4247_5241;
const PIXEL_FORMAT_555: u32 = 0x4C35_3535;
const PRIVATE_EXTENSIONS: u32 = 0x8A1E;
const EXTENSIONS_NAME: u32 = 0x1F03;
const VERSION_NAME: u32 = 0x1F02;
const SHADING_LANGUAGE_NAME: u32 = 0x8B8C;
const PAGE_IN_CHUNK: usize = 128 << 10;
const RECORD_OFFSET: u32 = 1424;
const POOL_SIZE: u32 = 1440;
pub const CALLBACK_BASE: u32 = 0x2200;
const GL_RENDERBUFFER_RGBA8: u32 = 0x8058;
const GL_RENDERBUFFER_RGB565: u32 = 0x8D62;
const DRAWABLE_ATTACH: u32 = 0;
const DRAWABLE_PRESENT: u32 = 1;
const DRAWABLE_DETACH: u32 = 2;
const DRAWABLE_ATTACH_RGB565: u32 = 3;
const WINDOW_ATTACH: usize = 1;
const WINDOW_DETACH: usize = 2;
const WINDOW_BEGIN: usize = 3;
const WINDOW_SWAP: usize = 4;
const WINDOW_PROPERTIES: usize = 6;

const IO3_HANDLE: u32 = 0x474C_4531;
pub const IO3_STUB_BASE: u32 = 0xBFF0_4000;
const IO3_EAGL_RANGE: std::ops::RangeInclusive<u32> = 0x31B1_4000..=0x31B2_A000;
pub const IO3_DLOPEN: Function = Function {
    unslid_address: 0x31E8_6970,
    signature: &[
        0xB0, 0xB5, 0x02, 0xAF, 0x0D, 0x46, 0x08, 0x49, 0x04, 0x46, 0x79, 0x44, 0x0B, 0x68,
        0x1B, 0xB9,
    ],
};
pub const IO3_DLSYM: Function = Function {
    unslid_address: 0x31E8_6BB0,
    signature: &[
        0xB0, 0xB5, 0x02, 0xAF, 0x81, 0xB0, 0x04, 0x46, 0x0D, 0xF1, 0x03, 0x00, 0x0D, 0x46,
        0xFF, 0xF7,
    ],
};
const IO3_NAMES: [&str; 16] = [
    "gliInitializeLibrary",
    "gliChoosePixelFormat",
    "gliDestroyPixelFormat",
    "gliQueryRendererInfo",
    "gliDestroyRendererInfo",
    "gliCreateContext",
    "gliDestroyContext",
    "gliAttachDrawable",
    "gliAttachDrawableWithOptions",
    "gliSwapBuffers",
    "gliSetInteger",
    "gliGetInteger",
    "gliGetAttribute",
    "gliSetAttribute",
    "gliCopyAttributes",
    "gliGetVersion",
];
const IO3_RECORD: u32 = 920;
const IO3_INVERT: u32 = 921;
const IO3_RETARGET: u32 = 922;
const IO3_RELEASE: u32 = 923;
const IO3_PRESENT: u32 = 924;
const IO3_ATTACH: u32 = 910;
const GL_RENDERBUFFER: u32 = 0x8D41;
const SURFACE_FORMAT_565: u32 = 0x4C35_3635;
const IO3_LOOKUP: u32 = 0x313C_1EF8;

const STRINGS: [(u32, u32, u32); 6] = [
    (0x1F00, 0, 64),
    (0x1F01, 64, 192),
    (0x1F02, 256, 64),
    (0x8B8C, 320, 64),
    (0x1F03, 384, 1024),
    (0x8A1E, 1408, 16),
];

const IOS3_HOST_EXTENSIONS: [(&str, &str); 11] = [
    ("GL_OES_depth24", "GL_OES_depth24"),
    (
        "GL_OES_packed_depth_stencil",
        "GL_OES_packed_depth_stencil",
    ),
    ("GL_OES_rgb8_rgba8", "GL_OES_rgb8_rgba8"),
    (
        "GL_OES_standard_derivatives",
        "GL_OES_standard_derivatives",
    ),
    ("GL_OES_mapbuffer", "GL_OES_mapbuffer"),
    ("GL_OES_draw_texture", "GL_OES_draw_texture"),
    ("GL_OES_matrix_palette", "GL_OES_matrix_palette"),
    (
        "GL_IMG_texture_compression_pvrtc",
        "GL_IMG_texture_compression_pvrtc",
    ),
    (
        "GL_OES_compressed_paletted_texture",
        "GL_OES_compressed_paletted_texture",
    ),
    (
        "GL_EXT_texture_format_BGRA8888",
        "GL_IMG_texture_format_BGRA8888",
    ),
    (
        "GL_EXT_texture_filter_anisotropic",
        "GL_EXT_texture_filter_anisotropic",
    ),
];

const IOS3_CORE_EXTENSIONS: [&str; 12] = [
    "GL_OES_blend_equation_separate",
    "GL_OES_blend_func_separate",
    "GL_OES_blend_subtract",
    "GL_OES_framebuffer_object",
    "GL_OES_stencil8",
    "GL_OES_fbo_render_mipmap",
    "GL_OES_point_sprite",
    "GL_OES_point_size_array",
    "GL_OES_texture_mirrored_repeat",
    "GL_OES_read_format",
    "GL_IMG_read_format",
    "GL_APPLE_texture_2D_limited_npot",
];

pub fn ios3_extensions(host: &str) -> String {
    let listed: HashSet<&str> = host.split(' ').filter(|part| !part.is_empty()).collect();
    let mut parts: Vec<&str> = IOS3_HOST_EXTENSIONS
        .iter()
        .filter(|(name, _)| listed.contains(name))
        .map(|(_, ios)| *ios)
        .collect();
    parts.extend(IOS3_CORE_EXTENSIONS.iter().copied());
    parts.join(" ")
}

#[derive(Debug, Clone)]
pub struct Routines {
    pub malloc: u32,
    pub memset: u32,
    pub free: u32,
    pub memcmp: u32,
    pub signatures: Vec<(u32, Vec<u8>)>,
}

impl Routines {
    pub fn shared_cache(slide: u32, device: BrightonDevice) -> Self {
        if device.firmware == BrightonFirmware::IOS3 {
            return Self {
                malloc: 0x31E8_45D8u32.wrapping_add(slide),
                memset: 0x31E8_39B0u32.wrapping_add(slide),
                free: 0x31E8_4A94u32.wrapping_add(slide),
                memcmp: 0x31E8_6AA8u32.wrapping_add(slide),
                signatures: vec![
                    (
                        0x31E8_45D8u32.wrapping_add(slide),
                        vec![
                            0x90, 0xB5, 0x01, 0xAF, 0x0B, 0x4B, 0x04, 0x46, 0x7B, 0x44, 0x1B,
                            0x68, 0x01, 0x2B, 0x01, 0xDC,
                        ],
                    ),
                    (
                        0x31E8_39B0u32.wrapping_add(slide),
                        vec![
                            0x02, 0x30, 0xA0, 0xE1, 0xFF, 0x10, 0x01, 0xE2, 0x01, 0x14, 0x81,
                            0xE1, 0x01, 0x28, 0x81, 0xE1,
                        ],
                    ),
                    (
                        0x31E8_4A94u32.wrapping_add(slide),
                        vec![
                            0xF0, 0xB5, 0x03, 0xAF, 0x2D, 0xE9, 0x00, 0x05, 0x06, 0x46, 0xF8,
                            0xB1, 0x11, 0x4B, 0x7B, 0x44,
                        ],
                    ),
                    (
                        0x31E8_6AA8u32.wrapping_add(slide),
                        vec![
                            0x7A, 0xB1, 0x10, 0xF8, 0x01, 0xCB, 0x11, 0xF8, 0x01, 0x3B, 0x9C,
                            0x45, 0x06, 0xD0, 0x10, 0xF8,
                        ],
                    ),
                ],
            };
        }
        if device.firmware == BrightonFirmware::IOS5 {
            return Self {
                malloc: 0x3473_DBB4u32.wrapping_add(slide),
                memset: (0x347A_B908u32.wrapping_add(slide)) | 1,
                free: 0x3473_8204u32.wrapping_add(slide),
                memcmp: 0x3473_C824u32.wrapping_add(slide),
                signatures: vec![
                    (
                        0x3473_DBB4u32.wrapping_add(slide),
                        vec![
                            0x90, 0xB5, 0x04, 0x46, 0x01, 0xAF, 0x4A, 0xF2, 0xCE, 0x60, 0xC0,
                            0xF6, 0x70, 0x20, 0x78, 0x44,
                        ],
                    ),
                    (
                        0x347A_B908u32.wrapping_add(slide),
                        vec![
                            0x84, 0x46, 0x08, 0x3A, 0x01, 0xF0, 0xFF, 0x01, 0x32, 0xDB, 0x1C,
                            0xF0, 0x07, 0x0F, 0x08, 0xD0,
                        ],
                    ),
                    (
                        0x3473_8204u32.wrapping_add(slide),
                        vec![
                            0xF0, 0xB5, 0x03, 0xAF, 0x2D, 0xE9, 0x00, 0x0D, 0x83, 0xB0, 0x04,
                            0x46, 0x00, 0x2C, 0x00, 0xF0,
                        ],
                    ),
                    (
                        0x3473_C824u32.wrapping_add(slide),
                        vec![
                            0x80, 0xB5, 0x6F, 0x46, 0x40, 0xEA, 0x01, 0x0C, 0x1C, 0xF0, 0x03,
                            0x0F, 0x13, 0xD1, 0x04, 0x3A,
                        ],
                    ),
                ],
            };
        }
        Self {
            malloc: 0x391F_585Cu32.wrapping_add(slide),
            memset: 0x3926_839Cu32.wrapping_add(slide),
            free: 0x391F_3234u32.wrapping_add(slide),
            memcmp: 0x391F_514Cu32.wrapping_add(slide),
            signatures: vec![
                (
                    0x391F_585Cu32.wrapping_add(slide),
                    vec![
                        0x90, 0xB5, 0x04, 0x46, 0x42, 0xF6, 0x3E, 0x50, 0xC0, 0xF2, 0xB6, 0x10,
                        0x01, 0xAF, 0x78, 0x44,
                    ],
                ),
                (
                    0x3926_839Cu32.wrapping_add(slide),
                    vec![
                        0x04, 0xC0, 0x9F, 0xE5, 0x0C, 0xC0, 0x8F, 0xE0, 0x00, 0xF0, 0x9C,
                        0xE5, 0xBC, 0xB3, 0xAE, 0x01,
                    ],
                ),
                (
                    0x391F_3234u32.wrapping_add(slide),
                    vec![
                        0xF0, 0xB5, 0x03, 0xAF, 0x2D, 0xE9, 0x00, 0x0D, 0x83, 0xB0, 0x80,
                        0x46, 0xB8, 0xF1, 0x00, 0x0F,
                    ],
                ),
                (
                    0x391F_514Cu32.wrapping_add(slide),
                    vec![
                        0x80, 0xB5, 0x6F, 0x46, 0x40, 0xEA, 0x01, 0x0C, 0x1C, 0xF0, 0x03,
                        0x0F, 0x13, 0xD1, 0x04, 0x3A,
                    ],
                ),
            ],
        }
    }
}

/// Runs one guest function on behalf of a native hook. The translated CPU layer
/// implements this; a synchronous implementation is enough for logic tests.
pub trait IOSCall<C: GLCPU> {
    fn return_address(&self) -> u32 {
        0x0000_2000
    }

    /// Runs `function` with up to four arguments and returns its r0, or `None`
    /// when the call could not be set up (the hook then returns false and lets
    /// the guest run the original function).
    fn call(&mut self, cpu: &mut C, function: u32, arguments: &[u32]) -> Option<u32>;
}

#[derive(Debug, Clone, Copy)]
struct Uploaded {
    context: u32,
    seed: Option<u32>,
    process: u32,
    fingerprint: u64,
    gpu_target: bool,
    rendered: bool,
    renderer: Option<u32>,
    gpu_newer: bool,
}

impl Uploaded {
    fn new(context: u32, seed: Option<u32>) -> Self {
        Self {
            context,
            seed,
            process: 0,
            fingerprint: 0,
            gpu_target: false,
            rendered: false,
            renderer: None,
            gpu_newer: false,
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct Drawable {
    window: u32,
    #[allow(dead_code)]
    surface: u32,
    key: u32,
    width: u32,
    height: u32,
    flags: u32,
}

#[derive(Debug, Clone, Copy)]
struct Alias {
    info: SurfaceInfo,
    process: u32,
    checked_at: i64,
}

#[derive(Debug, Clone, Copy)]
struct Mapping {
    pointer: u32,
    offset: u32,
    length: u32,
    access: u32,
}

#[derive(Debug, Clone, Copy)]
struct IOS3Drawable {
    key: u32,
    width: u32,
    height: u32,
}

#[derive(Debug, Clone, Copy)]
struct IOS3Surface {
    reference: u32,
    client: u32,
}

#[derive(Debug, Clone, Copy)]
struct SurfaceLayout {
    internal_formats: &'static [u32],
    format: u32,
    types: &'static [u32],
    fourcc: u32,
    element: u32,
    element_mask: u32,
    bytes: usize,
    image: i32,
}

const SURFACE_LAYOUTS: [SurfaceLayout; 16] = [
    SurfaceLayout {
        internal_formats: &[0x1908],
        format: 0x80E1,
        types: &[0x1401, 0x8367],
        fourcc: PIXEL_FORMAT_BGRA,
        element: 4,
        element_mask: 0xFFFF,
        bytes: 4,
        image: 1,
    },
    SurfaceLayout {
        internal_formats: &[0x1908],
        format: 0x80E1,
        types: &[0x1401],
        fourcc: 0,
        element: 0x0101_0004,
        element_mask: 0xFFFF_FFFF,
        bytes: 4,
        image: 1,
    },
    SurfaceLayout {
        internal_formats: &[0x1908],
        format: 0x1908,
        types: &[0x1401],
        fourcc: 0x5247_4241,
        element: 4,
        element_mask: 0xFFFF,
        bytes: 4,
        image: 0,
    },
    SurfaceLayout {
        internal_formats: &[0x1906],
        format: 0x1906,
        types: &[0x1401],
        fourcc: 0x4130_3038,
        element: 1,
        element_mask: 0xFFFF,
        bytes: 1,
        image: 10,
    },
    SurfaceLayout {
        internal_formats: &[0x1909],
        format: 0x1909,
        types: &[0x1401],
        fourcc: 0x4C30_3038,
        element: 1,
        element_mask: 0xFFFF,
        bytes: 1,
        image: 2,
    },
    SurfaceLayout {
        internal_formats: &[0x1903],
        format: 0x1903,
        types: &[0x1401],
        fourcc: 0x4C30_3038,
        element: 1,
        element_mask: 0xFFFF,
        bytes: 1,
        image: 6,
    },
    SurfaceLayout {
        internal_formats: &[0x190A],
        format: 0x190A,
        types: &[0x1401],
        fourcc: 0x3243_3038,
        element: 2,
        element_mask: 0xFFFF,
        bytes: 2,
        image: 4,
    },
    SurfaceLayout {
        internal_formats: &[0x8227],
        format: 0x8227,
        types: &[0x1401],
        fourcc: 0x3243_3038,
        element: 2,
        element_mask: 0xFFFF,
        bytes: 2,
        image: 7,
    },
    SurfaceLayout {
        internal_formats: &[0x1908],
        format: 0x80E1,
        types: &[0x8034],
        fourcc: PIXEL_FORMAT_555,
        element: 2,
        element_mask: 0xFFFF,
        bytes: 2,
        image: 3,
    },
    SurfaceLayout {
        internal_formats: &[0x1907],
        format: 0x1907,
        types: &[0x8363],
        fourcc: 0x4C35_3635,
        element: 2,
        element_mask: 0xFFFF,
        bytes: 2,
        image: 5,
    },
    SurfaceLayout {
        internal_formats: &[0x190A],
        format: 0x190A,
        types: &[0x1401],
        fourcc: 0,
        element: 0x0101_0002,
        element_mask: 0xFFFF_FFFF,
        bytes: 2,
        image: 4,
    },
    SurfaceLayout {
        internal_formats: &[0x190A],
        format: 0x190A,
        types: &[0x1401],
        fourcc: 0,
        element: 0x0101_0102,
        element_mask: 0xFFFF_FFFF,
        bytes: 2,
        image: 4,
    },
    SurfaceLayout {
        internal_formats: &[0x8A1F, 0x1907, 0x85B9],
        format: 0x8A1F,
        types: &[0x85BA, 0x85BB],
        fourcc: 0x3276_7579,
        element: 2,
        element_mask: 0xFFFF,
        bytes: 2,
        image: 8,
    },
    SurfaceLayout {
        internal_formats: &[0x8A1F, 0x1907, 0x85B9],
        format: 0x8A1F,
        types: &[0x85BA, 0x85BB],
        fourcc: 0x7975_7673,
        element: 2,
        element_mask: 0xFFFF,
        bytes: 2,
        image: 9,
    },
    SurfaceLayout {
        internal_formats: &[0x8A1F, 0x1907, 0x85B9],
        format: 0x85B9,
        types: &[0x85BA, 0x85BB],
        fourcc: 0x3276_7579,
        element: 2,
        element_mask: 0xFFFF,
        bytes: 2,
        image: 8,
    },
    SurfaceLayout {
        internal_formats: &[0x8A1F, 0x1907, 0x85B9],
        format: 0x85B9,
        types: &[0x85BA, 0x85BB],
        fourcc: 0x7975_7673,
        element: 2,
        element_mask: 0xFFFF,
        bytes: 2,
        image: 9,
    },
];

#[derive(Debug, Clone, Copy)]
struct SurfaceInfo {
    key: u64,
    width: u32,
    height: u32,
    row_bytes: u32,
    base: u32,
    seed_address: u32,
    client: u32,
    length: usize,
    format: i32,
    needs_map: bool,
}

impl SurfaceInfo {
    fn surface_id(&self) -> u32 {
        self.key as u32
    }

    fn plane(&self) -> Option<u32> {
        if self.key >> 32 == 0 {
            None
        } else {
            Some(((self.key >> 32) as u32) - 1)
        }
    }
}

struct Statistics {
    slots: u64,
    presents: u64,
    shown: u64,
    binds: u64,
    uploads: u64,
    refreshes: u64,
    failures: u64,
    game_presents: u64,
    window_failures: u64,
    readbacks: u64,
    hashed_bytes: u64,
}

impl Default for Statistics {
    fn default() -> Self {
        Self {
            slots: 0,
            presents: 0,
            shown: 0,
            binds: 0,
            uploads: 0,
            refreshes: 0,
            failures: 0,
            game_presents: 0,
            window_failures: 0,
            readbacks: 0,
            hashed_bytes: 0,
        }
    }
}

#[derive(Default)]
struct Spent {
    execute_ns: u64,
    upload_ns: u64,
    fetch_ns: u64,
    hash_ns: u64,
    since: Option<Instant>,
}

/// The last image the guest presented to the host display, kept as a handle
/// so `brighton_session_frame` can read the real UI back on demand.
#[derive(Clone, Copy)]
struct PresentedFrame {
    context: u32,
    key: u32,
    width: u32,
    height: u32,
}

pub struct BrightonIOSGL<C: GLCPU, B: BrightonGLBackend, I: IOSCall<C>> {
    cpu: C,
    backend: B,
    firmware: BrightonIOSGLFirmware,
    slide: u32,
    routines: Routines,
    ios_call: I,
    report: Box<dyn FnMut(&str)>,
    did_present: Option<Box<dyn FnMut()>>,
    memory: BrightonIOSGLMemory,
    routines_verified: bool,

    pools: HashMap<u32, u32>,
    sharegroups: HashMap<u64, u32>,
    drawables: HashMap<u32, Drawable>,
    images: HashMap<u64, Uploaded>,
    aliases: HashMap<u64, Alias>,
    bound_surfaces: HashMap<u64, u64>,
    framebuffer_surfaces: HashMap<u64, u64>,
    draw_framebuffer: HashMap<u32, u32>,
    read_framebuffer: HashMap<u32, u32>,
    active_unit: HashMap<u32, u32>,
    mapped_buffers: HashMap<u64, Mapping>,
    bound_textures: HashMap<u64, u32>,
    surfaces: HashMap<u32, u32>,
    reported: HashSet<String>,
    statistics: Statistics,
    spent: Spent,
    next_report: Option<Instant>,
    resuming_lock: Option<(u32, u32)>,
    ios3_renderer_contexts: HashMap<u64, u32>,
    ios3_renderer_verified: bool,
    ios3_drawables: HashMap<u32, IOS3Drawable>,
    ios3_records: HashMap<u32, (u32, u32)>,
    ios3_surfaces: HashMap<u64, IOS3Surface>,
    latest_presented: Option<PresentedFrame>,
}

impl<C: GLCPU, B: BrightonGLBackend, I: IOSCall<C>> BrightonIOSGL<C, B, I> {
    pub fn new(
        cpu: C,
        device: BrightonDevice,
        slide: u32,
        routines: Option<Routines>,
        ios_call: I,
        backend: B,
        report: impl FnMut(&str) + 'static,
    ) -> Self {
        let firmware = match device.firmware {
            BrightonFirmware::IOS3 => BrightonIOSGLFirmware::IOS3,
            BrightonFirmware::IOS5 => BrightonIOSGLFirmware::IOS5,
            BrightonFirmware::IOS6 => BrightonIOSGLFirmware::IOS6,
        };
        Self {
            cpu,
            backend,
            firmware,
            slide,
            routines: routines.unwrap_or_else(|| Routines::shared_cache(slide, device)),
            ios_call,
            report: Box::new(report),
            did_present: None,
            memory: BrightonIOSGLMemory::new(),
            routines_verified: false,
            pools: HashMap::new(),
            sharegroups: HashMap::new(),
            drawables: HashMap::new(),
            images: HashMap::new(),
            aliases: HashMap::new(),
            bound_surfaces: HashMap::new(),
            framebuffer_surfaces: HashMap::new(),
            draw_framebuffer: HashMap::new(),
            read_framebuffer: HashMap::new(),
            active_unit: HashMap::new(),
            mapped_buffers: HashMap::new(),
            bound_textures: HashMap::new(),
            surfaces: HashMap::new(),
            reported: HashSet::new(),
            statistics: Statistics::default(),
            spent: Spent::default(),
            next_report: None,
            resuming_lock: None,
            ios3_renderer_contexts: HashMap::new(),
            ios3_renderer_verified: false,
            ios3_drawables: HashMap::new(),
            ios3_records: HashMap::new(),
            ios3_surfaces: HashMap::new(),
            latest_presented: None,
        }
    }

    /// Reads the last frame the guest presented as tightly packed BGRA8
    /// (host display order, top row first), when the backend supports image
    /// readback. Returns `None` before the first presentation or on failure.
    pub fn read_latest_frame(&mut self) -> Option<(u32, u32, Vec<u8>)> {
        let presented = self.latest_presented?;
        let (width, height) = (presented.width, presented.height);
        if width == 0 || height == 0 || width > 4096 || height > 4096 {
            return None;
        }
        let stride = width.checked_mul(4)?;
        let count = (stride as usize).checked_mul(height as usize)?;
        if count > 64 << 20 {
            return None;
        }
        let mut pixels = vec![0u8; count];
        let status = self.backend.image_read(
            presented.context,
            presented.key,
            &mut pixels,
            stride,
            width,
            height,
            1, // BRIGHTON_GL_IMAGE_BGRA
        );
        if status != 0 {
            return None;
        }
        Some((width, height, pixels))
    }

    pub fn set_did_present(&mut self, callback: impl FnMut() + 'static) {
        self.did_present = Some(Box::new(callback));
    }

    pub fn cpu(&self) -> &C {
        &self.cpu
    }

    pub fn cpu_mut(&mut self) -> &mut C {
        &mut self.cpu
    }

    pub fn backend_mut(&mut self) -> &mut B {
        &mut self.backend
    }

    pub fn firmware(&self) -> BrightonIOSGLFirmware {
        self.firmware
    }

    pub fn slot_base(&self) -> u32 {
        if self.firmware.engine.is_none() {
            IOS3_SLOT_BASE
        } else {
            SLOT_BASE
        }
    }

    pub fn counters(&self) -> Vec<(&'static str, bool, u64)> {
        vec![
            ("hook.slots", false, self.statistics.slots),
            ("hook.game_presents", false, self.statistics.game_presents),
            (
                "hook.compositor_presents",
                false,
                self.statistics.presents - self.statistics.game_presents,
            ),
            ("hook.compositor_shown", false, self.statistics.shown),
            ("hook.binds", false, self.statistics.binds),
            ("hook.uploads", false, self.statistics.uploads),
            ("hook.refreshes", false, self.statistics.refreshes),
            ("hook.failures", false, self.statistics.failures),
            (
                "hook.window_failures",
                false,
                self.statistics.window_failures,
            ),
            ("hook.readbacks", false, self.statistics.readbacks),
            ("hook.execute_ns", false, self.spent.execute_ns),
            ("hook.upload_ns", false, self.spent.upload_ns),
            ("hook.fetch_ns", false, self.spent.fetch_ns),
            ("hook.hash_ns", false, self.spent.hash_ns),
            ("hook.hashed_bytes", false, self.statistics.hashed_bytes),
        ]
    }

    fn note(&mut self, message: impl Into<String>) {
        let message = message.into();
        if self.reported.len() < 256 && self.reported.insert(message.clone()) {
            (self.report)(&format!("ios gl: {message}"));
        }
    }

    fn finish(&mut self, result: u32) -> bool {
        self.cpu.set_register(0, result);
        true
    }

    fn unsupported(&mut self, name: &str) -> bool {
        self.note(format!("{name} is not provided by the host driver"));
        self.finish(FAILURE)
    }

    fn fail(&mut self, id: u32, error: u32, message: impl Into<String>) -> bool {
        self.note(message);
        let _ = self.backend.error(id, error);
        self.cpu.set_register(0, 0);
        true
    }

    pub fn fingerprint_of(pixels: &[u8]) -> u64 {
        fingerprint_of_bytes(pixels)
    }

    // ---- guest memory helpers -------------------------------------------------

    fn words(cpu: &mut C, address: u32, count: usize) -> Option<Vec<u32>> {
        cpu.begin();
        if count == 0 {
            return Some(Vec::new());
        }
        let bytes = cpu.bytes(address, count * 4, Access::Read)?;
        let mut result = Vec::with_capacity(count);
        for chunk in bytes.chunks_exact(4) {
            result.push(u32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]));
        }
        Some(result)
    }

    fn write_bytes(cpu: &mut C, address: u32, bytes: &[u8]) -> bool {
        cpu.begin();
        let mut done = 0usize;
        while done < bytes.len() {
            let cursor = address.wrapping_add(done as u32);
            let run = (bytes.len() - done).min(0x1000 - (cursor & 0xFFF) as usize);
            if !cpu.span(cursor, run, Access::Write) {
                return false;
            }
            if !cpu.write(cursor, &bytes[done..done + run]) {
                return false;
            }
            done += run;
        }
        true
    }

    fn cstring(cpu: &mut C, address: u32, limit: usize) -> Option<String> {
        let mut bytes: Vec<u8> = Vec::new();
        let mut cursor = address;
        while bytes.len() < limit {
            let run = (limit - bytes.len()).min(0x1000 - (cursor & 0xFFF) as usize);
            cpu.begin();
            let chunk = cpu.bytes(cursor, run, Access::Read)?;
            if let Some(end) = chunk.iter().position(|&b| b == 0) {
                bytes.extend_from_slice(&chunk[..end]);
                return Some(String::from_utf8_lossy(&bytes).into_owned());
            }
            bytes.extend_from_slice(&chunk);
            cursor = cursor.wrapping_add(run as u32);
        }
        None
    }

    fn little_endian(value: u32) -> [u8; 4] {
        value.to_le_bytes()
    }

    fn routines_matches(&mut self) -> bool {
        if self.routines_verified {
            return true;
        }
        let routines = self.routines.clone();
        for (address, bytes) in routines.signatures {
            let Some(found) = Self::bytes_with_access(&mut self.cpu, address, bytes.len(), Access::Execute)
            else {
                return true;
            };
            if found != bytes {
                self.note(format!(
                    "ios routines at {address:08x} differs from {}",
                    self.firmware.build
                ));
                return false;
            }
        }
        self.routines_verified = true;
        true
    }

    fn bytes_with_access(cpu: &mut C, address: u32, count: usize, access: Access) -> Option<Vec<u8>> {
        let mut result = vec![0u8; count];
        let mut done = 0usize;
        let mut cursor = address;
        cpu.begin();
        while done < count {
            let offset = (cursor & 0xFFF) as usize;
            let run = (count - done).min(0x1000 - offset);
            if !cpu.span(cursor, run, access) {
                return None;
            }
            if !cpu.read(cursor, &mut result[done..done + run]) {
                return None;
            }
            done += run;
            cursor = cursor.wrapping_add(run as u32);
        }
        Some(result)
    }

    /// Writes items to guest memory, retrying a blocked page after an iOS memset.
    fn write_items(&mut self, items: &[(u32, Vec<u8>)], attempt: usize) -> Option<bool> {
        self.cpu.begin();
        for (index, (address, bytes)) in items.iter().enumerate() {
            if !Self::write_bytes(&mut self.cpu, *address, bytes) {
                if attempt >= 2 || bytes.is_empty() {
                    return Some(false);
                }
                let memset = self.routines.memset;
                let args = [*address, 0, bytes.len() as u32];
                self.ios_call.call(&mut self.cpu, memset, &args)?;
                let mut rest = items[index..].to_vec();
                // Retry the whole list from the beginning, matching Swift's
                // recursive `write(items, attempt + 1)`.
                let _ = &mut rest;
                return self.write_items(items, attempt + 1);
            }
        }
        Some(true)
    }

    fn write_items_retry(&mut self, items: &[(u32, Vec<u8>)]) -> Option<bool> {
        self.write_items(items, 0)
    }

    fn readable(&mut self, address: u32, count: usize) -> bool {
        let mut cursor = address & !0xFFF;
        let end = u64::from(address) + count as u64;
        while u64::from(cursor) < end {
            let remaining = (end - u64::from(cursor)).min(0x1000) as usize;
            if !self.cpu.span(cursor, remaining, Access::Read) {
                return false;
            }
            if cursor > u32::MAX - 0x1000 {
                break;
            }
            cursor += 0x1000;
        }
        true
    }

    fn touch(&mut self, ranges: &[(u32, u32)]) -> Option<()> {
        for &(address, count) in ranges {
            self.ios_call.call(
                &mut self.cpu,
                self.routines.memcmp | 1,
                &[address, address, count],
            )?;
        }
        Some(())
    }

    fn copy_pages(&mut self, address: u32, dst: &mut [u8]) -> bool {
        self.cpu.begin();
        self.cpu.copy_to(address, dst)
    }

    fn fetch(&mut self, address: u32, count: usize) -> Option<Vec<u8>> {
        let mut target = vec![0u8; count];
        let mut filled = 0usize;
        while filled < count {
            self.cpu.begin();
            let start = address.wrapping_add(filled as u32);
            let length = (count - filled).min(PAGE_IN_CHUNK);
            let started = Instant::now();
            let copied = self.copy_pages(start, &mut target[filled..filled + length]);
            self.spent.fetch_ns = self.spent.fetch_ns.saturating_add(started.elapsed().as_nanos() as u64);
            if copied {
                filled += length;
                continue;
            }
            self.ios_call.call(
                &mut self.cpu,
                self.routines.memcmp | 1,
                &[start, start, length as u32],
            )?;
            self.cpu.begin();
            if !self.copy_pages(start, &mut target[filled..filled + length]) {
                return None;
            }
            filled += length;
        }
        Some(target)
    }

    fn store(&mut self, bytes: &[u8], address: u32) -> bool {
        let mut filled = 0usize;
        while filled < bytes.len() {
            self.cpu.begin();
            let start = address.wrapping_add(filled as u32);
            let length = (bytes.len() - filled).min(PAGE_IN_CHUNK);
            if Self::write_bytes(&mut self.cpu, start, &bytes[filled..filled + length]) {
                filled += length;
                continue;
            }
            let memset = self.routines.memset;
            let Some(_) = self.ios_call.call(
                &mut self.cpu,
                memset,
                &[start, 0, length as u32],
            ) else {
                return false;
            };
            self.cpu.begin();
            if !Self::write_bytes(&mut self.cpu, start, &bytes[filled..filled + length]) {
                return false;
            }
            filled += length;
        }
        true
    }

    fn write_to_guest(&mut self, address: u32, bytes: &[u8]) -> bool {
        Self::write_bytes(&mut self.cpu, address, bytes)
    }

    fn words_at(&mut self, address: u32, count: usize) -> Option<Vec<u32>> {
        Self::words(&mut self.cpu, address, count)
    }

    fn context(&self, token: u32) -> Option<u32> {
        if token & 0xFFFF_0000 == TOKEN_BASE && self.pools.contains_key(&(token & 0xFFFF)) {
            Some(token & 0xFFFF)
        } else {
            None
        }
    }

    fn surface_client(&mut self, address: u32) -> Option<Vec<u32>> {
        let raw = Self::words(&mut self.cpu, address, 17)?;
        self.firmware.surface_client(&raw)
    }

    // ---- context creation / destruction / setInteger --------------------------

    fn table_writes(&self, front: u32, back: u32) -> Vec<(u32, Vec<u8>)> {
        let mut table = Vec::with_capacity(self.firmware.slot_count * 4);
        for slot in 0..self.firmware.slot_count {
            let value = (self.slot_base() + (slot as u32) * 4) | 1;
            table.extend_from_slice(&Self::little_endian(value));
        }
        let mut items = vec![(front, table.clone())];
        if back != 0 {
            items.push((back, table));
        }
        items
    }

    fn string_writes(&mut self, id: u32, pool: u32, es1: bool) -> Option<Vec<(u32, Vec<u8>)>> {
        let mut items = Vec::new();
        for &(name, offset, capacity) in STRINGS.iter() {
            if name == PRIVATE_EXTENSIONS {
                continue;
            }
            let mut buffer = vec![0u8; capacity as usize];
            let mut length: u32 = 0;
            if self
                .backend
                .string(id, name, &mut buffer, &mut length)
                != 0
            {
                self.note(format!(
                    "host string {name} does not fit {capacity} bytes"
                ));
                return None;
            }
            let end = (length as usize).min(buffer.len().saturating_sub(1));
            let mut text = buffer[..=end].to_vec();
            if es1 && name == VERSION_NAME {
                text = b"OpenGL ES-CM 1.1 Brighton".to_vec();
                text.push(0);
            }
            if es1 && name == SHADING_LANGUAGE_NAME {
                text = vec![0];
            }
            if self.firmware.engine.is_none() && name == EXTENSIONS_NAME {
                let host = String::from_utf8_lossy(
                    text.strip_suffix(&[0]).unwrap_or(&text),
                )
                .into_owned();
                let extensions = ios3_extensions(&host);
                text = extensions.into_bytes();
                text.push(0);
                if text.len() > capacity as usize {
                    self.note(format!(
                        "ios 3 extension list does not fit {capacity} bytes"
                    ));
                    return None;
                }
            }
            items.push((pool + offset, text));
        }
        Some(items)
    }

    fn finish_create_status(
        &mut self,
        out: u32,
        share: u32,
        front: u32,
        back: u32,
        pool: u32,
        es1: bool,
    ) -> u32 {
        self.cpu.begin();
        let key = (u64::from(self.cpu.context_id() & 0xFF) << 32) | u64::from(share);
        let mut id: u32 = 0;
        let host_share = if self.firmware.engine.is_none() {
            self.context(share).unwrap_or(0)
        } else {
            self.sharegroups.get(&key).copied().unwrap_or(0)
        };
        let status = self
            .backend
            .create(if share != 0 { host_share } else { 0 }, &mut id);
        if status != 0 {
            self.note(format!("host context creation failed with {status}"));
            return FAILURE;
        }
        let callbacks = [
            TOKEN_BASE | id,
            (CALLBACK_BASE) | 1,
            (CALLBACK_BASE + 4) | 1,
            (CALLBACK_BASE + 8) | 1,
        ];
        let mut items = self.table_writes(front, back);
        let Some(strings) = self.string_writes(id, pool, es1) else {
            let _ = self.backend.destroy(id);
            return FAILURE;
        };
        items.extend(strings);
        let mut callback_bytes = Vec::new();
        for callback in callbacks {
            callback_bytes.extend_from_slice(&Self::little_endian(callback));
        }
        items.push((pool + RECORD_OFFSET, callback_bytes));
        items.push((out, Self::little_endian(TOKEN_BASE | id).to_vec()));
        match self.write_items_retry(&items) {
            Some(true) => {
                self.pools.insert(id, pool);
                if share != 0
                    && self.firmware.engine.is_some()
                    && !self.sharegroups.contains_key(&key)
                {
                    self.sharegroups.insert(key, id);
                }
                0
            }
            Some(false) => {
                self.note("ios memory for a new context is not writable");
                let destroyed = self.backend.destroy(id);
                if destroyed != 0 {
                    self.note(format!(
                        "cleanup of failed host context {id} failed with {destroyed}"
                    ));
                }
                FAILURE
            }
            None => {
                let destroyed = self.backend.destroy(id);
                if destroyed != 0 {
                    self.note(format!(
                        "cleanup of failed host context {id} failed with {destroyed}"
                    ));
                }
                FAILURE
            }
        }
    }

    pub fn create_context(&mut self) -> bool {
        let out = self.cpu.register(0);
        let share = self.cpu.register(2);
        let front = self.cpu.register(3);
        let Some(stack) = self.words_at(self.cpu.register(13), 2) else {
            self.note("context creation called with a null output or table");
            self.cpu.set_register(0, FAILURE);
            return true;
        };
        if out == 0 || front == 0 {
            self.note("context creation called with a null output or table");
            self.cpu.set_register(0, FAILURE);
            return true;
        }
        let back = stack[0];
        let es1 = self.firmware.engine.is_none() && stack[1] == 4;
        if !self.routines_matches() {
            self.cpu.set_register(0, FAILURE);
            return true;
        }
        let malloc = self.routines.malloc | 1;
        let Some(pool) = self.ios_call.call(&mut self.cpu, malloc, &[POOL_SIZE]) else {
            return false;
        };
        if pool == 0 {
            self.note("ios malloc failed for the context strings");
            self.cpu.set_register(0, FAILURE);
            return true;
        }
        let memset = self.routines.memset;
        if self
            .ios_call
            .call(&mut self.cpu, memset, &[pool, 0, POOL_SIZE])
            .is_none()
        {
            return false;
        }
        let mut ranges = vec![(out, 4u32), (front, (self.firmware.slot_count * 4) as u32)];
        if back != 0 {
            ranges.push((back, (self.firmware.slot_count * 4) as u32));
        }
        for (address, count) in ranges {
            if self
                .ios_call
                .call(&mut self.cpu, memset, &[address, 0, count])
                .is_none()
            {
                return false;
            }
        }
        let status = self.finish_create_status(out, share, front, back, pool, es1);
        if status == 0 {
            return self.finish(0);
        }
        let free = self.routines.free | 1;
        if self.ios_call.call(&mut self.cpu, free, &[pool]).is_none() {
            return false;
        }
        self.cpu.set_register(0, status);
        true
    }

    pub fn destroy_context(&mut self) -> bool {
        let token = self.cpu.register(0);
        let Some(id) = self.context(token) else {
            self.note("destroy of an unknown context");
            self.cpu.set_register(0, FAILURE);
            return true;
        };
        let Some(pool) = self.pools.get(&id).copied() else {
            self.note("destroy of an unknown context");
            self.cpu.set_register(0, FAILURE);
            return true;
        };
        let status = self.backend.destroy(id);
        if status != 0 {
            self.note(format!("host context {id} cannot be destroyed: {status}"));
            self.cpu.set_register(0, FAILURE);
            return true;
        }
        self.pools.remove(&id);
        self.drawables.remove(&id);
        self.sharegroups.retain(|_, value| *value != id);
        self.aliases.retain(|key, _| (*key >> 32) as u32 != id);
        self.bound_surfaces
            .retain(|key, _| (*key >> 32) as u32 != id);
        self.bound_textures
            .retain(|key, _| (*key >> 32) as u32 != id);
        self.framebuffer_surfaces
            .retain(|key, _| (*key >> 32) as u32 != id);
        self.draw_framebuffer.remove(&id);
        self.read_framebuffer.remove(&id);
        self.active_unit.remove(&id);
        self.mapped_buffers
            .retain(|key, _| (*key >> 32) as u32 != id);
        let free = self.routines.free | 1;
        if self.ios_call.call(&mut self.cpu, free, &[pool]).is_none() {
            return false;
        }
        self.cpu.set_register(0, 0);
        true
    }

    pub fn stop(&mut self) {
        let mut keys: Vec<u32> = self.pools.keys().copied().collect();
        keys.sort_unstable();
        for id in keys {
            let status = self.backend.destroy(id);
            if status != 0 {
                self.note(format!("host context {id} cleanup failed with {status}"));
            } else {
                self.pools.remove(&id);
            }
        }
    }

    pub fn note_tex_image_surface(&mut self) -> bool {
        let value = self.cpu.register(2);
        self.surfaces.insert(self.cpu.context_id() & 0xFF, value);
        false
    }

    pub fn set_integer(&mut self) -> bool {
        self.cpu.begin();
        let selector = self.cpu.register(1);
        let values = self.cpu.register(2);
        let Some(id) = self.context(self.cpu.register(0)) else {
            return self.unsupported("gliSetInteger without a live context");
        };
        match selector {
            SET_UNKNOWN_608 => {
                let result = if self.words_at(values, 1).is_none() {
                    FAILURE
                } else {
                    0
                };
                self.cpu.set_register(0, result);
                true
            }
            SET_IOSURFACE_TEXTURE => self.bind_surface(id, values, 0, None),
            FINISH_IOSURFACE_TEXTURE => {
                let result = match self.words_at(values, 2) {
                    Some(words) if words[0] == GL_TEXTURE_2D => 0,
                    _ => FAILURE,
                };
                self.cpu.set_register(0, result);
                true
            }
            _ => {
                self.note(format!("gliSetInteger selector {selector:x} is not provided"));
                self.cpu.set_register(0, FAILURE);
                true
            }
        }
    }

    pub fn copy_attributes(&mut self) -> bool {
        let source = self.context(self.cpu.register(0));
        let destination = self.context(self.cpu.register(1));
        let (Some(source), Some(destination)) = (source, destination) else {
            return self.unsupported("gliCopyAttributes without two live contexts");
        };
        let mut result: u32 = 0;
        let status = self.memory.execute(
            &mut self.cpu,
            destination,
            0x10003,
            &[source],
            &mut self.backend,
            &mut result,
        );
        if status != 0 {
            self.note(format!(
                "gliCopyAttributes from context {source} to {destination} failed with {status}"
            ));
            let _ = self.backend.error(destination, GL_INVALID_OPERATION);
            return self.finish(FAILURE);
        }
        if source != destination {
            self.bound_textures
                .retain(|key, _| (*key >> 32) as u32 != destination);
            let copies: Vec<(u64, u32)> = self
                .bound_textures
                .iter()
                .filter(|(key, _)| (*key >> 32) as u32 == source)
                .map(|(key, value)| (((u64::from(destination)) << 32) | (u64::from(*key as u32)), *value))
                .collect();
            for (key, value) in copies {
                self.bound_textures.insert(key, value);
            }
            if result != 0 {
                let surfaces: Vec<(u64, u64)> = self
                    .bound_surfaces
                    .iter()
                    .filter(|(key, _)| (*key >> 32) as u32 == source)
                    .map(|(key, value)| {
                        (
                            ((u64::from(destination)) << 32) | u64::from(*key as u32),
                            *value,
                        )
                    })
                    .collect();
                for (key, value) in surfaces {
                    self.bound_surfaces.insert(key, value);
                }
                let aliases: Vec<(u64, Alias)> = self
                    .aliases
                    .iter()
                    .filter(|(key, _)| (*key >> 32) as u32 == source)
                    .map(|(key, value)| {
                        (
                            ((u64::from(destination)) << 32) | u64::from(*key as u32),
                            *value,
                        )
                    })
                    .collect();
                for (key, value) in aliases {
                    self.aliases.insert(key, value);
                }
            }
            let unit = self.active_unit.get(&source).copied();
            match unit {
                Some(unit) => {
                    self.active_unit.insert(destination, unit);
                }
                None => {
                    self.active_unit.remove(&destination);
                }
            }
        }
        self.finish(0)
    }

    // ---- GL dispatch and buffer mapping ---------------------------------------

    pub fn dispatch_slot(&mut self, slot: u32) -> bool {
        self.dispatch(slot, 0)
    }

    fn dispatch(&mut self, slot: u32, attempt: usize) -> bool {
        let Some(id) = self.context(self.cpu.register(0)) else {
            self.note(format!("slot {slot} called without a live context"));
            self.cpu.set_register(0, 0);
            return true;
        };
        if slot == 117 {
            return self.get_string(id);
        }
        match slot {
            649 => return self.map_buffer(id, false),
            787 => return self.map_buffer(id, true),
            650 => return self.unmap_buffer(id),
            788 => return self.flush_mapping(id),
            652 => return self.buffer_pointer(id),
            _ => {}
        }
        self.statistics.slots += 1;
        let count = self.backend.arity(slot);
        if count < 0 {
            let r1 = self.cpu.register(1);
            let r2 = self.cpu.register(2);
            return self.fail(
                id,
                GL_INVALID_OPERATION,
                format!(
                    "slot {slot} has no OpenGL ES 2 call, r1 {r1:08x} r2 {r2:08x}"
                ),
            );
        }
        let Some(words) = self.memory.arguments(&mut self.cpu, count as isize) else {
            return self.fail(
                id,
                GL_INVALID_OPERATION,
                format!("slot {slot} arguments are unreadable"),
            );
        };
        let mut result = 0u32;
        let started = Instant::now();
        let status = self
            .memory
            .execute(&mut self.cpu, id, slot, &words, &mut self.backend, &mut result);
        self.spent.execute_ns = self
            .spent
            .execute_ns
            .saturating_add(started.elapsed().as_nanos() as u64);
        if status == 0 {
            self.track_textures(id, slot, &words);
        }
        if status == 0
            && slot == 5
            && words.first() == Some(&GL_TEXTURE_2D)
            && words.get(1).is_some()
        {
            self.refresh_surface(id, words[1]);
        }
        if status == -9 && attempt == 0 {
            if let Some((address, count)) = self.memory.blocked_read {
                if self.routines_matches() {
                    if let Some(bytes) = self.fetch(address, count as usize) {
                        self.memory.stage(address, bytes);
                        return self.dispatch(slot, 1);
                    }
                }
            }
        }
        if status != 0 {
            self.statistics.failures += 1;
            let joined = words
                .iter()
                .map(|word| format!("{word:08x}"))
                .collect::<Vec<_>>()
                .join(" ");
            self.fail(
                id,
                GL_INVALID_OPERATION,
                format!("slot {slot} failed with {status}, words {joined}"),
            );
        }
        let value = if status == 0 { result } else { 0 };
        self.cpu.set_register(0, value);
        true
    }

    fn texture_key(id: u32, texture: u32) -> u64 {
        (u64::from(id) << 32) | u64::from(texture)
    }

    fn map_buffer(&mut self, id: u32, range: bool) -> bool {
        self.statistics.slots += 1;
        let Some(words) = self.memory.arguments(&mut self.cpu, if range { 4 } else { 2 }) else {
            return self.fail(
                id,
                GL_INVALID_OPERATION,
                "buffer map arguments are unreadable",
            );
        };
        if !self.routines_matches() {
            return self.fail(
                id,
                GL_INVALID_OPERATION,
                "buffer map arguments are unreadable",
            );
        }
        let key = Self::texture_key(id, words[0]);
        let mut size = 0u32;
        let size_status = self.memory.execute(
            &mut self.cpu,
            id,
            649,
            &[words[0], 0],
            &mut self.backend,
            &mut size,
        );
        if size_status != 0 {
            self.statistics.failures += 1;
            let error = if size_status == -3 {
                GL_OUT_OF_MEMORY
            } else {
                GL_INVALID_OPERATION
            };
            return self.fail(id, error, format!("buffer map failed with {size_status}"));
        }
        if size == 0 {
            return self.finish(0);
        }
        let offset = if range { words[1] } else { 0 };
        let length = if range { words[2] } else { size };
        let access = if range { words[3] } else { MAP_WRITE };
        if !range && words[1] != GL_WRITE_ONLY_OES {
            return self.fail(
                id,
                GL_INVALID_ENUM,
                format!("glMapBufferOES access {:x} is not write only", words[1]),
            );
        }
        if length == 0
            || u64::from(offset) + u64::from(length) > u64::from(size)
            || access & !MAP_ACCESS_MASK != 0
            || access & (MAP_READ | MAP_WRITE) == 0
        {
            return self.fail(
                id,
                GL_INVALID_VALUE,
                "glMapBufferRangeEXT range or access is invalid",
            );
        }
        if self.mapped_buffers.contains_key(&key) {
            return self.fail(
                id,
                GL_INVALID_OPERATION,
                "a buffer that is already mapped cannot be mapped",
            );
        }
        let malloc = self.routines.malloc | 1;
        let Some(pointer) = self.ios_call.call(&mut self.cpu, malloc, &[length]) else {
            return false;
        };
        if pointer == 0 {
            return self.fail(
                id,
                GL_OUT_OF_MEMORY,
                format!("ios malloc failed for a mapped buffer of {length} bytes"),
            );
        }
        let memset = self.routines.memset;
        if self
            .ios_call
            .call(&mut self.cpu, memset, &[pointer, 0, length])
            .is_none()
        {
            return false;
        }
        self.mapped_buffers.insert(
            key,
            Mapping {
                pointer,
                offset,
                length,
                access,
            },
        );
        let preserve = access & (MAP_INVALIDATE_RANGE | MAP_INVALIDATE_BUFFER) == 0;
        if preserve {
            let mut unused = 0u32;
            let read = self.memory.execute(
                &mut self.cpu,
                id,
                648,
                &[words[0], offset, length, pointer],
                &mut self.backend,
                &mut unused,
            );
            if read != 0 {
                self.note(format!(
                    "mapped buffer keeps zeros, reading its bytes failed with {read}"
                ));
            }
        }
        self.finish(pointer)
    }

    fn unmap_buffer(&mut self, id: u32) -> bool {
        self.statistics.slots += 1;
        let Some(words) = self.memory.arguments(&mut self.cpu, 1) else {
            return self.fail(
                id,
                GL_INVALID_OPERATION,
                "glUnmapBufferOES arguments are unreadable",
            );
        };
        if !self.routines_matches() {
            return self.fail(
                id,
                GL_INVALID_OPERATION,
                "glUnmapBufferOES arguments are unreadable",
            );
        }
        let key = Self::texture_key(id, words[0]);
        let Some(mapping) = self.mapped_buffers.remove(&key) else {
            return self.fail(
                id,
                GL_INVALID_OPERATION,
                "glUnmapBufferOES on a buffer that is not mapped",
            );
        };
        let wrote = mapping.access & MAP_WRITE != 0 && mapping.access & MAP_FLUSH_EXPLICIT == 0;
        let uploaded = if wrote {
            self.upload_mapping(id, words[0], mapping, 0, mapping.length, 0)
        } else {
            true
        };
        let free = self.routines.free | 1;
        if self
            .ios_call
            .call(&mut self.cpu, free, &[mapping.pointer])
            .is_none()
        {
            return false;
        }
        self.finish(if uploaded { 1 } else { 0 })
    }

    fn flush_mapping(&mut self, id: u32) -> bool {
        self.statistics.slots += 1;
        let Some(words) = self.memory.arguments(&mut self.cpu, 3) else {
            return self.fail(
                id,
                GL_INVALID_OPERATION,
                "glFlushMappedBufferRangeEXT on a buffer that is not mapped",
            );
        };
        let Some(mapping) = self
            .mapped_buffers
            .get(&Self::texture_key(id, words[0]))
            .copied()
        else {
            return self.fail(
                id,
                GL_INVALID_OPERATION,
                "glFlushMappedBufferRangeEXT on a buffer that is not mapped",
            );
        };
        if mapping.access & MAP_FLUSH_EXPLICIT == 0 {
            return self.fail(
                id,
                GL_INVALID_OPERATION,
                "glFlushMappedBufferRangeEXT range is not flushable",
            );
        }
        if u64::from(words[1]) + u64::from(words[2]) > u64::from(mapping.length) {
            return self.fail(
                id,
                GL_INVALID_VALUE,
                "glFlushMappedBufferRangeEXT range is not flushable",
            );
        }
        let _ = self.upload_mapping(id, words[0], mapping, words[1], words[2], 0);
        self.finish(0)
    }

    fn buffer_pointer(&mut self, id: u32) -> bool {
        self.statistics.slots += 1;
        let Some(words) = self.memory.arguments(&mut self.cpu, 3) else {
            return self.fail(
                id,
                GL_INVALID_ENUM,
                "glGetBufferPointervOES asks for something other than the map pointer",
            );
        };
        if words[1] != BUFFER_MAP_POINTER || words[2] == 0 {
            return self.fail(
                id,
                GL_INVALID_ENUM,
                "glGetBufferPointervOES asks for something other than the map pointer",
            );
        }
        let pointer = self
            .mapped_buffers
            .get(&Self::texture_key(id, words[0]))
            .map(|mapping| mapping.pointer)
            .unwrap_or(0);
        let ok = self.write_to_guest(words[2], &Self::little_endian(pointer));
        if !ok {
            return self.fail(
                id,
                GL_INVALID_OPERATION,
                "glGetBufferPointervOES result is not writable",
            );
        }
        self.finish(0)
    }

    fn upload_mapping(
        &mut self,
        id: u32,
        target: u32,
        mapping: Mapping,
        from: u32,
        length: u32,
        attempt: usize,
    ) -> bool {
        let mut unused = 0u32;
        let status = self.memory.execute(
            &mut self.cpu,
            id,
            647,
            &[
                target,
                mapping.offset + from,
                length,
                mapping.pointer + from,
            ],
            &mut self.backend,
            &mut unused,
        );
        if status == -9 && attempt == 0 {
            if let Some((address, count)) = self.memory.blocked_read {
                if let Some(bytes) = self.fetch(address, count as usize) {
                    self.memory.stage(address, bytes);
                    return self.upload_mapping(id, target, mapping, from, length, 1);
                }
            }
        }
        if status != 0 {
            self.statistics.failures += 1;
            self.note(format!("buffer unmap upload failed with {status}"));
            let _ = self.backend.error(id, GL_INVALID_OPERATION);
        }
        status == 0
    }

    fn track_textures(&mut self, id: u32, slot: u32, words: &[u32]) {
        match slot {
            342 => {
                if !words.is_empty() {
                    self.active_unit.insert(id, words[0].wrapping_sub(0x84C0));
                }
            }
            5 if !words.is_empty() && words[0] == GL_TEXTURE_2D => {
                let unit = self.active_unit.get(&id).copied().unwrap_or(0);
                if words.len() > 1 {
                    self.bound_textures
                        .insert((u64::from(id) << 32) | u64::from(unit), words[1]);
                }
            }
            672 if words.len() > 1 => {
                if words[0] == 0x8D40 || words[0] == 0x8CA9 {
                    self.draw_framebuffer.insert(id, words[1]);
                }
                if words[0] == 0x8D40 || words[0] == 0x8CA8 {
                    self.read_framebuffer.insert(id, words[1]);
                }
            }
            679 if words.len() > 1 && words[1] == 0x8CE0 => {
                let framebuffer = if words[0] == 0x8CA8 {
                    self.read_framebuffer.get(&id).copied().unwrap_or(0)
                } else {
                    self.draw_framebuffer.get(&id).copied().unwrap_or(0)
                };
                self.framebuffer_surfaces
                    .remove(&Self::texture_key(id, framebuffer));
            }
            677 if words.len() > 4 && words[1] == 0x8CE0 => {
                let bound = if words[0] == 0x8CA8 {
                    self.read_framebuffer.get(&id).copied().unwrap_or(0)
                } else {
                    self.draw_framebuffer.get(&id).copied().unwrap_or(0)
                };
                let framebuffer = Self::texture_key(id, bound);
                self.framebuffer_surfaces.remove(&framebuffer);
                if words[2] == GL_TEXTURE_2D && words[4] == 0 {
                    let texture_key = Self::texture_key(id, words[3]);
                    let key = self
                        .aliases
                        .get(&texture_key)
                        .map(|alias| alias.info.key)
                        .or_else(|| self.bound_surfaces.get(&texture_key).copied());
                    if let Some(key) = key {
                        self.framebuffer_surfaces.insert(framebuffer, key);
                        if let Some(image) = self.images.get_mut(&key) {
                            image.gpu_target = true;
                            image.renderer = Some(id);
                        }
                        self.aliases.retain(|_, alias| alias.info.key != key);
                    }
                }
            }
            65 | 67 | 405 | 10 => {
                let is_draw = slot != 10 || (words.first().is_some_and(|w| w & 0x4000 != 0));
                if is_draw {
                    let framebuffer = self.draw_framebuffer.get(&id).copied().unwrap_or(0);
                    if let Some(key) = self
                        .framebuffer_surfaces
                        .get(&Self::texture_key(id, framebuffer))
                        .copied()
                    {
                        if let Some(image) = self.images.get_mut(&key) {
                            image.renderer = Some(id);
                            image.gpu_newer = true;
                        }
                    }
                }
            }
            673 if words.len() > 1 && words[0] <= 4096 => {
                if let Some(names) = Self::words(&mut self.cpu, words[1], words[0] as usize) {
                    for name in names {
                        self.framebuffer_surfaces
                            .remove(&Self::texture_key(id, name));
                        if self.draw_framebuffer.get(&id).copied() == Some(name) {
                            self.draw_framebuffer.insert(id, 0);
                        }
                        if self.read_framebuffer.get(&id).copied() == Some(name) {
                            self.read_framebuffer.insert(id, 0);
                        }
                    }
                }
            }
            301 if !words.is_empty() && words[0] == GL_TEXTURE_2D => {
                let unit = self.active_unit.get(&id).copied().unwrap_or(0);
                if let Some(texture) = self
                    .bound_textures
                    .get(&((u64::from(id) << 32) | u64::from(unit)))
                    .copied()
                {
                    self.aliases.remove(&Self::texture_key(id, texture));
                    self.bound_surfaces.remove(&Self::texture_key(id, texture));
                }
            }
            59 if words.len() > 1 && words[0] <= 4096 => {
                if let Some(names) = Self::words(&mut self.cpu, words[1], words[0] as usize) {
                    for name in names {
                        self.aliases.remove(&Self::texture_key(id, name));
                        self.bound_surfaces.remove(&Self::texture_key(id, name));
                    }
                }
            }
            _ => {}
        }
    }

    fn record_alias(&mut self, info: SurfaceInfo, id: u32) {
        let unit = self.active_unit.get(&id).copied().unwrap_or(0);
        let Some(texture) = self
            .bound_textures
            .get(&((u64::from(id) << 32) | u64::from(unit)))
            .copied()
        else {
            return;
        };
        let texture_key = Self::texture_key(id, texture);
        self.bound_surfaces.insert(texture_key, info.key);
        if self.images.get(&info.key).is_some_and(|image| image.gpu_target) {
            return;
        }
        self.aliases.insert(
            texture_key,
            Alias {
                info,
                process: self.cpu.context_id() & 0xFF,
                checked_at: -1,
            },
        );
    }

    fn refresh_surface(&mut self, id: u32, texture: u32) {
        let key = Self::texture_key(id, texture);
        let process = self.cpu.context_id() & 0xFF;
        let Some(mut alias) = self.aliases.get(&key).copied() else {
            return;
        };
        if alias.checked_at == self.statistics.presents as i64
            || alias.process != process
        {
            return;
        }
        let Some(known) = self.images.get(&alias.info.key).copied() else {
            return;
        };
        if known.process != alias.process || known.fingerprint == 0 || known.gpu_target {
            return;
        }
        alias.checked_at = self.statistics.presents as i64;
        self.aliases.insert(key, alias);
        let info = alias.info;
        let fingerprint = self.fingerprint_info(&info);
        if fingerprint == 0 || fingerprint == known.fingerprint {
            return;
        }
        let mut pixels = vec![0u8; info.length];
        self.cpu.begin();
        if !self.copy_pages(info.base, &mut pixels) {
            return;
        }
        self.statistics.refreshes += 1;
        let status = self.upload_image(&info, id, &pixels);
        if status != 0 {
            self.note(format!(
                "refresh of IOSurface {} failed with {status}",
                info.key
            ));
            return;
        }
        self.images.insert(
            info.key,
            Uploaded {
                context: id,
                seed: known.seed,
                process: alias.process,
                fingerprint,
                gpu_target: false,
                rendered: false,
                renderer: None,
                gpu_newer: false,
            },
        );
    }

    fn get_string(&mut self, id: u32) -> bool {
        let name = self.memory.arguments(&mut self.cpu, 1).map(|w| w[0]);
        let pool = self.pools.get(&id).copied();
        let (Some(name), Some(pool)) = (name, pool) else {
            let requested = name.unwrap_or(0);
            return self.fail(
                id,
                GL_INVALID_ENUM,
                format!("glGetString with unknown name {requested:x}"),
            );
        };
        let Some(entry) = STRINGS.iter().find(|(entry_name, _, _)| *entry_name == name) else {
            return self.fail(
                id,
                GL_INVALID_ENUM,
                format!("glGetString with unknown name {name:x}"),
            );
        };
        self.cpu.set_register(0, pool + entry.1);
        true
    }

    // ---- IOSurface description, upload, readback ------------------------------

    fn describe_surface(&mut self, values: u32) -> Option<SurfaceInfo> {
        let Some(w) = self.words_at(values, 9) else {
            self.note("IOSurface texture description does not match its client: []");
            return None;
        };
        let process = self.cpu.context_id() & 0xFF;
        let Some(object) = self.surfaces.get(&process).copied() else {
            self.note(format!(
                "IOSurface texture description does not match its client: {w:?}"
            ));
            return None;
        };
        let Some(handle) = self.words_at(object + 8, 1) else {
            self.note(format!(
                "IOSurface texture description does not match its client: {w:?}"
            ));
            return None;
        };
        let Some(client) = self.surface_client(handle[0]) else {
            self.note(format!(
                "IOSurface texture description does not match its client: {w:?}"
            ));
            return None;
        };
        if w[1] != GL_TEXTURE_2D || client[6] != w[0] || w[3] == 0 || w[4] == 0 {
            self.note(format!(
                "IOSurface texture description does not match its client: {w:?}"
            ));
            return None;
        }
        if client[12] == 0x34323076 || client[12] == 0x34323066 {
            return self.describe_plane(&w, &client, handle[0]);
        }
        if w[7] != 0 || client[8] != w[3] || client[9] != w[4] {
            self.note(format!(
                "IOSurface texture format is not supported: {w:?}, client {client:?}"
            ));
            return None;
        }
        let Some(layout) = SURFACE_LAYOUTS.iter().find(|layout| {
            layout.internal_formats.contains(&w[2])
                && layout.format == w[5]
                && layout.types.contains(&w[6])
                && layout.fourcc == client[12]
                && client[16] & layout.element_mask == layout.element
        }) else {
            self.note(format!(
                "IOSurface texture format is not supported: {w:?}, client {client:?}"
            ));
            return None;
        };
        if u64::from(w[3]) * layout.bytes as u64 > u64::from(client[10])
            || u64::from(w[3]) * u64::from(w[4]) > 16 << 20
        {
            self.note(format!(
                "IOSurface texture format is not supported: {w:?}, client {client:?}"
            ));
            return None;
        }
        let packed422 = layout.format == 0x8A1F || layout.format == 0x85B9;
        if packed422 && w[3] % 2 != 0 {
            self.note(format!("IOSurface 422 texture has an odd width: {w:?}"));
            return None;
        }
        let format = layout.image;
        let pixel_bytes = layout.bytes;
        let length =
            (client[10] as usize) * ((w[4] - 1) as usize) + (w[3] as usize) * pixel_bytes;
        if length > 64 << 20
            || u64::from(client[2]) + u64::from(client[11]) + length as u64 > (1u64 << 32)
            || client[4] > u32::MAX - 8
        {
            self.note(format!(
                "IOSurface {} exceeds the host pixel range",
                w[0]
            ));
            return None;
        }
        Some(SurfaceInfo {
            key: u64::from(w[0]),
            width: w[3],
            height: w[4],
            row_bytes: client[10],
            base: client[2] + client[11],
            seed_address: client[4] + 8,
            client: handle[0],
            length,
            format,
            needs_map: client[2] == 0,
        })
    }

    fn describe_plane(&mut self, w: &[u32], client: &[u32], pointer: u32) -> Option<SurfaceInfo> {
        let Some(profile) = self.firmware.surface_planes() else {
            self.note("IOSurface plane table is unreadable or has an invalid plane count");
            return None;
        };
        if w[7] >= 2 || w[6] != 0x1401 {
            self.note("IOSurface plane table is unreadable or has an invalid plane count");
            return None;
        }
        if !(1..=4096).contains(&client[8]) || !(1..=4096).contains(&client[9]) {
            self.note("IOSurface plane table is unreadable or has an invalid plane count");
            return None;
        }
        if u64::from(pointer) + u64::from(profile.1) + 80 > (1u64 << 32) {
            self.note("IOSurface plane table is unreadable or has an invalid plane count");
            return None;
        }
        if self.words_at(pointer + profile.0, 1)?[0] != 2 {
            self.note("IOSurface plane table is unreadable or has an invalid plane count");
            return None;
        }
        let Some(allocation) = self.words_at(pointer + profile.2, 1) else {
            self.note("IOSurface plane table is unreadable or has an invalid plane count");
            return None;
        };
        let plane = self.words_at(pointer + profile.1 + w[7] * 40, 10)?;
        let chroma = w[7] == 1;
        let width = if chroma {
            (client[8] + 1) / 2
        } else {
            client[8]
        };
        let height = if chroma {
            (client[9] + 1) / 2
        } else {
            client[9]
        };
        let unit: u32 = if chroma { 2 } else { 1 };
        let image: i32 = match (chroma, w[2], w[5]) {
            (false, 0x1909, 0x1909) => 2,
            (false, 0x1903, 0x1903) | (false, 0x8229, 0x1903) => 6,
            (true, 0x190A, 0x190A) => 4,
            (true, 0x8227, 0x8227) | (true, 0x822B, 0x8227) => 7,
            _ => {
                self.note("IOSurface plane GL format does not match its Y or CbCr channels");
                return None;
            }
        };
        let length = u64::from(plane[4]) * u64::from(height - 1) + u64::from(width) * u64::from(unit);
        if w[3] != width
            || w[4] != height
            || plane[0] != width
            || plane[1] != height
            || plane[6] != (0x0101_0000 | unit)
            || u64::from(width) * u64::from(unit) > u64::from(plane[4])
            || length > 8 << 20
            || u64::from(plane[3]) + length > u64::from(allocation[0])
            || u64::from(client[2]) + u64::from(plane[3]) + length > (1u64 << 32)
            || client[4] > u32::MAX - 8
        {
            self.note("IOSurface plane dimensions, row pitch or byte range are invalid");
            return None;
        }
        let key = (u64::from(w[7] + 1) << 32) | u64::from(client[6]);
        Some(SurfaceInfo {
            key,
            width,
            height,
            row_bytes: plane[4],
            base: client[2] + plane[3],
            seed_address: client[4] + 8,
            client: pointer,
            length: length as usize,
            format: image,
            needs_map: client[2] == 0,
        })
    }

    fn bind_image(&mut self, info: &SurfaceInfo, context: u32, created: &mut u32) -> i32 {
        match info.plane() {
            None => self.backend.image_bind(
                context,
                info.surface_id(),
                info.width,
                info.height,
                created,
            ),
            Some(plane) => self.memory.execute(
                &mut self.cpu,
                context,
                0x10000,
                &[
                    info.surface_id(),
                    plane,
                    info.width,
                    info.height,
                    info.format as u32,
                ],
                &mut self.backend,
                created,
            ),
        }
    }

    fn upload_image(&mut self, info: &SurfaceInfo, context: u32, pixels: &[u8]) -> i32 {
        match info.plane() {
            None => self.backend.image_upload(
                context,
                info.surface_id(),
                pixels,
                info.row_bytes,
                info.width,
                info.height,
                info.format,
            ),
            Some(plane) => {
                self.memory.stage(info.base, pixels.to_vec());
                let mut result = 0u32;
                self.memory.execute(
                    &mut self.cpu,
                    context,
                    0x10001,
                    &[
                        info.surface_id(),
                        plane,
                        info.base,
                        info.row_bytes,
                        info.width,
                        info.height,
                        info.format as u32,
                    ],
                    &mut self.backend,
                    &mut result,
                )
            }
        }
    }

    fn fingerprint_info(&mut self, info: &SurfaceInfo) -> u64 {
        let started = Instant::now();
        let mut hasher = BrightonSurfaceHash::new(info.length);
        let mut done = 0usize;
        let mut cursor = info.base;
        let mut buffer = vec![0u8; 0x1000];
        let mut ok = true;
        while done < info.length {
            let offset = (cursor & 0xFFF) as usize;
            let run = (info.length - done).min(0x1000 - offset);
            if !self.cpu.span(cursor, run, Access::Read)
                || !self.cpu.read(cursor, &mut buffer[..run])
            {
                ok = false;
                break;
            }
            hasher.update(&buffer[..run]);
            done += run;
            cursor = cursor.wrapping_add(run as u32);
        }
        self.spent.hash_ns = self
            .spent
            .hash_ns
            .saturating_add(started.elapsed().as_nanos() as u64);
        if !ok {
            return 0;
        }
        self.statistics.hashed_bytes += info.length as u64;
        hasher.value()
    }

    fn lock_surface(&mut self, info: SurfaceInfo, id: u32, values: u32, attempt: usize) -> bool {
        let (lock_fn, unlock_fn) = match self.firmware.engine {
            Some(engine) => (engine.surface_lock, engine.surface_unlock),
            None => (
                ios3_compositor::SURFACE_LOCK,
                ios3_compositor::SURFACE_UNLOCK,
            ),
        };
        let mut missing = Vec::new();
        for function in [lock_fn, unlock_fn] {
            let address = function.unslid_address.wrapping_add(self.slide);
            match Self::bytes_with_access(
                &mut self.cpu,
                address,
                function.signature.len(),
                Access::Execute,
            ) {
                Some(bytes) => {
                    if bytes != function.signature {
                        self.note(format!(
                            "IOSurface lock code differs from {}",
                            self.firmware.build
                        ));
                        return self.finish(FAILURE);
                    }
                }
                None => missing.push((address, function.signature.len() as u32)),
            }
        }
        if !missing.is_empty() {
            if attempt != 0 || !self.routines_matches() {
                self.note("IOSurface lock code is not readable");
                return self.finish(FAILURE);
            }
            if self.touch(&missing).is_none() {
                return false;
            }
            self.cpu.begin();
            return self.lock_surface(info, id, values, 1);
        }
        let function = lock_fn.unslid_address.wrapping_add(self.slide) | 1;
        let Some(result) = self
            .ios_call
            .call(&mut self.cpu, function, &[info.client, 1, 0])
        else {
            return false;
        };
        if result != 0 {
            self.note(format!(
                "IOSurface {} read lock failed with {result:08x}",
                info.surface_id()
            ));
            return self.finish(FAILURE);
        }
        self.bind_surface(id, values, 0, Some(info.client))
    }

    fn finish_surface(&mut self, result: u32, locked_client: Option<u32>) -> bool {
        let Some(client) = locked_client else {
            return self.finish(result);
        };
        let unlock_fn = match self.firmware.engine {
            Some(engine) => engine.surface_unlock,
            None => ios3_compositor::SURFACE_UNLOCK,
        };
        let function = unlock_fn.unslid_address.wrapping_add(self.slide) | 1;
        let Some(unlocked) = self
            .ios_call
            .call(&mut self.cpu, function, &[client, 1, 0])
        else {
            return false;
        };
        if unlocked != 0 {
            self.note(format!("IOSurface read unlock failed with {unlocked:08x}"));
        }
        self.finish(if unlocked == 0 { result } else { FAILURE })
    }

    fn bind_surface(
        &mut self,
        id: u32,
        values: u32,
        attempt: usize,
        locked_client: Option<u32>,
    ) -> bool {
        self.cpu.begin();
        let Some(info) = self.describe_surface(values) else {
            return self.finish_surface(FAILURE, locked_client);
        };
        if info.needs_map {
            if locked_client.is_some() {
                self.note(format!(
                    "IOSurface {} has no CPU mapping after its read lock",
                    info.key
                ));
                return self.finish_surface(FAILURE, locked_client);
            }
            return self.lock_surface(info, id, values, 0);
        }
        let mut created = 0u32;
        self.statistics.binds += 1;
        let status = self.bind_image(&info, id, &mut created);
        if status != 0 {
            self.note(format!(
                "host image for IOSurface {} failed with {status}",
                info.key
            ));
            return self.finish_surface(FAILURE, locked_client);
        }
        if created != 0 {
            self.images.remove(&info.key);
        }
        if created == 0
            && self
                .images
                .get(&info.key)
                .is_some_and(|image| image.rendered)
        {
            self.record_alias(info, id);
            return self.finish_surface(0, locked_client);
        }
        let seed = self.words_at(info.seed_address, 1).map(|words| words[0]);
        let process = self.cpu.context_id() & 0xFF;
        if created == 0 {
            if let (Some(seed), Some(known)) = (seed, self.images.get(&info.key).copied()) {
                if known.fingerprint != 0
                    && (known.gpu_target
                        || (known.seed == Some(seed) && known.process == process))
                    && self.fingerprint_info(&info) == known.fingerprint
                {
                    self.record_alias(info, id);
                    return self.finish_surface(0, locked_client);
                }
            }
        }
        let pixels_readable = self.readable(info.base, info.length);
        if !pixels_readable && locked_client.is_none() && attempt == 0 {
            return self.lock_surface(info, id, values, 0);
        }
        if attempt == 0 && seed.is_none() {
            if self.touch(&[(info.seed_address, 4)]).is_none() {
                return false;
            }
            return self.bind_surface(id, values, 1, locked_client);
        }
        let context_byte = self.cpu.context_id() & 0xFF;
        let Some(pixels) = self.fetch(info.base, info.length) else {
            self.note(format!(
                "IOSurface {} ({}x{}, row {}, {} bytes) pixels are not readable at {:08x}, context {}, locked {}",
                info.surface_id(),
                info.width,
                info.height,
                info.row_bytes,
                info.length as u32,
                info.base,
                context_byte,
                if locked_client.is_none() { 0 } else { 1 }
            ));
            let gpu_target = self
                .images
                .get(&info.key)
                .map(|image| image.gpu_target)
                .unwrap_or(false);
            let mut uploaded = Uploaded::new(id, None);
            uploaded.gpu_target = gpu_target;
            self.images.insert(info.key, uploaded);
            self.record_alias(info, id);
            return self.finish_surface(0, locked_client);
        };
        self.upload_surface(&info, id, seed, &pixels, locked_client)
    }

    fn upload_surface(
        &mut self,
        info: &SurfaceInfo,
        id: u32,
        seed: Option<u32>,
        pixels: &[u8],
        locked_client: Option<u32>,
    ) -> bool {
        let fingerprint = fingerprint_of_bytes(pixels);
        if let Some(known) = self.images.get(&info.key).copied() {
            if known.gpu_target && known.fingerprint != 0 && known.fingerprint == fingerprint {
                return self.finish_surface(0, locked_client);
            }
        }
        self.statistics.uploads += 1;
        let started = Instant::now();
        let upload_status = self.upload_image(info, id, pixels);
        let elapsed = started.elapsed().as_nanos() as u64;
        self.spent.upload_ns = self.spent.upload_ns.saturating_add(elapsed);
        if upload_status != 0 {
            self.note(format!(
                "upload of IOSurface {} failed with {upload_status}",
                info.key
            ));
            return self.finish_surface(FAILURE, locked_client);
        }
        let gpu_target = self
            .images
            .get(&info.key)
            .map(|image| image.gpu_target)
            .unwrap_or(false);
        let process = self.cpu.context_id() & 0xFF;
        self.images.insert(
            info.key,
            Uploaded {
                context: id,
                seed,
                process,
                fingerprint,
                gpu_target,
                rendered: false,
                renderer: None,
                gpu_newer: false,
            },
        );
        self.record_alias(*info, id);
        self.finish_surface(0, locked_client)
    }

    pub fn read_back(&mut self) -> bool {
        let client = self.cpu.register(0);
        let process = self.cpu.context_id() & 0xFF;
        if let Some((resuming_process, resuming_client)) = self.resuming_lock {
            if resuming_process == process && resuming_client == client {
                self.resuming_lock = None;
                return false;
            }
        }
        if self.cpu.register(14) & !1 != self.ios_call.return_address() {
            return false;
        }
        if client == 0 {
            return false;
        }
        let Some(c) = self.surface_client(client) else {
            return false;
        };
        let lock_fn = match self.firmware.engine {
            Some(engine) => engine.surface_lock,
            None => ios3_compositor::SURFACE_LOCK,
        };
        let lock_function = lock_fn.unslid_address.wrapping_add(self.slide) | 1;
        if c[12] == 0x34323076 || c[12] == 0x34323066 {
            let has_plane = (0..2).any(|plane| {
                let key = (u64::from(plane as u32 + 1) << 32) | u64::from(c[6]);
                self.images
                    .get(&key)
                    .is_some_and(|known| known.gpu_newer && known.renderer.is_some())
            });
            if !has_plane {
                return false;
            }
            self.resuming_lock = Some((process, client));
            let values = [
                self.cpu.register(0),
                self.cpu.register(1),
                self.cpu.register(2),
            ];
            let Some(locked) = self.ios_call.call(&mut self.cpu, lock_function, &values) else {
                return false;
            };
            self.resuming_lock = None;
            if locked != 0 {
                return self.finish(locked);
            }
            return match self.copy_back_planes(client, 0) {
                Some(success) => self.finish(if success { locked } else { FAILURE }),
                None => false,
            };
        }
        let conditions = match self.images.get(&u64::from(c[6])) {
            Some(known) => {
                known.gpu_target
                    && known.gpu_newer
                    && (self.firmware.build == "7C145" || !known.rendered)
                    && known.renderer.is_some()
            }
            None => false,
        };
        let format_ok = (c[12] == PIXEL_FORMAT_BGRA && c[16] & 0xFFFF == 4)
            || (self.firmware.build == "7C145"
                && c[12] == SURFACE_FORMAT_565
                && c[16] & 0xFFFF == 2);
        if !conditions || !format_ok {
            return false;
        }
        self.resuming_lock = Some((process, client));
        let values = [
            self.cpu.register(0),
            self.cpu.register(1),
            self.cpu.register(2),
        ];
        let Some(locked) = self.ios_call.call(&mut self.cpu, lock_function, &values) else {
            return false;
        };
        self.resuming_lock = None;
        if locked != 0 {
            return self.finish(locked);
        }
        if !self.copy_back(client) {
            return false;
        }
        self.finish(locked)
    }

    fn copy_back_planes(&mut self, client: u32, plane: u32) -> Option<bool> {
        if plane >= 2 {
            return Some(true);
        }
        self.cpu.begin();
        let Some(c) = self.surface_client(client) else {
            return Some(false);
        };
        if !(1..=4096).contains(&c[8]) || !(1..=4096).contains(&c[9]) {
            return Some(false);
        }
        let key = (u64::from(plane + 1) << 32) | u64::from(c[6]);
        let renderer = match self.images.get(&key).copied() {
            Some(known) if known.gpu_newer => known.renderer,
            _ => None,
        };
        let Some(renderer) = renderer else {
            return self.copy_back_planes(client, plane + 1);
        };
        let width = if plane == 0 {
            c[8]
        } else {
            (c[8] + 1) / 2
        };
        let height = if plane == 0 {
            c[9]
        } else {
            (c[9] + 1) / 2
        };
        let format: u32 = if plane == 0 { 0x1903 } else { 0x8227 };
        let w = [
            GL_TEXTURE_2D,
            0,
            format,
            width,
            height,
            format,
            0x1401,
            plane,
        ];
        let Some(info) = self.describe_plane(&w, &c, client) else {
            return Some(false);
        };
        if info.base == 0 {
            return Some(false);
        }
        let row = (width as usize) * if plane == 0 { 1 } else { 2 };
        let length = (info.row_bytes as usize) * (height as usize - 1) + row;
        let args = [
            info.surface_id(),
            plane,
            info.base,
            info.row_bytes,
            width,
            height,
            info.format as u32,
        ];
        let (status, pixels) = self.memory.capture(
            &mut self.cpu,
            renderer,
            0x10002,
            &args,
            info.base,
            length,
            &mut self.backend,
        );
        if status != 0 {
            self.note(format!(
                "IOSurface {} plane {plane} read back failed with {status}",
                info.surface_id()
            ));
            return Some(false);
        }
        self.statistics.readbacks += 1;
        let stored = self.store_plane_rows(
            &pixels,
            info.base,
            info.row_bytes as usize,
            row,
            height as usize,
        );
        if !stored {
            self.note(format!(
                "IOSurface {} plane {plane} has unwritable pages",
                info.surface_id()
            ));
            return Some(false);
        }
        if let Some(known) = self.images.get_mut(&key) {
            known.gpu_newer = false;
        }
        self.copy_back_planes(client, plane + 1)
    }

    fn store_plane_rows(
        &mut self,
        bytes: &[u8],
        address: u32,
        stride: usize,
        row: usize,
        height: usize,
    ) -> bool {
        if stride == row {
            return self.store(bytes, address);
        }
        for y in 0..height {
            let offset = y * stride;
            if offset + row > bytes.len() {
                return false;
            }
            if !self.store(&bytes[offset..offset + row], address.wrapping_add(offset as u32)) {
                return false;
            }
        }
        true
    }

    fn copy_back(&mut self, client: u32) -> bool {
        self.cpu.begin();
        let Some(c) = self.surface_client(client) else {
            return true;
        };
        let renderer = self
            .images
            .get(&u64::from(c[6]))
            .and_then(|known| known.renderer);
        if c[2] == 0
            || renderer.is_none()
            || !(1..=4096).contains(&c[8])
            || !(1..=4096).contains(&c[9])
        {
            return true;
        }
        let renderer = renderer.unwrap();
        let key = c[6];
        let width = c[8];
        let height = c[9];
        let row_bytes = c[10];
        let rgb565 = self.firmware.build == "7C145" && c[12] == SURFACE_FORMAT_565;
        let unit: u32 = if rgb565 { 2 } else { 4 };
        if row_bytes < width * unit || row_bytes % unit != 0 {
            return true;
        }
        let length =
            (row_bytes as usize) * (height as usize - 1) + (width as usize) * (unit as usize);
        let capacity = (row_bytes as usize) * (height as usize);
        if capacity > 64 << 20
            || u64::from(c[2]) + u64::from(c[11]) + length as u64 > (1u64 << 32)
        {
            self.note(format!(
                "read back of IOSurface {key} exceeds the host pixel range"
            ));
            return true;
        }
        let host_stride = if rgb565 { width * 4 } else { row_bytes };
        let mut pixels = vec![0u8; (host_stride as usize) * (height as usize)];
        let status = self.backend.image_read(
            renderer,
            key,
            &mut pixels,
            host_stride,
            width,
            height,
            1,
        );
        if status != 0 {
            self.note(format!("read back of IOSurface {key} failed with {status}"));
            return true;
        }
        if rgb565 {
            let mut converted = vec![0u8; capacity];
            for y in 0..height as usize {
                for x in 0..width as usize {
                    let source = y * host_stride as usize + x * 4;
                    let value = ((u16::from(pixels[source + 2]) >> 3) << 11)
                        | ((u16::from(pixels[source + 1]) >> 2) << 5)
                        | (u16::from(pixels[source]) >> 3);
                    let offset = y * row_bytes as usize + x * 2;
                    converted[offset] = value as u8;
                    converted[offset + 1] = (value >> 8) as u8;
                }
            }
            pixels = converted;
        }
        self.statistics.readbacks += 1;
        pixels.truncate(length);
        let stored = self.store(&pixels, c[2].wrapping_add(c[11]));
        if stored {
            if let Some(known) = self.images.get_mut(&u64::from(key)) {
                known.gpu_newer = false;
            }
        } else {
            self.note(format!(
                "IOSurface {key} has pages the ios could not map for the read back"
            ));
        }
        true
    }

    // ---- EAGL drawable / view hooks -------------------------------------------

    fn window_function(&mut self, window: u32, index: usize) -> Option<u32> {
        let word = self.words_at(window.wrapping_add((index * 4) as u32), 1)?[0];
        if word & 1 == 1 {
            Some(word)
        } else {
            None
        }
    }

    fn fail_drawable(&mut self, window: u32, detach: u32) -> bool {
        if self
            .ios_call
            .call(&mut self.cpu, detach, &[window])
            .is_none()
        {
            return false;
        }
        self.finish(0)
    }

    fn detach_view_finish(&mut self, id: u32, result: u32) -> bool {
        let Some(drawable) = self.drawables.remove(&id) else {
            return self.finish(result);
        };
        let status = self.backend.drawable(id, DRAWABLE_DETACH, 0, 0, 0);
        if status != 0 {
            self.note(format!(
                "host drawable of context {id} cannot be dropped: {status}"
            ));
        }
        let Some(detach) = self.window_function(drawable.window, WINDOW_DETACH) else {
            return self.finish(result);
        };
        if self
            .ios_call
            .call(&mut self.cpu, detach, &[drawable.window])
            .is_none()
        {
            return false;
        }
        self.finish(result)
    }

    fn drawable_surface(&mut self, surface: u32, flags: u32) -> Option<(u32, u32, u32)> {
        self.cpu.begin();
        let handle = self.words_at(surface + 8, 1)?;
        let client = self.surface_client(handle[0])?;
        if client[12] != PIXEL_FORMAT_BGRA
            || client[16] & 0xFFFF != 4
            || client[6] == 0
            || client[8] == 0
            || client[9] == 0
        {
            self.note("EAGL drawable surface is not a BGRA IOSurface");
            return None;
        }
        if flags & 4 != 0 {
            self.note(format!(
                "EAGL drawable flags {flags:x} ask for a rotated buffer, not provided"
            ));
            return None;
        }
        Some((client[6], client[8], client[9]))
    }

    fn attach_drawable(
        &mut self,
        id: u32,
        window: u32,
        surface: u32,
        flags: u32,
        format: u32,
    ) -> bool {
        let Some((key, width, height)) = self.drawable_surface(surface, flags) else {
            return false;
        };
        let operation = if format == GL_RENDERBUFFER_RGB565 {
            DRAWABLE_ATTACH_RGB565
        } else {
            DRAWABLE_ATTACH
        };
        let status = self.backend.drawable(id, operation, key, width, height);
        if status != 0 {
            self.note(format!(
                "host drawable for IOSurface {key} failed with {status}"
            ));
            return false;
        }
        self.drawables.insert(
            id,
            Drawable {
                window,
                surface,
                key,
                width,
                height,
                flags,
            },
        );
        self.mark_rendered(id, key);
        true
    }

    fn advance_drawable(&mut self, id: u32, surface: u32) -> bool {
        let Some(drawable) = self.drawables.get(&id).copied() else {
            self.note("the next buffer of the EAGL window changed size");
            return false;
        };
        let Some((key, width, height)) = self.drawable_surface(surface, drawable.flags) else {
            self.note("the next buffer of the EAGL window changed size");
            return false;
        };
        if width != drawable.width || height != drawable.height {
            self.note("the next buffer of the EAGL window changed size");
            return false;
        }
        let updated = Drawable {
            surface,
            key,
            ..drawable
        };
        self.drawables.insert(id, updated);
        self.mark_rendered(id, key);
        true
    }

    fn mark_rendered(&mut self, id: u32, key: u32) {
        self.images.insert(
            u64::from(key),
            Uploaded {
                context: id,
                seed: None,
                process: 0,
                fingerprint: 0,
                gpu_target: true,
                rendered: true,
                renderer: None,
                gpu_newer: false,
            },
        );
    }

    pub fn bind_view(&mut self) -> bool {
        self.cpu.begin();
        let window = self.cpu.register(1);
        let format = self.cpu.register(3);
        let Some(id) = self.context(self.cpu.register(0)) else {
            self.note("gliBindViewES without a live context");
            return self.finish(0);
        };
        let has_pool = self.pools.contains_key(&id);
        if !has_pool || !self.routines_matches() {
            self.note("gliBindViewES without a live context");
            return self.finish(0);
        }
        if window == 0 {
            return self.detach_view_finish(id, 1);
        }
        if format != GL_RENDERBUFFER_RGBA8 && format != GL_RENDERBUFFER_RGB565 {
            self.note(format!("gliBindViewES format {format:x} is not provided"));
            return self.finish(0);
        }
        if self.drawables.contains_key(&id) {
            self.note("gliBindViewES window is not usable");
            return self.finish(0);
        }
        let attach = self.window_function(window, WINDOW_ATTACH);
        let begin = self.window_function(window, WINDOW_BEGIN);
        let detach = self.window_function(window, WINDOW_DETACH);
        let version = self.words_at(window, 1).map(|words| words[0]);
        let (Some(attach), Some(begin), Some(detach), Some(version)) =
            (attach, begin, detach, version)
        else {
            self.note("gliBindViewES window is not usable");
            return self.finish(0);
        };
        let properties = if version >= 2 {
            self.window_function(window, WINDOW_PROPERTIES)
        } else {
            None
        };
        if version >= 2 && properties.is_none() {
            self.note("gliBindViewES window has no properties function");
            return self.finish(0);
        }
        let Some(pool) = self.pools.get(&id).copied() else {
            self.note("gliBindViewES without a live context");
            return self.finish(0);
        };
        let record = pool + RECORD_OFFSET;
        let Some(accepted) = self
            .ios_call
            .call(&mut self.cpu, attach, &[window, PIXEL_FORMAT_BGRA, record])
        else {
            return false;
        };
        if accepted != 1 {
            self.note("native window refused the BGRA format");
            return self.finish(0);
        }
        let flags = if let Some(properties) = properties {
            let Some(flags) = self
                .ios_call
                .call(&mut self.cpu, properties, &[window])
            else {
                return false;
            };
            flags & !8
        } else {
            0
        };
        let Some(surface) = self.ios_call.call(&mut self.cpu, begin, &[window]) else {
            return false;
        };
        if surface == 0 {
            self.note("native window has no buffer");
            return self.fail_drawable(window, detach);
        }
        if self.attach_drawable(id, window, surface, flags, format) {
            self.finish(1)
        } else {
            self.fail_drawable(window, detach)
        }
    }

    pub fn present_view(&mut self) -> bool {
        self.cpu.begin();
        let Some(id) = self.context(self.cpu.register(0)) else {
            self.note("gliPresentViewES without a bound drawable");
            return self.finish(0);
        };
        let Some(drawable) = self.drawables.get(&id).copied() else {
            self.note("gliPresentViewES without a bound drawable");
            return self.finish(0);
        };
        if !self.routines_matches() {
            self.note("gliPresentViewES without a bound drawable");
            return self.finish(0);
        }
        let swap = self.window_function(drawable.window, WINDOW_SWAP);
        let begin = self.window_function(drawable.window, WINDOW_BEGIN);
        let (Some(swap), Some(begin)) = (swap, begin) else {
            self.note("gliPresentViewES without a bound drawable");
            return self.finish(0);
        };
        self.statistics.presents += 1;
        self.statistics.game_presents += 1;
        let status = self.backend.drawable(
            id,
            DRAWABLE_PRESENT,
            drawable.key,
            drawable.width,
            drawable.height,
        );
        if status != 0 {
            self.statistics.failures += 1;
            self.note(format!(
                "host present of IOSurface {} failed with {status}",
                drawable.key
            ));
            return self.finish(0);
        }
        self.latest_presented = Some(PresentedFrame {
            context: id,
            key: drawable.key,
            width: drawable.width,
            height: drawable.height,
        });
        let window = drawable.window;
        let Some(swapped) = self
            .ios_call
            .call(&mut self.cpu, swap, &[window, 1])
        else {
            return false;
        };
        if swapped != 1 {
            self.statistics.window_failures += 1;
            self.note(format!("native window swap failed with {swapped}"));
            return self.finish(0);
        }
        let Some(surface) = self.ios_call.call(&mut self.cpu, begin, &[window]) else {
            return false;
        };
        if surface == 0 || !self.advance_drawable(id, surface) {
            self.statistics.window_failures += 1;
            self.note("native window has no next buffer");
            return self.finish(0);
        }
        self.finish(1)
    }

    // ---- swap signalling and compositor presentation --------------------------

    pub fn signal_swap(&mut self) -> bool {
        let object = self.cpu.register(0);
        let framebuffer = self.cpu.register(2);
        let transaction = self.cpu.register(3);
        let sp = self.cpu.register(13);
        let Some(layer) = self.words_at(sp, 1).map(|w| w[0]) else {
            return false;
        };
        let Some(engine) = self.firmware.engine else {
            return false;
        };
        let Some(offset) = self
            .words_at(engine.private_offset.wrapping_add(self.slide), 1)
            .map(|w| w[0])
        else {
            return false;
        };
        if !(4..=64).contains(&offset) || offset & 3 != 0 || object == 0 || object > u32::MAX - offset
        {
            return false;
        }
        let Some(storage) = self.words_at(object + offset, 1).map(|w| w[0]) else {
            return false;
        };
        if storage == 0 || storage > u32::MAX - 0x10 {
            return false;
        }
        let Some(token) = self.words_at(storage.wrapping_add(0x10), 1).map(|w| w[0]) else {
            return false;
        };
        let Some(id) = self.context(token) else {
            return false;
        };
        let address = engine.swap_signal.unslid_address.wrapping_add(self.slide);
        let Some(signature) = Self::bytes_with_access(
            &mut self.cpu,
            address,
            engine.swap_signal.signature.len(),
            Access::Execute,
        ) else {
            if !self.routines_matches() {
                self.note("framebuffer swap signal code is not readable");
                return self.finish(FAILURE);
            }
            if self
                .touch(&[(address, engine.swap_signal.signature.len() as u32)])
                .is_none()
            {
                return false;
            }
            self.cpu.begin();
            return self.signal_swap();
        };
        if signature != engine.swap_signal.signature {
            self.note(format!(
                "framebuffer swap signal differs from {}",
                self.firmware.build
            ));
            return self.finish(FAILURE);
        }
        let mut result = 0u32;
        let status = self.memory.execute(
            &mut self.cpu,
            id,
            89,
            &[],
            &mut self.backend,
            &mut result,
        );
        if status != 0 {
            self.note(format!(
                "finishing framebuffer transaction {transaction} failed with {status}"
            ));
            return self.finish(FAILURE);
        }
        let Some(signaled) = self.ios_call.call(
            &mut self.cpu,
            address | 1,
            &[framebuffer, transaction, layer],
        ) else {
            return false;
        };
        if signaled != 0 {
            self.note(format!(
                "framebuffer transaction {transaction} signal failed with {signaled:08x}"
            ));
        }
        self.cpu.set_register(0, signaled);
        true
    }

    pub fn present(&mut self) -> bool {
        self.cpu.begin();
        let object = self.cpu.register(2);
        if object == 0 {
            return false;
        }
        let Some(handle) = self.words_at(object + 8, 1) else {
            return false;
        };
        let Some(client) = self.surface_client(handle[0]) else {
            return false;
        };
        let key = client[6];
        self.statistics.presents += 1;
        let Some(image) = self.images.get(&u64::from(key)).copied() else {
            return false;
        };
        let context = if self.pools.contains_key(&image.context) {
            image.context
        } else {
            self.pools.keys().min().copied().unwrap_or(0)
        };
        let status = self.backend.image_present(context, key);
        if status != 0 {
            self.statistics.failures += 1;
            self.note(format!("presenting IOSurface {key} failed with {status}"));
        } else {
            self.statistics.shown += 1;
            let width = client[8];
            let height = client[9];
            if width != 0 && height != 0 {
                self.latest_presented = Some(PresentedFrame {
                    context,
                    key,
                    width,
                    height,
                });
            }
            if let Some(callback) = self.did_present.as_mut() {
                callback();
            }
        }
        let now = Instant::now();
        let due = match self.next_report {
            None => true,
            Some(next) => now >= next,
        };
        if due {
            self.next_report = Some(now + Duration::from_secs(5));
            let since = self.spent.since.get_or_insert(now);
            let elapsed = now.duration_since(*since).as_millis() as u64;
            let report = format!(
                "ios gl: {} calls, {} swaps, {} shown, {} binds, {} uploads, {} refreshes, {} failures, surface {}, host ms: execute {} upload {} copy {} of {}",
                self.statistics.slots,
                self.statistics.presents,
                self.statistics.shown,
                self.statistics.binds,
                self.statistics.uploads,
                self.statistics.refreshes,
                self.statistics.failures,
                key,
                self.spent.execute_ns / 1_000_000,
                self.spent.upload_ns / 1_000_000,
                self.spent.fetch_ns / 1_000_000,
                elapsed
            );
            (self.report)(&report);
        }
        false
    }

    // ---- iOS 3 loader / compositor stubs --------------------------------------

    fn ios3_called_by_eagl(&self) -> bool {
        let lr = self.cpu.register(14).wrapping_sub(self.slide);
        IO3_EAGL_RANGE.contains(&lr)
    }

    pub fn ios3_load_bundle(&mut self) -> bool {
        if !self.ios3_called_by_eagl() {
            return false;
        }
        let Some(address) = Some(self.cpu.register(0)) else {
            return false;
        };
        let Some(path) = Self::cstring(&mut self.cpu, address, 512) else {
            return false;
        };
        if !path.contains("GLEngine") {
            return false;
        }
        self.cpu.set_register(0, IO3_HANDLE);
        true
    }

    pub fn ios3_symbol(&mut self) -> bool {
        if !self.ios3_called_by_eagl() || self.cpu.register(0) != IO3_HANDLE {
            return false;
        }
        let address = self.cpu.register(1);
        let name = Self::cstring(&mut self.cpu, address, 64);
        match name.and_then(|name| IO3_NAMES.iter().position(|entry| *entry == name)) {
            Some(index) => {
                self.cpu
                    .set_register(0, (IO3_STUB_BASE + (index as u32) * 4) | 1);
            }
            None => {
                self.cpu.set_register(0, 0);
            }
        }
        true
    }

    pub fn ios3_stub(&mut self, index: usize) -> bool {
        let Some(&name) = IO3_NAMES.get(index) else {
            return false;
        };
        let registers = [
            self.cpu.register(0),
            self.cpu.register(1),
            self.cpu.register(2),
            self.cpu.register(3),
        ];
        match name {
            "gliInitializeLibrary" => self.finish(0),
            "gliGetVersion" => {
                let items = vec![
                    (registers[0], Self::little_endian(2).to_vec()),
                    (registers[1], Self::little_endian(3).to_vec()),
                    (registers[2], Self::little_endian(0x20000).to_vec()),
                ];
                let Some(written) = self.write_items_retry(&items) else {
                    return false;
                };
                self.finish(if written { 1 } else { 0 })
            }
            "gliChoosePixelFormat" => self.ios3_choose_pixel_format(registers[0]),
            "gliDestroyPixelFormat" | "gliDestroyRendererInfo" => self.finish(0),
            "gliCreateContext" => self.create_context(),
            "gliDestroyContext" => self.ios3_destroy(),
            "gliSetInteger" => self.ios3_set_integer(),
            "gliGetInteger" => self.ios3_get_integer(),
            _ => self.unsupported(name),
        }
    }

    fn ios3_choose_pixel_format(&mut self, out: u32) -> bool {
        if out == 0 || !self.routines_matches() {
            return self.finish(FAILURE);
        }
        let malloc = self.routines.malloc | 1;
        let Some(pointer) = self.ios_call.call(&mut self.cpu, malloc, &[64]) else {
            return false;
        };
        if pointer == 0 {
            return self.finish(FAILURE);
        }
        let memset = self.routines.memset;
        if self
            .ios_call
            .call(&mut self.cpu, memset, &[pointer, 0, 64])
            .is_none()
        {
            return false;
        }
        let items = vec![(out, Self::little_endian(pointer).to_vec())];
        let Some(written) = self.write_items_retry(&items) else {
            return false;
        };
        self.finish(if written { 0 } else { FAILURE })
    }

    fn ios3_create_eagl(&mut self) -> Option<u32> {
        let alloc = self.ios_call.call(
            &mut self.cpu,
            ios3_compositor::SELECTOR
                .unslid_address
                .wrapping_add(self.slide)
                | 1,
            &[ios3_compositor::ALLOC_NAME.wrapping_add(self.slide)],
        )?;
        if alloc == 0 {
            return Some(0);
        }
        let object = self.ios_call.call(
            &mut self.cpu,
            ios3_compositor::MESSAGE
                .unslid_address
                .wrapping_add(self.slide)
                | 1,
            &[
                ios3_compositor::EAGL_CLASS.wrapping_add(self.slide),
                alloc,
            ],
        )?;
        if object == 0 {
            return Some(0);
        }
        let initialize = self.ios_call.call(
            &mut self.cpu,
            ios3_compositor::SELECTOR
                .unslid_address
                .wrapping_add(self.slide)
                | 1,
            &[ios3_compositor::INIT_NAME.wrapping_add(self.slide)],
        )?;
        if initialize == 0 {
            self.ios_call.call(
                &mut self.cpu,
                ios3_compositor::RELEASE_OBJECT
                    .unslid_address
                    .wrapping_add(self.slide)
                    | 1,
                &[object],
            )?;
            return Some(0);
        }
        self.ios_call.call(
            &mut self.cpu,
            ios3_compositor::MESSAGE
                .unslid_address
                .wrapping_add(self.slide)
                | 1,
            &[object, initialize, 2],
        )
    }

    fn ios3_create_renderer(&mut self, attempt: usize) -> bool {
        if !self.ios3_renderer_verified {
            let mut missing = Vec::new();
            for function in [
                ios3_compositor::MESSAGE,
                ios3_compositor::SELECTOR,
                ios3_compositor::CREATE_RENDERER,
                ios3_compositor::RELEASE_OBJECT,
            ] {
                let address = function.unslid_address.wrapping_add(self.slide);
                match Self::bytes_with_access(
                    &mut self.cpu,
                    address,
                    function.signature.len(),
                    Access::Execute,
                ) {
                    None => missing.push((address, function.signature.len() as u32)),
                    Some(found) => {
                        if found != function.signature {
                            let joined = found
                                .iter()
                                .map(|b| format!("{b:02x}"))
                                .collect::<String>();
                            self.note(format!(
                                "ios 3 renderer helper differs at {address:08x}: {joined}"
                            ));
                            return self.finish(0);
                        }
                    }
                }
            }
            if !missing.is_empty() {
                if attempt != 0 || !self.routines_matches() {
                    self.note("ios 3 renderer helpers are not mapped");
                    return self.finish(0);
                }
                if self.touch(&missing).is_none() {
                    return false;
                }
                return self.ios3_create_renderer(1);
            }
            self.ios3_renderer_verified = true;
        }
        if !self.routines_matches() {
            return self.finish(0);
        }
        let Some(eagl) = self.ios3_create_eagl() else {
            return false;
        };
        if eagl == 0 {
            self.note("ios 3 compositor EAGL context creation failed");
            return self.finish(0);
        }
        let malloc = self.routines.malloc | 1;
        let Some(config) = self.ios_call.call(&mut self.cpu, malloc, &[8]) else {
            return false;
        };
        if config == 0 {
            self.note("ios 3 renderer configuration allocation failed");
            let release = ios3_compositor::RELEASE_OBJECT
                .unslid_address
                .wrapping_add(self.slide)
                | 1;
            if self.ios_call.call(&mut self.cpu, release, &[eagl]).is_none() {
                return false;
            }
            return self.finish(0);
        }
        let mut config_bytes = Self::little_endian(2).to_vec();
        config_bytes.extend_from_slice(&Self::little_endian(eagl));
        let written = Self::write_bytes(&mut self.cpu, config, &config_bytes);
        let renderer = if written {
            let create = ios3_compositor::CREATE_RENDERER
                .unslid_address
                .wrapping_add(self.slide)
                | 1;
            let Some(renderer) = self.ios_call.call(&mut self.cpu, create, &[config, 0]) else {
                return false;
            };
            renderer
        } else {
            0
        };
        if renderer != 0 {
            let process = self.cpu.context_id() & 0xFF;
            self.ios3_renderer_contexts
                .insert((u64::from(process) << 32) | u64::from(renderer), eagl);
        }
        let free = self.routines.free | 1;
        if self.ios_call.call(&mut self.cpu, free, &[config]).is_none() {
            return false;
        }
        if renderer != 0 {
            return self.finish(renderer);
        }
        self.note("ios 3 native GLES renderer creation failed");
        let release = ios3_compositor::RELEASE_OBJECT
            .unslid_address
            .wrapping_add(self.slide)
            | 1;
        if self.ios_call.call(&mut self.cpu, release, &[eagl]).is_none() {
            return false;
        }
        self.finish(0)
    }

    fn ios3_destroy_renderer(&mut self) -> bool {
        let process = self.cpu.context_id() & 0xFF;
        let key = (u64::from(process) << 32) | u64::from(self.cpu.register(0));
        let Some(eagl) = self.ios3_renderer_contexts.remove(&key) else {
            return false;
        };
        let renderer = self.cpu.register(0);
        let destroy = ios3_compositor::DESTROY_RENDERER
            .unslid_address
            .wrapping_add(self.slide)
            | 1;
        let Some(result) =
            self.ios_call
                .call(&mut self.cpu, destroy, &[renderer])
        else {
            return false;
        };
        let release = ios3_compositor::RELEASE_OBJECT
            .unslid_address
            .wrapping_add(self.slide)
            | 1;
        if self.ios_call.call(&mut self.cpu, release, &[eagl]).is_none() {
            return false;
        }
        self.finish(result)
    }

    fn ios3_destroy(&mut self) -> bool {
        let Some(id) = self.context(self.cpu.register(0)) else {
            return self.destroy_context();
        };
        self.ios3_drawables.remove(&id);
        let Some(held) = self.ios3_records.remove(&id) else {
            return self.destroy_context();
        };
        if held.0 == 0 || held.1 == 0 {
            return self.destroy_context();
        }
        if self
            .ios_call
            .call(&mut self.cpu, held.1, &[held.0])
            .is_none()
        {
            return false;
        }
        self.destroy_context()
    }

    fn ios3_get_integer(&mut self) -> bool {
        let selector = self.cpu.register(1);
        let out = self.cpu.register(2);
        let Some(id) = self.context(self.cpu.register(0)) else {
            return self.unsupported(&format!("gliGetInteger selector {selector}"));
        };
        if selector != IO3_RECORD {
            return self.unsupported(&format!("gliGetInteger selector {selector}"));
        }
        let record = self.ios3_records.get(&id).map(|held| held.0).unwrap_or(0);
        let items = vec![(out, Self::little_endian(record).to_vec())];
        let Some(written) = self.write_items_retry(&items) else {
            return false;
        };
        self.finish(if written { 0 } else { FAILURE })
    }

    fn ios3_resolve(&mut self, key: u32) -> Option<Option<IOS3Surface>> {
        let process_key =
            (u64::from(self.cpu.context_id() & 0xFF) << 32) | u64::from(key);
        if let Some(known) = self.ios3_surfaces.get(&process_key).copied() {
            self.cpu.begin();
            if self
                .words_at(known.client + 12, 1)
                .is_some_and(|words| words[0] == key)
            {
                return Some(Some(known));
            }
            self.ios3_surfaces.remove(&process_key);
        }
        let lookup = IO3_LOOKUP.wrapping_add(self.slide) | 1;
        let Some(reference) = self.ios_call.call(&mut self.cpu, lookup, &[key]) else {
            return None;
        };
        self.cpu.begin();
        if reference == 0 {
            self.note(format!("ios 3 IOSurface {key} cannot be looked up"));
            return Some(None);
        }
        let reject = |this: &mut Self| -> Option<Option<IOS3Surface>> {
            this.note(format!(
                "ios 3 IOSurface {key} has an unreadable or unsupported layout"
            ));
            let release = ios3_compositor::RELEASE_OBJECT
                .unslid_address
                .wrapping_add(this.slide)
                | 1;
            this.ios_call
                .call(&mut this.cpu, release, &[reference])
                .map(|_| None)
        };
        let Some(handle) = self.words_at(reference + 8, 1) else {
            return reject(self);
        };
        let Some(client) = self.words_at(handle[0], 10) else {
            return reject(self);
        };
        let layout = SURFACE_LAYOUTS
            .iter()
            .find(|layout| layout.fourcc == client[9]);
        let Some(layout) = layout else {
            return reject(self);
        };
        let valid = client[3] == key
            && (1..=4096).contains(&client[5])
            && (1..=4096).contains(&client[6])
            && u64::from(client[7]) >= u64::from(client[5]) * layout.bytes as u64
            && u64::from(client[7]) * u64::from(client[6]) <= 64 << 20
            && u64::from(client[8])
                + u64::from(client[2])
                + u64::from(client[7]) * u64::from(client[6])
                <= 1u64 << 32;
        if !valid {
            return reject(self);
        }
        let surface = IOS3Surface {
            reference,
            client: handle[0],
        };
        self.ios3_surfaces.insert(process_key, surface);
        Some(Some(surface))
    }

    fn ios3_set_integer(&mut self) -> bool {
        let selector = self.cpu.register(1);
        let values = self.cpu.register(2);
        let Some(id) = self.context(self.cpu.register(0)) else {
            return self.unsupported(
                "gliSetInteger selector without a context or readable values",
            );
        };
        let Some(items) = self.words_at(values, 8) else {
            return self.unsupported(
                "gliSetInteger selector without a context or readable values",
            );
        };
        match selector {
            IO3_RECORD => {
                if items[0] == 0 {
                    self.ios3_records.remove(&id);
                    self.ios3_drawables.remove(&id);
                } else {
                    self.ios3_records.insert(id, (items[0], items[1]));
                }
                self.finish(0)
            }
            IO3_INVERT => self.finish(0),
            IO3_RELEASE => {
                let process_key =
                    (u64::from(self.cpu.context_id() & 0xFF) << 32) | u64::from(items[0]);
                let Some(surface) = self.ios3_surfaces.remove(&process_key) else {
                    return self.finish(0);
                };
                let release = ios3_compositor::RELEASE_OBJECT
                    .unslid_address
                    .wrapping_add(self.slide)
                    | 1;
                if self
                    .ios_call
                    .call(&mut self.cpu, release, &[surface.reference])
                    .is_none()
                {
                    return false;
                }
                self.finish(0)
            }
            IO3_ATTACH => {
                if items[1] == GL_TEXTURE_2D {
                    let Some(resolved) = self.ios3_resolve(items[0]) else {
                        return false;
                    };
                    let Some(surface) = resolved else {
                        return self.finish(FAILURE);
                    };
                    self.surfaces
                        .insert(self.cpu.context_id() & 0xFF, surface.reference);
                    return self.bind_surface(id, values, 0, None);
                }
                if items[1] != GL_RENDERBUFFER {
                    return self.unsupported(&format!(
                        "gliSetInteger 910 for target {:x}",
                        items[1]
                    ));
                }
                let status = self.backend.drawable(
                    id,
                    if items[2] == GL_RENDERBUFFER_RGB565 {
                        DRAWABLE_ATTACH_RGB565
                    } else {
                        DRAWABLE_ATTACH
                    },
                    items[0],
                    items[3],
                    items[4],
                );
                if status != 0 {
                    self.note(format!("ios 3 drawable attach failed with {status}"));
                    return self.finish(FAILURE);
                }
                self.ios3_drawables.insert(
                    id,
                    IOS3Drawable {
                        key: items[0],
                        width: items[3],
                        height: items[4],
                    },
                );
                match self.ios3_resolve(items[0]) {
                    None => false,
                    Some(surface) => self.finish(if surface.is_none() { FAILURE } else { 0 }),
                }
            }
            IO3_RETARGET => {
                let Some(mut drawable) = self.ios3_drawables.get(&id).copied() else {
                    return self.unsupported("gliSetInteger 922 without a drawable");
                };
                drawable.key = items[0];
                self.ios3_drawables.insert(id, drawable);
                match self.ios3_resolve(items[0]) {
                    None => false,
                    Some(surface) => self.finish(if surface.is_none() { FAILURE } else { 0 }),
                }
            }
            IO3_PRESENT => {
                let Some(drawable) = self.ios3_drawables.get(&id).copied() else {
                    return self.unsupported("gliSetInteger 924 without a drawable");
                };
                let status = self.backend.drawable(
                    id,
                    DRAWABLE_PRESENT,
                    drawable.key,
                    drawable.width,
                    drawable.height,
                );
                if status != 0 {
                    self.note(format!("ios 3 drawable present failed with {status}"));
                    return self.finish(FAILURE);
                }
                self.statistics.presents += 1;
                self.statistics.game_presents += 1;
                self.images.insert(
                    u64::from(drawable.key),
                    Uploaded {
                        context: id,
                        seed: None,
                        process: 0,
                        fingerprint: 0,
                        gpu_target: true,
                        rendered: true,
                        renderer: Some(id),
                        gpu_newer: true,
                    },
                );
                self.finish(0)
            }
            _ => self.unsupported(&format!("gliSetInteger selector {selector}")),
        }
    }

    pub fn ios3_software_renderer_hook(&mut self) -> bool {
        self.ios3_create_renderer(0)
    }

    pub fn ios3_destroy_renderer_hook(&mut self) -> bool {
        self.ios3_destroy_renderer()
    }

    /// Reports a firmware GL entry point the host driver does not provide and
    /// returns its failure status to the guest.
    pub fn unsupported_hook(&mut self, name: &str) -> bool {
        self.unsupported(name)
    }
}

/// The driver fingerprint helper exposed for surface-hash tests.
pub fn fingerprint(pixels: &[u8]) -> u64 {
    fingerprint_of_bytes(pixels)
}
