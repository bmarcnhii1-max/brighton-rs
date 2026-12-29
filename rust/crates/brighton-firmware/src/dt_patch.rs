//! Fills in device-tree properties that iBoot populates on a real device and
//! the kernel can't boot without (ported from `DeviceTreePatcher.swift`).

const NODE_HEADER_SIZE: usize = 8;
const PROPERTY_NAME_SIZE: usize = 32;
const PROPERTY_HEADER_SIZE: usize = PROPERTY_NAME_SIZE + 4;

/// 24 MHz reference clock used for the A4's timebase/fixed clocks.
pub const REAL_TIMEBASE_FREQUENCY_HZ: u64 = 24_000_000;
/// Stand-in for the ID iBoot reads back from the panel over MIPI-DSI.
pub const STAND_IN_LCD_PANEL_ID: u32 = 0x00A2_C102;
/// The iPod touch 4's panel: 326 dots per inch.
pub const PANEL_DOT_PITCH: u32 = 326;
/// 2 pixels per point.
pub const DISPLAY_SCALE: u32 = 2;
pub const DEFAULT_NVRAM_VARIABLES: &[(&str, &str)] = &[("auto-boot", "true")];

struct PropertyLocation {
    name: String,
    length_field_offset: usize,
    value_offset: usize,
    current_length: usize,
}

fn read_u32_le(data: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes([
        data[offset],
        data[offset + 1],
        data[offset + 2],
        data[offset + 3],
    ])
}

