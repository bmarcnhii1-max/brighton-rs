//! The memory device of 10B500 and 9B206 truncates byte offsets at 4 GB and
//! reserves the disk in RAM; keep its buffer mapping and completion code,
//! serve md0 from a host file instead. Ported from
//! `engine/boot/BrightonBlockDisk.swift`.

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::Path;

use brighton_firmware::hfs::HFSPlusError;
use brighton_memory::MemoryAccessError;

use crate::memory_layout::IOSMemoryLayout;

const PAGE_SIZE: usize = 4096;

/// CPU view needed by the block disk trap handler. The real CPU/session
/// implements these over its MMU and memory bus; tests use a linear-mapped
/// implementation over `brighton_memory::MemoryBus`.
pub trait BlockDiskCpu {
    fn register(&self, index: usize) -> u32;
    fn set_register(&mut self, index: usize, value: u32);

    fn pc(&self) -> u32 {
        self.register(15)
    }
    fn set_pc(&mut self, value: u32) {
        self.set_register(15, value);
    }

    fn read_data(&mut self, address: u32, width: usize) -> Result<u32, MemoryAccessError>;
    fn write_data(
        &mut self,
        value: u32,
        address: u32,
        width: usize,
    ) -> Result<(), MemoryAccessError>;

    /// Translates a guest virtual address to a physical address. `is_write`
    /// selects the MMU access permission, matching Swift's
    /// `translatedAddress(_:access:)`.
    fn translate_address(
        &mut self,
        address: u32,
        is_write: bool,
    ) -> Result<u32, MemoryAccessError>;

    /// Whether `physical` names RAM that the disks may address.
    fn has_physical_ram(&mut self, physical: u32) -> bool;

    fn read_physical_bytes(&mut self, physical: u32, buffer: &mut [u8]) -> bool;
    fn write_physical_bytes(&mut self, physical: u32, bytes: &[u8]) -> bool;
    fn write_physical_byte(&mut self, value: u8, physical: u32)
        -> Result<(), MemoryAccessError>;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BlockDiskError {
    Hfs(HFSPlusError),
    Memory(MemoryAccessError),
}

impl From<HFSPlusError> for BlockDiskError {
    fn from(error: HFSPlusError) -> Self {
        Self::Hfs(error)
    }
}

impl From<MemoryAccessError> for BlockDiskError {
    fn from(error: MemoryAccessError) -> Self {
        Self::Memory(error)
    }
}

impl BlockDiskError {
    pub fn corrupt(what: impl Into<String>) -> Self {
        Self::Hfs(HFSPlusError::corrupt(what))
    }

    pub fn unsupported(what: impl Into<String>) -> Self {
        Self::Hfs(HFSPlusError::unsupported(what))
    }
}

impl fmt::Display for BlockDiskError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Hfs(error) => write!(formatter, "{error}"),
            Self::Memory(error) => write!(formatter, "{error}"),
        }
    }
}

impl std::error::Error for BlockDiskError {}

