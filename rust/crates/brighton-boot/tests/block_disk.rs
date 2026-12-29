//! Block disk backend and kernel trap handler tests, ported from
//! `tests/swift/platform/BrightonDiskTests.swift` with a synthetic backing
//! file and a small linear-mapped CPU over `SegmentedMemoryBus`.

use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use brighton_boot::{BlockDiskCpu, BrightonBlockDisk, Profile, Slot};
use brighton_memory::{
    FlatPhysicalMemory, MemoryAccessError, MemoryBus, SegmentedMemoryBus,
};

static COUNTER: AtomicU64 = AtomicU64::new(0);

struct TempDisk {
    path: PathBuf,
}

impl TempDisk {
    fn new(name: &str) -> Self {
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        let mut path = std::env::temp_dir();
        path.push(format!(
            "brighton-boot-{}-{}-{}.hfs",
            std::process::id(),
            id,
            name
        ));
        let _ = fs::remove_file(&path);
        Self { path }
    }

    fn path(&self) -> &Path {
        &self.path
    }

    /// Creates a sparse file of `size` bytes.
    fn sparse(&self, size: u64) {
        let file =
            brighton_firmware::host_files::create_host_disk_file(&self.path).unwrap();
        file.set_len(size).unwrap();
    }
}

impl Drop for TempDisk {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

const RAM_BASE: u32 = 0x4000_0000;
const RAM_SIZE: u32 = 8 << 20;

/// A linear-mapped CPU over an 8 MiB RAM bus: virtual 0x80000000 and
/// 0xC0000000 both map to physical 0x40000000, like the Swift test's page
/// tables plus linear map.
struct TestCpu {
    registers: [u32; 16],
    bus: SegmentedMemoryBus,
}

impl TestCpu {
    fn new() -> Self {
        let ram = FlatPhysicalMemory::new(RAM_SIZE as usize, RAM_BASE);
        Self {
            registers: [0; 16],
            bus: SegmentedMemoryBus::new(vec![Box::new(ram)]),
        }
    }

    fn map(address: u32) -> Option<u32> {
        if (0x8000_0000..0x8000_0000 + RAM_SIZE).contains(&address) {
            Some(address - 0x8000_0000 + RAM_BASE)
        } else if (0xC000_0000..0xC000_0000 + RAM_SIZE).contains(&address) {
            Some(address - 0xC000_0000 + RAM_BASE)
        } else {
            None
        }
    }

    fn read_word(&mut self, address: u32) -> u32 {
        self.read_data(address, 4).unwrap()
    }
}

impl BlockDiskCpu for TestCpu {
    fn register(&self, index: usize) -> u32 {
        self.registers[index]
    }

    fn set_register(&mut self, index: usize, value: u32) {
        self.registers[index] = value;
    }

    fn read_data(&mut self, address: u32, width: usize) -> Result<u32, MemoryAccessError> {
        let physical = self.translate_address(address, false)?;
        match width {
            1 => self.bus.read_byte(physical).map(u32::from),
            2 => self.bus.read_word16(physical).map(u32::from),
            4 => self.bus.read_word32(physical),
            _ => Err(MemoryAccessError::Misaligned { address, width }),
        }
    }

    fn write_data(
        &mut self,
        value: u32,
        address: u32,
        width: usize,
    ) -> Result<(), MemoryAccessError> {
        let physical = self.translate_address(address, true)?;
        match width {
            1 => self.bus.write_byte(value as u8, physical),
            2 => self.bus.write_word16(value as u16, physical),
            4 => self.bus.write_word32(value, physical),
            _ => Err(MemoryAccessError::Misaligned { address, width }),
        }
    }

    fn translate_address(
        &mut self,
        address: u32,
        _is_write: bool,
    ) -> Result<u32, MemoryAccessError> {
        Self::map(address).ok_or(MemoryAccessError::UnmappedAddress(address))
    }

    fn has_physical_ram(&mut self, physical: u32) -> bool {
        (RAM_BASE..RAM_BASE + RAM_SIZE).contains(&physical)
    }

    fn read_physical_bytes(&mut self, physical: u32, buffer: &mut [u8]) -> bool {
        match self.bus.read_bytes(buffer.len(), physical) {
            Ok(bytes) => {
                buffer.copy_from_slice(&bytes);
                true
            }
            Err(_) => false,
        }
    }

