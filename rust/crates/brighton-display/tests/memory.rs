use std::collections::HashMap;

use brighton_display::gl::{
    Access, BrightonGLBackend, BrightonIOSGLMemory, GLCPU, GLMemoryTransfer,
};

struct TestCpu {
    registers: [u32; 16],
    context_id: u32,
    bytes: Vec<u8>,
    /// virtual page -> (backing offset of page, writable)
    mappings: HashMap<u32, (usize, bool)>,
}

impl TestCpu {
    fn new(len: usize) -> Self {
        Self {
            registers: [0; 16],
            context_id: 1,
            bytes: vec![0; len],
            mappings: HashMap::new(),
        }
    }

    fn map_page(&mut self, virtual_page: u32, backing_offset: usize, writable: bool) {
        self.mappings
            .insert(virtual_page & !0xFFF, (backing_offset, writable));
    }

    fn poke_word32(&mut self, address: u32, value: u32) {
        GLCPU::write(self, address, &value.to_le_bytes());
    }

    fn peek_word32(&mut self, address: u32) -> Option<u32> {
        self.read32(address)
    }

    fn page_info(&self, page: u32, access: Access) -> Option<usize> {
        if let Some(&(offset, writable)) = self.mappings.get(&page) {
            if access == Access::Write && !writable {
                return None;
            }
            return Some(offset);
        }
        let page_end = u64::from(page) + 0x1000;
        if page_end > self.bytes.len() as u64 {
            return None;
        }
        Some(page as usize)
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
        self.read_unaligned(address, &mut bytes, Access::Read)?;
        Some(u32::from_le_bytes(bytes))
    }

    fn span(&mut self, address: u32, count: usize, access: Access) -> bool {
        if count > 0x1000 - (address & 0xFFF) as usize {
            return false;
        }
        self.page_info(address & !0xFFF, access).is_some()
    }

    fn read(&mut self, address: u32, dst: &mut [u8]) -> bool {
        self.read_unaligned(address, dst, Access::Read).is_some()
    }

    fn write(&mut self, address: u32, src: &[u8]) -> bool {
        let mut done = 0usize;
        while done < src.len() {
            let cursor = address.wrapping_add(done as u32);
            let page = cursor & !0xFFF;
            let offset = (cursor & 0xFFF) as usize;
            let run = (src.len() - done).min(0x1000 - offset);
            let Some(base) = self.page_info(page, Access::Write) else {
                return false;
            };
            let target = base + offset;
            if target + run > self.bytes.len() {
                return false;
            }
            self.bytes[target..target + run].copy_from_slice(&src[done..done + run]);
            done += run;
        }
        true
    }

    fn contiguous_span(&mut self, address: u32, count: usize, access: Access) -> Option<u32> {
        if count == 0 || access == Access::Write {
            // Read validation is all the tests need; still check mapping.
        }
        let first_page = address & !0xFFF;
        let first_offset = self.page_info(first_page, access)?;
        let delta = first_offset as i64 - first_page as i64;
        let mut checked = 0usize;
        let mut page = first_page;
        while checked < count {
            let offset = self.page_info(page, access)?;
            if offset as i64 - page as i64 != delta {
                return None;
            }
            let offset_in_page = (address.wrapping_add(checked as u32) & 0xFFF) as usize;
            let chunk = (count - checked).min(0x1000 - offset_in_page);
            checked += chunk;
            page = page.wrapping_add(0x1000);
        }
        Some(address)
    }

    fn read_span_u32(&mut self, token: u32, offset: usize) -> Option<u32> {
        let mut bytes = [0u8; 4];
        self.read_unaligned(token.checked_add(offset as u32)?, &mut bytes, Access::Read)?;
        Some(u32::from_le_bytes(bytes))
    }
}

