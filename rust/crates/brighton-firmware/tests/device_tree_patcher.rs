use brighton_firmware::dt_map::nodes;
use brighton_firmware::dt_patch::*;

fn property(name: &str, value: &[u8]) -> Vec<u8> {
    let mut data = vec![0u8; 32];
    data[..name.len()].copy_from_slice(name.as_bytes());
    data.extend_from_slice(&(value.len() as u32).to_le_bytes());
    data.extend_from_slice(value);
    let padding = (4 - value.len() % 4) % 4;
    data.extend(std::iter::repeat_n(0u8, padding));
    data
}

fn raw_node(properties: &[Vec<u8>], children: &[Vec<u8>]) -> Vec<u8> {
    let mut data = vec![0u8; 8];
    data[..4].copy_from_slice(&(properties.len() as u32).to_le_bytes());
    data[4..8].copy_from_slice(&(children.len() as u32).to_le_bytes());
    for p in properties {
        data.extend_from_slice(p);
    }
    for c in children {
        data.extend_from_slice(c);
    }
    data
}

fn named_node(name: &str, properties: &[Vec<u8>], children: &[Vec<u8>]) -> Vec<u8> {
    let mut with_name = vec![property("name", format!("{name}\0").as_bytes())];
    with_name.extend(properties.iter().cloned());
    raw_node(&with_name, children)
}

fn value_offset(property_name: &str, tree: &[u8]) -> Option<usize> {
    let mut field = [0u8; 32];
    field[..property_name.len()].copy_from_slice(property_name.as_bytes());
    tree.windows(32)
        .position(|window| window == field)
        .map(|position| position + 36)
}

fn read_u32(data: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes(data[offset..offset + 4].try_into().unwrap())
}

#[test]
fn usbphy_clock_fills_only_an_empty_four_byte_reference() {
    let mut populated = vec![0u8; 4];
    populated[..4].copy_from_slice(&48_000_000u32.to_le_bytes());
    for original in [vec![0u8; 4], populated.clone(), Vec::new(), vec![0u8; 8]] {
        for has_table in [false, true] {
            let mut arm_io_props = Vec::new();
            if has_table {
                arm_io_props.push(property("clock-frequencies", &vec![0u8; 128]));
            }
            arm_io_props.push(property("usbphy-frequency", &original));
            let compatible = b"otgphyctrl,s5l8720x\0".to_vec();
            let arm_io = named_node(
                "arm-io",
                &arm_io_props,
                &[
                    named_node("otgphyctrl", &[property("compatible", &compatible)], &[]),
                    named_node("usb-otg", &[property("compatible", b"usb-otg,s5l8720x\0")], &[]),
                    named_node("tv-out", &[property("compatible", b"tv-out,s5l8920x\0")], &[]),
                    named_node("sgx", &[property("compatible", b"sgx,s5l8920x\0")], &[]),
                    named_node("uart0", &[], &[named_node("iap", &[], &[])]),
                    named_node("uart1", &[], &[named_node("bluetooth", &[], &[])]),
                ],
            );
            let other = named_node(
                "other",
                &[property("usbphy-frequency", &vec![0u8; 4])],
                &[],
            );
            let mut tree = named_node("device-tree", &[], &[arm_io, other]);
            let size = tree.len();
            prepare_s5l8922_devices(&mut tree);
            let inventory = nodes(&tree);
            let io = inventory.iter().find(|node| node.name == "arm-io").unwrap();
            let clock = io.properties.get("usbphy-frequency").unwrap().clone();
            if original == vec![0u8; 4] {
                assert_eq!(read_u32(&clock, 0), 24_000_000);
            } else {
                assert_eq!(clock, original);
            }
            assert_eq!(
                inventory
                    .iter()
                    .find(|node| node.name == "other")
                    .unwrap()
                    .properties["usbphy-frequency"],
                vec![0u8; 4]
            );
            assert_eq!(
                inventory
                    .iter()
                    .find(|node| node.name == "otgphyctrl")
                    .unwrap()
                    .properties["compatible"],
                compatible
            );
            for name in ["usb-otg", "tv-out", "sgx"] {
                let node = inventory.iter().find(|node| node.name == name).unwrap();
                assert!(!node.properties.contains_key("compatible"));
                assert!(node.properties.contains_key("brighton-unused-compatible"));
            }
            assert_eq!(tree.len(), size + 4);
            assert!(inventory.iter().find(|node| node.name == "iap").is_none());
            assert!(inventory.iter().any(|node| node.name == "debug"));
            assert!(inventory.iter().any(|node| node.name == "bluetooth"));
            let patched = tree.clone();
            prepare_s5l8922_devices(&mut tree);
            assert_eq!(tree, patched);
        }
    }
}

