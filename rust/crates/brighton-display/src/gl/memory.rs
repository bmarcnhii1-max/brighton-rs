//! Guest memory transfer / argument marshalling, ported from
//! `BrightonIOSGLMemory.swift` and `IOSPageCache.swift`.
//!
//! The CPU and its MMU/page table are behind the [`GLCPU`] trait: the actual
//! ARMv7 emulator lives in the CPU crate. This module keeps the argument-shift,
//! callback transfer, staging, capture and block-tracking logic pure.

use super::backend::BrightonGLBackend;

pub const TRANSFER_LIMIT: u32 = 8 << 20;
pub const SLOT_COUNT: u32 = 914;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Access {
    Read,
    Write,
    Execute,
}

/// The guest CPU view used by the GL driver and memory bridge.
///
/// Implementors translate iOS virtual addresses through the current address
/// space and expose the ARM register file (`r0..r15`, where `13` is `sp`).
pub trait GLCPU {
    fn register(&self, index: usize) -> u32;
    fn set_register(&mut self, index: usize, value: u32);
    /// `cp15.contextID & 0xFF` (low byte of the address space id).
    fn context_id(&self) -> u32;

    /// Forget cached page translations (`IOSPageCache.begin`).
    fn begin(&mut self);
    /// Read an aligned 32-bit word from guest virtual memory.
    fn read32(&mut self, address: u32) -> Option<u32>;

    /// Whether `count` bytes at `address` can be accessed as `access`,
    /// requiring them to stay within one 4 KB page (like `IOSPageCache.span`).
    fn span(&mut self, address: u32, count: usize, access: Access) -> bool;

    /// Copy `dst.len()` bytes out of guest memory.
    fn read(&mut self, address: u32, dst: &mut [u8]) -> bool;
    /// Copy `src` bytes into guest memory.
    fn write(&mut self, address: u32, src: &[u8]) -> bool;

    /// Validate that `count` bytes at `address` are accessible and contiguous
    /// in host memory; returns an opaque token naming the span.
    fn contiguous_span(&mut self, address: u32, count: usize, access: Access) -> Option<u32>;

    /// Validate the same span and return its host virtual address when the
    /// backend can promise it stays contiguous in host memory for the whole
    /// duration of the native call (`BRIGHTON_GL_READ_SPAN`). The default
    /// falls back to `contiguous_span`, which backends that hand pointers to
    /// native code should override.
    fn contiguous_host_span(
        &mut self,
        address: u32,
        count: usize,
        access: Access,
    ) -> Option<u64> {
        self.contiguous_span(address, count, access)
            .map(u64::from)
    }

    /// Read a 32-bit word from a token returned by `contiguous_span`
    /// (default: unsupported, for backends that only validate spans).
    fn read_span_u32(&mut self, token: u32, offset: usize) -> Option<u32> {
        let _ = (token, offset);
        None
    }

    /// Read `count` bytes with explicit page permission checks.
    fn bytes(&mut self, mut address: u32, count: usize, access: Access) -> Option<Vec<u8>> {
        let mut result = vec![0u8; count];
        let mut done = 0usize;
        while done < count {
            let offset = (address & 0xFFF) as usize;
            let run = (count - done).min(0x1000 - offset);
            if !self.span(address, run, access) {
                return None;
            }
            if !self.read(address, &mut result[done..done + run]) {
                return None;
            }
            done += run;
            address = address.wrapping_add(run as u32);
        }
        Some(result)
    }

    /// Copy guest bytes page by page into `dst`, checking read permission.
    fn copy_to(&mut self, mut address: u32, dst: &mut [u8]) -> bool {
        let mut done = 0usize;
        while done < dst.len() {
            let offset = (address & 0xFFF) as usize;
            let run = (dst.len() - done).min(0x1000 - offset);
            if !self.span(address, run, Access::Read) {
                return false;
            }
            if !self.read(address, &mut dst[done..done + run]) {
                return false;
            }
            done += run;
            address = address.wrapping_add(run as u32);
        }
        true
    }
}

/// Matching Swift's `BrightonGLMemoryFunction` callback.
pub trait GLMemoryTransfer {
    fn transfer(
        &mut self,
        access: u32,
        address: u32,
        bytes: Option<&mut [u8]>,
        count: u32,
    ) -> i32;
}

struct Captured {
    address: u32,
    bytes: Vec<u8>,
}

struct Staged {
    address: u32,
    bytes: Vec<u8>,
}