impl TestCpu {
    fn read_unaligned(&mut self, address: u32, dst: &mut [u8], access: Access) -> Option<()> {
        let mut done = 0usize;
        while done < dst.len() {
            let cursor = address.checked_add(done as u32)?;
            let page = cursor & !0xFFF;
            let offset = (cursor & 0xFFF) as usize;
            let run = (dst.len() - done).min(0x1000 - offset);
            let base = self.page_info(page, access)?;
            let source = base + offset;
            if source + run > self.bytes.len() {
                return None;
            }
            dst[done..done + run].copy_from_slice(&self.bytes[source..source + run]);
            done += run;
        }
        Some(())
    }
}

struct FakeBackend<F> {
    execute: F,
}

impl<F> BrightonGLBackend for FakeBackend<F>
where
    F: FnMut(&[u32], &mut dyn GLMemoryTransfer, &mut u32) -> i32,
{
    fn create(&mut self, _share: u32, _id: &mut u32) -> i32 {
        -1
    }
    fn destroy(&mut self, _context: u32) -> i32 {
        -1
    }
    fn error(&mut self, _context: u32, _error: u32) -> i32 {
        -1
    }
    fn arity(&mut self, _slot: u32) -> i32 {
        -1
    }
    fn string(&mut self, _context: u32, _name: u32, _buffer: &mut [u8], _length: &mut u32) -> i32 {
        -1
    }
    fn execute(
        &mut self,
        _context: u32,
        _slot: u32,
        arguments: &[u32],
        transfer: &mut dyn GLMemoryTransfer,
        result: &mut u32,
    ) -> i32 {
        (self.execute)(arguments, transfer, result)
    }
    fn image_bind(
        &mut self,
        _context: u32,
        _surface_id: u32,
        _width: u32,
        _height: u32,
        _image: &mut u32,
    ) -> i32 {
        -1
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
        -1
    }
    fn image_present(&mut self, _context: u32, _surface_id: u32) -> i32 {
        -1
    }
    fn drawable(
        &mut self,
        _context: u32,
        _operation: u32,
        _key: u32,
        _width: u32,
        _height: u32,
    ) -> i32 {
        -1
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
        -1
    }
}

#[test]
fn read_only_mmu_page_cannot_receive_gl_query_output() {
    let mut cpu = TestCpu::new(0x20000);
    cpu.map_page(0x0080_0000, 0x10000, false);
    cpu.poke_word32(0x10000, 0xDEADBEEF);
    let mut memory = BrightonIOSGLMemory::new();
    let mut bytes = [0u8; 4];
    assert_eq!(
        memory.transfer(&mut cpu, 0, 0x0080_0000, Some(&mut bytes), 4),
        0
    );
    assert_eq!(
        memory.transfer(&mut cpu, 1, 0x0080_0000, Some(&mut bytes), 4),
        -9
    );
    assert_eq!(bytes, [0xEF, 0xBE, 0xAD, 0xDE]);
    assert_eq!(cpu.peek_word32(0x10000), Some(0xDEADBEEF));
}

#[test]
fn partial_physical_page_is_rejected() {
    let mut cpu = TestCpu::new(0x1001);
    let mut memory = BrightonIOSGLMemory::new();
    assert_eq!(memory.transfer(&mut cpu, 2, 0x1000, None, 1), -9);
    assert_eq!(memory.transfer(&mut cpu, 2, 0x1000, None, 2), -9);
}

