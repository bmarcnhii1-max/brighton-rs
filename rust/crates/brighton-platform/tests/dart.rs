use brighton_memory::{FlatPhysicalMemory, MemoryBus};
use brighton_platform::{S5L8922XDART, S5L8930XDART};

#[test]
fn dart_segment_entries_read_back_through_the_operation_register() {
    let mut dart = S5L8930XDART::new();
    dart.write_register(0x4000_1001, 0x08);
    dart.write_register((1 << 8) | (3 << 22) | 5, 0x00);
    dart.write_register(0x4000_2001, 0x08);
    dart.write_register((0 << 8) | (0 << 22) | 5, 0x00);
    dart.write_register((1 << 8) | (3 << 22) | 4, 0x00);
    assert_eq!(dart.read_register(0x08), 0x4000_1001);
    assert_eq!(dart.read_register(0x00) & 8, 0);
    assert!(dart.has_segments(1));
    assert!(dart.has_segments(0));
    assert!(!dart.has_segments(2));
}

#[test]
fn dart_translates_through_segment_and_page_tables() {
    let mut dart = S5L8930XDART::new();
    let mut memory = FlatPhysicalMemory::new(0x10000, 0x4000_0000);
    dart.write_register(0x4000_1001, 0x08);
    dart.write_register((0 << 8) | (1 << 22) | 5, 0x00);
    memory.write_word32(0x4000_8001, 0x4000_1000 + 2 * 4).unwrap();
    assert_eq!(
        dart.translate(0x0040_2ABC, 0, &mut memory),
        Some(0x4000_8ABC)
    );
    assert_eq!(dart.translate(0x0040_3000, 0, &mut memory), None);
    assert_eq!(dart.translate(0x0040_2ABC, 1, &mut memory), None);
}

#[test]
fn h2p_dart_display_pages_use_segment_selector_and_dram_offsets() {
    let mut dart = S5L8922XDART::new();
    let mut ram = FlatPhysicalMemory::new(0x10000, 0x4000_0000);
    assert_eq!(dart.translate_display(0x4000_1234, &mut ram), Some(0x4000_1234));
    assert_eq!(dart.translate_display(0x3C00_1234, &mut ram), None);
    dart.write_register(0x0000_1001, 8);
    dart.write_register(0x0000_2101, 8);
    ram.write_word32(0x0000_8001, 0x4000_1004).unwrap();
    ram.write_word32(0x0000_A001, 0x4000_2004).unwrap();
    assert_eq!(dart.translate_display(0x3C00_1234, &mut ram), Some(0x4000_8234));
    assert_eq!(dart.translate_display(0x3C40_1ABC, &mut ram), Some(0x4000_AABC));
    assert_eq!(dart.translate_display(0x3C00_2000, &mut ram), None);
    assert_eq!(dart.translate_display(0x3C80_1000, &mut ram), None);
    dart.write_register(0, 8);
    assert_eq!(dart.translate_display(0x3C00_1234, &mut ram), None);
    assert_eq!(dart.translate_display(0x3C40_1ABC, &mut ram), Some(0x4000_AABC));
    dart.write_register(0x000F_FF01, 8);
    assert_eq!(dart.translate_display(0x3FFF_FFFF, &mut ram), None);
}