    fn write_physical_bytes(&mut self, physical: u32, bytes: &[u8]) -> bool {
        self.bus.write_bytes(bytes, physical).is_ok()
    }

    fn write_physical_byte(
        &mut self,
        value: u8,
        physical: u32,
    ) -> Result<(), MemoryAccessError> {
        self.bus.write_byte(value, physical)
    }
}

fn place(_profile: Profile, value: u32, slot: Slot, cpu: &mut TestCpu) {
    match slot {
        Slot::Register(index) => cpu.registers[index] = value,
        Slot::Stack(offset) => {
            let sp = cpu.registers[13];
            cpu.write_data(value, sp.wrapping_add(offset), 4).unwrap();
        }
    }
}

fn read_slot(slot: Slot, cpu: &mut TestCpu) -> u32 {
    match slot {
        Slot::Register(index) => cpu.registers[index],
        Slot::Stack(offset) => {
            let sp = cpu.registers[13];
            cpu.read_data(sp.wrapping_add(offset), 4).unwrap()
        }
    }
}

fn make_synthetic_kernel(profile: &Profile) -> Vec<u8> {
    let signatures = profile.signatures();
    let mut base = u32::MAX;
    let mut max_address = 0u32;
    for &(address, bytes) in signatures {
        base = base.min(address);
        max_address = max_address.max(address + bytes.len() as u32);
    }
    assert!(base != u32::MAX);
    let size = max_address - base;
    let fileoff = 28 + 56;
    let mut kernel = vec![0u8; fileoff + size as usize];
    kernel[0..4].copy_from_slice(&0xFEED_FACEu32.to_le_bytes());
    kernel[4..8].copy_from_slice(&12u32.to_le_bytes());
    kernel[16..20].copy_from_slice(&1u32.to_le_bytes());
    kernel[20..24].copy_from_slice(&56u32.to_le_bytes());
    let command = 28;
    kernel[command..command + 4].copy_from_slice(&1u32.to_le_bytes());
    kernel[command + 4..command + 8].copy_from_slice(&56u32.to_le_bytes());
    kernel[command + 24..command + 28].copy_from_slice(&base.to_le_bytes());
    kernel[command + 28..command + 32].copy_from_slice(&size.to_le_bytes());
    kernel[command + 32..command + 36]
        .copy_from_slice(&(fileoff as u32).to_le_bytes());
    kernel[command + 36..command + 40].copy_from_slice(&size.to_le_bytes());
    for &(address, bytes) in signatures {
        let offset = fileoff + (address - base) as usize;
        kernel[offset..offset + bytes.len()].copy_from_slice(bytes);
    }
    kernel
}

#[test]
fn profile_matching_uses_code_signatures_and_segments() {
    for profile in Profile::ALL {
        let kernel = make_synthetic_kernel(&profile);
        let matched = BrightonBlockDisk::profile_for(&kernel).unwrap();
        assert_eq!(matched.name, profile.name);
        assert!(BrightonBlockDisk::supports(&kernel));

        // One flipped byte inside a signature refuses the kernel.
        let mut broken = kernel.clone();
        let &(address, _) = profile.signatures().last().unwrap();
        let base = profile
            .signatures()
            .iter()
            .map(|(address, _)| *address)
            .min()
            .unwrap();
        let offset = 28 + 56 + (address - base) as usize;
        broken[offset] ^= 0xFF;
        assert!(BrightonBlockDisk::profile_for(&broken).is_none());
    }
    assert!(BrightonBlockDisk::profile_for(&vec![0u8; 64]).is_none());
    assert!(BrightonBlockDisk::profile_for(&[]).is_none());
}

#[test]
fn sparse_disk_transfers_above_four_gib_and_at_last_sector() {
    let temp = TempDisk::new("sparse");
    temp.sparse(BrightonBlockDisk::MAXIMUM_BYTES);
    let mut backend =
        BrightonBlockDisk::open_default(temp.path(), true).unwrap();
    let mut buffer = [0u8; 512];
    for offset in [
        0u64,
        (4u64 << 30) + 512,
        (8u64 << 30) + 512,
        BrightonBlockDisk::MAXIMUM_BYTES - 512,
    ] {
        buffer.fill(0x5A);
        backend.transfer(offset, &mut buffer, false).unwrap();
        buffer.fill(0);
        backend.transfer(offset, &mut buffer, true).unwrap();
        assert_eq!(buffer, [0x5A; 512]);
    }
    let mut one = [0u8; 1];
    assert!(backend
        .transfer(BrightonBlockDisk::MAXIMUM_BYTES, &mut one, false)
        .is_err());
    assert!(backend.transfer(u64::MAX, &mut one, true).is_err());
    backend.flush().unwrap();
    drop(backend);

    let mut file = File::open(temp.path()).unwrap();
    file.seek(SeekFrom::Start(BrightonBlockDisk::MAXIMUM_BYTES - 512))
        .unwrap();
    let mut byte = [0u8; 1];
    file.read_exact(&mut byte).unwrap();
    assert_eq!(byte[0], 0x5A);
}

#[test]
fn private_disk_changes_are_discarded_and_unsafe_files_rejected() {
    let temp = TempDisk::new("private");
    temp.sparse(4096);
    {
        let mut backend =
            BrightonBlockDisk::open_default(temp.path(), false).unwrap();
        let mut byte = [0xAAu8; 1];
        backend.transfer(0, &mut byte, false).unwrap();
        backend.flush().unwrap();
    }
    assert_eq!(fs::read(temp.path()).unwrap()[0], 0);

    // Symlinks are rejected when the host allows creating one.
    let link = temp.path().with_extension("link");
    let _ = fs::remove_file(&link);
    let linked = {
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(temp.path(), &link).is_ok()
        }
        #[cfg(windows)]
        {
            std::os::windows::fs::symlink_file(temp.path(), &link).is_ok()
        }
    };
    if linked {
        assert!(BrightonBlockDisk::open_default(&link, true).is_err());
        let _ = fs::remove_file(&link);
    }

