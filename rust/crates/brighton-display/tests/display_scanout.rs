use brighton_display::device::BrightonDevice;
use brighton_display::display::SharedMemory;
use brighton_display::{
    DisplayDart, DisplayScanout, FramebufferSource, H2PDart, IOSFramebuffer, S5L8922XDart,
    S5L8930XDart,
};
use brighton_memory::{FlatPhysicalMemory, MemoryBus, SegmentedMemoryBus};

const PIPE_BASE: u32 = 0x8900_0000;
const LAYER0: u32 = PIPE_BASE + 0x4040;

fn frame<M: MemoryBus, D: DisplayDart, B: FramebufferSource, H: H2PDart>(
    scanout: &mut DisplayScanout<M, D, B, H>,
) -> Vec<u32> {
    let mut pixels = vec![0u8; 8 * 4];
    scanout.copy_current_frame(&mut pixels);
    pixels
        .chunks_exact(4)
        .map(|chunk| u32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]))
        .collect()
}

struct Setup {
    ram: SharedMemory<FlatPhysicalMemory>,
    bus: SharedMemory<SegmentedMemoryBus>,
    scanout: DisplayScanout<
        SharedMemory<SegmentedMemoryBus>,
        S5L8930XDart,
        IOSFramebuffer<SharedMemory<FlatPhysicalMemory>>,
    >,
}

fn setup() -> Setup {
    let ram = SharedMemory::new(FlatPhysicalMemory::new(0x20000, 0x4000_0000));
    let pipe = SharedMemory::new(FlatPhysicalMemory::new(0x7000, PIPE_BASE));
    let bus = SharedMemory::new(SegmentedMemoryBus::new(vec![
        Box::new(ram.clone()),
        Box::new(pipe.clone()),
    ]));
    let boot = IOSFramebuffer::new(ram.clone(), 0x4001_0000, 4, 2);
    let scanout = DisplayScanout::new(
        bus.clone(),
        S5L8930XDart::new(),
        boot,
        BrightonDevice::IPOD_TOUCH_4,
    );
    Setup { ram, bus, scanout }
}

#[test]
fn boot_screen_tracks_physical_and_mapped_surfaces() {
    let mut s = setup();
    assert!(s.scanout.shows_boot_screen());
    let layer = LAYER0;
    s.bus.write_word32(1, layer).unwrap();
    s.bus.write_word32((4 << 16) | 2, layer + 0x20).unwrap();
    s.bus.write_word32(0x4001_0000, layer + 4).unwrap();
    assert!(s.scanout.shows_boot_screen());
    s.scanout.dart_mut().write_register_at(0x4000_1001, 0x08);
    s.scanout.dart_mut().write_register_at(5, 0x00);
    s.ram.write_word32(0x4001_0001, 0x4000_1004).unwrap();
    s.bus.write_word32(0x1000, layer + 4).unwrap();
    assert!(s.scanout.shows_boot_screen());
    s.ram.write_word32(0x4000_8001, 0x4000_1004).unwrap();
    assert!(!s.scanout.shows_boot_screen());
}

#[test]
fn layers_fetch_through_the_display_dart() {
    let mut ram = SharedMemory::new(FlatPhysicalMemory::new(0x20000, 0x4000_0000));
    let pipe = SharedMemory::new(FlatPhysicalMemory::new(0x7000, PIPE_BASE));
    let mut bus = SharedMemory::new(SegmentedMemoryBus::new(vec![
        Box::new(ram.clone()),
        Box::new(pipe.clone()),
    ]));
    let boot = IOSFramebuffer::new(ram.clone(), 0x4001_0000, 4, 2);
    let mut scanout = DisplayScanout::new(
        bus.clone(),
        S5L8930XDart::new(),
        boot,
        BrightonDevice::IPOD_TOUCH_4,
    );
    let dart = scanout.dart_mut();
    dart.write_register_at(0x4000_1001, 0x08);
    dart.write_register_at(5, 0x00);
    ram.write_word32(0x4000_4001, 0x4000_1000 + 4).unwrap();
    ram.write_word32(0x4000_9001, 0x4000_1000 + 8).unwrap();
    ram.write_word32(0x0011_1111, 0x4000_4FF8).unwrap();
    ram.write_word32(0x0022_2222, 0x4000_4FFC).unwrap();
    ram.write_word32(0x0033_3333, 0x4000_9038).unwrap();
    ram.write_word32(0x0044_4444, 0x4000_903C).unwrap();
    let layer = LAYER0;
    bus.write_word32(1, layer).unwrap();
    bus.write_word32(0x1FF8, layer + 4).unwrap();
    bus.write_word32(0x40 | 2, layer + 8).unwrap();
    bus.write_word32((2 << 16) | 2, layer + 0x20).unwrap();
    assert_eq!(
        frame(&mut scanout),
        vec![
            0xFF11_1111, 0xFF22_2222, 0xFF00_0000, 0xFF00_0000, 0xFF33_3333, 0xFF44_4444,
            0xFF00_0000, 0xFF00_0000
        ]
    );
}

