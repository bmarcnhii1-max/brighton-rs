use brighton_display::device::BrightonDevice;
use brighton_display::gl::{
    fingerprint, ios3_extensions, Access, BrightonGLBackend, BrightonIOSGL, BrightonSurfaceHash,
    GLCPU, GLMemoryTransfer, IOSCall, Routines,
};

struct TestCpu {
    registers: [u32; 16],
    context_id: u32,
    bytes: Vec<u8>,
}

impl TestCpu {
    fn new(len: usize) -> Self {
        Self {
            registers: [0; 16],
            context_id: 1,
            bytes: vec![0; len],
        }
    }
}

impl GLCPU for TestCpu {
    fn register(&self, index: usize) -> u32 {
        self.registers[index]
    }
    fn set_register(&mut self, index: usize, value: u32) {
        self.registers[index] = value;
    }
    fn context_id(&self) -> u32 {
        self.context_id
    }
    fn begin(&mut self) {}
    fn read32(&mut self, address: u32) -> Option<u32> {
        if address & 3 != 0 {
            return None;
        }
        let mut bytes = [0u8; 4];
        self.read(address, &mut bytes)
            .then(|| u32::from_le_bytes(bytes))
    }
    fn span(&mut self, address: u32, count: usize, _access: Access) -> bool {
        if count > 0x1000 - (address & 0xFFF) as usize {
            return false;
        }
        (address as usize)
            .checked_add(count)
            .is_some_and(|end| end <= self.bytes.len())
    }
    fn read(&mut self, address: u32, dst: &mut [u8]) -> bool {
        let start = address as usize;
        let Some(end) = start.checked_add(dst.len()) else {
            return false;
        };
        if end > self.bytes.len() {
            return false;
        }
        dst.copy_from_slice(&self.bytes[start..end]);
        true
    }
    fn write(&mut self, address: u32, src: &[u8]) -> bool {
        let start = address as usize;
        let Some(end) = start.checked_add(src.len()) else {
            return false;
        };
        if end > self.bytes.len() {
            return false;
        }
        self.bytes[start..end].copy_from_slice(src);
        true
    }
    fn contiguous_span(&mut self, address: u32, count: usize, _access: Access) -> Option<u32> {
        if count == 0 || (address as usize).checked_add(count)? > self.bytes.len() {
            return None;
        }
        Some(address)
    }
}

struct MockBackend {
    errors: Vec<(u32, u32)>,
}

impl MockBackend {
    fn new() -> Self {
        Self { errors: Vec::new() }
    }
}

impl BrightonGLBackend for MockBackend {
    fn create(&mut self, _share: u32, id: &mut u32) -> i32 {
        *id = 1;
        0
    }
    fn destroy(&mut self, _context: u32) -> i32 {
        0
    }
    fn error(&mut self, context: u32, error: u32) -> i32 {
        self.errors.push((context, error));
        0
    }
    fn arity(&mut self, _slot: u32) -> i32 {
        0
    }
    fn string(&mut self, _context: u32, name: u32, buffer: &mut [u8], length: &mut u32) -> i32 {
        let text: &[u8] = match name {
            0x1F02 => b"OpenGL ES 2.0 Brighton",
            _ => b"Brighton GL",
        };
        if text.len() + 1 > buffer.len() {
            return -1;
        }
        buffer[..text.len()].copy_from_slice(text);
        buffer[text.len()] = 0;
        *length = text.len() as u32;
        0
    }
    fn execute(
        &mut self,
        _context: u32,
        _slot: u32,
        _arguments: &[u32],
        _transfer: &mut dyn GLMemoryTransfer,
        result: &mut u32,
    ) -> i32 {
        *result = 0;
        0
    }
    fn image_bind(
        &mut self,
        _context: u32,
        _surface_id: u32,
        _width: u32,
        _height: u32,
        image: &mut u32,
    ) -> i32 {
        *image = 0;
        0
    }
    fn image_upload(
        &mut self,
        _context: u32,
        _surface_id: u32,
        _pixels: &[u8],
        _row_bytes: u32,
        _width: u32,
        _height: u32,
        _format: i32,
    ) -> i32 {
        0
    }
    fn image_present(&mut self, _context: u32, _surface_id: u32) -> i32 {
        0
    }
    fn drawable(
        &mut self,
        _context: u32,
        _operation: u32,
        _key: u32,
        _width: u32,
        _height: u32,
    ) -> i32 {
        0
    }
    fn image_read(
        &mut self,
        _context: u32,
        _surface_id: u32,
        _pixels: &mut [u8],
        _row_bytes: u32,
        _width: u32,
        _height: u32,
        _format: i32,
    ) -> i32 {
        0
    }
}

struct MockCall {
    malloc: u32,
    memset: u32,
    free: u32,
    memcmp: u32,
    pool: u32,
}

