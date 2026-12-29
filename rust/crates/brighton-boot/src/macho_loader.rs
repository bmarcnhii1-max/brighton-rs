//! Parses a 32-bit ARM Mach-O (`MH_MAGIC` / `CPU_TYPE_ARM`) and loads its
//! `LC_SEGMENT`s into iOS physical memory, at their linked (virtual) addresses
//! mapped through `physical_address_for_virtual`, the way iBoot places the
//! kernel in DRAM before handing it control with the MMU still off. Ported
//! from `engine/boot/MachOLoader.swift`.

use std::fmt;

use brighton_memory::{MemoryAccessError, MemoryBus};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MachOLoaderError {
    NotMachO,
    Not32BitArm,
    NoEntryPoint,
    MemoryWriteFailed(MemoryAccessError),
}

impl MachOLoaderError {
    pub fn user_message(&self) -> &'static str {
        "Brighton couldn't load this kernel binary."
    }

    pub fn developer_detail(&self) -> String {
        match self {
            Self::NotMachO => "Missing 32-bit Mach-O magic (0xFEEDFACE).".to_owned(),
            Self::Not32BitArm => "cputype is not CPU_TYPE_ARM (12).".to_owned(),
            Self::NoEntryPoint => "No LC_UNIXTHREAD load command found.".to_owned(),
            Self::MemoryWriteFailed(underlying) => underlying.to_string(),
        }
    }
}

impl fmt::Display for MachOLoaderError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{} ({})", self.user_message(), self.developer_detail())
    }
}

impl std::error::Error for MachOLoaderError {}

/// The entry point and initial register state a loaded kernel image should
/// start executing with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoadedKernelImage {
    /// Same layout as `Registers`' own storage: index 13 = sp, 14 = lr,
    /// 15 = pc. Everything XNU's `LC_UNIXTHREAD` specifies (typically all
    /// zero except pc, per the real reference kernel this was verified
    /// against).
    pub initial_registers: [u32; 16],

    /// One past the highest *physical* address any `LC_SEGMENT` occupies
    /// (`vmaddr + vmsize` after mapping, not just the file-backed portion: a
    /// segment's zero-fill tail still claims that range). Lets callers place
    /// anything else they need in iOS memory (like a `boot_args` struct)
    /// somewhere that's provably past the loaded kernel.
    pub highest_address_used: u32,
}

impl LoadedKernelImage {
    pub const PC_INDEX: usize = 15;

    pub fn entry_point_pc(&self) -> u32 {
        self.initial_registers[Self::PC_INDEX]
    }
}

pub struct MachOLoader;

impl MachOLoader {
    const MACH_HEADER_MAGIC_32: u32 = 0xFEED_FACE;
    const CPU_TYPE_ARM: i32 = 12;
    const LC_SEGMENT: u32 = 0x1;
    const LC_UNIXTHREAD: u32 = 0x5;
    const ARM_THREAD_STATE_COUNT: usize = 17;
    const PC_INDEX: usize = 15;
    const MACH_HEADER_SIZE: usize = 28;
    const SEGMENT_COMMAND_SIZE: usize = 56;

    fn read_u32_le(bytes: &[u8], offset: usize) -> u32 {
        u32::from_le_bytes([
            bytes[offset],
            bytes[offset + 1],
            bytes[offset + 2],
            bytes[offset + 3],
        ])
    }

