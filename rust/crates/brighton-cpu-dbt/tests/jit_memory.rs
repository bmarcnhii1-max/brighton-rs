use brighton_cpu_dbt::jit_memory::{JitMemory, MemoryJit};

#[test]
fn memory_jit_reads_and_writes_little_endian_words() {
    let region = MemoryJit::new(4096);
    assert_eq!(region.size(), 4096);
    region.write_bytes(12, &0x1234_5678u32.to_le_bytes());
    assert_eq!(region.read_u32(12), 0x1234_5678);
    assert_eq!(region.read_bytes(12, 4), vec![0x78, 0x56, 0x34, 0x12]);
    region.write_bytes(4095, &[0xAB]);
    assert_eq!(region.read_bytes(4095, 1), vec![0xAB]);
}

#[test]
#[should_panic]
fn memory_jit_rejects_out_of_bounds_writes() {
    let region = MemoryJit::new(4096);
    region.write_bytes(4094, &[1, 2, 3, 4]);
}

#[test]
fn default_region_size_is_a_sane_power_of_two() {
    let size = MemoryJit::default_region_size();
    assert!(size >= 16 << 20);
    assert!(size.is_power_of_two());
}