    let oversized = TempDisk::new("oversized");
    oversized.sparse(BrightonBlockDisk::MAXIMUM_BYTES + 512);
    assert!(BrightonBlockDisk::open_default(oversized.path(), true).is_err());

    let misaligned = TempDisk::new("misaligned");
    misaligned.sparse(513);
    assert!(BrightonBlockDisk::open_default(misaligned.path(), true).is_err());

    let empty = TempDisk::new("empty");
    empty.sparse(0);
    assert!(BrightonBlockDisk::open_default(empty.path(), true).is_err());
    assert!(BrightonBlockDisk::open_default(&std::env::temp_dir(), true).is_err());
}

#[test]
fn persistent_disk_with_unicode_file_name_can_be_reopened() {
    let temp = TempDisk::new("持久化-тест");
    temp.sparse(512);
    {
        let mut backend =
            BrightonBlockDisk::open_default(temp.path(), true).unwrap();
        let mut byte = [0xA5u8; 1];
        backend.transfer(511, &mut byte, false).unwrap();
        backend.flush().unwrap();
    }
    let mut reopened =
        BrightonBlockDisk::open_default(temp.path(), false).unwrap();
    let mut byte = [0u8; 1];
    reopened.transfer(511, &mut byte, true).unwrap();
    assert_eq!(byte[0], 0xA5);
}

#[test]
fn entry_keeps_the_buffer_where_the_kernel_reads_it_and_refuses_other_devices() {
    for profile in Profile::ALL {
        let temp = TempDisk::new(&format!("entry-{}", profile.name));
        temp.sparse(4096);
        let mut backend =
            BrightonBlockDisk::open(temp.path(), false, profile).unwrap();
        let mut cpu = TestCpu::new();
        cpu.registers[13] = 0x8060_0000;
        cpu.registers[5] = 0;
        cpu.registers[profile.entry_buffer] = 0x8050_0000;

        assert!(backend.handle(profile.entry, &mut cpu).unwrap(), "{}", profile.name);
        assert_eq!(cpu.registers[15], profile.entry_resume, "{}", profile.name);
        assert_eq!(
            read_slot(profile.entry_keep, &mut cpu),
            0x8050_0000,
            "{}",
            profile.name
        );

        cpu.write_data(0x0200_0001, 0x8050_0000 + 0x38, 4)
            .unwrap();
        assert!(backend.handle(profile.entry, &mut cpu).is_err(), "{}", profile.name);
        assert!(!backend.handle(0x8000_1000, &mut cpu).unwrap());
    }
}

