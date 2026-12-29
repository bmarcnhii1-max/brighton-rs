//! Synthetic kernel/Mach-O fixtures for `KernelEntries`.

use brighton_boot::KernelEntries;

fn put_u32(data: &mut [u8], offset: usize, value: u32) {
    data[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
}

const SEGMENT_BASE: u32 = 0x8000_1000;
const FILE_OFF: usize = 28 + 56 + 24;
const FILE_LEN: usize = 0x10000;
const TABLE_OFFSET: usize = 0x4000;
const SYMTAB_OFFSET: usize = 0x8000;
const STRINGS_OFFSET: usize = 0x8100;
const EXECVE_PROLOGUE: [u8; 8] = [0x80, 0xB5, 0x6F, 0x46, 0x84, 0xB0, 0x0B, 0x68];
const POSIX_SPAWN_PROLOGUE: [u8; 8] = [0xF0, 0xB5, 0x03, 0xAF, 0x2D, 0xE9, 0x00, 0x0D];
const PANIC_CONTEXT_PROLOGUE: [u8; 12] = [
    0x81, 0xB0, 0xF0, 0xB5, 0x03, 0xAF, 0x2D, 0xE9, 0x00, 0x05, 0x81, 0xB0,
];
const MDEVADD_PROLOGUE: [u8; 16] = [
    0xF0, 0xB5, 0x03, 0xAF, 0x2D, 0xE9, 0x00, 0x0D, 0x89, 0xB0, 0x83, 0x46, 0x05, 0x93, 0x08,
    0x92,
];
const SHARED_REGION_SIGNATURE: [u8; 16] = [
    0xF0, 0xB5, 0x03, 0xAF, 0x2D, 0xE9, 0x00, 0x0D, 0xD0, 0xB0, 0x8B, 0x46, 0x06, 0x46, 0xDB,
    0xF8,
];

fn virtual_to_file(address: u32) -> usize {
    FILE_OFF + (address - SEGMENT_BASE) as usize
}

fn place(data: &mut [u8], address: u32, bytes: &[u8]) {
    let offset = virtual_to_file(address);
    data[offset..offset + bytes.len()].copy_from_slice(bytes);
}

fn make_kernel_with_sysent() -> Vec<u8> {
    let mut data = vec![0u8; FILE_LEN];
    // Mach-O header.
    put_u32(&mut data, 0, 0xFEED_FACE);
    put_u32(&mut data, 4, 12);
    put_u32(&mut data, 8, 0);
    put_u32(&mut data, 12, 2);
    put_u32(&mut data, 16, 2);
    put_u32(&mut data, 20, 80);
    put_u32(&mut data, 24, 0);
    // LC_SEGMENT.
    let segment = 28;
    put_u32(&mut data, segment, 1);
    put_u32(&mut data, segment + 4, 56);
    put_u32(&mut data, segment + 24, SEGMENT_BASE);
    put_u32(&mut data, segment + 28, (FILE_LEN - FILE_OFF) as u32); // vmsize/span
    put_u32(&mut data, segment + 32, FILE_OFF as u32);
    put_u32(&mut data, segment + 36, (FILE_LEN - FILE_OFF) as u32);
    put_u32(&mut data, segment + 40, 7);
    put_u32(&mut data, segment + 44, 7);
    // LC_SYMTAB.
    let symtab = segment + 56;
    put_u32(&mut data, symtab, 2);
    put_u32(&mut data, symtab + 4, 24);
    put_u32(&mut data, symtab + 8, SYMTAB_OFFSET as u32);
    put_u32(&mut data, symtab + 12, 2);
    put_u32(&mut data, symtab + 16, STRINGS_OFFSET as u32);
    put_u32(&mut data, symtab + 20, 14);

    // Prologues and signatures inside the segment.
    place(&mut data, 0x8000_1100, &EXECVE_PROLOGUE);
    place(&mut data, 0x8000_1200, &PANIC_CONTEXT_PROLOGUE);
    place(&mut data, 0x8000_1300, &SHARED_REGION_SIGNATURE);
    place(&mut data, 0x8000_1400, &MDEVADD_PROLOGUE);
    place(&mut data, 0x8000_1500, &POSIX_SPAWN_PROLOGUE);

    // sysent table entries.
    let exec_entry = TABLE_OFFSET + 59 * 24;
    put_u32(&mut data, exec_entry + 4, 0x8000_1100 | 1);
    let spawn_entry = TABLE_OFFSET + 244 * 24;
    put_u32(&mut data, spawn_entry + 4, 0x8000_1500);
    let shared_entry = TABLE_OFFSET + 438 * 24;
    put_u32(&mut data, shared_entry, 6);
    put_u32(&mut data, shared_entry + 4, 0x8000_1300);

    // Symbol table.
    put_u32(&mut data, SYMTAB_OFFSET, 1); // _panic strx
    data[SYMTAB_OFFSET + 4] = 0x0F;
    data[SYMTAB_OFFSET + 5] = 1;
    put_u32(&mut data, SYMTAB_OFFSET + 8, 0x8000_1080);
    put_u32(&mut data, SYMTAB_OFFSET + 12, 8); // _boot strx
    data[SYMTAB_OFFSET + 16] = 0x0F;
    data[SYMTAB_OFFSET + 17] = 1;
    put_u32(&mut data, SYMTAB_OFFSET + 20, 0x8000_1000);
    data[STRINGS_OFFSET..STRINGS_OFFSET + 14].copy_from_slice(b"\0_panic\0_boot\0");
    data
}

fn make_kernel_with_exported_launches() -> Vec<u8> {
    const STRINGS: &[u8] = b"\0_execve\0_posix_spawn\0";
    let mut data = vec![0u8; 0x100];
    put_u32(&mut data, 0, 0xFEED_FACE);
    put_u32(&mut data, 4, 12);
    put_u32(&mut data, 16, 1);
    put_u32(&mut data, 20, 24);
    let symtab = 28;
    let table = 52;
    let strings = table + 24;
    put_u32(&mut data, symtab, 2);
    put_u32(&mut data, symtab + 4, 24);
    put_u32(&mut data, symtab + 8, table as u32);
    put_u32(&mut data, symtab + 12, 2);
    put_u32(&mut data, symtab + 16, strings as u32);
    put_u32(&mut data, symtab + 20, STRINGS.len() as u32);
    put_u32(&mut data, table, 1); // "_execve"
    data[table + 4] = 0x0F;
    data[table + 5] = 1;
    put_u32(&mut data, table + 8, 0x8000_1201); // thumb bit set
    put_u32(&mut data, table + 12, 9); // "_posix_spawn"
    data[table + 16] = 0x0F;
    data[table + 17] = 1;
    put_u32(&mut data, table + 20, 0x8000_1301);
    data[strings..strings + STRINGS.len()].copy_from_slice(STRINGS);
    data
}

#[test]
fn symbols_parses_lc_symtab() {
    let kernel = make_kernel_with_sysent();
    let symbols = KernelEntries::symbols(&kernel, &["_panic", "_boot", "_missing"]);
    assert_eq!(symbols.get("_panic"), Some(&0x8000_1080));
    assert_eq!(symbols.get("_boot"), Some(&0x8000_1000));
    assert!(!symbols.contains_key("_missing"));
    // Names are matched exactly; a non-Mach-O yields no symbols.
    assert!(KernelEntries::symbols(&[0u8; 32], &["_panic"]).is_empty());
    assert!(KernelEntries::symbols(&kernel, &["_other"]).is_empty());
}

#[test]
fn parses_panic_shutdown_shared_region_mdevadd_and_launches() {
    let kernel = make_kernel_with_sysent();
    let entries = KernelEntries::new(&kernel);
    assert_eq!(entries.panic.get(&0x8000_1080), Some(&0));
    assert_eq!(
        entries.panic.get(&0x8000_1200),
        Some(&2),
        "panic_context is found near _panic"
    );
    assert_eq!(entries.shutdown, Some(0x8000_1000));
    assert_eq!(entries.shared_region, Some(0x8000_1300));
    assert_eq!(entries.memory_device_add, Some(0x8000_1400));
    assert_eq!(entries.launches.len(), 2);
    assert_eq!(entries.launches[0].kind, "exec");
    assert_eq!(entries.launches[0].address, 0x8000_1100);
    assert_eq!(entries.launches[0].path_offset, 0);
    assert_eq!(entries.launches[1].kind, "spawn");
    assert_eq!(entries.launches[1].address, 0x8000_1500);
    assert_eq!(entries.launches[1].path_offset, 4);

    let breakpoints = entries.breakpoints();
    assert_eq!(breakpoints.len(), 5);
    for expected in [
        0x8000_1080,
        0x8000_1200,
        0x8000_1000,
        0x8000_1300,
        0x8000_1400,
    ] {
        assert!(breakpoints.contains(&expected), "missing {expected:#x}");
    }
}

#[test]
fn exported_symbols_fallback_for_launches() {
    let kernel = make_kernel_with_exported_launches();
    let entries = KernelEntries::new(&kernel);
    assert!(entries.panic.is_empty());
    assert_eq!(entries.shutdown, None);
    assert_eq!(entries.shared_region, None);
    assert_eq!(entries.memory_device_add, None);
    assert_eq!(entries.launches.len(), 2);
    assert_eq!(
        (entries.launches[0].kind.as_str(), entries.launches[0].address, entries.launches[0].path_offset),
        ("exec", 0x8000_1200, 0)
    );
    assert_eq!(
        (entries.launches[1].kind.as_str(), entries.launches[1].address, entries.launches[1].path_offset),
        ("spawn", 0x8000_1300, 4)
    );
}

#[test]
fn ignores_malformed_mach_o_for_entries() {
    let entries = KernelEntries::new(&[0u8; 64]);
    assert!(entries.panic.is_empty());
    assert_eq!(entries.shutdown, None);
    assert_eq!(entries.shared_region, None);
    assert_eq!(entries.memory_device_add, None);
    assert!(entries.launches.is_empty());
    assert!(entries.breakpoints().is_empty());
}
