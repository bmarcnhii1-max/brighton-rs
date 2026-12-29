use brighton_firmware::dt_map::{
    node_referenced_by, nodes, peripheral_regions, physical_regions, Region,
};

fn words(values: &[u32]) -> Vec<u8> {
    let mut data = Vec::new();
    for value in values {
        data.extend_from_slice(&value.to_le_bytes());
    }
    data
}

fn property(name: &str, value: &[u8]) -> Vec<u8> {
    let mut data = vec![0u8; 32];
    data[..name.len()].copy_from_slice(name.as_bytes());
    data.extend_from_slice(&(value.len() as u32).to_le_bytes());
    data.extend_from_slice(value);
    let padding = (4 - value.len() % 4) % 4;
    data.extend(std::iter::repeat_n(0u8, padding));
    data
}

fn node(properties_data: &[Vec<u8>], child_count: usize, children: &[u8]) -> Vec<u8> {
    let mut header = vec![0u8; 8];
    header[..4].copy_from_slice(&(properties_data.len() as u32).to_le_bytes());
    header[4..8].copy_from_slice(&(child_count as u32).to_le_bytes());
    for property in properties_data {
        header.extend_from_slice(property);
    }
    header.extend_from_slice(children);
    header
}

fn reg_value(pairs: &[(u32, u32)]) -> Vec<u8> {
    let mut data = Vec::new();
    for (address, size) in pairs {
        data.extend_from_slice(&address.to_le_bytes());
        data.extend_from_slice(&size.to_le_bytes());
    }
    data
}

fn address_space(child_count: usize, children: &[u8]) -> Vec<u8> {
    node(
        &[
            property("#address-cells", &words(&[1])),
            property("#size-cells", &words(&[1])),
        ],
        child_count,
        children,
    )
}

#[test]
fn inventory_retains_node_path_and_device_tree_properties() {
    let wifi = node(
        &[
            property("name", b"wifi\0"),
            property("compatible", b"brcm,bcm4329\0apple,bcm4329\0"),
            property("reg", &reg_value(&[(0x3f410000, 0x1000)])),
            property("interrupts", &reg_value(&[(0x2a, 1)])),
        ],
        0,
        &[],
    );
    let arm_io = node(&[property("name", b"arm-io\0")], 1, &wifi);
    let tree = node(&[], 1, &arm_io);

    let inventory = nodes(&tree);
    let wifi_node = inventory.iter().find(|node| node.path == "/arm-io/wifi").unwrap();
    assert_eq!(inventory.len(), 3);
    assert_eq!(wifi_node.compatible_identifiers(), vec!["brcm,bcm4329", "apple,bcm4329"]);
    assert_eq!(wifi_node.regions(), vec![Region { address: 0x3f410000, size: 0x1000 }]);
    assert_eq!(wifi_node.interrupt_cells(), vec![0x2a, 1]);
}

#[test]
fn truncated_tree_does_not_return_partial_inventory() {
    let mut tree = vec![0u8; 8];
    tree[..4].copy_from_slice(&1u32.to_le_bytes());
    assert!(nodes(&tree).is_empty());
}

#[test]
fn deep_trees_and_excessive_node_counts_are_rejected() {
    let mut deep = Vec::new();
    for index in 0..65u32 {
        deep.extend_from_slice(&words(&[0, u32::from(index != 64)]));
    }
    assert!(nodes(&deep).is_empty());
    let mut wide = words(&[0, 4096]);
    wide.extend(std::iter::repeat_n(0u8, 4096 * 8));
    assert!(nodes(&wide).is_empty());
}

#[test]
fn collects_reg_properties_and_their_aliased_address() {
    let child = node(
        &[
            property("name", b"wdt\0"),
            property("reg", &reg_value(&[(0x3f102020, 0x10)])),
        ],
        0,
        &[],
    );
    let tree = address_space(1, &child);
    let regions = peripheral_regions(&tree, 0x8000_0000..0x9000_0000, &[]);
    assert!(regions.contains(&Region { address: 0x3f102020, size: 0x10 }));
    assert!(regions.contains(&Region { address: 0xbf102020, size: 0x10 }));
    assert_eq!(regions.len(), 2);
}

