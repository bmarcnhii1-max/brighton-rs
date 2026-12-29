//! iOS physical/virtual memory layout, ported from
//! `engine/boot/IOSMemoryLayout.swift`.

use std::fmt;
use std::ops::Range;

use crate::device::BrightonDevice;

/// DRAM starts at 0x40000000, while 0x80000000 contains peripheral windows;
/// the kernel maps DRAM linearly from virtual 0x80000000.
pub struct IOSMemoryLayout;

impl IOSMemoryLayout {
    pub const LOW_SRAM_BASE: u32 = 0;
    pub const LOW_SRAM_SIZE: usize = 0x0010_0000;

    pub const RAM_PHYSICAL_BASE: u32 = 0x4000_0000;
    pub const RAM_SIZE: usize = 1024 * 1024 * 1024;
    pub const KERNEL_VIRTUAL_BASE: u32 = 0x8000_0000;

    /// Synthetic kernels use a disk outside DRAM to preserve their page budget;
    /// the kernel memory device can reach it through `bcopy_phys`.
    pub const EXTERNAL_DISK_BASE: u32 = 0xC000_0000;
    pub const EXTERNAL_DISK_LIMIT: usize = 1 << 30;

    pub fn low_sram_range() -> Range<u32> {
        Self::LOW_SRAM_BASE..(Self::LOW_SRAM_BASE.wrapping_add(Self::LOW_SRAM_SIZE as u32))
    }

    pub fn ram_physical_range() -> Range<u32> {
        Self::RAM_PHYSICAL_BASE
            ..(Self::RAM_PHYSICAL_BASE.wrapping_add(Self::RAM_SIZE as u32))
    }

    /// Validates an iOS RAM size for the given kernel virtual base.
    ///
    /// `bytes` is an `i64` so negative values reach the same validation the
    /// Swift `Int` API applies.
    pub fn validate_ram_size(
        bytes: i64,
        kernel_virtual_base: u32,
    ) -> Result<(), ConfigurationError> {
        // Physical 0x80000000 starts the A4 peripheral windows.
        if bytes < (256 << 20)
            || bytes > Self::RAM_SIZE as i64
            || bytes % (256 << 20) != 0
        {
            return Err(ConfigurationError::InvalidRAMSize);
        }
        // 7C145 starts at 0xc0000000, a 1 GiB linear map wraps its kernel pointers.
        if u64::from(kernel_virtual_base) + bytes as u64 > u64::from(u32::MAX) {
            return Err(ConfigurationError::KernelAddressOverflow);
        }
        Ok(())
    }

    pub fn framebuffer_address(ram_bytes: usize, device: &BrightonDevice) -> u32 {
        Self::RAM_PHYSICAL_BASE
            .wrapping_add(ram_bytes as u32)
            .wrapping_sub(device.framebuffer_size())
    }

    /// Translates through the kernel linear map.
    pub fn physical_from_kernel_virtual(address: u32) -> u32 {
        address
            .wrapping_sub(Self::KERNEL_VIRTUAL_BASE)
            .wrapping_add(Self::RAM_PHYSICAL_BASE)
    }

    /// Translates through the kernel linear map.
    pub fn kernel_virtual_from_physical(address: u32) -> u32 {
        address
            .wrapping_sub(Self::RAM_PHYSICAL_BASE)
            .wrapping_add(Self::KERNEL_VIRTUAL_BASE)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConfigurationError {
    InvalidRAMSize,
    KernelAddressOverflow,
}

impl ConfigurationError {
    pub fn error_description(&self) -> &'static str {
        match self {
            Self::InvalidRAMSize => "ios RAM must be 256, 512, 768 or 1024 MiB",
            Self::KernelAddressOverflow => "ios RAM exceeds the kernel virtual address range",
        }
    }
}

impl fmt::Display for ConfigurationError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.error_description())
    }
}

impl std::error::Error for ConfigurationError {}