impl IOSCall<TestCpu> for MockCall {
    fn call(&mut self, _cpu: &mut TestCpu, function: u32, _arguments: &[u32]) -> Option<u32> {
        let plain = function & !1;
        if plain == self.malloc {
            Some(self.pool)
        } else if plain == self.memset || plain == self.free || plain == self.memcmp {
            Some(0)
        } else {
            Some(0)
        }
    }
}

fn routines(malloc: u32, memset: u32, free: u32, memcmp: u32) -> Routines {
    Routines {
        malloc,
        memset,
        free,
        memcmp,
        signatures: Vec::new(),
    }
}

#[test]
fn ios3_extensions_filter_and_order() {
    let host = "GL_OES_depth24 GL_EXT_texture_format_BGRA8888 GL_EXT_texture_filter_anisotropic GL_DEV_ONLY";
    let extensions = ios3_extensions(host);
    assert_eq!(
        extensions,
        "GL_OES_depth24 GL_IMG_texture_format_BGRA8888 GL_EXT_texture_filter_anisotropic \
         GL_OES_blend_equation_separate GL_OES_blend_func_separate GL_OES_blend_subtract \
         GL_OES_framebuffer_object GL_OES_stencil8 GL_OES_fbo_render_mipmap \
         GL_OES_point_sprite GL_OES_point_size_array GL_OES_texture_mirrored_repeat \
         GL_OES_read_format GL_IMG_read_format GL_APPLE_texture_2D_limited_npot"
    );
    assert!(ios3_extensions("").contains("GL_OES_framebuffer_object"));
}

#[test]
fn ios3_loader_answers_only_eagl_and_only_gle_engine_bundle() {
    let cpu = TestCpu::new(0x20000);
    let backend = MockBackend::new();
    let call = MockCall {
        malloc: 1,
        memset: 2,
        free: 3,
        memcmp: 4,
        pool: 0,
    };
    let mut driver = BrightonIOSGL::new(
        cpu,
        BrightonDevice::IPOD_TOUCH_3,
        0,
        Some(routines(1, 2, 3, 4)),
        call,
        backend,
        |_| {},
    );
    let path = "/System/Library/Frameworks/OpenGLES.framework/GLEngine.bundle/GLEngine";
    let path_address = 0x7000u32;
    let mut path_bytes = path.as_bytes().to_vec();
    path_bytes.push(0);
    driver.cpu_mut().write(path_address, &path_bytes);
    let eagl = 0x31B1_8DA1u32;
    let elsewhere = 0x3169_5DAFu32;
    // dlopen path from EAGL
    driver.cpu_mut().set_register(0, path_address);
    driver.cpu_mut().set_register(14, eagl);
    assert!(driver.ios3_load_bundle());
    assert_eq!(driver.cpu().register(0), 0x474C_4531);
    // same path from another library
    driver.cpu_mut().set_register(0, path_address);
    driver.cpu_mut().set_register(14, elsewhere);
    assert!(!driver.ios3_load_bundle());
    // other library from EAGL
    let other = "/usr/lib/libz.1.dylib";
    let other_address = 0x7400u32;
    let mut other_bytes = other.as_bytes().to_vec();
    other_bytes.push(0);
    driver.cpu_mut().write(other_address, &other_bytes);
    driver.cpu_mut().set_register(0, other_address);
    driver.cpu_mut().set_register(14, eagl);
    assert!(!driver.ios3_load_bundle());

    // dlsym names become stubs in order
    let handle = 0x474C_4531u32;
    let mut name_address = 0x8000u32;
    for (name, expected) in [
        ("gliInitializeLibrary", 0u32),
        ("gliChoosePixelFormat", 1),
        ("gliCreateContext", 5),
        ("gliGetVersion", 15),
    ] {
        let mut bytes = name.as_bytes().to_vec();
        bytes.push(0);
        driver.cpu_mut().write(name_address, &bytes);
        driver.cpu_mut().set_register(0, handle);
        driver.cpu_mut().set_register(1, name_address);
        driver.cpu_mut().set_register(14, eagl);
        assert!(driver.ios3_symbol(), "{name}");
        assert_eq!(
            driver.cpu().register(0),
            (0xBFF0_4000 + expected * 4) | 1,
            "{name}"
        );
        name_address += 0x80;
    }
    driver.cpu_mut().write(name_address, b"gliNoSuchCall\0");
    driver.cpu_mut().set_register(0, handle);
    driver.cpu_mut().set_register(1, name_address);
    driver.cpu_mut().set_register(14, eagl);
    assert!(driver.ios3_symbol());
    assert_eq!(driver.cpu().register(0), 0);
    driver.cpu_mut().set_register(0, handle);
    driver.cpu_mut().set_register(1, name_address);
    driver.cpu_mut().set_register(14, elsewhere);
    assert!(!driver.ios3_symbol());
    driver.cpu_mut().set_register(0, 0x1234);
    driver.cpu_mut().set_register(1, name_address);
    driver.cpu_mut().set_register(14, eagl);
    assert!(!driver.ios3_symbol());
}