#[test]
fn ipad_identity_fills_only_empty_iboot_fields() {
    let bluetooth = named_node(
        "bluetooth",
        &[property("local-mac-address", &[2, 1, 2, 3, 4, 5])],
        &[],
    );
    let uart = named_node("uart3", &[], &[bluetooth]);
    let sdio = named_node("sdio", &[property("local-mac-address", &vec![0u8; 6])], &[]);
    let arm_io = named_node("arm-io", &[], &[sdio, uart]);
    let mut tree = named_node(
        "device-tree",
        &[property("serial-number", &vec![0u8; 32])],
        &[arm_io],
    );
    let count = tree.len();
    populate_ipad_identity(&mut tree);
    let inventory = nodes(&tree);
    assert_eq!(tree.len(), count);
    let mut expected_serial = b"BRIGHTONK4801\0".to_vec();
    expected_serial.extend(std::iter::repeat_n(0u8, 18));
    assert_eq!(inventory[0].properties["serial-number"], expected_serial);
    assert_eq!(
        inventory
            .iter()
            .find(|node| node.name == "sdio")
            .unwrap()
            .properties["local-mac-address"],
        vec![2, 0x42, 0x52, 0x48, 0, 1]
    );
    assert_eq!(
        inventory
            .iter()
            .find(|node| node.name == "bluetooth")
            .unwrap()
            .properties["local-mac-address"],
        vec![2, 1, 2, 3, 4, 5]
    );
    let populated = tree.clone();
    populate_ipad_identity(&mut tree);
    assert_eq!(tree, populated);
    let mut short = named_node(
        "device-tree",
        &[property("serial-number", &vec![0u8; 4])],
        &[],
    );
    let original = short.clone();
    populate_ipad_identity(&mut short);
    assert_eq!(short, original);
}

fn make_synthetic_device_tree() -> Vec<u8> {
    let zero4 = vec![0u8; 4];
    let cpu0 = raw_node(
        &[
            property("name", b"cpu0\0"),
            property("bus-frequency", &zero4),
            property("peripheral-frequency", &zero4),
            property("memory-frequency", &zero4),
            property("timebase-frequency", &zero4),
            property("clock-frequency", &zero4),
            property("fixed-frequency", &zero4),
            property("unrelated-4byte-prop", &zero4),
        ],
        &[],
    );
    let cpus = raw_node(&[property("name", b"cpus\0")], &[cpu0]);
    raw_node(&[], &[cpus])
}

#[test]
fn expands_the_six_named_frequency_properties_under_cpus_cpu0_to_8_bytes() {
    let mut tree = make_synthetic_device_tree();
    patch_clock_placeholders(&mut tree);
    let expected: [(&str, u64); 6] = [
        ("bus-frequency", 200_000_000),
        ("peripheral-frequency", 100_000_000),
        ("memory-frequency", 200_000_000),
        ("timebase-frequency", 24_000_000),
        ("clock-frequency", 800_000_000),
        ("fixed-frequency", 24_000_000),
    ];
    for (name, expected_value) in expected {
        let offset = value_offset(name, &tree).unwrap();
        assert_eq!(read_u32(&tree, offset - 4), 8, "{name} length field");
        let low = u64::from(read_u32(&tree, offset));
        let high = u64::from(read_u32(&tree, offset + 4));
        assert_eq!(low | (high << 32), expected_value, "{name} value");
    }
    let unrelated = value_offset("unrelated-4byte-prop", &tree).unwrap();
    assert_eq!(read_u32(&tree, unrelated - 4), 4);
    assert_eq!(read_u32(&tree, unrelated), 0);
}

#[test]
fn grows_tree_by_exactly_four_bytes_per_expanded_property() {
    let mut tree = make_synthetic_device_tree();
    let original_size = tree.len();
    patch_clock_placeholders(&mut tree);
    assert_eq!(tree.len(), original_size + 6 * 4);
    let once = tree.len();
    patch_clock_placeholders(&mut tree);
    assert_eq!(tree.len(), once);
}

fn make_synthetic_device_tree_with_pram() -> Vec<u8> {
    let pram = raw_node(
        &[
            property("name", b"pram\0"),
            property("reg", &vec![0u8; 8]),
        ],
        &[],
    );
    raw_node(&[], &[pram])
}

#[test]
fn patch_pram_region_overwrites_reg_value_in_place() {
    let mut tree = make_synthetic_device_tree_with_pram();
    let original_size = tree.len();
    patch_pram_region(&mut tree, 0x8100_0000, 0x1000);
    assert_eq!(tree.len(), original_size);
    let offset = value_offset("reg", &tree).unwrap();
    assert_eq!(read_u32(&tree, offset), 0x8100_0000);
    assert_eq!(read_u32(&tree, offset + 4), 0x1000);
}

#[test]
fn nvram_image_parses_like_iodtnvram() {
    let size = 0x2000;
    let image = nvram_image(
        size,
        &[("auto-boot", "true"), ("boot-args", "debug=0x8")],
    );
    let mut offset = 0usize;
    let mut names: Vec<String> = Vec::new();
    let mut steps = 0;
    while offset < size {
        steps += 1;
        assert!(steps < 16, "partition walk must terminate");
        let units = usize::from(image[offset + 2]) | (usize::from(image[offset + 3]) << 8);
        assert!(units > 0);
        let mut header = image[offset..offset + 16].to_vec();
        let stored_checksum = header[1];
        header[1] = 0;
        assert_eq!(partition_checksum(&header), stored_checksum);
        names.push(String::from_utf8_lossy(&image[offset + 4..offset + 16]).trim_end_matches('\0').to_string());
        offset += units * 16;
    }
    assert_eq!(offset, size);
    assert_eq!(names, vec!["common".to_string(), "wwwwwwwwwwww".to_string()]);
    let common = String::from_utf8_lossy(&image[16..64]).to_string();
    assert!(common.starts_with("auto-boot=true\0boot-args=debug=0x8\0"));
}