fn io_corrupt(context: &str, error: std::io::Error) -> HFSPlusError {
    HFSPlusError::corrupt(format!("{context}: {error}"))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Slot {
    Register(usize),
    Stack(u32),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Abi {
    pub capacity_command: usize,
    pub capacity_data: usize,
    pub capacity_result: usize,
    pub compare_register: usize,
    pub compare_value: u32,
    pub mapped_buffer: u32,
    pub completion_buffer: usize,
    pub raw_uio: usize,
    pub raw_segment: usize,
    pub raw_high: usize,
    pub kernel_virtual_base: u32,
}

impl Abi {
    pub const DEFAULT: Abi = Abi {
        capacity_command: 6,
        capacity_data: 4,
        capacity_result: 8,
        compare_register: 1,
        compare_value: 0x6417,
        mapped_buffer: 8,
        completion_buffer: 4,
        raw_uio: 4,
        raw_segment: 5,
        raw_high: 8,
        kernel_virtual_base: 0x8000_0000,
    };
}

const IOS6_SIGNATURES: &[(u32, &[u8])] = &[
    (
        0x8009_7474,
        &[
            0xF0, 0xB5, 0x03, 0xAF, 0x2D, 0xE9, 0x00, 0x05, 0x20, 0xF0, 0x7F, 0x40, 0x0C,
            0x46, 0x10, 0x28,
        ],
    ),
    (
        0x8009_7534,
        &[
            0x46, 0xF2, 0x17, 0x41, 0x19, 0x20, 0xC4, 0xF2, 0x04, 0x01, 0x8E, 0x42, 0x1C,
            0xDC, 0x46, 0xF2,
        ],
    ),
    (
        0x8009_7704,
        &[
            0x05, 0xEB, 0xC5, 0x00, 0xA0, 0x46, 0x06, 0xEB, 0x80, 0x04, 0x06, 0x46, 0x40,
            0x46, 0x05, 0xF0,
        ],
    ),
    (
        0x8009_7772,
        &[
            0x60, 0x68, 0x43, 0xF6, 0x88, 0x01, 0xC0, 0xF2, 0x29, 0x01, 0x79, 0x44, 0x00,
            0x03, 0x51, 0xF8,
        ],
    ),
    (
        0x8009_7908,
        &[
            0x20, 0x46, 0x00, 0x21, 0x05, 0xF0, 0x7E, 0xFA, 0x20, 0x46, 0x05, 0xF0, 0x5F,
            0xFE, 0x03, 0xB0,
        ],
    ),
    (
        0x8009_D178,
        &[
            0xD0, 0xE9, 0x12, 0x01, 0x70, 0x47, 0x00, 0xBF, 0xD0, 0xE9, 0x10, 0x01, 0x70,
            0x47, 0x00, 0xBF,
        ],
    ),
];

const IOS5_SIGNATURES: &[(u32, &[u8])] = &[
    (
        0x8008_84BC,
        &[
            0xF0, 0xB5, 0x03, 0xAF, 0x2D, 0xE9, 0x00, 0x05, 0x0C, 0x46, 0x20, 0xF0, 0x7F,
            0x41, 0x06, 0x20,
        ],
    ),
    (
        0x8008_8516,
        &[
            0x20, 0x46, 0x22, 0xF1, 0xDA, 0xF9, 0x41, 0x46, 0x23, 0x46, 0x02, 0x46, 0x50,
            0x46, 0x22, 0xF1,
        ],
    ),
    (
        0x8008_8520,
        &[
            0x02, 0x46, 0x50, 0x46, 0x22, 0xF1, 0x1E, 0xF9, 0x25, 0x61, 0xBD, 0xE8, 0x00,
            0x05, 0xF0, 0xBD,
        ],
    ),
    (
        0x8008_8528,
        &[
            0x25, 0x61, 0xBD, 0xE8, 0x00, 0x05, 0xF0, 0xBD, 0x2C, 0x36, 0x2E, 0x80, 0x80,
            0xB5, 0x6F, 0x46,
        ],
    ),
    (
        0x8008_854C,
        &[
            0xF0, 0xB5, 0x03, 0xAF, 0x4D, 0xF8, 0x04, 0x8D, 0x20, 0xF0, 0x7F, 0x45, 0x14,
            0x46, 0x0E, 0x46,
        ],
    ),
    (
        0x8008_8574,
        &[
            0x46, 0xF2, 0x17, 0x41, 0x19, 0x20, 0xC4, 0xF2, 0x04, 0x01, 0x8E, 0x42, 0x18,
            0xDC, 0x46, 0xF2,
        ],
    ),
    (
        0x8008_8688,
        &[
            0xF0, 0xB5, 0x03, 0xAF, 0x2D, 0xE9, 0x00, 0x0D, 0x83, 0xB0, 0x01, 0x46, 0xDF,
            0xF8, 0x0C, 0x82,
        ],
    ),
    (
        0x8008_86D8,
        &[
            0x01, 0x96, 0x30, 0x46, 0x25, 0x46, 0x05, 0xF0, 0xB7, 0xFD, 0x21, 0x69, 0xA1,
            0xFB, 0x00, 0x60,
        ],
    ),
    (
        0x8008_8730,
        &[
            0x64, 0x68, 0x58, 0xF8, 0x2A, 0x50, 0x01, 0x98, 0x05, 0xF0, 0xC0, 0xFB, 0x22,
            0x03, 0xDB, 0xF8,
        ],
    ),
    (
        0x8008_888E,
        &[
            0x20, 0x46, 0x00, 0x21, 0x05, 0xF0, 0x33, 0xFB, 0x20, 0x46, 0x05, 0xF0, 0x10,
            0xFF, 0x03, 0xB0,
        ],
    ),
    (
        0x8008_E250,
        &[
            0xD0, 0xE9, 0x12, 0x01, 0x70, 0x47, 0x00, 0xBF, 0xD0, 0xE9, 0x10, 0x01, 0x70,
            0x47, 0x00, 0xBF,
        ],
    ),
];

const IOS3_SIGNATURES: &[(u32, &[u8])] = &[
    (
        0xC007_20BA,
        &[
            0x35, 0x4B, 0x9C, 0x42, 0x2C, 0xD0, 0x0B, 0xD9, 0x34, 0x4B, 0x9C, 0x42, 0x28,
            0xD0, 0x27, 0xD3,
        ],
    ),
    (
        0xC007_22C0,
        &[
            0x01, 0x46, 0x40, 0x46, 0x05, 0xF0, 0x4E, 0xFB, 0x40, 0x46, 0x05, 0xF0, 0xA9,
            0xFB, 0xD4, 0xF8,
        ],
    ),
    (
        0xC007_230A,
        &[
            0x40, 0x46, 0x03, 0xA9, 0x05, 0xF0, 0x03, 0xFF, 0x00, 0x28, 0x40, 0xF0, 0xE8,
            0x80, 0x78, 0x4B,
        ],
    ),
    (
        0xC007_2318,
        &[
            0x78, 0x4B, 0x61, 0x68, 0xAA, 0x46, 0x4F, 0xF0, 0x00, 0x0B, 0xF0, 0x58, 0x0B,
            0x03, 0x02, 0x03,
        ],
    ),
    (
        0xC007_24BE,
        &[
            0x40, 0x46, 0x05, 0xF0, 0x50, 0xFE, 0x40, 0x46, 0x00, 0x21, 0x05, 0xF0, 0x4C,
            0xFA, 0x40, 0x46,
        ],
    ),
    (
        0xC007_24C4,
        &[
            0x40, 0x46, 0x00, 0x21, 0x05, 0xF0, 0x4C, 0xFA, 0x40, 0x46, 0x06, 0xF0, 0xF1,
            0xFD, 0xED, 0xE6,
        ],
    ),
    (
        0xC007_2236,
        &[
            0x30, 0x46, 0xB1, 0xF0, 0x88, 0xFD, 0x29, 0x03, 0x41, 0xEA, 0x14, 0x51, 0x33,
            0x46, 0x02, 0x46,
        ],
    ),
    (
        0xC007_2244,
        &[
            0x02, 0x46, 0x20, 0x03, 0x1A, 0xEB, 0x00, 0x0A, 0x4B, 0xEB, 0x01, 0x0B, 0x50,
            0x46, 0x59, 0x46,
        ],
    ),
    (
        0xC007_2258,
        &[
            0xC6, 0xF8, 0x10, 0x80, 0xBD, 0xE8, 0x00, 0x0D, 0xF0, 0xBD, 0x06, 0x20, 0xFA,
            0xE7, 0x07, 0x23,
        ],
    ),
    (
        0xC007_78EC,
        &[
            0x81, 0x62, 0x21, 0xB1, 0x03, 0x6A, 0x43, 0xF4, 0x00, 0x23, 0x03, 0x62, 0x70,
            0x47, 0x03, 0x6A,
        ],
    ),
    (
        0xC007_7950,
        &[
            0x00, 0x6B, 0x70, 0x47, 0x01, 0x63, 0x70, 0x47, 0xC0, 0x6A, 0x70, 0x47, 0xC1,
            0x62, 0x70, 0x47,
        ],
    ),
    (
        0xC007_7A20,
        &[
            0x00, 0xF1, 0x48, 0x00, 0x03, 0xC8, 0x70, 0x47, 0x00, 0xF1, 0x40, 0x00, 0x03,
            0xC8, 0x70, 0x47,
        ],
    ),
    (
        0xC012_3D4C,
        &[
            0x00, 0xB1, 0x80, 0x69, 0x70, 0x47, 0x00, 0xBF, 0x00, 0xB1, 0x81, 0x61, 0x70,
            0x47, 0x00, 0xBF,
        ],
    ),
];

/// Where the instructions of one kernel's `memdev.c` sit. Both kernels are
/// built from the same source, so the stops do the same work and only the
/// addresses and registers the compiler picked differ.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Profile {
    pub name: &'static str,
    signatures: &'static [(u32, &'static [u8])],
    /// `mdev[0].mdSecsize`
    pub sector_size: u32,
    /// `mdevioctl` at the `movw r1, #0x6417` that starts the command compare:
    /// r4 is the argument, r5 the minor and r6 the command, `capacity_resume`
    /// is the instruction after it and `capacity_return` the epilogue that
    /// returns r8.
    pub capacity: u32,
    pub capacity_resume: u32,
    pub capacity_return: u32,
    /// `mdevstrategy` once the buf's count is read: `entry_buffer` holds the
    /// buf, `entry_keep` is where the code at `entry_resume` (the `buf_map`
    /// call) reads it from.
    pub entry: u32,
    pub entry_buffer: usize,
    pub entry_keep: Slot,
    pub entry_resume: u32,
    /// The first instruction after `buf_map`, with the buf in
    /// `transfer_buffer`, and the `buf_unmap` call that ends the strategy
    /// routine.
    pub transfer: u32,
    pub transfer_buffer: Slot,
    pub transfer_resume: u32,
    /// The `buf_seterror(bp, 0)` that would clear the error the transfer left,
    /// and the call after it.
    pub completion: u32,
    pub completion_resume: u32,
    /// `mdevrw`: the instruction that loads the uio into r0 for `uio_resid`,
    /// the one that moves the resid into the length of `uiomove64`, and the
    /// store that restores the uio's segment flag at the end.
    pub raw_start: u32,
    pub raw_start_resume: u32,
    pub raw_length: u32,
    pub raw_length_resume: u32,
    pub raw_finish: u32,
    pub raw_finish_resume: u32,
    pub abi: Abi,
}

