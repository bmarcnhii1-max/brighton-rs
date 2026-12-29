//! Ported from `tests/swift/boot/MachOLoaderTests.swift`.

use brighton_boot::{MachOLoader, MachOLoaderError};
use brighton_memory::{FlatPhysicalMemory, MemoryAccessError, MemoryBus};

fn append_le32(data: &mut Vec<u8>, value: u32) {
    data.extend_from_slice(&value.to_le_bytes());
}

fn make_segment_command(vmaddr: u32, fileoff: u32, file_size: u32) -> Vec<u8> {
    let mut cmd = Vec::new();
    append_le32(&mut cmd, 0x1); // LC_SEGMENT
    append_le32(&mut cmd, 56); // cmdsize, no sections
    cmd.extend_from_slice(&[0u8; 16]); // segname
    append_le32(&mut cmd, vmaddr);
    append_le32(&mut cmd, file_size); // vmsize
    append_le32(&mut cmd, fileoff);
    append_le32(&mut cmd, file_size); // filesize
    append_le32(&mut cmd, 7); // maxprot
    append_le32(&mut cmd, 7); // initprot
    append_le32(&mut cmd, 0); // nsects
    append_le32(&mut cmd, 0); // flags
    cmd
}

fn make_unix_thread_command(pc: u32) -> Vec<u8> {
    let mut cmd = Vec::new();
    append_le32(&mut cmd, 0x5); // LC_UNIXTHREAD
    append_le32(&mut cmd, (8 + 8 + 17 * 4) as u32);
    append_le32(&mut cmd, 1); // flavor = ARM_THREAD_STATE
    append_le32(&mut cmd, 17); // count
    for _ in 0..13 {
        append_le32(&mut cmd, 0); // r0-r12
    }
    append_le32(&mut cmd, 0); // sp
    append_le32(&mut cmd, 0); // lr
    append_le32(&mut cmd, pc); // pc
    append_le32(&mut cmd, 0); // cpsr
    cmd
}

fn make_header(ncmds: u32, sizeofcmds: u32) -> Vec<u8> {
    let mut header = Vec::new();
    append_le32(&mut header, 0xFEED_FACE); // MH_MAGIC (32-bit)
    append_le32(&mut header, 12); // cputype = CPU_TYPE_ARM
    append_le32(&mut header, 0); // cpusubtype
    append_le32(&mut header, 2); // filetype = MH_EXECUTE
    append_le32(&mut header, ncmds);
    append_le32(&mut header, sizeofcmds);
    append_le32(&mut header, 0); // flags
    header
}

fn build_mach_o(vmaddr: u32, entry_pc: u32, payload: &[u8]) -> Vec<u8> {
    let placeholder_commands = {
        let mut commands = make_segment_command(vmaddr, 0, payload.len() as u32);
        commands.extend_from_slice(&make_unix_thread_command(entry_pc));
        commands
    };
    let mut header = make_header(2, placeholder_commands.len() as u32);
    let fileoff = (header.len() + placeholder_commands.len()) as u32;
    // Rebuild header only to keep its length; the content is identical.
    header = make_header(2, placeholder_commands.len() as u32);
    let mut commands = make_segment_command(vmaddr, fileoff, payload.len() as u32);
    commands.extend_from_slice(&make_unix_thread_command(entry_pc));
    let mut mach_o = header;
    mach_o.extend_from_slice(&commands);
    mach_o.extend_from_slice(payload);
    mach_o
}

#[test]
fn loads_segment_data_and_reads_entry_point() {
    let payload = [0xDE, 0xAD, 0xBE, 0xEF];
    let vmaddr = 0x8000_1000;
    let entry_pc = 0x8000_1002;
    let mach_o = build_mach_o(vmaddr, entry_pc, &payload);

    let mut memory = FlatPhysicalMemory::new(0x1_0000, 0x8000_0000);
    let image = MachOLoader::load(&mach_o, &mut memory, |address| address).unwrap();

    assert_eq!(image.entry_point_pc(), entry_pc);
    assert_eq!(image.highest_address_used, vmaddr + payload.len() as u32);
    assert_eq!(memory.read_byte(vmaddr).unwrap(), 0xDE);
    assert_eq!(memory.read_byte(vmaddr + 1).unwrap(), 0xAD);
    assert_eq!(memory.read_byte(vmaddr + 2).unwrap(), 0xBE);
    assert_eq!(memory.read_byte(vmaddr + 3).unwrap(), 0xEF);
}

#[test]
fn maps_entry_point_and_segments_to_physical_addresses() {
    let payload = [1u8, 2, 3, 4];
    let mach_o = build_mach_o(0x8000_1000, 0x8000_1002, &payload);
    let mut memory = FlatPhysicalMemory::new(0x1_0000, 0x4000_0000);
    let image = MachOLoader::load(&mach_o, &mut memory, |address| {
        address.wrapping_sub(0x8000_0000).wrapping_add(0x4000_0000)
    })
    .unwrap();
    assert_eq!(image.entry_point_pc(), 0x4000_1002);
    assert_eq!(image.highest_address_used, 0x4000_1004);
    assert_eq!(
        memory.read_bytes(4, 0x4000_1000).unwrap(),
        vec![1, 2, 3, 4]
    );
}

#[test]
fn reports_memory_write_failure() {
    let payload = [0xDE, 0xAD, 0xBE, 0xEF];
    let vmaddr = 0x8000_1000;
    let mach_o = build_mach_o(vmaddr, vmaddr, &payload);
    // Memory doesn't cover vmaddr.
    let mut memory = FlatPhysicalMemory::new(0x1000, 0x8000_0000);
    let error = MachOLoader::load(&mach_o, &mut memory, |address| address).unwrap_err();
    match error {
        MachOLoaderError::MemoryWriteFailed(MemoryAccessError::UnmappedAddress(_))
        | MachOLoaderError::MemoryWriteFailed(MemoryAccessError::OutOfBounds { .. }) => {}
        other => panic!("Expected memoryWriteFailed, got {other:?}"),
    }
}

#[test]
fn rejects_non_mach_o_magic() {
    let bogus = vec![0u8; 32];
    let mut memory = FlatPhysicalMemory::new(4096, 0);
    let error = MachOLoader::load(&bogus, &mut memory, |address| address).unwrap_err();
    assert!(matches!(error, MachOLoaderError::NotMachO));
}

#[test]
fn rejects_non_arm_cpu_type() {
    let mut header = make_header(0, 0);
    header[4..8].copy_from_slice(&[0x07, 0x00, 0x00, 0x01]); // x86_64
    let mut memory = FlatPhysicalMemory::new(4096, 0);
    let error = MachOLoader::load(&header, &mut memory, |address| address).unwrap_err();
    assert!(matches!(error, MachOLoaderError::Not32BitArm));
}

#[test]
fn missing_unix_thread_throws_no_entry_point() {
    let header = make_header(0, 0);
    let mut memory = FlatPhysicalMemory::new(4096, 0);
    let error = MachOLoader::load(&header, &mut memory, |address| address).unwrap_err();
    assert!(matches!(error, MachOLoaderError::NoEntryPoint));
}