#[test]
fn transfer_preflights_all_pages_and_rejects_address_wrap() {
    let mut cpu = TestCpu::new(0x3000);
    let mut memory = BrightonIOSGLMemory::new();
    let mut bytes = [1u8, 2, 3, 4];
    assert_eq!(
        memory.transfer(&mut cpu, 1, 0x2FFE, Some(&mut bytes), 4),
        -9
    );
    let mut untouched = [0xFFu8; 2];
    assert!(cpu.read(0x2FFE, &mut untouched));
    assert_eq!(untouched, [0, 0]);
    // Crossing the 0x1000 page boundary succeeds.
    assert_eq!(
        memory.transfer(&mut cpu, 1, 0xFFE, Some(&mut bytes), 4),
        0
    );
    let mut pair = [0u8; 2];
    assert!(cpu.read(0xFFE, &mut pair));
    assert_eq!(u16::from_le_bytes(pair), 0x0201);
    assert!(cpu.read(0x1000, &mut pair));
    assert_eq!(u16::from_le_bytes(pair), 0x0403);

    let mut read_back = [0u8; 4];
    assert_eq!(
        memory.transfer(&mut cpu, 0, 0xFFE, Some(&mut read_back), 4),
        0
    );
    assert_eq!(
        memory.transfer(&mut cpu, 0, 0xFFFF_FFFE, Some(&mut read_back), 4),
        -9
    );
    assert_eq!(
        memory.transfer(&mut cpu, 0, 0, Some(&mut read_back), 4),
        -9
    );
    assert_eq!(read_back, [1, 2, 3, 4]);
    assert_eq!(memory.transfer(&mut cpu, 2, 0xFFE, None, 4), 0);
    assert_eq!(memory.transfer(&mut cpu, 0, 0xFFE, None, 4), -9);
    assert_eq!(memory.transfer(&mut cpu, 4, 0xFFE, None, 0), -9);
    assert_eq!(memory.transfer(&mut cpu, 2, 0x1000, None, 8 << 20), -9);
    assert_eq!(memory.transfer(&mut cpu, 2, 0, None, 0), 0);
}

#[test]
fn borrowed_span_checks_every_page_and_keeps_fallback_state() {
    let mut cpu = TestCpu::new(0x3000);
    cpu.poke_word32(0xFFE, 0x04030201);
    let mut memory = BrightonIOSGLMemory::new();
    let mut host = [0u8; 8];
    assert_eq!(
        memory.transfer(&mut cpu, 4, 0xFFE, Some(&mut host), 4),
        0
    );
    let token = u32::from_le_bytes([host[0], host[1], host[2], host[3]]);
    assert_eq!(cpu.read_span_u32(token, 0), Some(0x04030201));
    host = [0u8; 8];
    assert_eq!(
        memory.transfer(&mut cpu, 4, 0x2FFE, Some(&mut host), 4),
        -9
    );
    assert_eq!(host, [0u8; 8]);
    assert_eq!(memory.blocked_read, None);
    assert_eq!(
        memory.transfer(&mut cpu, 4, 0xFFFF_FFFE, Some(&mut host), 4),
        -9
    );
    memory.stage(0xFFE, vec![5, 6, 7, 8]);
    assert_eq!(
        memory.transfer(&mut cpu, 4, 0xFFE, Some(&mut host), 4),
        -9
    );
    let mut copied = [0u8; 4];
    assert_eq!(
        memory.transfer(&mut cpu, 0, 0xFFE, Some(&mut copied), 4),
        0
    );
    assert_eq!(u32::from_le_bytes(copied), 0x08070605);
}

#[test]
fn hidden_context_argument_shift_and_stack_bounds() {
    let mut cpu = TestCpu::new(0x3000);
    let mut memory = BrightonIOSGLMemory::new();
    cpu.registers[0] = 0xDEADBEEF;
    cpu.registers[1] = 1;
    cpu.registers[2] = 2;
    cpu.registers[3] = 3;
    cpu.registers[13] = 0x1000;
    for index in 0..13u32 {
        cpu.poke_word32(0x1000 + index * 4, index + 4);
    }
    assert_eq!(
        memory.arguments(&mut cpu, 16),
        Some((1..=16).collect::<Vec<u32>>())
    );
    assert_eq!(memory.arguments(&mut cpu, 0), Some(Vec::new()));
    assert!(memory.arguments(&mut cpu, 17).is_none());
    assert!(memory.arguments(&mut cpu, -1).is_none());
    cpu.registers[13] = 0x2FFC;
    assert_eq!(memory.arguments(&mut cpu, 4), Some(vec![1, 2, 3, 0]));
    assert!(memory.arguments(&mut cpu, 5).is_none());
    cpu.registers[13] = 0xFFFF_FFFC;
    assert!(memory.arguments(&mut cpu, 5).is_none());
}