#[test]
fn block_io_retains_64bit_offsets_and_error_residuals() {
    for profile in Profile::ALL {
        let temp = TempDisk::new(&format!("blockio-{}", profile.name));
        temp.sparse(BrightonBlockDisk::MAXIMUM_BYTES);
        let mut backend =
            BrightonBlockDisk::open(temp.path(), true, profile).unwrap();
        let mut cpu = TestCpu::new();
        let buffer: u32 = 0x8050_0000;
        let data: u32 = 0x8050_1FFC;
        cpu.registers[13] = 0x8060_0000;
        place(profile, buffer, profile.transfer_buffer, &mut cpu);
        cpu.write_data(512, profile.sector_size, 4).unwrap();
        cpu.write_data(8, buffer + 0x30, 4).unwrap();
        let block: u32 = ((8u64 << 30) / 512) as u32;
        cpu.write_data(block, buffer + 0x48, 4).unwrap();
        cpu.write_data(
            data,
            cpu.registers[13] + profile.abi.mapped_buffer,
            4,
        )
        .unwrap();
        cpu.write_data(0x1234_5678, data, 4).unwrap();
        cpu.write_data(0xABCD_EF01, data + 4, 4).unwrap();

        assert!(backend.handle(profile.transfer, &mut cpu).unwrap());
        assert_eq!(cpu.registers[15], profile.transfer_resume, "{}", profile.name);
        assert_eq!(
            cpu.registers[profile.abi.completion_buffer],
            buffer,
            "{}",
            profile.name
        );
        assert_eq!(cpu.read_word(buffer + 0x34), 0);

        cpu.write_data(1, buffer + 0x20, 4).unwrap();
        cpu.write_data(0, data, 4).unwrap();
        cpu.write_data(0, data + 4, 4).unwrap();
        backend.handle(profile.transfer, &mut cpu).unwrap();
        assert_eq!(cpu.read_word(data), 0x1234_5678, "{}", profile.name);
        assert_eq!(cpu.read_word(data + 4), 0xABCD_EF01, "{}", profile.name);

        cpu.write_data(((16u64 << 30) / 512 + 1) as u32, buffer + 0x48, 4)
            .unwrap();
        backend.handle(profile.transfer, &mut cpu).unwrap();
        assert_eq!(cpu.read_word(buffer + 0x28), 22);
        assert_eq!(cpu.read_word(buffer + 0x34), 8);
        assert_ne!(cpu.read_word(buffer + 0x20) & 0x80000, 0);
        backend.handle(profile.completion, &mut cpu).unwrap();
        assert_eq!(cpu.registers[15], profile.completion_resume, "{}", profile.name);
        assert_eq!(cpu.read_word(buffer + 0x34), 8);
    }
}

#[test]
fn capacity_ioctl_uses_full_disk_and_retains_ios_authorization_path() {
    for profile in Profile::ALL {
        let temp = TempDisk::new(&format!("capacity-{}", profile.name));
        temp.sparse(BrightonBlockDisk::MAXIMUM_BYTES);
        let mut backend =
            BrightonBlockDisk::open(temp.path(), true, profile).unwrap();
        let mut cpu = TestCpu::new();
        cpu.write_data(512, profile.sector_size, 4).unwrap();
        cpu.registers[profile.abi.capacity_data] = 0x8050_0000;
        cpu.registers[5] = 0;
        cpu.registers[profile.abi.capacity_command] = 0x4008_6419;
        backend.handle(profile.capacity, &mut cpu).unwrap();
        let data = cpu.registers[profile.abi.capacity_data];
        assert_eq!(cpu.read_word(data), 33_554_432, "{}", profile.name);
        assert_eq!(cpu.read_word(data + 4), 0, "{}", profile.name);
        assert_eq!(cpu.registers[15], profile.capacity_return);
        assert_eq!(cpu.registers[profile.abi.capacity_result], 0);

        cpu.registers[profile.abi.capacity_command] = 0x4004_6418;
        backend.handle(profile.capacity, &mut cpu).unwrap();
        assert_eq!(
            cpu.registers[profile.abi.compare_register],
            profile.abi.compare_value
        );
        assert_eq!(cpu.registers[15], profile.capacity_resume);
    }
}

