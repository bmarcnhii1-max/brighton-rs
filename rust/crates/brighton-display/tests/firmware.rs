use brighton_display::gl::BrightonIOSGLFirmware;

#[test]
fn ios3_mapping_is_distinct_from_the_pixel_offset() {
    let mut raw = vec![0u32; 17];
    raw[2] = 0x100000;
    raw[3] = 27;
    raw[5] = 320;
    raw[6] = 480;
    raw[7] = 1280;
    raw[9] = 0x42475241;
    raw[13] = 0x01010004;
    raw[15] = 0x200000;
    let client = BrightonIOSGLFirmware::IOS3.surface_client(&raw).unwrap();
    assert_eq!(client[2], 0x100000);
    assert_eq!(client[11], 0);
    assert_eq!(client[4] + 8, 0x200008);
    assert_eq!(client[6], 27);
    assert_eq!(client[8], 320);
    assert_eq!(client[9], 480);
    assert_eq!(client[10], 1280);
    assert_eq!(client[12], 0x42475241);
    assert_eq!(client[16], 4);
    raw[8] = 4096;
    let offset = BrightonIOSGLFirmware::IOS3.surface_client(&raw).unwrap();
    assert_eq!(offset[2], 0x100000);
    assert_eq!(offset[11], 4096);
}

#[test]
fn firmware_layouts_reject_short_records_and_preserve_the_ios6_order() {
    let raw: Vec<u32> = (0..17).collect();
    assert_eq!(
        BrightonIOSGLFirmware::IOS6.surface_client(&raw).unwrap(),
        raw
    );
    let client = BrightonIOSGLFirmware::IOS5.surface_client(&raw).unwrap();
    assert_eq!(client[2], 2);
    assert_eq!(client[4], 16);
    assert_eq!(client[6], 4);
    assert_eq!(client[8], 6);
    assert_eq!(client[9], 7);
    assert_eq!(client[10], 8);
    assert_eq!(client[11], 9);
    assert_eq!(client[12], 10);
    assert_eq!(client[16], 14);
    for firmware in [
        BrightonIOSGLFirmware::IOS3,
        BrightonIOSGLFirmware::IOS5,
        BrightonIOSGLFirmware::IOS6,
    ] {
        assert!(firmware.surface_client(&[]).is_none());
        assert!(firmware.surface_client(&raw[..16]).is_none());
        let mut long = raw.clone();
        long.push(17);
        assert!(firmware.surface_client(&long).is_none());
    }
}

#[test]
fn surface_plane_profiles_and_engine_presence() {
    assert_eq!(
        BrightonIOSGLFirmware::IOS6.surface_planes(),
        Some((56, 88, 28))
    );
    assert_eq!(
        BrightonIOSGLFirmware::IOS5.surface_planes(),
        Some((48, 80, 20))
    );
    assert_eq!(BrightonIOSGLFirmware::IOS3.surface_planes(), None);
    assert!(BrightonIOSGLFirmware::IOS3.engine.is_none());
    assert_eq!(BrightonIOSGLFirmware::IOS5.slot_count, 905);
    assert_eq!(BrightonIOSGLFirmware::IOS6.slot_count, 914);
    assert_eq!(BrightonIOSGLFirmware::IOS3.slot_count, 822);
}