impl Profile {
    /// 10B500, iOS 6.1.6, the iPod touch 4.
    pub const IOS6: Profile = Profile {
        name: "10B500",
        signatures: IOS6_SIGNATURES,
        sector_size: 0x8032_B018,
        capacity: 0x8009_7534,
        capacity_resume: 0x8009_7538,
        capacity_return: 0x8009_76B4,
        entry: 0x8009_7704,
        entry_buffer: 4,
        entry_keep: Slot::Register(8),
        entry_resume: 0x8009_7758,
        transfer: 0x8009_7772,
        transfer_buffer: Slot::Register(5),
        transfer_resume: 0x8009_7902,
        completion: 0x8009_7908,
        completion_resume: 0x8009_7910,
        raw_start: 0x8009_74D2,
        raw_start_resume: 0x8009_74D4,
        raw_length: 0x8009_74D8,
        raw_length_resume: 0x8009_74DA,
        raw_finish: 0x8009_74E4,
        raw_finish_resume: 0x8009_74E6,
        abi: Abi::DEFAULT,
    };

    /// 9B206, iOS 5.1.1, the iPad. The buf is spilled to the stack where
    /// 10B500 keeps it in registers.
    pub const IOS5: Profile = Profile {
        name: "9B206",
        signatures: IOS5_SIGNATURES,
        sector_size: 0x802E_363C,
        capacity: 0x8008_8574,
        capacity_resume: 0x8008_8578,
        capacity_return: 0x8008_867C,
        entry: 0x8008_86D8,
        entry_buffer: 6,
        entry_keep: Slot::Stack(4),
        entry_resume: 0x8008_871E,
        transfer: 0x8008_8730,
        transfer_buffer: Slot::Stack(4),
        transfer_resume: 0x8008_8888,
        completion: 0x8008_888E,
        completion_resume: 0x8008_8896,
        raw_start: 0x8008_8516,
        raw_start_resume: 0x8008_8518,
        raw_length: 0x8008_8520,
        raw_length_resume: 0x8008_8522,
        raw_finish: 0x8008_8528,
        raw_finish_resume: 0x8008_852A,
        abi: Abi::DEFAULT,
    };