#[test]
fn collects_multiple_reg_pairs_from_one_property() {
    let child = node(
        &[
            property("name", b"pmgr\0"),
            property("reg", &reg_value(&[(0x3f100000, 0x6000), (0x05e00000, 0x1000)])),
        ],
        0,
        &[],
    );
    let tree = address_space(1, &child);
    let regions = peripheral_regions(&tree, 0x8000_0000..0x9000_0000, &[]);
    assert!(regions.contains(&Region { address: 0x3f100000, size: 0x6000 }));
    assert!(regions.contains(&Region { address: 0x05e00000, size: 0x1000 }));
}

#[test]
fn skips_zero_size_placeholders_and_ram_range_addresses() {
    let placeholder = node(
        &[
            property("name", b"pram\0"),
            property("reg", &reg_value(&[(0, 0)])),
        ],
        0,
        &[],
    );
    let in_ram = node(
        &[
            property("name", b"cpu0\0"),
            property("reg", &reg_value(&[(0x4000_1000, 4)])),
        ],
        0,
        &[],
    );
    let mut children = Vec::new();
    children.extend_from_slice(&placeholder);
    children.extend_from_slice(&in_ram);
    let tree = address_space(2, &children);
    let regions = peripheral_regions(&tree, 0x4000_0000..0x8000_0000, &[]);
    assert!(regions.is_empty());
}

#[test]
fn translates_arm_io_bus_ranges_and_avoids_low_sram_alias() {
    let sdio = node(
        &[
            property("name", b"sdio\0"),
            property("reg", &reg_value(&[(0, 0x1000)])),
            property("interrupt-parent", &words(&[0x1234])),
            property("dma-parent", &words(&[0x5678])),
        ],
        0,
        &[],
    );
    let vic = node(
        &[
            property("name", b"vic\0"),
            property("compatible", b"vic,pl192\0"),
            property("AAPL,phandle", &words(&[0x1234])),
        ],
        0,
        &[],
    );
    let cdma = node(
        &[
            property("name", b"cdma\0"),
            property("AAPL,phandle", &words(&[0x5678])),
        ],
        0,
        &[],
    );
    let mut arm_io_children = Vec::new();
    arm_io_children.extend_from_slice(&sdio);
    arm_io_children.extend_from_slice(&vic);
    arm_io_children.extend_from_slice(&cdma);
    let arm_io = node(
        &[
            property("name", b"arm-io\0"),
            property("#address-cells", &words(&[1])),
            property("#size-cells", &words(&[1])),
            property("ranges", &words(&[0, 0x8000_0000, 0x4000_0000])),
        ],
        3,
        &arm_io_children,
    );
    let tree = node(
        &[
            property("#address-cells", &words(&[1])),
            property("#size-cells", &words(&[1])),
        ],
        1,
        &arm_io,
    );
    let inventory = nodes(&tree);
    let controller = inventory.iter().find(|node| node.path == "/arm-io/sdio").unwrap();
    assert_eq!(
        physical_regions(controller, &inventory),
        vec![Region { address: 0x8000_0000, size: 0x1000 }]
    );
    let interrupt_path = controller
        .interrupt_parent()
        .and_then(|phandle| node_referenced_by(phandle, &inventory))
        .map(|node| node.path.clone());
    assert_eq!(interrupt_path.as_deref(), Some("/arm-io/vic"));
    let dma_path = controller
        .dma_parent()
        .and_then(|phandle| node_referenced_by(phandle, &inventory))
        .map(|node| node.path.clone());
    assert_eq!(dma_path.as_deref(), Some("/arm-io/cdma"));
    assert_eq!(
        peripheral_regions(&tree, 0x4000_0000..0x8000_0000, &[0..0x0010_0000]),
        vec![Region { address: 0x8000_0000, size: 0x1000 }]
    );
}