fn write_u32_le(data: &mut [u8], offset: usize, value: u32) {
    data[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
}

fn property_name(data: &[u8], offset: usize) -> String {
    let bytes = &data[offset..offset + PROPERTY_NAME_SIZE];
    let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
    String::from_utf8_lossy(&bytes[..end]).into_owned()
}

fn c_string_lossy(bytes: &[u8]) -> String {
    let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
    String::from_utf8_lossy(&bytes[..end]).into_owned()
}

fn padded_length(length: usize) -> usize {
    (length + 3) & !3
}

fn targets() -> &'static [(&'static [&'static str], &'static [(&'static str, u64)])] {
    &[(
        &["cpus", "cpu0"],
        &[
            ("bus-frequency", 200_000_000),
            ("peripheral-frequency", 100_000_000),
            ("memory-frequency", 200_000_000),
            ("timebase-frequency", REAL_TIMEBASE_FREQUENCY_HZ),
            ("clock-frequency", 800_000_000),
            ("fixed-frequency", REAL_TIMEBASE_FREQUENCY_HZ),
        ],
    )]
}

/// Expands the six CPU frequency properties under `/cpus/cpu0` from 4-byte
/// placeholders to 8-byte values, growing the tree by four bytes per property.
pub fn patch_clock_placeholders(device_tree: &mut Vec<u8>) {
    for (path, properties) in targets() {
        let names: Vec<&str> = properties.iter().map(|(name, _)| *name).collect();
        let mut locations = find_properties(device_tree, path, &names);
        locations.sort_by(|left, right| right.value_offset.cmp(&left.value_offset));
        for location in locations {
            if location.current_length != 4 {
                continue;
            }
            let Some(&(_, value)) = properties.iter().find(|(name, _)| *name == location.name) else {
                continue;
            };
            let mut replacement = [0u8; 8];
            write_u32_le(&mut replacement, 0, value as u32);
            write_u32_le(&mut replacement, 4, (value >> 32) as u32);
            let start = location.value_offset;
            device_tree.splice(start..start + 4, replacement);
            write_u32_le(device_tree, location.length_field_offset, 8);
        }
    }
}

/// Points the `pram` node's `reg` property at a backed physical range.
pub fn patch_pram_region(device_tree: &mut Vec<u8>, physical_address: u32, size: u32) {
    let locations = find_properties(device_tree, &["pram"], &["reg"]);
    let Some(location) = locations.first() else {
        return;
    };
    if location.current_length != 8 {
        return;
    }
    let offset = location.value_offset;
    write_u32_le(device_tree, offset, physical_address);
    write_u32_le(device_tree, offset + 4, size);
}

/// Fills `/chosen/nvram-proxy-data` with a minimal CHRP-style NVRAM image.
pub fn patch_nvram_proxy_data(device_tree: &mut Vec<u8>, variables: &[(&str, &str)]) {
    let locations = find_properties(device_tree, &["chosen"], &["nvram-proxy-data"]);
    let Some(location) = locations.first() else {
        return;
    };
    if location.current_length < 64 || location.current_length % 16 != 0 {
        return;
    }
    let image = nvram_image(location.current_length, variables);
    let start = location.value_offset;
    device_tree[start..start + location.current_length].copy_from_slice(&image);
}

/// Fills `/arm-io/clock-frequencies` slots with the 24 MHz reference clock.
pub fn patch_clock_frequencies(device_tree: &mut Vec<u8>) {
    let locations = find_properties(device_tree, &["arm-io"], &["clock-frequencies"]);
    let Some(location) = locations.first() else {
        return;
    };
    if location.current_length % 4 != 0 {
        return;
    }
    for slot in 0..location.current_length / 4 {
        write_u32_le(
            device_tree,
            location.value_offset + slot * 4,
            REAL_TIMEBASE_FREQUENCY_HZ as u32,
        );
    }
}

/// S5L8922-specific patches: rename uart0's `iap` child to `debug`, fill a
/// missing USB PHY clock, and hide usb-otg/tv-out/sgx compatible strings.
pub fn prepare_s5l8922_devices(device_tree: &mut Vec<u8>) {
    if let Some(name) = find_properties(device_tree, &["arm-io", "uart0", "iap"], &["name"])
        .first()
        .map(|location| {
            (
                location.value_offset,
                location.length_field_offset,
                location.current_length,
            )
        })
    {
        let (value_offset, length_field_offset, current_length) = name;
        let value = b"debug\0\0\0";
        let end = value_offset + padded_length(current_length);
        if end <= device_tree.len() {
            device_tree.splice(value_offset..end, value.iter().copied());
            write_u32_le(device_tree, length_field_offset, 6);
        }
    }
    let usbphy = find_properties(device_tree, &["arm-io"], &["usbphy-frequency"])
        .first()
        .map(|location| (location.value_offset, location.current_length));
    if let Some((value_offset, current_length)) = usbphy {
        if current_length == 4 && read_u32_le(device_tree, value_offset) == 0 {
            write_u32_le(
                device_tree,
                value_offset,
                REAL_TIMEBASE_FREQUENCY_HZ as u32,
            );
        }
    }
    for path in [
        &["arm-io", "usb-otg"][..],
        &["arm-io", "tv-out"][..],
        &["arm-io", "sgx"][..],
    ] {
        rename_property(
            device_tree,
            path,
            "compatible",
            "brighton-unused-compatible",
        );
    }
}

/// Records a RAM disk in `/chosen/memory-map` as a `RAMDisk` property.
pub fn add_ram_disk(device_tree: &mut Vec<u8>, physical_address: u32, size: u32) {
    let mut value = [0u8; 8];
    write_u32_le(&mut value, 0, physical_address);
    write_u32_le(&mut value, 4, size);
    add_property(device_tree, &["chosen", "memory-map"], "RAMDisk", &value);
}

/// Renames the root node's `secure-root-prefix` property in place.
pub fn disable_secure_root_check(device_tree: &mut Vec<u8>) {
    rename_property(
        device_tree,
        &[],
        "secure-root-prefix",
        "brighton-unused-secure-root",
    );
}

/// Sets `/chosen/debug-enabled` to 1 in place.
pub fn enable_debugging(device_tree: &mut Vec<u8>) {
    let location = find_properties(device_tree, &["chosen"], &["debug-enabled"])
        .first()
        .map(|location| (location.value_offset, location.current_length));
    if let Some((value_offset, current_length)) = location {
        if current_length == 4 {
            write_u32_le(device_tree, value_offset, 1);
        }
    }
}

pub fn set_lcd_panel_id(device_tree: &mut Vec<u8>, id: u32) {
    let location = find_properties(
        device_tree,
        &["arm-io", "mipi-dsim", "lcd"],
        &["lcd-panel-id"],
    )
    .first()
    .map(|location| (location.value_offset, location.current_length));
    if let Some((value_offset, current_length)) = location {
        if current_length == 4 {
            write_u32_le(device_tree, value_offset, id);
        }
    }
}

pub fn set_dot_pitch(device_tree: &mut Vec<u8>, dots_per_inch: u32) {
    let location = find_properties(device_tree, &["arm-io", "clcd"], &["dot-pitch"])
        .first()
        .map(|location| (location.value_offset, location.current_length));
    if let Some((value_offset, current_length)) = location {
        if current_length == 4 {
            write_u32_le(device_tree, value_offset, dots_per_inch);
        }
    }
}

pub fn root_model(device_tree: &[u8]) -> Option<String> {
    let locations = find_properties(device_tree, &[], &["model"]);
    let location = locations.first()?;
    if location.value_offset + location.current_length > device_tree.len() {
        return None;
    }
    Some(c_string_lossy(
        &device_tree[location.value_offset..location.value_offset + location.current_length],
    ))
}

pub fn set_display_scale(device_tree: &mut Vec<u8>, scale: u32) {
    let location = find_properties(device_tree, &["chosen"], &["display-scale"])
        .first()
        .map(|location| (location.value_offset, location.current_length));
    if let Some((value_offset, current_length)) = location {
        if current_length == 4 {
            write_u32_le(device_tree, value_offset, scale);
        }
    }
}

pub fn set_vram(device_tree: &mut Vec<u8>, physical_address: u32, size: u32) {
    let location = find_properties(device_tree, &["vram"], &["reg"])
        .first()
        .map(|location| (location.value_offset, location.current_length));
    if let Some((value_offset, current_length)) = location {
        if current_length == 8 {
            write_u32_le(device_tree, value_offset, physical_address);
            write_u32_le(device_tree, value_offset + 4, size);
        }
    }
}

/// Fills iBoot's identity fields (serial number, local MAC addresses) when
/// their placeholders are all zero.
pub fn populate_ipad_identity(device_tree: &mut Vec<u8>) {
    let values: &[(&[&str], &str, &[u8])] = &[
        (&[], "serial-number", b"BRIGHTONK4801\0"),
        (
            &["arm-io", "sdio"],
            "local-mac-address",
            &[0x02, 0x42, 0x52, 0x48, 0x00, 0x01],
        ),
        (
            &["arm-io", "uart3", "bluetooth"],
            "local-mac-address",
            &[0x02, 0x42, 0x52, 0x48, 0x00, 0x02],
        ),
    ];
    for (path, name, value) in values {
        let location = find_properties(device_tree, path, &[name])
            .first()
            .map(|location| (location.value_offset, location.current_length));
        let Some((value_offset, current_length)) = location else {
            continue;
        };
        if current_length < value.len() || value_offset + current_length > device_tree.len() {
            continue;
        }
        if device_tree[value_offset..value_offset + current_length]
            .iter()
            .all(|&byte| byte == 0)
        {
            device_tree[value_offset..value_offset + value.len()].copy_from_slice(value);
        }
    }
}

pub fn mark_no_effaceable_storage(device_tree: &mut Vec<u8>) {
    add_property(
        device_tree,
        &["defaults"],
        "no-effaceable-storage",
        &[],
    );
}

pub fn prepare_network_uart(device_tree: &mut Vec<u8>, uart: usize) {
    let node = format!("uart{uart}");
    let path = ["arm-io", node.as_str()];
    add_property(device_tree, &path, "dma-disable", &[]);
    rename_property(device_tree, &path, "no-flow-control", "brighton-flow-control");
}

pub fn hide_iop(device_tree: &mut Vec<u8>) {
    rename_property(
        device_tree,
        &["arm-io", "iop"],
        "compatible",
        "brighton-unused-compatible",
    );
}

/// Renames a property of the node at `path` without changing its size.
pub fn rename_property(device_tree: &mut Vec<u8>, path: &[&str], from: &str, to: &str) {
    let Some(location) = find_properties(device_tree, path, &[from]).into_iter().next() else {
        return;
    };
    let name_offset = location.length_field_offset - PROPERTY_NAME_SIZE;
    let mut field = [0u8; PROPERTY_NAME_SIZE];
    for (index, byte) in to.bytes().take(PROPERTY_NAME_SIZE - 1).enumerate() {
        field[index] = byte;
    }
    device_tree[name_offset..name_offset + PROPERTY_NAME_SIZE].copy_from_slice(&field);
}

/// Appends a property to the node at `path` (after its existing properties,
/// before its children), growing the tree. Does nothing if the node is absent.
pub fn add_property(device_tree: &mut Vec<u8>, path: &[&str], name: &str, value: &[u8]) {
    let Some(node) = node_offset(device_tree, path) else {
        return;
    };
    let n_properties = read_u32_le(device_tree, node) as usize;
    let mut cursor = node + NODE_HEADER_SIZE;
    for _ in 0..n_properties {
        if cursor + PROPERTY_HEADER_SIZE > device_tree.len() {
            return;
        }
        let real_length =
            (read_u32_le(device_tree, cursor + PROPERTY_NAME_SIZE) & 0x7FFF_FFFF) as usize;
        cursor += PROPERTY_HEADER_SIZE + padded_length(real_length);
    }
    let mut property = vec![0u8; PROPERTY_HEADER_SIZE + padded_length(value.len())];
    for (index, byte) in name.bytes().take(PROPERTY_NAME_SIZE - 1).enumerate() {
        property[index] = byte;
    }
    write_u32_le(&mut property, PROPERTY_NAME_SIZE, value.len() as u32);
    property[PROPERTY_HEADER_SIZE..PROPERTY_HEADER_SIZE + value.len()].copy_from_slice(value);
    device_tree.splice(cursor..cursor, property);
    write_u32_le(device_tree, node, (n_properties + 1) as u32);
}

fn node_offset(data: &[u8], path: &[&str]) -> Option<usize> {
    let mut offset = 0usize;
    for segment in path {
        if offset + NODE_HEADER_SIZE > data.len() {
            return None;
        }
        let n_properties = read_u32_le(data, offset) as usize;
        let n_children = read_u32_le(data, offset + 4) as usize;
        let mut cursor = offset + NODE_HEADER_SIZE;
        for _ in 0..n_properties {
            if cursor + PROPERTY_HEADER_SIZE > data.len() {
                return None;
            }
            let real_length =
                (read_u32_le(data, cursor + PROPERTY_NAME_SIZE) & 0x7FFF_FFFF) as usize;
            cursor += PROPERTY_HEADER_SIZE + padded_length(real_length);
        }
        let mut found: Option<usize> = None;
        for _ in 0..n_children {
            if peek_name(data, cursor).as_deref() == Some(*segment) {
                found = Some(cursor);
                break;
            }
            cursor = skip_node(data, cursor)?;
        }
        offset = found?;
    }
    Some(offset)
}

/// A CHRP-style NVRAM image as `IODTNVRAM::initNVRAMImage` reads it.
pub fn nvram_image(size: usize, variables: &[(&str, &str)]) -> Vec<u8> {
    let mut image = vec![0u8; size];
    let common_length = size / 2;

    fn header(
        image: &mut [u8],
        offset: usize,
        signature: u8,
        length: usize,
        name: &str,
    ) {
        image[offset] = signature;
        image[offset + 1] = 0;
        image[offset + 2] = ((length / 16) & 0xFF) as u8;
        image[offset + 3] = (((length / 16) >> 8) & 0xFF) as u8;
        for (index, byte) in name.bytes().take(12).enumerate() {
            image[offset + 4 + index] = byte;
        }
        let checksum = partition_checksum(&image[offset..offset + 16]);
        image[offset + 1] = checksum;
    }

    header(&mut image, 0, 0x70, common_length, "common");
    let mut cursor = 16usize;
    for (name, value) in variables {
        let mut entry = format!("{name}={value}").into_bytes();
        entry.push(0);
        if cursor + entry.len() < common_length {
            image[cursor..cursor + entry.len()].copy_from_slice(&entry);
            cursor += entry.len();
        } else {
            break;
        }
    }
    header(
        &mut image,
        common_length,
        0x7F,
        size - common_length,
        "wwwwwwwwwwww",
    );
    image
}

/// `IODTNVRAM::calculatePartitionChecksum`: an 8-bit add-with-carry over the
/// 16 header bytes, computed with the checksum byte zeroed.
pub fn partition_checksum(header: &[u8]) -> u8 {
    let mut sum: u8 = 0;
    for &byte in header {
        let total = u16::from(sum) + u16::from(byte);
        let partial = total as u8;
        sum = if total > 0xFF {
            partial.wrapping_add(1)
        } else {
            partial
        };
    }
    sum
}

fn find_properties(data: &[u8], path: &[&str], property_names: &[&str]) -> Vec<PropertyLocation> {
    let mut results = Vec::new();
    walk(data, 0, path, property_names, &mut results);
    results
}

fn walk(
    data: &[u8],
    offset: usize,
    remaining_path: &[&str],
    property_names: &[&str],
    results: &mut Vec<PropertyLocation>,
) -> Option<usize> {
    if offset.checked_add(NODE_HEADER_SIZE)? > data.len() {
        return None;
    }
    let n_properties = read_u32_le(data, offset) as usize;
    let n_children = read_u32_le(data, offset + 4) as usize;
    let mut cursor = offset + NODE_HEADER_SIZE;
    let mut local_matches = Vec::new();
    for _ in 0..n_properties {
        if cursor.checked_add(PROPERTY_HEADER_SIZE)? > data.len() {
            return None;
        }
        let name = property_name(data, cursor);
        let length_field_offset = cursor + PROPERTY_NAME_SIZE;
        let raw_length = read_u32_le(data, length_field_offset);
        let real_length = (raw_length & 0x7FFF_FFFF) as usize;
        let value_offset = cursor + PROPERTY_HEADER_SIZE;
        if remaining_path.is_empty() && property_names.contains(&name.as_str()) {
            local_matches.push(PropertyLocation {
                name,
                length_field_offset,
                value_offset,
                current_length: real_length,
            });
        }
        cursor = value_offset + padded_length(real_length);
    }
    if remaining_path.is_empty() {
        results.extend(local_matches);
        return Some(cursor);
    }
    let first_segment = remaining_path[0];
    let rest = &remaining_path[1..];
    for _ in 0..n_children {
        let child_offset = cursor;
        if cursor + NODE_HEADER_SIZE > data.len() {
            return None;
        }
        let child_name = peek_name(data, child_offset);
        if child_name.as_deref() == Some(first_segment) {
            cursor = walk(data, child_offset, rest, property_names, results)?;
        } else {
            cursor = skip_node(data, child_offset)?;
        }
    }
    Some(cursor)
}

fn peek_name(data: &[u8], offset: usize) -> Option<String> {
    if offset.checked_add(NODE_HEADER_SIZE)? > data.len() {
        return None;
    }
    let n_properties = read_u32_le(data, offset) as usize;
    let mut cursor = offset + NODE_HEADER_SIZE;
    for _ in 0..n_properties {
        if cursor + PROPERTY_HEADER_SIZE > data.len() {
            return None;
        }
        let name = property_name(data, cursor);
        let raw_length = read_u32_le(data, cursor + PROPERTY_NAME_SIZE);
        let real_length = (raw_length & 0x7FFF_FFFF) as usize;
        let value_offset = cursor + PROPERTY_HEADER_SIZE;
        if name == "name" {
            if value_offset + real_length > data.len() {
                return None;
            }
            return Some(c_string_lossy(&data[value_offset..value_offset + real_length]));
        }
        cursor = value_offset + padded_length(real_length);
    }
    None
}

fn skip_node(data: &[u8], offset: usize) -> Option<usize> {
    if offset.checked_add(NODE_HEADER_SIZE)? > data.len() {
        return None;
    }
    let n_properties = read_u32_le(data, offset) as usize;
    let n_children = read_u32_le(data, offset + 4) as usize;
    let mut cursor = offset + NODE_HEADER_SIZE;
    for _ in 0..n_properties {
        if cursor.checked_add(PROPERTY_HEADER_SIZE)? > data.len() {
            return None;
        }
        let raw_length = read_u32_le(data, cursor + PROPERTY_NAME_SIZE);
        let real_length = (raw_length & 0x7FFF_FFFF) as usize;
        cursor = cursor + PROPERTY_HEADER_SIZE + padded_length(real_length);
    }
    for _ in 0..n_children {
        cursor = skip_node(data, cursor)?;
    }
    Some(cursor)
}