    /// 7C145, iOS 3.1.1, the iPod touch 3. `bcopy_phys` only addresses linear
    /// DRAM, so external disk pages cannot back md0.
    pub const IOS3: Profile = Profile {
        name: "7C145",
        signatures: IOS3_SIGNATURES,
        sector_size: 0xC022_643C,
        capacity: 0xC007_20BA,
        capacity_resume: 0xC007_20BC,
        capacity_return: 0xC007_20A6,
        entry: 0xC007_22C0,
        entry_buffer: 8,
        entry_keep: Slot::Register(8),
        entry_resume: 0xC007_230A,
        transfer: 0xC007_2318,
        transfer_buffer: Slot::Register(8),
        transfer_resume: 0xC007_24BE,
        completion: 0xC007_24C4,
        completion_resume: 0xC007_24CC,
        raw_start: 0xC007_2236,
        raw_start_resume: 0xC007_2238,
        raw_length: 0xC007_2244,
        raw_length_resume: 0xC007_2250,
        raw_finish: 0xC007_2258,
        raw_finish_resume: 0xC007_225C,
        abi: Abi {
            capacity_command: 4,
            capacity_data: 8,
            capacity_result: 6,
            compare_register: 3,
            compare_value: 0x4008_6440,
            mapped_buffer: 12,
            completion_buffer: 8,
            raw_uio: 6,
            raw_segment: 8,
            raw_high: 11,
            kernel_virtual_base: 0xC000_0000,
        },
    };

    pub const ALL: [Profile; 3] = [Self::IOS6, Self::IOS5, Self::IOS3];

    /// The code signatures that identify this kernel profile.
    pub fn signatures(&self) -> &'static [(u32, &'static [u8])] {
        self.signatures
    }

    pub fn stops(&self) -> HashSet<u32> {
        [
            self.capacity,
            self.entry,
            self.transfer,
            self.completion,
            self.raw_start,
            self.raw_length,
            self.raw_finish,
        ]
        .into_iter()
        .collect()
    }

    fn is_stop(&self, address: u32) -> bool {
        address == self.capacity
            || address == self.entry
            || address == self.transfer
            || address == self.completion
            || address == self.raw_start
            || address == self.raw_length
            || address == self.raw_finish
    }
}

#[derive(Debug, Clone, Copy)]
struct RawTransfer {
    slot: usize,
    offset: u64,
    count: usize,
    residual: u64,
    reading: bool,
}

enum DiskStorage {
    Persistent {
        file: File,
    },
    Private {
        file: File,
        size: u64,
        pages: HashMap<u64, Box<[u8; PAGE_SIZE]>>,
    },
}

