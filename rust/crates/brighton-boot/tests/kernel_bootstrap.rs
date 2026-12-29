//! Kernel bootstrap tests, ported from
//! `tests/swift/boot/KernelBootstrapTests.swift` with the platform display
//! regions replaced by plain memory regions.

use std::sync::Mutex;

use brighton_boot::{
    BootstrapError, BrightonDevice, IOSMemoryLayout, KernelBootstrap, PreparationError,
};
use brighton_firmware::{dt_map, BootLogoImage};
use brighton_memory::{FlatPhysicalMemory, MemoryBus, SegmentedMemoryBus};

static RAM_LOCK: Mutex<()> = Mutex::new(());

fn le32(value: u32) -> Vec<u8> {
    value.to_le_bytes().to_vec()
}

fn word(data: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes([
        data[offset],
        data[offset + 1],
        data[offset + 2],
        data[offset + 3],
    ])
}

fn property(name: &str, value: &[u8]) -> Vec<u8> {
    let mut header = vec![0u8; 32];
    header[..name.len()].copy_from_slice(name.as_bytes());
    let mut result = header;
    result.extend_from_slice(&le32(value.len() as u32));
    result.extend_from_slice(value);
    let padding = (4 - value.len() % 4) % 4;
    result.extend_from_slice(&vec![0u8; padding]);
    result
}

/// A minimal kernel: one segment at the real link address with a 4-byte
/// payload, and an LC_UNIXTHREAD entry point.
fn make_kernel(vmaddr: u32, payload: &[u8], entry: u32) -> Vec<u8> {
    let header_size = 28usize;
    let segment_size = 56usize;
    let thread_size = 8 + 8 + 17 * 4;

    let mut segment = Vec::new();
    segment.extend_from_slice(&le32(0x1)); // LC_SEGMENT
    segment.extend_from_slice(&le32(segment_size as u32));
    segment.extend_from_slice(&[0u8; 16]);
    segment.extend_from_slice(&le32(vmaddr));
    segment.extend_from_slice(&le32(payload.len() as u32)); // vmsize
    segment.extend_from_slice(&le32((header_size + segment_size + thread_size) as u32));
    segment.extend_from_slice(&le32(payload.len() as u32)); // filesize
    segment.extend_from_slice(&le32(7));
    segment.extend_from_slice(&le32(7));
    segment.extend_from_slice(&le32(0));
    segment.extend_from_slice(&le32(0));

    let mut thread = Vec::new();
    thread.extend_from_slice(&le32(0x5)); // LC_UNIXTHREAD
    thread.extend_from_slice(&le32(thread_size as u32));
    thread.extend_from_slice(&le32(1));
    thread.extend_from_slice(&le32(17));
    for _ in 0..15 {
        thread.extend_from_slice(&le32(0));
    }
    thread.extend_from_slice(&le32(entry));
    thread.extend_from_slice(&le32(0));

    let mut header = Vec::new();
    header.extend_from_slice(&le32(0xFEED_FACE));
    header.extend_from_slice(&le32(12));
    header.extend_from_slice(&le32(0));
    header.extend_from_slice(&le32(2));
    header.extend_from_slice(&le32(2));
    header.extend_from_slice(&le32((segment_size + thread_size) as u32));
    header.extend_from_slice(&le32(0));

    let mut kernel = header;
    kernel.extend_from_slice(&segment);
    kernel.extend_from_slice(&thread);
    kernel.extend_from_slice(payload);
    kernel
}

fn valid_tree() -> Vec<u8> {
    let mut tree = le32(1);
    tree.extend_from_slice(&le32(0));
    tree.extend_from_slice(b"name");
    tree.extend_from_slice(&[0u8; 28]);
    tree.extend_from_slice(&le32(1));
    tree.extend_from_slice(&[0u8; 4]);
    tree
}