#[test]
fn c_function_callback_reads_and_writes_ios_bytes() {
    let mut cpu = TestCpu::new(0x2000);
    cpu.poke_word32(0x1000, 0x04030201);
    let mut memory = BrightonIOSGLMemory::new();
    let backend_factory = || FakeBackend {
        execute: |arguments: &[u32], transfer: &mut dyn GLMemoryTransfer, output: &mut u32| {
            if arguments.len() != 2 {
                return -1;
            }
            let mut bytes = [0u8; 4];
            let read = transfer.transfer(0, arguments[0], Some(&mut bytes), 4);
            if read != 0 {
                return read;
            }
            *output = bytes.iter().map(|&b| u32::from(b)).sum();
            transfer.transfer(1, arguments[1], Some(&mut bytes), 4)
        },
    };
    let mut backend = backend_factory();
    let mut result = 17u32;
    assert_eq!(
        memory.execute(
            &mut cpu,
            1,
            646,
            &[0x1000, 0x1FFC],
            &mut backend,
            &mut result
        ),
        0
    );
    assert_eq!(result, 10);
    assert_eq!(cpu.peek_word32(0x1FFC), Some(0x04030201));
    assert_eq!(
        memory.execute(
            &mut cpu,
            1,
            646,
            &[0x2000, 0x1000],
            &mut backend,
            &mut result
        ),
        -9
    );
    assert_eq!(memory.blocked_read, Some((0x2000, 4)));
    assert_eq!(
        memory.execute(
            &mut cpu,
            1,
            646,
            &[0x1000, 0x2000],
            &mut backend,
            &mut result
        ),
        -9
    );
    assert_eq!(memory.blocked_read, None);
    assert_eq!(
        memory.execute(&mut cpu, 1, 914, &[], &mut backend, &mut result),
        -1
    );
    assert_eq!(result, 0);
}

#[test]
fn staged_bytes_replace_unmapped_pages_for_one_call() {
    let mut cpu = TestCpu::new(0x2000);
    let mut memory = BrightonIOSGLMemory::new();
    let mut backend = FakeBackend {
        execute: |arguments: &[u32], transfer: &mut dyn GLMemoryTransfer, output: &mut u32| {
            if arguments.len() != 2 {
                return -1;
            }
            let mut bytes = [0u8; 4];
            let read = transfer.transfer(0, arguments[0], Some(&mut bytes), 4);
            *output = u32::from(bytes[0]) | (u32::from(bytes[3]) << 24);
            read
        },
    };
    let mut result = 0u32;
    assert_eq!(
        memory.execute(&mut cpu, 1, 646, &[0x2000, 0], &mut backend, &mut result),
        -9
    );
    assert_eq!(memory.blocked_read, Some((0x2000, 4)));
    memory.stage(0x2000, vec![1, 2, 3, 4, 5, 6, 7, 8]);
    assert_eq!(
        memory.execute(&mut cpu, 1, 646, &[0x2004, 0], &mut backend, &mut result),
        0
    );
    assert_eq!(result, 5 | (8 << 24));
    assert_eq!(
        memory.execute(&mut cpu, 1, 646, &[0x2004, 0], &mut backend, &mut result),
        -9
    );
    memory.stage(0x2000, vec![1, 2, 3, 4, 5, 6, 7, 8]);
    assert_eq!(
        memory.execute(&mut cpu, 1, 646, &[0x2006, 0], &mut backend, &mut result),
        -9
    );
}

#[test]
fn capture_collects_guest_writes_for_planes() {
    let mut cpu = TestCpu::new(0x2000);
    let mut memory = BrightonIOSGLMemory::new();
    let mut backend = FakeBackend {
        execute: |arguments: &[u32], transfer: &mut dyn GLMemoryTransfer, _output: &mut u32| {
            // The plane capture backend writes 4 bytes at the plane address.
            let bytes = [10u8, 20, 30, 40];
            transfer.transfer(1, arguments[0], Some(&mut bytes.to_vec()), 4)
        },
    };
    let (status, bytes) = memory.capture(&mut cpu, 1, 0x10002, &[0x500], 0x500, 4, &mut backend);
    assert_eq!(status, 0);
    assert_eq!(bytes, vec![10, 20, 30, 40]);
}
