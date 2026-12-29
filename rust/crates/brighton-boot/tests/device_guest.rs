//! Device profiles, memory layout validation and guest-service options.

use brighton_boot::{
    BrightonBlockDisk, BrightonDevice, BrightonGuestServices, ConfigurationError, Firmware,
    IOSMemoryLayout, SoC,
};

fn le32(value: u32) -> [u8; 4] {
    value.to_le_bytes()
}

fn property(name: &str, value: &[u8]) -> Vec<u8> {
    let mut header = vec![0u8; 32];
    header[..name.len()].copy_from_slice(name.as_bytes());
    let mut result = header;
    result.extend_from_slice(&le32(value.len() as u32));
    result.extend_from_slice(value);
    let padded = (4 - value.len() % 4) % 4;
    result.extend_from_slice(&vec![0u8; padded]);
    result
}

#[test]
fn device_profiles_match_swift() {
    let touch4 = BrightonDevice::ipod_touch_4();
    assert_eq!(touch4.identifier, "iPod4,1");
    assert_eq!(touch4.soc, SoC::A4);
    assert_eq!(touch4.board, "N81AP");
    assert_eq!(touch4.services.firmware, Firmware::Ios6);
    assert_eq!(touch4.panel_width, 640);
    assert_eq!(touch4.panel_height, 960);
    assert_eq!(touch4.dots_per_inch, 326);
    assert_eq!(touch4.display_scale, 2);
    assert_eq!(touch4.network_uart, 2);
    assert!(touch4.starts_iop);
    assert!(!touch4.has_nor_flash);
    assert_eq!(touch4.kernel_virtual_base(), 0x8000_0000);
    assert_eq!(touch4.boot_args_version(), 3);
    assert_eq!(touch4.preferred_ram_bytes(), 1 << 30);
    assert_eq!(touch4.framebuffer_row_bytes(), 640 * 4);
    assert_eq!(touch4.framebuffer_size(), 640 * 960 * 4);
    assert_eq!(touch4.button_pins().menu, 0);
    assert_eq!(touch4.touch_pins().interrupt, 21);

    let ipad = BrightonDevice::ipad1();
    assert_eq!(ipad.identifier, "iPad1,1");
    assert_eq!(ipad.board, "K48AP");
    assert_eq!(ipad.services.firmware, Firmware::Ios5);
    assert_eq!(ipad.panel_width, 768);
    assert_eq!(ipad.panel_height, 1024);
    assert_eq!(ipad.dots_per_inch, 132);
    assert_eq!(ipad.display_scale, 1);
    assert_eq!(ipad.network_uart, 1);
    assert!(!ipad.starts_iop);
    assert!(ipad.has_nor_flash);

    let touch3 = BrightonDevice::ipod_touch_3();
    assert_eq!(touch3.identifier, "iPod3,1");
    assert_eq!(touch3.soc, SoC::S5L8922);
    assert_eq!(touch3.board, "N18AP");
    assert_eq!(touch3.services.firmware, Firmware::Ios3);
    assert_eq!(touch3.panel_width, 320);
    assert_eq!(touch3.panel_height, 480);
    assert_eq!(touch3.kernel_virtual_base(), 0xC000_0000);
    assert_eq!(touch3.boot_args_version(), 2);
    assert_eq!(touch3.preferred_ram_bytes(), 256 << 20);
    assert_eq!(touch3.button_pins().menu, 182);
    assert_eq!(touch3.touch_pins().reset, 161);

    assert_eq!(BrightonDevice::all().len(), 3);
}

#[test]
fn device_linear_map_and_identify() {
    for device in BrightonDevice::all() {
        let virtual_address = device.kernel_virtual_base() + 0x1000;
        assert_eq!(
            device.physical_from_kernel_virtual(virtual_address),
            0x4000_1000
        );
        assert_eq!(
            device.kernel_virtual_from_physical(0x4FFF_F000),
            device.kernel_virtual_base() + 0x0FFF_F000
        );
        let mut tree = le32(1).to_vec();
        tree.extend_from_slice(&le32(0));
        tree.extend_from_slice(&property("model", device.identifier.as_bytes()));
        assert_eq!(BrightonDevice::identify(&tree), Some(device));
    }
    let mut tree = le32(1).to_vec();
    tree.extend_from_slice(&le32(0));
    tree.extend_from_slice(&property("model", b"iPhone9,1\0"));
    assert_eq!(BrightonDevice::identify(&tree), None);
    assert_eq!(BrightonDevice::identify(&[0u8; 4]), None);
}

#[test]
fn guest_services_expose_firmware_options_and_validation() {
    let services = BrightonGuestServices::new(Firmware::Ios6);
    assert!(services.hooks_eagl());
    assert!(!services.ios5());
    assert_eq!(services.supported_options(), 63);
    assert_eq!(services.default_options(), 63);
    assert_eq!(services.maximum_disk_bytes(), BrightonBlockDisk::MAXIMUM_BYTES);
    assert_eq!(services.maximum_disk_bytes(), 16 << 30);
    assert!(services.validate(0).is_ok());
    assert!(services.validate(63).is_ok());
    assert!(services.validate(64).is_err());
    assert!(services.validate(255).is_err());
    assert!(services.validate(256).is_err());

    let ios5 = BrightonGuestServices::new(Firmware::Ios5);
    assert!(ios5.ios5());
    assert_eq!(ios5.firmware, Firmware::Ios5);
}

#[test]
fn memory_layout_constants_and_validation() {
    assert_eq!(IOSMemoryLayout::low_sram_range(), 0..0x10_0000);
    assert_eq!(IOSMemoryLayout::RAM_PHYSICAL_BASE, 0x4000_0000);
    assert_eq!(IOSMemoryLayout::KERNEL_VIRTUAL_BASE, 0x8000_0000);
    assert_eq!(IOSMemoryLayout::EXTERNAL_DISK_BASE, 0xC000_0000);
    assert_eq!(IOSMemoryLayout::EXTERNAL_DISK_LIMIT, 1 << 30);
    assert_eq!(
        IOSMemoryLayout::RAM_PHYSICAL_BASE + IOSMemoryLayout::RAM_SIZE as u32,
        0x8000_0000
    );
    assert_eq!(
        IOSMemoryLayout::physical_from_kernel_virtual(0x8000_1000),
        0x4000_1000
    );
    assert_eq!(
        IOSMemoryLayout::kernel_virtual_from_physical(0x4FFF_F000),
        0x8FFF_F000
    );
    assert!(!IOSMemoryLayout::ram_physical_range().contains(&0x8630_0000));

    for good in [256 << 20, 512 << 20, 768 << 20, 1024 << 20] {
        assert!(IOSMemoryLayout::validate_ram_size(good, 0x8000_0000).is_ok());
    }
    for bad in [-1, 0, 128 << 20, 257 << 20, 1280 << 20, i64::MAX] {
        assert_eq!(
            IOSMemoryLayout::validate_ram_size(bad, 0x8000_0000),
            Err(ConfigurationError::InvalidRAMSize)
        );
    }
    // 7C145 starts at 0xc0000000; a full 1 GiB linear map wraps its pointers.
    assert_eq!(
        IOSMemoryLayout::validate_ram_size(1024 << 20, 0xC000_0000),
        Err(ConfigurationError::KernelAddressOverflow)
    );
    assert!(IOSMemoryLayout::validate_ram_size(256 << 20, 0xC000_0000).is_ok());
    assert_eq!(
        ConfigurationError::InvalidRAMSize.to_string(),
        "ios RAM must be 256, 512, 768 or 1024 MiB"
    );
}