#[test]
fn add_ram_disk_appends_to_memory_map() {
    let memory_map = raw_node(&[property("name", b"memory-map\0")], &[]);
    let chosen = raw_node(&[property("name", b"chosen\0")], &[memory_map]);
    let after = raw_node(&[property("name", b"after\0")], &[]);
    let mut tree = raw_node(&[], &[chosen, after]);
    let original_count = tree.len();
    add_ram_disk(&mut tree, 0x4100_0000, 0x2000_0000);
    assert_eq!(tree.len(), original_count + 32 + 4 + 8);
    let offset = value_offset("RAMDisk", &tree).unwrap();
    assert_eq!(read_u32(&tree, offset), 0x4100_0000);
    assert_eq!(read_u32(&tree, offset + 4), 0x2000_0000);
    assert_eq!(read_u32(&tree, offset - 4), 8);
    let memory_map_offset = tree
        .windows(b"memory-map".len())
        .position(|window| window == b"memory-map")
        .unwrap()
        - 36
        - 8;
    assert_eq!(read_u32(&tree, memory_map_offset), 2);
    let after_position = tree
        .windows(b"after".len())
        .position(|window| window == b"after")
        .unwrap();
    assert!(after_position > offset);
}

#[test]
fn enable_debugging_sets_chosen_debug_enabled_in_place() {
    let chosen = raw_node(
        &[
            property("name", b"chosen\0"),
            property("debug-enabled", &vec![0u8; 4]),
        ],
        &[],
    );
    let mut tree = raw_node(&[], &[chosen]);
    let original_count = tree.len();
    enable_debugging(&mut tree);
    assert_eq!(tree.len(), original_count);
    let offset = value_offset("debug-enabled", &tree).unwrap();
    assert_eq!(read_u32(&tree, offset), 1);
}

#[test]
fn mark_no_effaceable_storage_adds_flag_to_defaults() {
    let defaults = raw_node(
        &[
            property("name", b"defaults\0"),
            property("content-protect", &[]),
        ],
        &[],
    );
    let mut tree = raw_node(&[], &[defaults]);
    let original_count = tree.len();
    mark_no_effaceable_storage(&mut tree);
    assert_eq!(tree.len(), original_count + 32 + 4);
    let offset = value_offset("no-effaceable-storage", &tree).unwrap();
    assert_eq!(read_u32(&tree, offset - 4), 0);
    let defaults_offset = tree
        .windows(b"defaults".len())
        .position(|window| window == b"defaults")
        .unwrap()
        - 36
        - 8;
    assert_eq!(read_u32(&tree, defaults_offset), 3);
}

#[test]
fn set_lcd_panel_id_fills_in_the_mipi_panel_node_in_place() {
    let lcd = named_node("lcd", &[property("lcd-panel-id", &vec![0u8; 4])], &[]);
    let arm_io = named_node(
        "arm-io",
        &[],
        &[named_node("mipi-dsim", &[], &[lcd])],
    );
    let mut tree = named_node("device-tree", &[], &[arm_io]);
    let original_count = tree.len();
    set_lcd_panel_id(&mut tree, STAND_IN_LCD_PANEL_ID);
    assert_eq!(tree.len(), original_count);
    let offset = value_offset("lcd-panel-id", &tree).unwrap();
    assert_eq!(read_u32(&tree, offset), STAND_IN_LCD_PANEL_ID);
    assert_eq!(STAND_IN_LCD_PANEL_ID & 0x38, 0);
}

#[test]
fn set_dot_pitch_fills_in_the_display_node_in_place() {
    let clcd = named_node("clcd", &[property("dot-pitch", &vec![0u8; 4])], &[]);
    let mut tree = named_node(
        "device-tree",
        &[],
        &[named_node("arm-io", &[], &[clcd])],
    );
    let original_count = tree.len();
    set_dot_pitch(&mut tree, PANEL_DOT_PITCH);
    assert_eq!(tree.len(), original_count);
    let offset = value_offset("dot-pitch", &tree).unwrap();
    assert_eq!(read_u32(&tree, offset), 326);
}

#[test]
fn set_display_scale_fills_chosen_in_place() {
    let chosen = named_node("chosen", &[property("display-scale", &vec![0u8; 4])], &[]);
    let mut tree = named_node("device-tree", &[], &[chosen]);
    let original_count = tree.len();
    set_display_scale(&mut tree, DISPLAY_SCALE);
    assert_eq!(tree.len(), original_count);
    let offset = value_offset("display-scale", &tree).unwrap();
    assert_eq!(read_u32(&tree, offset), 2);
}