    /// Loads the Mach-O into `memory`; `physical_address_for_virtual`
    /// translates linked virtual addresses to DRAM physical addresses.
    pub fn load<M, F>(
        mach_o: &[u8],
        memory: &mut M,
        physical_address_for_virtual: F,
    ) -> Result<LoadedKernelImage, MachOLoaderError>
    where
        M: MemoryBus + ?Sized,
        F: Fn(u32) -> u32,
    {
        if mach_o.len() < Self::MACH_HEADER_SIZE
            || Self::read_u32_le(mach_o, 0) != Self::MACH_HEADER_MAGIC_32
        {
            return Err(MachOLoaderError::NotMachO);
        }
        let cpu_type = Self::read_u32_le(mach_o, 4) as i32;
        if cpu_type != Self::CPU_TYPE_ARM {
            return Err(MachOLoaderError::Not32BitArm);
        }

        let ncmds = Self::read_u32_le(mach_o, 16) as usize;
        let mut offset = Self::MACH_HEADER_SIZE;
        let mut initial_registers: Option<[u32; 16]> = None;
        let mut highest_address_used: u32 = 0;

        for _ in 0..ncmds {
            if offset + 8 > mach_o.len() {
                break;
            }
            let cmd = Self::read_u32_le(mach_o, offset);
            let cmd_size = Self::read_u32_le(mach_o, offset + 4) as usize;
            if cmd_size < 8 || offset + cmd_size > mach_o.len() {
                break;
            }

            match cmd {
                Self::LC_SEGMENT => {
                    let segment_end = Self::load_segment(
                        mach_o,
                        offset,
                        memory,
                        &physical_address_for_virtual,
                    )?;
                    highest_address_used = highest_address_used.max(segment_end);
                }
                Self::LC_UNIXTHREAD => {
                    initial_registers =
                        Self::read_unix_thread_registers(mach_o, offset, cmd_size);
                }
                _ => {}
            }

            offset += cmd_size;
        }

        let mut registers = initial_registers.ok_or(MachOLoaderError::NoEntryPoint)?;
        registers[Self::PC_INDEX] =
            physical_address_for_virtual(registers[Self::PC_INDEX]);
        Ok(LoadedKernelImage {
            initial_registers: registers,
            highest_address_used,
        })
    }

    /// Convenience wrapper with an identity virtual-to-physical mapping.
    pub fn load_identity<M: MemoryBus + ?Sized>(
        mach_o: &[u8],
        memory: &mut M,
    ) -> Result<LoadedKernelImage, MachOLoaderError> {
        Self::load(mach_o, memory, |address| address)
    }

    /// Loads one segment's file-backed bytes into memory and returns the
    /// physical address one past everything this segment claims, including
    /// any zero-fill tail beyond what's file-backed.
    fn load_segment<M, F>(
        mach_o: &[u8],
        offset: usize,
        memory: &mut M,
        physical_address_for_virtual: &F,
    ) -> Result<u32, MachOLoaderError>
    where
        M: MemoryBus + ?Sized,
        F: Fn(u32) -> u32,
    {
        if offset + Self::SEGMENT_COMMAND_SIZE > mach_o.len() {
            return Ok(0);
        }

        let vmaddr = Self::read_u32_le(mach_o, offset + 24);
        let physical_address = physical_address_for_virtual(vmaddr);
        let vmsize = Self::read_u32_le(mach_o, offset + 28);
        let fileoff = Self::read_u32_le(mach_o, offset + 32) as usize;
        let filesize = Self::read_u32_le(mach_o, offset + 36) as usize;

        if filesize > 0 && fileoff + filesize <= mach_o.len() {
            let segment_data = &mach_o[fileoff..fileoff + filesize];
            memory
                .write_bytes(segment_data, physical_address)
                .map_err(MachOLoaderError::MemoryWriteFailed)?;
        }
        // vmsize can exceed filesize (zero-fill / .bss-style regions); a
        // freshly-allocated FlatPhysicalMemory already reads zero everywhere,
        // so there's nothing further to write for that gap. It still counts
        // toward highest_address_used below.
        Ok(physical_address.wrapping_add(vmsize))
    }

    fn read_unix_thread_registers(
        mach_o: &[u8],
        offset: usize,
        cmd_size: usize,
    ) -> Option<[u32; 16]> {
        if offset + 16 > mach_o.len() || cmd_size < 16 {
            return None;
        }
        let count = Self::read_u32_le(mach_o, offset + 12) as usize;
        let registers_offset = offset + 16;
        if count != Self::ARM_THREAD_STATE_COUNT
            || registers_offset + count * 4 > mach_o.len()
        {
            return None;
        }

        let mut registers = [0u32; 16];
        for (index, register) in registers.iter_mut().enumerate().take(13) {
            *register = Self::read_u32_le(mach_o, registers_offset + index * 4);
        }
        registers[13] = Self::read_u32_le(mach_o, registers_offset + 13 * 4);
        registers[14] = Self::read_u32_le(mach_o, registers_offset + 14 * 4);
        registers[15] = Self::read_u32_le(mach_o, registers_offset + 15 * 4);
        Some(registers)
    }
}