#[test]
fn ios3_enables_the_boot_window_before_the_display_driver_starts() {
    let _guard = RAM_LOCK.lock().unwrap();
    let device = BrightonDevice::ipod_touch_3();
    let ram_bytes = device.preferred_ram_bytes();
    let ram = FlatPhysicalMemory::new(ram_bytes, IOSMemoryLayout::RAM_PHYSICAL_BASE);
    let xclcd = FlatPhysicalMemory::new(0x3000, KernelBootstrap::S5L8922_XCLCD_WINDOW);
    let mut bus = SegmentedMemoryBus::new(vec![Box::new(ram), Box::new(xclcd)]);
    let kernel = make_kernel(
        device.kernel_virtual_base() + 0x1000,
        &[0, 0, 0, 0],
        device.kernel_virtual_base() + 0x1000,
    );
    let tree = valid_tree();
    let _prepared = KernelBootstrap::prepare(
        &kernel,
        Some(&tree),
        &mut bus,
        None,
        None,
        None,
        ram_bytes,
        &device,
        |memory| Box::new(memory),
    )
    .unwrap();
    let base = KernelBootstrap::S5L8922_XCLCD_WINDOW;
    assert_eq!(bus.read_word32(base + 4).unwrap() & 0x30, 0x10);
    assert_eq!(
        bus.read_word32(base + 0x24).unwrap(),
        IOSMemoryLayout::framebuffer_address(ram_bytes, &device)
    );
    assert_eq!(
        bus.read_word32(base + 0x28).unwrap(),
        device.panel_width as u32
    );
    assert_eq!(
        bus.read_word32(base + 0x30).unwrap(),
        ((device.panel_width as u32) << 16) | device.panel_height as u32
    );
}

#[test]
fn loads_kernel_through_the_linear_map_and_lays_out_boot_args() {
    let _guard = RAM_LOCK.lock().unwrap();
    let ram_bytes = 256 << 20;
    let ram = FlatPhysicalMemory::new(ram_bytes, IOSMemoryLayout::RAM_PHYSICAL_BASE);
    let mut bus = SegmentedMemoryBus::new(vec![Box::new(ram)]);
    let kernel = make_kernel(0x8000_1000, &[0xDE, 0xAD, 0xBE, 0xEF], 0x8000_1000);
    let device = BrightonDevice::ipod_touch_4();
    let prepared = KernelBootstrap::prepare(
        &kernel,
        None,
        &mut bus,
        None,
        None,
        None,
        ram_bytes,
        &device,
        |memory| Box::new(memory),
    )
    .unwrap();

    assert_eq!(bus.read_word32(0x4000_1000).unwrap(), 0xEFBE_ADDE);
    assert_eq!(prepared.entry_point(), 0x4000_1000);
    assert_eq!(
        prepared.initial_registers[0],
        prepared.boot_args_address
    );
    assert_eq!(
        prepared.boot_args_address, 0x4000_2000,
        "the page after the kernel"
    );
    assert_eq!(prepared.device_tree_address, None);

    let boot_args = bus
        .read_bytes(
            brighton_boot::BootArgsBuilder::STRUCT_SIZE,
            prepared.boot_args_address,
        )
        .unwrap();
    assert_eq!(word(&boot_args, 4), 0x8000_0000, "virtBase");
    assert_eq!(word(&boot_args, 8), 0x4000_0000, "physBase");
    assert_eq!(
        word(&boot_args, 12),
        prepared.memory_size_given_to_kernel,
        "memSize"
    );
    assert_eq!(
        word(&boot_args, 20),
        IOSMemoryLayout::framebuffer_address(ram_bytes, &device),
        "video base is physical"
    );

    let top_of_kernel_data = word(&boot_args, 16);
    assert_eq!(
        top_of_kernel_data & 0x3FFF,
        0,
        "goes straight into TTBR0: 16 KB aligned"
    );
    assert!(top_of_kernel_data >= prepared.pram_address + prepared.pram_size);
}

#[test]
fn memory_given_to_kernel_stops_below_the_framebuffer() {
    let _guard = RAM_LOCK.lock().unwrap();
    let ram_bytes = 256 << 20;
    let ram = FlatPhysicalMemory::new(ram_bytes, IOSMemoryLayout::RAM_PHYSICAL_BASE);
    let mut bus = SegmentedMemoryBus::new(vec![Box::new(ram)]);
    let kernel = make_kernel(0x8000_1000, &[0, 0, 0, 0], 0x8000_1000);
    let device = BrightonDevice::ipod_touch_4();
    let prepared = KernelBootstrap::prepare(
        &kernel,
        None,
        &mut bus,
        None,
        None,
        None,
        ram_bytes,
        &device,
        |memory| Box::new(memory),
    )
    .unwrap();
    let framebuffer = IOSMemoryLayout::framebuffer_address(ram_bytes, &device);
    assert!(
        IOSMemoryLayout::RAM_PHYSICAL_BASE + prepared.memory_size_given_to_kernel
            <= framebuffer
    );
    assert_eq!(prepared.memory_size_given_to_kernel & 0xF_FFFF, 0);
}