#[test]
fn context_creation_writes_tables_strings_and_pool() {
    let cpu = TestCpu::new(0x20_0000);
    let pool = 0x10_0000u32;
    let call = MockCall {
        malloc: 0x100,
        memset: 0x200,
        free: 0x300,
        memcmp: 0x400,
        pool,
    };
    let backend = MockBackend::new();
    let mut driver = BrightonIOSGL::new(
        cpu,
        BrightonDevice::IPOD_TOUCH_4,
        0,
        Some(routines(0x100, 0x200, 0x300, 0x400)),
        call,
        backend,
        |_| {},
    );
    let out = 0x10000u32;
    let front = 0x20000u32;
    let back = 0x30000u32;
    let stack = 0x80000u32;
    driver.cpu_mut().write(stack, &back.to_le_bytes());
    driver.cpu_mut().write(stack + 4, &8u32.to_le_bytes());
    driver.cpu_mut().set_register(0, out);
    driver.cpu_mut().set_register(2, 0);
    driver.cpu_mut().set_register(3, front);
    driver.cpu_mut().set_register(13, stack);
    let sentinel = 0xCAFE_1234u32;
    let front_sentinel = front + 914 * 4;
    let back_sentinel = back + 914 * 4;
    driver.cpu_mut().write(front_sentinel, &sentinel.to_le_bytes());
    driver.cpu_mut().write(back_sentinel, &sentinel.to_le_bytes());
    assert!(driver.create_context());
    assert_eq!(driver.cpu().register(0), 0);
    let token = driver.cpu_mut().read32(out).unwrap();
    assert_eq!(token & 0xFFFF_0000, 0xB160_0000);
    assert_eq!(token, 0xB160_0001);
    for table in [front, back] {
        for slot in [0u32, 5, 10, 117, 913] {
            let word = driver.cpu_mut().read32(table + slot * 4).unwrap();
            assert_eq!(word, (0x1000 + slot * 4) | 1, "slot {slot}");
        }
    }
    assert_eq!(driver.cpu_mut().read32(front_sentinel).unwrap(), sentinel);
    assert_eq!(driver.cpu_mut().read32(back_sentinel).unwrap(), sentinel);
    let record = pool + 1424;
    assert_eq!(driver.cpu_mut().read32(record).unwrap(), token);
    assert_eq!(driver.cpu_mut().read32(record + 4).unwrap(), 0x2201);
    assert_eq!(driver.cpu_mut().read32(record + 8).unwrap(), 0x2205);
    assert_eq!(driver.cpu_mut().read32(record + 12).unwrap(), 0x2209);
    let version = pool + 256;
    let mut bytes = [0u8; 22];
    assert!(driver.cpu_mut().read(version, &mut bytes));
    assert_eq!(&bytes, b"OpenGL ES 2.0 Brighton");
    driver.cpu_mut().set_register(0, token);
    driver.cpu_mut().set_register(1, 0x1F02);
    assert!(driver.dispatch_slot(117));
    assert_eq!(driver.cpu().register(0), version);
    driver.cpu_mut().set_register(0, token);
    driver.cpu_mut().set_register(1, 0x1234);
    assert!(driver.dispatch_slot(117));
    assert_eq!(driver.cpu().register(0), 0);
    let values = 0x40000u32;
    driver.cpu_mut().write(values, &0xDE1u32.to_le_bytes());
    driver.cpu_mut().write(values + 4, &0u32.to_le_bytes());
    driver.cpu_mut().set_register(0, token);
    driver.cpu_mut().set_register(1, 0x399);
    driver.cpu_mut().set_register(2, values);
    assert!(driver.set_integer());
    assert_eq!(driver.cpu().register(0), 0);
    driver.cpu_mut().set_register(0, token);
    assert!(driver.dispatch_slot(5));
    assert_eq!(driver.cpu().register(0), 0);
    driver.cpu_mut().set_register(0, token);
    assert!(driver.destroy_context());
    assert_eq!(driver.cpu().register(0), 0);
    driver.cpu_mut().set_register(0, token);
    assert!(driver.dispatch_slot(5));
    assert_eq!(driver.cpu().register(0), 0);
}

#[test]
fn surface_hash_used_by_driver_matches_hasher() {
    let bytes: Vec<u8> = (0..1000).map(|index| (index * 7) as u8).collect();
    let mut hasher = BrightonSurfaceHash::new(bytes.len());
    hasher.update(&bytes);
    assert_eq!(fingerprint(&bytes), hasher.value());
}