/// Arguments and host memory transfers for one GL call.
#[derive(Default)]
pub struct BrightonIOSGLMemory {
    pub blocked_read: Option<(u32, u32)>,
    captured: Option<Captured>,
    staged: Option<Staged>,
}

impl BrightonIOSGLMemory {
    pub fn new() -> Self {
        Self::default()
    }

    /// `count` arguments in the iOS ABI: r1..r3, then words on the stack at sp.
    pub fn arguments<C: GLCPU>(&mut self, cpu: &mut C, count: isize) -> Option<Vec<u32>> {
        if !(0..=16).contains(&count) {
            return None;
        }
        cpu.begin();
        let mut result = Vec::with_capacity(count as usize);
        for index in 0..count as usize {
            if index < 3 {
                result.push(cpu.register(index + 1));
            } else {
                let address = u64::from(cpu.register(13)) + ((index - 3) * 4) as u64;
                if address > u64::from(u32::MAX) {
                    return None;
                }
                result.push(cpu.read32(address as u32)?);
            }
        }
        Some(result)
    }

    pub fn stage(&mut self, address: u32, bytes: Vec<u8>) {
        self.staged = Some(Staged { address, bytes });
    }

    pub fn execute<C: GLCPU, B: BrightonGLBackend>(
        &mut self,
        cpu: &mut C,
        context: u32,
        slot: u32,
        arguments: &[u32],
        backend: &mut B,
        result: &mut u32,
    ) -> i32 {
        *result = 0;
        self.blocked_read = None;
        let status = if (slot < SLOT_COUNT || (0x10000..=0x10003).contains(&slot))
            && arguments.len() <= 16
        {
            cpu.begin();
            let mut transfer = MemoryTransfer {
                memory: self,
                cpu,
            };
            backend.execute(context, slot, arguments, &mut transfer, result)
        } else {
            -1
        };
        self.staged = None;
        status
    }

    pub fn capture<C: GLCPU, B: BrightonGLBackend>(
        &mut self,
        cpu: &mut C,
        context: u32,
        slot: u32,
        arguments: &[u32],
        address: u32,
        count: usize,
        backend: &mut B,
    ) -> (i32, Vec<u8>) {
        if self.captured.is_some()
            || count > TRANSFER_LIMIT as usize
            || u64::from(address) + count as u64 > (1u64 << 32)
        {
            return (-9, Vec::new());
        }
        self.captured = Some(Captured {
            address,
            bytes: vec![0; count],
        });
        let mut result = 0u32;
        let status = self.execute(cpu, context, slot, arguments, backend, &mut result);
        let bytes = self
            .captured
            .take()
            .map(|captured| captured.bytes)
            .unwrap_or_default();
        (status, bytes)
    }