#[test]
fn linear_map_conversions_round_trip() {
    assert_eq!(
        IOSMemoryLayout::physical_from_kernel_virtual(0x8000_1000),
        0x4000_1000
    );
    assert_eq!(
        IOSMemoryLayout::kernel_virtual_from_physical(0x4FFF_F000),
        0x8FFF_F000
    );
    assert!(!IOSMemoryLayout::ram_physical_range().contains(&0x8630_0000));
}

#[test]
fn configured_ram_moves_framebuffer_and_bounds_kernel_memory() {
    let _guard = RAM_LOCK.lock().unwrap();
    let kernel = make_kernel(0x8000_1000, &[0, 0, 0, 0], 0x8000_1000);
    let device = BrightonDevice::ipod_touch_4();
    for mib in [256usize, 512, 768, 1024] {
        let bytes = mib << 20;
        let ram = FlatPhysicalMemory::new(bytes, IOSMemoryLayout::RAM_PHYSICAL_BASE);
        let mut bus = SegmentedMemoryBus::new(vec![Box::new(ram)]);
        let prepared = KernelBootstrap::prepare(
            &kernel,
            None,
            &mut bus,
            None,
            None,
            None,
            bytes,
            &device,
            |memory| Box::new(memory),
        )
        .unwrap();
        let framebuffer = IOSMemoryLayout::framebuffer_address(bytes, &device);
        let args = bus
            .read_bytes(
                brighton_boot::BootArgsBuilder::STRUCT_SIZE,
                prepared.boot_args_address,
            )
            .unwrap();
        assert_eq!(word(&args, 12), bytes as u32 - (3 << 20));
        assert_eq!(word(&args, 20), framebuffer);
        assert!(
            IOSMemoryLayout::RAM_PHYSICAL_BASE + prepared.memory_size_given_to_kernel
                <= framebuffer
        );
        bus.write_word32(
            0x1234_5678,
            framebuffer + device.framebuffer_size() - 4,
        )
        .unwrap();
        assert!(bus
            .read_byte(IOSMemoryLayout::RAM_PHYSICAL_BASE + bytes as u32)
            .is_err());
    }
}

#[test]
fn ram_configuration_rejects_invalid_sizes_and_overlapping_ram_disks() {
    let _guard = RAM_LOCK.lock().unwrap();
    for bytes in [-1i64, 0, 128 << 20, 257 << 20, 1280 << 20, i64::MAX] {
        assert!(IOSMemoryLayout::validate_ram_size(bytes, 0x8000_0000).is_err());
    }
    let kernel = make_kernel(0x8000_1000, &[0, 0, 0, 0], 0x8000_1000);
    let bytes = 256usize << 20;
    let ram = FlatPhysicalMemory::new(bytes, IOSMemoryLayout::RAM_PHYSICAL_BASE);
    let mut bus = SegmentedMemoryBus::new(vec![Box::new(ram)]);
    let device = BrightonDevice::ipod_touch_4();
    for size in [
        -1i64,
        0,
        (bytes - (2 << 20)) as i64,
        bytes as i64,
        bytes as i64 + 1,
        i64::MAX,
    ] {
        assert!(KernelBootstrap::prepare(
            &kernel,
            None,
            &mut bus,
            Some(size),
            None,
            None,
            bytes,
            &device,
            |memory| Box::new(memory),
        )
        .is_err());
    }
}

