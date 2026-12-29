//! Shared in-memory guest for hook tests.

#![allow(dead_code)]

use std::cell::RefCell;
use std::collections::HashSet;
use std::rc::Rc;

use brighton_hooks::{Access, GuestMemory};

struct Inner {
    ram: Vec<u8>,
    virtual_base: u32,
    physical_base: u32,
    code_pages: HashSet<u32>,
}

/// Linear guest RAM with optional separate physical base and code-page marks.
#[derive(Clone)]
pub struct TestMemory {
    inner: Rc<RefCell<Inner>>,
}

impl TestMemory {
    pub fn new(base: u32, length: usize) -> Self {
        Self::mapped(base, base, length)
    }

    pub fn zero(length: usize) -> Self {
        Self::new(0, length)
    }

    pub fn mapped(virtual_base: u32, physical_base: u32, length: usize) -> Self {
        Self {
            inner: Rc::new(RefCell::new(Inner {
                ram: vec![0u8; length],
                virtual_base,
                physical_base,
                code_pages: HashSet::new(),
            })),
        }
    }

    fn index(&self, address: u32) -> Option<usize> {
        let inner = self.inner.borrow();
        let relative = address.checked_sub(inner.virtual_base)? as usize;
        if relative < inner.ram.len() {
            Some(relative)
        } else {
            None
        }
    }

    pub fn write_bytes(&self, address: u32, bytes: &[u8]) {
        let index = self.index(address).expect("write_bytes address out of range");
        let mut inner = self.inner.borrow_mut();
        assert!(index + bytes.len() <= inner.ram.len(), "write past RAM");
        inner.ram[index..index + bytes.len()].copy_from_slice(bytes);
    }

    pub fn write_word32(&self, value: u32, address: u32) {
        self.write_bytes(address, &value.to_le_bytes());
    }

    pub fn write_word16(&self, value: u16, address: u32) {
        self.write_bytes(address, &value.to_le_bytes());
    }

    pub fn write_byte(&self, value: u8, address: u32) {
        self.write_bytes(address, &[value]);
    }

    pub fn read_bytes(&self, address: u32, count: usize) -> Vec<u8> {
        let index = self.index(address).expect("read_bytes address out of range");
        let inner = self.inner.borrow();
        assert!(index + count <= inner.ram.len(), "read past RAM");
        inner.ram[index..index + count].to_vec()
    }

    pub fn read_word32(&self, address: u32) -> u32 {
        let bytes = self.read_bytes(address, 4);
        u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])
    }

    pub fn read_word16(&self, address: u32) -> u16 {
        let bytes = self.read_bytes(address, 2);
        u16::from_le_bytes([bytes[0], bytes[1]])
    }

    pub fn mark_code_page(&self, physical_address: u32) {
        self.inner
            .borrow_mut()
            .code_pages
            .insert(physical_address & 0xFFFF_F000);
    }
}

impl GuestMemory for TestMemory {
    fn translate(&mut self, virtual_address: u32, _access: Access) -> Option<u32> {
        let inner = self.inner.borrow();
        let relative = virtual_address.checked_sub(inner.virtual_base)?;
        if (relative as usize) >= inner.ram.len() {
            return None;
        }
        inner.physical_base.checked_add(relative)
    }

    fn is_code_page(&self, physical_address: u32) -> bool {
        self.inner
            .borrow()
            .code_pages
            .contains(&(physical_address & 0xFFFF_F000))
    }

    fn read_physical(&mut self, physical_address: u32, buffer: &mut [u8]) -> bool {
        let inner = self.inner.borrow();
        let Some(relative) = physical_address.checked_sub(inner.physical_base) else {
            return false;
        };
        let start = relative as usize;
        if start
            .checked_add(buffer.len())
            .is_none_or(|end| end > inner.ram.len())
        {
            return false;
        }
        buffer.copy_from_slice(&inner.ram[start..start + buffer.len()]);
        true
    }

    fn write_physical(&mut self, physical_address: u32, bytes: &[u8]) -> bool {
        let mut inner = self.inner.borrow_mut();
        let Some(relative) = physical_address.checked_sub(inner.physical_base) else {
            return false;
        };
        let start = relative as usize;
        if start
            .checked_add(bytes.len())
            .is_none_or(|end| end > inner.ram.len())
        {
            return false;
        }
        inner.ram[start..start + bytes.len()].copy_from_slice(bytes);
        true
    }
}
