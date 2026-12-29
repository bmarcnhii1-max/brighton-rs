//! Ported from `tests/swift/boot/BootArgsBuilderTests.swift`.

use brighton_boot::{BootArgsBuilder, BootVideoInfo};

fn u16_at(data: &[u8], offset: usize) -> u16 {
    u16::from(data[offset]) | (u16::from(data[offset + 1]) << 8)
}

fn u32_at(data: &[u8], offset: usize) -> u32 {
    u32::from(data[offset])
        | (u32::from(data[offset + 1]) << 8)
        | (u32::from(data[offset + 2]) << 16)
        | (u32::from(data[offset + 3]) << 24)
}

#[test]
fn struct_size_matches_real_boot_args() {
    assert_eq!(BootArgsBuilder::STRUCT_SIZE, 320);
}

#[test]
fn fields_land_at_their_real_offsets() {
    let data = BootArgsBuilder::build(
        0x8000_0000,
        0x8000_0000,
        0x1000_0000,
        0x8100_0140,
        0x8200_0000,
        0x1234,
        None,
        "hi",
        BootArgsBuilder::VERSION,
    );
    assert_eq!(data.len(), 320);

    assert_eq!(u16_at(&data, 0), 1, "Revision");
    assert_eq!(
        u16_at(&data, 2),
        3,
        "Version — the real iPod4,1 6.1.6 kernel panics with \"Epoch Mismatch\" unless this is exactly 3"
    );
    assert_eq!(u32_at(&data, 4), 0x8000_0000, "virtBase");
    assert_eq!(
        u32_at(&data, 8),
        0x8000_0000,
        "physBase — what the real kernel reads first, via ldr r8, [r0, #8]"
    );
    assert_eq!(u32_at(&data, 12), 0x1000_0000, "memSize");
    assert_eq!(u32_at(&data, 16), 0x8100_0140, "topOfKernelData");
    // Boot_Video: offset 20, 24 bytes, all zero (no framebuffer yet)
    for byte in &data[20..44] {
        assert_eq!(*byte, 0);
    }
    assert_eq!(u32_at(&data, 44), 0, "machineType");
    assert_eq!(u32_at(&data, 48), 0x8200_0000, "deviceTreeP");
    assert_eq!(u32_at(&data, 52), 0x1234, "deviceTreeLength");
    assert_eq!(data[56], b'h');
    assert_eq!(data[57], b'i');
    assert_eq!(data[58], 0, "CommandLine is null-terminated/zero-padded");
    assert_eq!(u32_at(&data, 312), 0, "bootFlags");
    assert_eq!(u32_at(&data, 316), 0x1000_0000, "memSizeActual");
}

#[test]
fn phys_base_offset_matches_what_the_real_kernel_reads() {
    // The real iPod4,1 6.1.6 kernel's very first boot_args access is
    // `ldr r8, [r0, #0x8]`, then `[r0, #0x4]`, then `[r0, #0xc]`,
    // physBase, virtBase, memSize, in that order.
    let data = BootArgsBuilder::build(
        0x1111_1111,
        0x2222_2222,
        0x3333_3333,
        0,
        0,
        0,
        None,
        "",
        BootArgsBuilder::VERSION,
    );
    assert_eq!(u32_at(&data, 0x4), 0x1111_1111);
    assert_eq!(u32_at(&data, 0x8), 0x2222_2222);
    assert_eq!(u32_at(&data, 0xc), 0x3333_3333);
}

#[test]
fn video_fields_and_command_line_truncation() {
    let video = BootVideoInfo {
        base_address: 0x5FD8_6000,
        display: 1,
        row_bytes: 640 * 4,
        width: 640,
        height: 960,
        depth: 32,
    };
    let long = "x".repeat(300);
    let data = BootArgsBuilder::build(
        0xC000_0000,
        0x4000_0000,
        256 << 20,
        0x5000_0000,
        0,
        0,
        Some(video),
        &long,
        2,
    );
    assert_eq!(u16_at(&data, 0), 1);
    assert_eq!(u16_at(&data, 2), 2);
    assert_eq!(u32_at(&data, 20), 0x5FD8_6000);
    assert_eq!(u32_at(&data, 24), 1);
    assert_eq!(u32_at(&data, 28), 640 * 4);
    assert_eq!(u32_at(&data, 32), 640);
    assert_eq!(u32_at(&data, 36), 960);
    assert_eq!(u32_at(&data, 40), 32);
    assert_eq!(&data[56..56 + 255], &vec![b'x'; 255][..]);
    assert_eq!(data[56 + 255], 0);
    assert_eq!(u32_at(&data, 312), 0);
}