#[test]
fn boot_console_ends_when_ios_reuses_boot_memory() {
    let mut s = setup();
    assert!(s.scanout.shows_boot_screen());
    s.ram.write_word32(0xFF12_3456, 0x4001_0000).unwrap();
    assert!(!s.scanout.shows_boot_screen());
    s.ram.write_word32(0, 0x4001_0000).unwrap();
    assert!(!s.scanout.shows_boot_screen());
}

#[test]
fn gl_presentation_ends_boot_console_without_changing_boot_memory() {
    let mut s = setup();
    assert!(s.scanout.shows_boot_screen());
    s.scanout.ios_frame_presented();
    assert!(!s.scanout.shows_boot_screen());
    assert_eq!(frame(&mut s.scanout), vec![0; 8]);
    assert!(!s.scanout.shows_boot_screen());
}

#[test]
fn boot_console_does_not_return_after_layer_is_disabled() {
    let mut s = setup();
    let layer = LAYER0;
    s.bus.write_word32(1, layer).unwrap();
    s.bus.write_word32((4 << 16) | 2, layer + 0x20).unwrap();
    s.bus.write_word32(0x4000_8000, layer + 4).unwrap();
    assert!(!s.scanout.shows_boot_screen());
    s.bus.write_word32(0, layer).unwrap();
    assert!(!s.scanout.shows_boot_screen());
}

#[test]
fn full_layer_clears_missing_pages_and_overflowing_rows() {
    let mut s = setup();
    let layer = LAYER0;
    s.bus.write_word32(1, layer).unwrap();
    s.bus.write_word32((4 << 16) | 2, layer + 0x20).unwrap();
    s.bus.write_word32(0xFFFF_F000, layer + 4).unwrap();
    s.bus.write_word32(0x1000, layer + 8).unwrap();
    assert_eq!(frame(&mut s.scanout), vec![0xFF00_0000; 8]);
}

#[test]
fn falls_back_to_boot_framebuffer_until_a_layer_is_enabled() {
    let mut s = setup();
    s.ram.write_word32(0xFF12_3456, 0x4001_0000).unwrap();
    assert_eq!(frame(&mut s.scanout)[0], 0xFF12_3456);
}