    pub fn transfer<C: GLCPU>(
        &mut self,
        cpu: &mut C,
        access: u32,
        address: u32,
        bytes: Option<&mut [u8]>,
        count: u32,
    ) -> i32 {
        if access > 4
            || count > TRANSFER_LIMIT
            || u64::from(address) + u64::from(count) > 0x1_0000_0000
        {
            return -9;
        }
        if access == 4 {
            if count == 0 || address == 0 || self.staged.is_some() {
                return -9;
            }
            let Some(bytes) = bytes else {
                return -9;
            };
            if bytes.len() < core::mem::size_of::<u64>() {
                return -9;
            }
            let Some(host) = cpu.contiguous_host_span(address, count as usize, Access::Read)
            else {
                return -9;
            };
            bytes[..8].copy_from_slice(&host.to_le_bytes());
            return 0;
        }
        if count == 0 {
            return 0;
        }
        if address == 0 || (access < 2 && bytes.is_none()) {
            return -9;
        }
        if let Some(captured) = self.captured.as_mut() {
            if access == 1 || access == 2 {
                let end = u64::from(address) + u64::from(count);
                if address < captured.address
                    || end > u64::from(captured.address) + captured.bytes.len() as u64
                {
                    return -9;
                }
                if access == 1 {
                    let Some(bytes) = bytes else {
                        return -9;
                    };
                    if bytes.len() < count as usize {
                        return -9;
                    }
                    let offset = (address - captured.address) as usize;
                    captured.bytes[offset..offset + count as usize]
                        .copy_from_slice(&bytes[..count as usize]);
                }
                return 0;
            }
        }
        let permission = if access == 1 || access == 2 {
            Access::Write
        } else {
            Access::Read
        };
        if permission == Access::Read {
            if let Some(staged) = self.staged.as_ref() {
                if address >= staged.address
                    && u64::from(address) + u64::from(count)
                        <= u64::from(staged.address) + staged.bytes.len() as u64
                {
                    if access == 0 {
                        let Some(bytes) = bytes else {
                            return -9;
                        };
                        if bytes.len() < count as usize {
                            return -9;
                        }
                        let offset = (address - staged.address) as usize;
                        bytes[..count as usize]
                            .copy_from_slice(&staged.bytes[offset..offset + count as usize]);
                    }
                    return 0;
                }
            }
        }
        if access < 2 {
            if let Some(bytes) = bytes.as_ref() {
                if bytes.len() < count as usize {
                    return -9;
                }
            }
        }
        let mut checked = 0usize;
        while checked < count as usize {
            let cursor = address.wrapping_add(checked as u32);
            let length =
                (count as usize - checked).min(0x1000 - (cursor & 0xFFF) as usize);
            if !cpu.span(cursor, length, permission) {
                if permission == Access::Read {
                    self.blocked_read = Some((address, count));
                }
                return -9;
            }
            checked += length;
        }
        if access >= 2 {
            return 0;
        }
        let bytes = bytes.expect("checked present for access < 2");
        let mut copied = 0usize;
        while copied < count as usize {
            let cursor = address.wrapping_add(copied as u32);
            let length =
                (count as usize - copied).min(0x1000 - (cursor & 0xFFF) as usize);
            if !cpu.span(cursor, length, permission) {
                return -9;
            }
            if access == 0 {
                if !cpu.read(cursor, &mut bytes[copied..copied + length]) {
                    return -9;
                }
            } else if !cpu.write(cursor, &bytes[copied..copied + length]) {
                return -9;
            }
            copied += length;
        }
        0
    }
}

struct MemoryTransfer<'a, C: GLCPU> {
    memory: &'a mut BrightonIOSGLMemory,
    cpu: &'a mut C,
}

impl<C: GLCPU> GLMemoryTransfer for MemoryTransfer<'_, C> {
    fn transfer(
        &mut self,
        access: u32,
        address: u32,
        bytes: Option<&mut [u8]>,
        count: u32,
    ) -> i32 {
        self.memory
            .transfer(self.cpu, access, address, bytes, count)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// CPU that can hand out a real contiguous host pointer for READ_SPAN.
    struct HostCpu {
        bytes: Vec<u8>,
    }

    impl GLCPU for HostCpu {
        fn register(&self, _index: usize) -> u32 {
            0
        }
        fn set_register(&mut self, _index: usize, _value: u32) {}
        fn context_id(&self) -> u32 {
            0
        }
        fn begin(&mut self) {}
        fn read32(&mut self, _address: u32) -> Option<u32> {
            None
        }
        fn span(&mut self, address: u32, count: usize, _access: Access) -> bool {
            count <= 0x1000 - (address & 0xFFF) as usize
                && (address as usize).checked_add(count).is_some_and(|end| end <= self.bytes.len())
        }
        fn read(&mut self, _address: u32, _dst: &mut [u8]) -> bool {
            false
        }
        fn write(&mut self, _address: u32, _src: &[u8]) -> bool {
            false
        }
        fn contiguous_span(&mut self, _address: u32, _count: usize, _access: Access) -> Option<u32> {
            None
        }
        fn contiguous_host_span(
            &mut self,
            address: u32,
            count: usize,
            _access: Access,
        ) -> Option<u64> {
            if count == 0 || (address as usize).checked_add(count)? > self.bytes.len() {
                return None;
            }
            Some(self.bytes.as_ptr() as u64 + address as u64)
        }
    }

    #[test]
    fn read_span_writes_the_host_pointer() {
        let mut cpu = HostCpu {
            bytes: vec![0x11; 0x2000],
        };
        let base = cpu.bytes.as_ptr() as u64;
        let mut memory = BrightonIOSGLMemory::new();
        let mut host = [0u8; 8];
        assert_eq!(memory.transfer(&mut cpu, 4, 0x1010, Some(&mut host), 64), 0);
        assert_eq!(u64::from_le_bytes(host), base + 0x1010);
        host = [0u8; 8];
        assert_eq!(memory.transfer(&mut cpu, 4, 0x2000, Some(&mut host), 4), -9);
        assert_eq!(host, [0u8; 8]);
    }
}