impl DiskStorage {
    fn read_at(&mut self, offset: u64, out: &mut [u8]) -> Result<(), HFSPlusError> {
        match self {
            Self::Persistent { file, .. } => {
                file.seek(SeekFrom::Start(offset))
                    .map_err(|error| io_corrupt("host disk seek", error))?;
                file.read_exact(out)
                    .map_err(|error| io_corrupt("host disk read", error))?;
                Ok(())
            }
            Self::Private { file, size, pages } => {
                let mut remaining = out;
                let mut cursor = offset;
                while !remaining.is_empty() {
                    let page_index = cursor / PAGE_SIZE as u64;
                    let within = (cursor % PAGE_SIZE as u64) as usize;
                    let chunk = remaining.len().min(PAGE_SIZE - within);
                    if let Some(page) = pages.get(&page_index) {
                        remaining[..chunk]
                            .copy_from_slice(&page[within..within + chunk]);
                    } else {
                        let page_start = page_index * PAGE_SIZE as u64;
                        if page_start >= *size {
                            remaining[..chunk].fill(0);
                        } else {
                            file.seek(SeekFrom::Start(cursor))
                                .map_err(|error| io_corrupt("host disk seek", error))?;
                            file.read_exact(&mut remaining[..chunk])
                                .map_err(|error| io_corrupt("host disk read", error))?;
                        }
                    }
                    cursor += chunk as u64;
                    remaining = &mut remaining[chunk..];
                }
                Ok(())
            }
        }
    }

    fn write_at(&mut self, offset: u64, input: &[u8]) -> Result<(), HFSPlusError> {
        match self {
            Self::Persistent { file, .. } => {
                file.seek(SeekFrom::Start(offset))
                    .map_err(|error| io_corrupt("host disk seek", error))?;
                file.write_all(input)
                    .map_err(|error| io_corrupt("host disk write", error))?;
                Ok(())
            }
            Self::Private { file, size, pages } => {
                let mut remaining = input;
                let mut cursor = offset;
                while !remaining.is_empty() {
                    let page_index = cursor / PAGE_SIZE as u64;
                    let within = (cursor % PAGE_SIZE as u64) as usize;
                    let chunk = remaining.len().min(PAGE_SIZE - within);
                    if !pages.contains_key(&page_index) {
                        let mut page = Box::new([0u8; PAGE_SIZE]);
                        let page_start = page_index * PAGE_SIZE as u64;
                        if page_start < *size {
                            let page_length =
                                ((*size - page_start) as usize).min(PAGE_SIZE);
                            file.seek(SeekFrom::Start(page_start))
                                .map_err(|error| io_corrupt("host disk seek", error))?;
                            file.read_exact(&mut page[..page_length])
                                .map_err(|error| io_corrupt("host disk read", error))?;
                        }
                        pages.insert(page_index, page);
                    }
                    let page = pages
                        .get_mut(&page_index)
                        .expect("page was just inserted");
                    page[within..within + chunk]
                        .copy_from_slice(&remaining[..chunk]);
                    cursor += chunk as u64;
                    remaining = &remaining[chunk..];
                }
                Ok(())
            }
        }
    }

    fn flush(&mut self) -> Result<(), HFSPlusError> {
        match self {
            Self::Persistent { file, .. } => file
                .sync_all()
                .map_err(|error| io_corrupt("host disk flush", error)),
            Self::Private { .. } => Ok(()),
        }
    }
}

pub struct BrightonBlockDisk {
    pub profile: Profile,
    pub size: u64,
    storage: DiskStorage,
    scratch: u32,
    raw: HashMap<u32, RawTransfer>,
}

impl BrightonBlockDisk {
    pub const MAXIMUM_BYTES: u64 = 16 << 30;
    pub const SCRATCH_BYTES: usize = 1 << 20;