#[test]
fn m2_reads_physical_rgb565_with_pixel_stride_and_panel_power() {
    let mut ram = SharedMemory::new(FlatPhysicalMemory::new(0x20000, 0x4000_0000));
    let mut controller = SharedMemory::new(FlatPhysicalMemory::new(0x3000, 0x8540_0000));
    let bus = SharedMemory::new(SegmentedMemoryBus::new(vec![
        Box::new(ram.clone()),
        Box::new(controller.clone()),
    ]));
    let boot = IOSFramebuffer::new(ram.clone(), 0x4001_0000, 4, 2);
    let mut scanout = DisplayScanout::new(
        bus,
        S5L8930XDart::new(),
        boot,
        BrightonDevice::IPOD_TOUCH_3,
    );
    controller.write_word32(1, 0x8540_0000).unwrap();
    controller.write_word32(1 << 4, 0x8540_0004).unwrap();
    controller.write_word32(0x200400, 0x8540_0020).unwrap();
    controller.write_word32(0x4000_8000, 0x8540_0024).unwrap();
    controller.write_word32(3, 0x8540_0028).unwrap();
    controller.write_word32((2 << 16) | 2, 0x8540_0030).unwrap();
    ram.write_bytes(&[0, 0xF8, 0xE0, 7, 0xAA, 0xAA, 0x1F, 0, 0xFF, 0xFF], 0x4000_8000)
        .unwrap();
    assert_eq!(
        frame(&mut scanout),
        vec![
            0xFFFF_0000,
            0xFF00_FF00,
            0xFF00_0000,
            0xFF00_0000,
            0xFF00_00FF,
            0xFFFF_FFFF,
            0xFF00_0000,
            0xFF00_0000
        ]
    );
    controller.write_word32(u32::MAX, 0x8540_0028).unwrap();
    assert_eq!(frame(&mut scanout)[4..8], vec![0xFF00_0000; 4]);
    controller.write_word32(0, 0x8540_0000).unwrap();
    assert!(!scanout.is_lit());
    assert_eq!(frame(&mut scanout), vec![0xFF00_0000; 8]);
}

#[test]
fn m2_fetches_both_windows_through_h2p_and_keeps_boot_console_hidden_after_wake() {
    let mut ram = SharedMemory::new(FlatPhysicalMemory::new(0x20000, 0x4000_0000));
    let mut controller = SharedMemory::new(FlatPhysicalMemory::new(0x3000, 0x8540_0000));
    let bus = SharedMemory::new(SegmentedMemoryBus::new(vec![
        Box::new(ram.clone()),
        Box::new(controller.clone()),
    ]));
    ram.write_word32(0x4001, 0x4000_1004).unwrap();
    ram.write_word32(0x9001, 0x4000_1008).unwrap();
    ram.write_word32(0xA001, 0x4000_100C).unwrap();
    ram.write_word32(0x0011_2233, 0x4000_4FFC).unwrap();
    ram.write_word32(0x0044_5566, 0x4000_9000).unwrap();
    ram.write_word32(0x807F_0000, 0x4000_A000).unwrap();
    controller.write_word32(1, 0x8540_0000).unwrap();
    controller.write_word32(0x30, 0x8540_0004).unwrap();
    for (base, address, width) in [
        (0x8540_0020u32, 0x3C00_1FFCu32, 2u32),
        (0x8540_0040u32, 0x3C00_3000u32, 1u32),
    ] {
        controller.write_word32(0x200700, base).unwrap();
        controller.write_word32(address, base + 4).unwrap();
        controller.write_word32(width, base + 8).unwrap();
        controller.write_word32((width << 16) | 1, base + 0x10).unwrap();
    }
    let boot = IOSFramebuffer::new(ram.clone(), 0x4001_0000, 4, 2);
    let mut scanout = DisplayScanout::new_with_h2p(
        bus,
        S5L8930XDart::new(),
        boot,
        BrightonDevice::IPOD_TOUCH_3,
        Some(S5L8922XDart::new()),
    );
    scanout.h2p_dart_mut().unwrap().write_register_at(0x1001, 8);
    assert_eq!(scanout.active_layers().len(), 2);
    assert!(!scanout.shows_boot_screen());
    assert_eq!(
        &frame(&mut scanout)[..2],
        &[0xFF87_1019, 0xFF44_5566]
    );
    controller.write_word32(0x10, 0x8540_0004).unwrap();
    let visible = frame(&mut scanout);
    assert_eq!(&visible[..2], &[0xFF11_2233, 0xFF44_5566]);
    controller.write_word32(0, 0x8540_0000).unwrap();
    assert!(!scanout.is_lit());
    assert_eq!(frame(&mut scanout), vec![0xFF00_0000; 8]);
    controller.write_word32(1, 0x8540_0000).unwrap();
    assert!(scanout.is_lit());
    assert!(!scanout.shows_boot_screen());
    assert_eq!(frame(&mut scanout), visible);
    ram.write_word32(0, 0x4000_1008).unwrap();
    assert_eq!(
        &frame(&mut scanout)[..2],
        &[0xFF11_2233, 0xFF00_0000]
    );
}