#[test]
fn configured_ram_updates_device_tree_and_display_controller() {
    let _guard = RAM_LOCK.lock().unwrap();
    let mut tree = le32(1);
    tree.extend_from_slice(&le32(1));
    tree.extend_from_slice(&property("name", &[0]));
    tree.extend_from_slice(&le32(2));
    tree.extend_from_slice(&le32(0));
    tree.extend_from_slice(&property("name", b"vram\0"));
    tree.extend_from_slice(&property("reg", &[&le32(0)[..], &le32(0)[..]].concat()));

    let kernel = make_kernel(0x8000_1000, &[0, 0, 0, 0], 0x8000_1000);
    let device = BrightonDevice::ipod_touch_4();
    for mib in [256usize, 512, 768, 1024] {
        let bytes = mib << 20;
        let mut bus = SegmentedMemoryBus::new(vec![
            Box::new(FlatPhysicalMemory::new(
                bytes,
                IOSMemoryLayout::RAM_PHYSICAL_BASE,
            )),
            Box::new(FlatPhysicalMemory::new(
                0x10000,
                KernelBootstrap::DISPLAY_PIPE,
            )),
            Box::new(FlatPhysicalMemory::new(
                0x1000,
                KernelBootstrap::CLCD_SECONDARY_WINDOW,
            )),
        ]);
        let prepared = KernelBootstrap::prepare(
            &kernel,
            Some(&tree),
            &mut bus,
            None,
            None,
            None,
            bytes,
            &device,
            |memory| Box::new(memory),
        )
        .unwrap();
        let stored = bus
            .read_bytes(
                prepared.device_tree_length,
                prepared.device_tree_address.unwrap(),
            )
            .unwrap();
        let nodes = dt_map::nodes(&stored);
        let vram = nodes
            .iter()
            .find(|node| node.path == "/vram")
            .and_then(|node| node.properties.get("reg"))
            .unwrap();
        let address = IOSMemoryLayout::framebuffer_address(bytes, &device);
        assert_eq!(word(vram, 0), address);
        assert_eq!(word(vram, 4), device.framebuffer_size());
        assert_eq!(
            bus.read_word32(KernelBootstrap::DISPLAY_PIPE + 0x5044)
                .unwrap(),
            address
        );
    }
}

#[test]
fn ram_disk_is_placed_in_the_static_region() {
    let _guard = RAM_LOCK.lock().unwrap();
    let ram_bytes = 256 << 20;
    let ram = FlatPhysicalMemory::new(ram_bytes, IOSMemoryLayout::RAM_PHYSICAL_BASE);
    let mut bus = SegmentedMemoryBus::new(vec![Box::new(ram)]);
    let kernel = make_kernel(0x8000_1000, &[0, 0, 0, 0], 0x8000_1000);
    let size = 0x0300_0000i64;
    let device = BrightonDevice::ipod_touch_4();
    let prepared = KernelBootstrap::prepare(
        &kernel,
        None,
        &mut bus,
        Some(size),
        None,
        None,
        ram_bytes,
        &device,
        |memory| Box::new(memory),
    )
    .unwrap();

    let address = prepared.ram_disk_address.expect("no RAM disk address");
    assert_eq!(address & 0xF_FFFF, 0);
    assert!(address >= prepared.pram_address + prepared.pram_size);
    let boot_args = bus
        .read_bytes(
            brighton_boot::BootArgsBuilder::STRUCT_SIZE,
            prepared.boot_args_address,
        )
        .unwrap();
    assert!(
        word(&boot_args, 16) >= address + size as u32,
        "topOfKernelData covers the RAM disk"
    );
    let command_line_bytes: Vec<u8> = boot_args[56..312]
        .iter()
        .copied()
        .take_while(|&byte| byte != 0)
        .collect();
    let command_line = String::from_utf8(command_line_bytes).unwrap();
    assert!(command_line.contains("rd=md0"));
}

#[test]
fn invalid_device_tree_and_boot_logo() {
    let _guard = RAM_LOCK.lock().unwrap();
    let ram_bytes = 256 << 20;
    let mut bus = SegmentedMemoryBus::new(vec![Box::new(FlatPhysicalMemory::new(
        ram_bytes,
        IOSMemoryLayout::RAM_PHYSICAL_BASE,
    ))]);
    let kernel = make_kernel(0x8000_1000, &[0, 0, 0, 0], 0x8000_1000);
    let device = BrightonDevice::ipod_touch_4();
    let bogus_tree = [0u8, 0, 0, 0];
    let error = KernelBootstrap::prepare(
        &kernel,
        Some(&bogus_tree),
        &mut bus,
        None,
        None,
        None,
        ram_bytes,
        &device,
        |memory| Box::new(memory),
    )
    .unwrap_err();
    assert_eq!(
        error,
        BootstrapError::Preparation(PreparationError::InvalidDeviceTree)
    );

    let logo = BootLogoImage {
        width: 1,
        height: 1,
        pixels: vec![0, 0],
    };
    let prepared = KernelBootstrap::prepare(
        &kernel,
        None,
        &mut bus,
        None,
        None,
        Some(&logo),
        ram_bytes,
        &device,
        |memory| Box::new(memory),
    )
    .unwrap();
    assert_eq!(prepared.entry_point(), 0x4000_1000);
    let framebuffer = IOSMemoryLayout::framebuffer_address(ram_bytes, &device);
    assert_eq!(bus.read_word32(framebuffer).unwrap(), 0xFF00_0000);
}