    /// The profile whose instructions the kernel holds, `None` for any other
    /// kernel.
    pub fn profile_for(kernel: &[u8]) -> Option<&'static Profile> {
        if kernel.len() < 28 || read_u32_le(kernel, 0) != 0xFEED_FACE {
            return None;
        }
        let mut segments: Vec<(u32, u32, u32)> = Vec::new();
        let mut cursor = 28usize;
        let commands = read_u32_le(kernel, 16) as usize;
        if commands > 128 {
            return None;
        }
        for _ in 0..commands {
            if cursor > kernel.len() - 8 {
                return None;
            }
            let length = read_u32_le(kernel, cursor + 4) as usize;
            if length < 8 || length > kernel.len() - cursor {
                return None;
            }
            if read_u32_le(kernel, cursor) == 1 && length >= 56 {
                segments.push((
                    read_u32_le(kernel, cursor + 24),
                    read_u32_le(kernel, cursor + 32),
                    read_u32_le(kernel, cursor + 36),
                ));
            }
            cursor += length;
        }
        Profile::ALL.iter().find(|profile| {
            profile.signatures.iter().all(|&(address, bytes)| {
                for &(base, offset, size) in &segments {
                    if address >= base {
                        let delta = u64::from(address - base);
                        let start = u64::from(offset) + delta;
                        if delta + bytes.len() as u64 <= u64::from(size)
                            && start + bytes.len() as u64 <= kernel.len() as u64
                        {
                            return &kernel[start as usize..start as usize + bytes.len()]
                                == bytes;
                        }
                    }
                }
                false
            })
        })
    }

    pub fn supports(kernel: &[u8]) -> bool {
        Self::profile_for(kernel).is_some()
    }

    pub fn open(
        path: &Path,
        persistent: bool,
        profile: Profile,
    ) -> Result<Self, HFSPlusError> {
        let metadata = fs::symlink_metadata(path)
            .map_err(|error| io_corrupt("host disk metadata", error))?;
        if metadata.file_type().is_symlink() || !metadata.is_file() {
            return Err(HFSPlusError::unsupported(
                "disk must be a sector-aligned regular file, at most 16 GiB",
            ));
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
            if metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
                return Err(HFSPlusError::unsupported(
                    "disk must be a sector-aligned regular file, at most 16 GiB",
                ));
            }
        }
        let size = metadata.len();
        // Mirrors brighton_host_disk.c's valid_size().
        if size == 0 || size > Self::MAXIMUM_BYTES || size % 512 != 0 {
            return Err(HFSPlusError::unsupported(
                "disk must be a sector-aligned regular file, at most 16 GiB",
            ));
        }
        let mut options = OpenOptions::new();
        options.read(true);
        if persistent {
            options.write(true);
        }
        let file = options
            .open(path)
            .map_err(|error| io_corrupt("host disk open", error))?;
        let storage = if persistent {
            DiskStorage::Persistent { file }
        } else {
            DiskStorage::Private {
                file,
                size,
                pages: HashMap::new(),
            }
        };
        Ok(Self {
            profile,
            size,
            storage,
            scratch: 0,
            raw: HashMap::new(),
        })
    }

    /// Opens with the default iOS 6 profile (10B500).
    pub fn open_default(path: &Path, persistent: bool) -> Result<Self, HFSPlusError> {
        Self::open(path, persistent, Profile::IOS6)
    }

    pub fn set_scratch(&mut self, address: u32) {
        self.scratch = address;
    }

    pub fn flush(&mut self) -> Result<(), HFSPlusError> {
        self.storage.flush()
    }

    pub fn transfer(
        &mut self,
        offset: u64,
        buffer: &mut [u8],
        reading: bool,
    ) -> Result<(), HFSPlusError> {
        let count = buffer.len();
        if count > Self::SCRATCH_BYTES
            || offset > self.size
            || count as u64 > self.size - offset
        {
            return Err(HFSPlusError::corrupt("disk transfer outside capacity"));
        }
        if reading {
            self.storage.read_at(offset, buffer)
        } else {
            self.storage.write_at(offset, buffer)
        }
    }

    fn copy_buffer<C: BlockDiskCpu + ?Sized>(
        &mut self,
        cpu: &mut C,
        address: u32,
        count: usize,
        offset: u64,
        reading: bool,
    ) -> Result<(), BlockDiskError> {
        if count > Self::SCRATCH_BYTES || u64::from(address) + count as u64 > 0x1_0000_0000 {
            return Err(BlockDiskError::corrupt("disk buffer bounds"));
        }
        let mut pages: Vec<(u32, usize)> = Vec::new();
        let mut done = 0usize;
        while done < count {
            let cursor = address.wrapping_add(done as u32);
            let run = (count - done).min(4096 - (cursor as usize & 4095));
            let physical = cpu.translate_address(cursor, reading)?;
            if !cpu.has_physical_ram(physical) {
                return Err(BlockDiskError::corrupt("disk buffer outside RAM"));
            }
            pages.push((physical, run));
            done += run;
        }
        done = 0;
        for (physical, run) in pages {
            // An executable buffer must invalidate translated code after a
            // disk read.
            if reading {
                let mut temp = vec![0u8; run];
                self.transfer(offset + done as u64, &mut temp, true)?;
                if !cpu.write_physical_bytes(physical, &temp) {
                    return Err(BlockDiskError::corrupt("disk buffer outside RAM"));
                }
                if run > 0 {
                    let first = temp[0];
                    cpu.write_physical_byte(first, physical)?;
                }
            } else {
                let mut temp = vec![0u8; run];
                if !cpu.read_physical_bytes(physical, &mut temp) {
                    return Err(BlockDiskError::corrupt("disk buffer outside RAM"));
                }
                self.transfer(offset + done as u64, &mut temp, false)?;
            }
            done += run;
        }
        Ok(())
    }

    fn complete_buffer<C: BlockDiskCpu + ?Sized>(
        &self,
        cpu: &mut C,
        buffer: u32,
        residual: u32,
        error: u32,
    ) -> Result<(), BlockDiskError> {
        let flags = cpu.read_data(buffer.wrapping_add(0x20), 4)?;
        cpu.write_data(error, buffer.wrapping_add(0x28), 4)?;
        let new_flags = if error == 0 {
            flags & !0x80000
        } else {
            flags | 0x80000
        };
        cpu.write_data(new_flags, buffer.wrapping_add(0x20), 4)?;
        cpu.write_data(residual, buffer.wrapping_add(0x34), 4)?;
        Ok(())
    }

    /// `uio_resid` is a word at `uio + 24` in both kernels; the word after it
    /// belongs to another field.
    fn uio_residual<C: BlockDiskCpu + ?Sized>(
        &self,
        cpu: &mut C,
        uio: u32,
    ) -> Result<u64, BlockDiskError> {
        Ok(u64::from(
            cpu.read_data(uio.wrapping_add(24), 4)?,
        ))
    }

    fn load_slot<C: BlockDiskCpu + ?Sized>(
        &self,
        slot: Slot,
        cpu: &mut C,
    ) -> Result<u32, BlockDiskError> {
        match slot {
            Slot::Register(index) => Ok(cpu.register(index)),
            Slot::Stack(offset) => {
                let sp = cpu.register(13);
                Ok(cpu.read_data(sp.wrapping_add(offset), 4)?)
            }
        }
    }

    fn store_slot<C: BlockDiskCpu + ?Sized>(
        &self,
        value: u32,
        slot: Slot,
        cpu: &mut C,
    ) -> Result<(), BlockDiskError> {
        match slot {
            Slot::Register(index) => {
                cpu.set_register(index, value);
                Ok(())
            }
            Slot::Stack(offset) => {
                let sp = cpu.register(13);
                cpu.write_data(value, sp.wrapping_add(offset), 4)?;
                Ok(())
            }
        }
    }

    pub fn handle<C: BlockDiskCpu + ?Sized>(
        &mut self,
        address: u32,
        cpu: &mut C,
    ) -> Result<bool, BlockDiskError> {
        let profile = self.profile;
        let abi = profile.abi;
        if !profile.is_stop(address) {
            return Ok(false);
        }
        if address == profile.capacity {
            let command = cpu.register(abi.capacity_command);
            if cpu.register(5) == 0 && (command == 0x4008_6419 || command == 0x4004_6419) {
                let sector = cpu.read_data(profile.sector_size, 4)?;
                if sector < 512 {
                    return Err(BlockDiskError::corrupt("memory device sector size"));
                }
                let blocks =
                    (self.size + u64::from(sector) - 1) / u64::from(sector);
                let capacity_data = cpu.register(abi.capacity_data);
                if command == 0x4008_6419 {
                    write64(cpu, blocks, capacity_data)?;
                } else {
                    cpu.write_data(blocks as u32, capacity_data, 4)?;
                }
                cpu.set_register(abi.capacity_result, 0);
                cpu.set_register(15, profile.capacity_return);
            } else {
                cpu.set_register(abi.compare_register, abi.compare_value);
                cpu.set_register(15, profile.capacity_resume);
            }
        } else if address == profile.entry {
            let buffer = cpu.register(profile.entry_buffer);
            if cpu.read_data(buffer.wrapping_add(0x38), 4)? & 0x00FF_FFFF != 0 {
                return Err(BlockDiskError::unsupported("only md0 is file-backed"));
            }
            let kept = cpu.register(profile.entry_buffer);
            self.store_slot(kept, profile.entry_keep, cpu)?;
            cpu.set_register(15, profile.entry_resume);
        } else if address == profile.transfer {
            let buffer = self.load_slot(profile.transfer_buffer, cpu)?;
            let count = cpu.read_data(buffer.wrapping_add(0x30), 4)?;
            let block = read64(cpu, buffer.wrapping_add(0x48))?;
            let sector = cpu.read_data(profile.sector_size, 4)?;
            let (offset, overflow) = block.overflowing_mul(u64::from(sector));
            let mut error: u32 = 0;
            let mut residual = count;
            if overflow || sector < 512 || offset > self.size {
                error = 22;
            } else if offset < self.size {
                let length = u64::from(count).min(self.size - offset);
                if length > Self::SCRATCH_BYTES as u64 {
                    error = 22;
                } else {
                    let sp = cpu.register(13);
                    let target = cpu.read_data(sp.wrapping_add(abi.mapped_buffer), 4)?;
                    let reading =
                        cpu.read_data(buffer.wrapping_add(0x20), 4)? & 1 != 0;
                    self.copy_buffer(cpu, target, length as usize, offset, reading)?;
                    residual = residual.wrapping_sub(length as u32);
                }
            }
            self.complete_buffer(cpu, buffer, residual, error)?;
            cpu.set_register(abi.completion_buffer, buffer);
            cpu.set_register(15, profile.transfer_resume);
        } else if address == profile.completion {
            // Retain EOF and error residuals through the iOS buf_unmap and
            // biodone.
            cpu.set_register(15, profile.completion_resume);
        } else if address == profile.raw_start {
            let raw_uio = cpu.register(abi.raw_uio);
            let uio = raw_uio;
            let offset = read64(cpu, uio.wrapping_add(8))?;
            let residual = self.uio_residual(cpu, uio)?;
            if offset > self.size || residual > i32::MAX as u64 {
                cpu.set_register(0, 22);
                cpu.set_register(15, profile.raw_finish);
                return Ok(true);
            }
            let occupied: HashSet<usize> =
                self.raw.values().map(|pending| pending.slot).collect();
            let Some(slot) = (0..16).find(|slot| !occupied.contains(slot)) else {
                return Err(BlockDiskError::unsupported(
                    "too many simultaneous raw disk requests",
                ));
            };
            let count = residual
                .min(self.size - offset)
                .min(65536) as usize;
            let reading = cpu.read_data(uio.wrapping_add(20), 4)? == 0;
            let physical = self.scratch.wrapping_add((slot * 65536) as u32);
            let page_physical = physical & !0xFFF;
            if !cpu.has_physical_ram(page_physical) {
                return Err(BlockDiskError::corrupt("disk scratch buffer"));
            }
            if reading {
                let mut temp = vec![0u8; count];
                self.transfer(offset, &mut temp, true)?;
                if !cpu.write_physical_bytes(page_physical, &temp) {
                    return Err(BlockDiskError::corrupt("disk scratch buffer"));
                }
            }
            self.raw.insert(
                uio,
                RawTransfer {
                    slot,
                    offset,
                    count,
                    residual,
                    reading,
                },
            );
            // uiomove's copyin/copyout require a kernel virtual buffer, even
            // when md0 is physical.
            let segment = cpu.register(abi.raw_segment);
            cpu.write_data(segment, uio.wrapping_add(16), 4)?;
            cpu.set_register(0, uio);
            let kernel_virtual = physical
                .wrapping_sub(IOSMemoryLayout::RAM_PHYSICAL_BASE)
                .wrapping_add(abi.kernel_virtual_base);
            cpu.set_register(10, kernel_virtual);
            cpu.set_register(abi.raw_high, 0);
            cpu.set_register(15, profile.raw_start_resume);
        } else if address == profile.raw_length {
            let uio = cpu.register(abi.raw_uio);
            let Some(pending) = self.raw.get(&uio) else {
                return Err(BlockDiskError::corrupt("missing raw disk transfer"));
            };
            let count = pending.count as u32;
            cpu.set_register(2, count);
            cpu.set_register(15, profile.raw_length_resume);
        } else {
            let uio = cpu.register(abi.raw_uio);
            if let Some(pending) = self.raw.remove(&uio) {
                let remaining = self.uio_residual(cpu, uio)?;
                if remaining > pending.residual
                    || pending.residual - remaining > pending.count as u64
                {
                    return Err(BlockDiskError::corrupt("raw disk residual"));
                }
                let moved = (pending.residual - remaining) as usize;
                if !pending.reading && moved > 0 {
                    let physical =
                        self.scratch.wrapping_add((pending.slot * 65536) as u32);
                    let page_physical = physical & !0xFFF;
                    if !cpu.has_physical_ram(page_physical) {
                        return Err(BlockDiskError::corrupt("disk scratch buffer"));
                    }
                    let mut temp = vec![0u8; moved];
                    if !cpu.read_physical_bytes(page_physical, &mut temp) {
                        return Err(BlockDiskError::corrupt("disk scratch buffer"));
                    }
                    self.transfer(pending.offset, &mut temp, false)?;
                }
                if cpu.register(0) == 0
                    && remaining > 0
                    && moved > 0
                    && pending.offset + (moved as u64) < self.size
                {
                    cpu.set_register(15, profile.raw_start);
                    return Ok(true);
                }
            }
            let segment = cpu.register(abi.raw_segment);
            cpu.write_data(segment, uio.wrapping_add(16), 4)?;
            cpu.set_register(15, profile.raw_finish_resume);
        }
        Ok(true)
    }
}

fn read_u32_le(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes([
        bytes[offset],
        bytes[offset + 1],
        bytes[offset + 2],
        bytes[offset + 3],
    ])
}

fn read64<C: BlockDiskCpu + ?Sized>(
    cpu: &mut C,
    address: u32,
) -> Result<u64, BlockDiskError> {
    let low = cpu.read_data(address, 4)?;
    let high = cpu.read_data(address.wrapping_add(4), 4)?;
    Ok(u64::from(low) | (u64::from(high) << 32))
}

fn write64<C: BlockDiskCpu + ?Sized>(
    cpu: &mut C,
    value: u64,
    address: u32,
) -> Result<(), BlockDiskError> {
    cpu.write_data(value as u32, address, 4)?;
    cpu.write_data((value >> 32) as u32, address.wrapping_add(4), 4)?;
    Ok(())
}
