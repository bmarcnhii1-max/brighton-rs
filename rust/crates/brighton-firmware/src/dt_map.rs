//! Reads every peripheral's real physical `reg` address/size straight out of
//! a firmware's binary device tree (ported from `DeviceTreeMemoryMap.swift`).

use std::collections::{BTreeMap, HashSet};
use std::ops::Range;

const NODE_HEADER_SIZE: usize = 8;
const PROPERTY_NAME_SIZE: usize = 32;
const PROPERTY_HEADER_SIZE: usize = PROPERTY_NAME_SIZE + 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Region {
    pub address: u32,
    pub size: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Node {
    pub name: String,
    pub path: String,
    pub parent_path: Option<String>,
    pub properties: BTreeMap<String, Vec<u8>>,
}

fn read_u32_le(data: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes([
        data[offset],
        data[offset + 1],
        data[offset + 2],
        data[offset + 3],
    ])
}

fn c_string_lossy(bytes: &[u8]) -> String {
    let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
    String::from_utf8_lossy(&bytes[..end]).into_owned()
}

impl Node {
    pub fn phandle(&self) -> Option<u32> {
        let value = self
            .properties
            .get("AAPL,phandle")
            .or_else(|| self.properties.get("phandle"))?;
        if value.len() < 4 {
            return None;
        }
        Some(read_u32_le(value, 0))
    }

    pub fn interrupt_parent(&self) -> Option<u32> {
        let value = self.properties.get("interrupt-parent")?;
        if value.len() < 4 {
            return None;
        }
        Some(read_u32_le(value, 0))
    }

    pub fn dma_parent(&self) -> Option<u32> {
        let value = self.properties.get("dma-parent")?;
        if value.len() < 4 {
            return None;
        }
        Some(read_u32_le(value, 0))
    }

    pub fn dma_channels(&self) -> Vec<u32> {
        let Some(value) = self.properties.get("dma-channels") else {
            return Vec::new();
        };
        (0..value.len() - value.len() % 4)
            .step_by(4)
            .map(|offset| read_u32_le(value, offset))
            .collect()
    }

    pub fn compatible_identifiers(&self) -> Vec<String> {
        let Some(compatible) = self.properties.get("compatible") else {
            return Vec::new();
        };
        compatible
            .split(|&byte| byte == 0)
            .filter(|part| !part.is_empty())
            .map(|part| String::from_utf8_lossy(part).into_owned())
            .collect()
    }

    /// Raw one-cell `{address, size}` tuples for diagnostics on 32-bit firmware.
    pub fn regions(&self) -> Vec<Region> {
        let Some(reg) = self.properties.get("reg") else {
            return Vec::new();
        };
        let mut result = Vec::new();
        let mut offset = 0usize;
        while offset + 8 <= reg.len() {
            result.push(Region {
                address: read_u32_le(reg, offset),
                size: read_u32_le(reg, offset + 4),
            });
            offset += 8;
        }
        result
    }

    pub fn interrupt_cells(&self) -> Vec<u32> {
        let Some(interrupts) = self.properties.get("interrupts") else {
            return Vec::new();
        };
        (0..interrupts.len() - interrupts.len() % 4)
            .step_by(4)
            .map(|offset| read_u32_le(interrupts, offset))
            .collect()
    }
}

/// Walks the binary tree into named nodes. A malformed or truncated tree
/// yields no inventory rather than a partial list.
pub fn nodes(device_tree: &[u8]) -> Vec<Node> {
    let mut result = Vec::new();
    if collect_nodes(device_tree, 0, None, 0, &mut result).is_none() {
        return Vec::new();
    }
    result
}

fn collect_nodes(
    data: &[u8],
    offset: usize,
    parent_path: Option<&str>,
    depth: usize,
    nodes: &mut Vec<Node>,
) -> Option<usize> {
    if depth >= 64 || nodes.len() >= 4096 || offset.checked_add(NODE_HEADER_SIZE)? > data.len() {
        return None;
    }
    let n_properties = read_u32_le(data, offset) as usize;
    let n_children = read_u32_le(data, offset + 4) as usize;
    let mut cursor = offset + NODE_HEADER_SIZE;
    let mut properties = BTreeMap::new();

    for _ in 0..n_properties {
        if cursor.checked_add(PROPERTY_HEADER_SIZE)? > data.len() {
            return None;
        }
        let name = c_string_lossy(&data[cursor..cursor + PROPERTY_NAME_SIZE]);
        let raw_length = read_u32_le(data, cursor + PROPERTY_NAME_SIZE);
        let real_length = (raw_length & 0x7FFF_FFFF) as usize;
        let value_offset = cursor + PROPERTY_HEADER_SIZE;
        let padded_length = (real_length + 3) & !3;
        if real_length > data.len() - value_offset || padded_length > data.len() - value_offset {
            return None;
        }
        properties.insert(
            name,
            data[value_offset..value_offset + real_length].to_vec(),
        );
        cursor = value_offset + padded_length;
    }

    let name = properties
        .get("name")
        .map(|value| c_string_lossy(value))
        .unwrap_or_default();
    let path = match parent_path {
        Some(parent) if parent == "/" => format!("/{name}"),
        Some(parent) => format!("{parent}/{name}"),
        None => "/".to_string(),
    };
    nodes.push(Node {
        name,
        path: path.clone(),
        parent_path: parent_path.map(str::to_string),
        properties,
    });

    for _ in 0..n_children {
        let end = collect_nodes(data, cursor, Some(&path), depth + 1, nodes)?;
        cursor = end;
    }
    Some(cursor)
}

pub fn node_referenced_by(phandle: u32, nodes: &[Node]) -> Option<&Node> {
    nodes.iter().find(|node| node.phandle() == Some(phandle))
}

fn cell_count(property: &str, node: &Node, default: usize) -> Option<usize> {
    let Some(value) = node.properties.get(property) else {
        return Some(default);
    };
    if value.len() < 4 {
        return None;
    }
    let count = read_u32_le(value, 0) as usize;
    if (1..=2).contains(&count) {
        Some(count)
    } else {
        None
    }
}

fn cell_value(data: &[u8], offset: usize, count: usize) -> Option<u64> {
    if !(1..=2).contains(&count) || offset.checked_add(count * 4)? > data.len() {
        return None;
    }
    let mut value: u64 = 0;
    for index in 0..count {
        value = (value << 32) | u64::from(read_u32_le(data, offset + index * 4));
    }
    Some(value)
}

fn translate(address: u64, size: u64, initial_bus: &Node, nodes: &[Node]) -> Option<u64> {
    let mut address = address;
    let mut bus = initial_bus;
    while bus.path != "/" {
        let parent_path = bus.parent_path.as_deref()?;
        let parent = nodes.iter().find(|node| node.path == parent_path)?;
        let ranges = bus.properties.get("ranges")?;
        if !ranges.is_empty() {
            let child_address_cells = cell_count("#address-cells", bus, 2)?;
            let parent_address_cells = cell_count("#address-cells", parent, 1)?;
            let size_cells = cell_count("#size-cells", bus, 1)?;
            let tuple_bytes = (child_address_cells + parent_address_cells + size_cells) * 4;
            if tuple_bytes == 0 || ranges.len() % tuple_bytes != 0 {
                return None;
            }
            let mut mapped_address: Option<u64> = None;
            let mut offset = 0usize;
            while offset < ranges.len() {
                let mapped = (|| -> Option<u64> {
                    let child_base = cell_value(ranges, offset, child_address_cells)?;
                    let parent_base = cell_value(
                        ranges,
                        offset + child_address_cells * 4,
                        parent_address_cells,
                    )?;
                    let range_size = cell_value(
                        ranges,
                        offset + (child_address_cells + parent_address_cells) * 4,
                        size_cells,
                    )?;
                    if range_size == 0
                        || address < child_base
                        || address - child_base > range_size
                        || size > range_size - (address - child_base)
                    {
                        return None;
                    }
                    parent_base.checked_add(address - child_base)
                })();
                if let Some(translated) = mapped {
                    mapped_address = Some(translated);
                    break;
                }
                offset += tuple_bytes;
            }
            address = mapped_address?;
        }
        bus = parent;
    }
    Some(address)
}

fn resolve_region(
    reg: &[u8],
    offset: usize,
    address_cells: usize,
    size_cells: usize,
    parent: &Node,
    nodes: &[Node],
) -> Option<Region> {
    let raw_address = cell_value(reg, offset, address_cells)?;
    let raw_size = cell_value(reg, offset + address_cells * 4, size_cells)?;
    if raw_size == 0 {
        return None;
    }
    let address = translate(raw_address, raw_size, parent, nodes)?;
    if address > u64::from(u32::MAX) || raw_size > u64::from(u32::MAX) {
        return None;
    }
    let end = address.checked_add(raw_size)?;
    if end > u64::from(u32::MAX) + 1 {
        return None;
    }
    Some(Region {
        address: address as u32,
        size: raw_size as u32,
    })
}

/// Resolves a node's `reg` tuples from its parent bus address space through
/// each ancestor's `ranges` into the root physical address space.
pub fn physical_regions(node: &Node, nodes: &[Node]) -> Vec<Region> {
    let Some(parent_path) = node.parent_path.as_deref() else {
        return Vec::new();
    };
    let Some(parent) = nodes.iter().find(|candidate| candidate.path == parent_path) else {
        return Vec::new();
    };
    let Some(reg) = node.properties.get("reg") else {
        return Vec::new();
    };
    let Some(address_cells) = cell_count("#address-cells", parent, 2) else {
        return Vec::new();
    };
    let Some(size_cells) = cell_count("#size-cells", parent, 1) else {
        return Vec::new();
    };
    if address_cells == 0 || size_cells == 0 {
        return Vec::new();
    }
    let tuple_bytes = (address_cells + size_cells) * 4;
    if tuple_bytes == 0 || reg.len() % tuple_bytes != 0 {
        return Vec::new();
    }
    let mut result = Vec::new();
    let mut offset = 0usize;
    while offset < reg.len() {
        if let Some(region) =
            resolve_region(reg, offset, address_cells, size_cells, parent, nodes)
        {
            result.push(region);
        }
        offset += tuple_bytes;
    }
    result
}

/// Every `reg` region translated through each bus's `ranges`, plus the legacy
/// alias with bit 31 toggled. Zero-size regions and ranges overlapping iOS RAM
/// or reserved on-chip SRAM are not backed a second time.
pub fn peripheral_regions(
    device_tree: &[u8],
    ram_range: Range<u32>,
    also_excluding: &[Range<u32>],
) -> Vec<Region> {
    let inventory = nodes(device_tree);
    let regions: Vec<Region> = inventory
        .iter()
        .flat_map(|node| physical_regions(node, &inventory))
        .collect();
    let mut excluded_ranges: Vec<Range<u32>> = vec![ram_range];
    excluded_ranges.extend_from_slice(also_excluding);

    let overlaps_excluded = |region: Region| -> bool {
        let start = u64::from(region.address);
        let end = start + u64::from(region.size);
        excluded_ranges
            .iter()
            .any(|range| start < u64::from(range.end) && u64::from(range.start) < end)
    };

    let mut seen: HashSet<u32> = HashSet::new();
    let mut result = Vec::new();
    for region in regions {
        if overlaps_excluded(region) {
            continue;
        }
        for address in [region.address, region.address ^ 0x8000_0000] {
            let candidate = Region {
                address,
                size: region.size,
            };
            if overlaps_excluded(candidate) || seen.contains(&address) {
                continue;
            }
            seen.insert(address);
            result.push(candidate);
        }
    }
    result
}