#[test]
fn raw_disk_uses_bounded_scratch_and_commits_only_moved_bytes() {
    for profile in Profile::ALL {
        let temp = TempDisk::new(&format!("raw-{}", profile.name));
        temp.sparse(1 << 30);
        let mut backend =
            BrightonBlockDisk::open(temp.path(), true, profile).unwrap();
        let mut cpu = TestCpu::new();
        backend.set_scratch(0x4040_0000);
        let uio: u32 = 0x8050_0000;
        cpu.registers[profile.abi.raw_uio] = uio;
        cpu.registers[profile.abi.raw_segment] = 5;
        cpu.write_data(7, uio + 16, 4).unwrap();
        cpu.write_data(1, uio + 20, 4).unwrap();
        cpu.write_data(65540, uio + 24, 4).unwrap();
        // The word after the residual is another field of the uio.
        cpu.write_data(0xDEAD_BEEF, uio + 28, 4).unwrap();

        assert!(backend.handle(profile.raw_start, &mut cpu).unwrap());
        assert_eq!(cpu.registers[0], uio);
        assert_eq!(
            cpu.registers[10],
            profile.abi.kernel_virtual_base + 0x400000,
            "{}",
            profile.name
        );
        assert_eq!(cpu.registers[15], profile.raw_start_resume);
        assert_eq!(cpu.read_word(uio + 16), 5);

        assert!(backend.handle(profile.raw_length, &mut cpu).unwrap());
        assert_eq!(cpu.registers[2], 65536);
        assert_eq!(cpu.registers[15], profile.raw_length_resume);

        cpu.write_data(0x1122_3344, cpu.registers[10], 4).unwrap();
        cpu.write_data(65536, uio + 8, 4).unwrap();
        cpu.write_data(4, uio + 24, 4).unwrap();
        cpu.registers[0] = 0;
        assert!(backend.handle(profile.raw_finish, &mut cpu).unwrap());
        assert_eq!(cpu.registers[15], profile.raw_start);

        assert!(backend.handle(profile.raw_start, &mut cpu).unwrap());
        assert!(backend.handle(profile.raw_length, &mut cpu).unwrap());
        assert_eq!(cpu.registers[2], 4);
        cpu.write_data(0x5566_7788, cpu.registers[10], 4).unwrap();
        cpu.write_data(0, uio + 24, 4).unwrap();
        cpu.registers[0] = 0;
        assert!(backend.handle(profile.raw_finish, &mut cpu).unwrap());
        assert_eq!(cpu.registers[15], profile.raw_finish_resume);
        assert_eq!(cpu.read_word(uio + 16), 5);

        backend.flush().unwrap();
        drop(backend);
        let mut file = File::open(temp.path()).unwrap();
        let mut bytes = [0u8; 4];
        file.read_exact(&mut bytes).unwrap();
        assert_eq!(bytes, [0x44, 0x33, 0x22, 0x11], "{}", profile.name);
        file.seek(SeekFrom::Start(65536)).unwrap();
        file.read_exact(&mut bytes).unwrap();
        assert_eq!(bytes, [0x88, 0x77, 0x66, 0x55], "{}", profile.name);
    }
}

#[test]
fn raw_io_passes_kernel_virtual_scratch_for_user_and_system_requests() {
    for profile in Profile::ALL {
        let temp = TempDisk::new(&format!("rawvirtual-{}", profile.name));
        temp.sparse(4096);
        let mut backend =
            BrightonBlockDisk::open(temp.path(), false, profile).unwrap();
        let mut cpu = TestCpu::new();
        backend.set_scratch(0x4040_0000);
        let uio: u32 = 0x8050_0000;
        for segment in [0u32, 2, 5, 8, 11] {
            cpu.registers[profile.abi.raw_uio] = uio;
            cpu.registers[profile.abi.raw_segment] = segment;
            cpu.write_data(7, uio + 16, 4).unwrap();
            cpu.write_data(0, uio + 8, 4).unwrap();
            cpu.write_data(4, uio + 24, 4).unwrap();
            assert!(backend.handle(profile.raw_start, &mut cpu).unwrap());
            assert_eq!(
                cpu.registers[10],
                profile.abi.kernel_virtual_base + 0x400000,
                "{}",
                profile.name
            );
            assert_eq!(
                cpu.translate_address(cpu.registers[10], false).unwrap(),
                0x4040_0000
            );
            assert_eq!(cpu.read_word(uio + 16), segment);
            cpu.write_data(0, uio + 24, 4).unwrap();
            cpu.registers[0] = 0;
            assert!(backend.handle(profile.raw_finish, &mut cpu).unwrap());
            assert_eq!(cpu.read_word(uio + 16), segment);
        }
    }
}
