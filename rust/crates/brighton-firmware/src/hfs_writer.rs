//! HFS+ volume rebuilding (port of `HFSPlusVolumeWriter.swift` and `BTreeBuilder`).

use std::collections::HashMap;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use crate::hfs::{
    be32, put_be16, put_be32, put_be64, HFSPlusError, HFSPlusForkData, HFSPlusVolumeHeader,
};
use crate::hfs_volume::{BTreeHeader, BTreeRecord, HFSPlusCatalogRecord, HFSPlusVolume, ROOT_FOLDER_ID};

pub struct BTreeBuilder;

impl BTreeBuilder {
    pub const VARIABLE_INDEX_KEYS_ATTRIBUTE: u32 = 1 << 2;
    const DESCRIPTOR_SIZE: usize = 14;

    pub fn nodes_needed(records: &[BTreeRecord], node_size: usize) -> usize {
        let sizes: Vec<usize> = records
            .iter()
            .map(|record| record.key.len() + record.data.len())
            .collect();
        let mut level_sizes = Self::packed_sizes(&sizes, node_size);
        let mut total = 1 + level_sizes.len();
        let keys: Vec<Vec<u8>> = records.iter().map(|record| record.key.clone()).collect();
        let mut first_keys = Self::pack_first_keys(&keys, &level_sizes);
        while level_sizes.len() > 1 {
            let sizes: Vec<usize> = first_keys.iter().map(|key| key.len() + 4).collect();
            level_sizes = Self::packed_sizes(&sizes, node_size);
            first_keys = Self::pack_first_keys(&first_keys, &level_sizes);
            total += level_sizes.len();
        }
        total
    }

    /// The largest node count a header node's map record can describe.
    pub fn map_capacity(node_size: usize) -> usize {
        (node_size - 256) * 8
    }

    pub fn build(
        records: &[BTreeRecord],
        template: &BTreeHeader,
        total_nodes: usize,
    ) -> Result<Vec<u8>, HFSPlusError> {
        let node_size = usize::from(template.node_size);
        if total_nodes > Self::map_capacity(node_size) {
            return Err(HFSPlusError::unsupported(format!(
                "B-tree of {total_nodes} nodes needs map nodes"
            )));
        }
        let mut nodes: Vec<Vec<u8>> = vec![Vec::new()];
        let mut header = template.clone();
        let mut level_keys: Vec<Vec<u8>> = Vec::new();
        let mut level_nodes: Vec<usize> = Vec::new();

        let leaf_items: Vec<(Vec<u8>, Vec<u8>)> = records
            .iter()
            .map(|record| {
                let mut full = record.key.clone();
                full.extend_from_slice(&record.data);
                (record.key.clone(), full)
            })
            .collect();
        let leaf_groups = Self::group(&leaf_items, node_size);
        let leaf_group_count = leaf_groups.len();
        for (index, group) in leaf_groups.iter().enumerate() {
            let number = nodes.len();
            let records_in_node: Vec<Vec<u8>> =
                group.iter().map(|(_, record)| record.clone()).collect();
            let previous = if index > 0 { number - 1 } else { 0 };
            let next = if index + 1 < leaf_group_count { number + 1 } else { 0 };
            nodes.push(Self::node(-1, 1, &records_in_node, node_size, previous, next));
            level_keys.push(group[0].0.clone());
            level_nodes.push(number);
        }
        header.leaf_records = records.len() as u32;
        header.first_leaf_node = level_nodes.first().copied().unwrap_or(0) as u32;
        header.last_leaf_node = level_nodes.last().copied().unwrap_or(0) as u32;
        let mut height: u8 = 1;
        if level_nodes.len() > 1 {
            header.attributes |= Self::VARIABLE_INDEX_KEYS_ATTRIBUTE;
        }
        while level_nodes.len() > 1 {
            height += 1;
            let entries: Vec<(Vec<u8>, Vec<u8>)> = level_keys
                .iter()
                .zip(level_nodes.iter())
                .map(|(key, child)| {
                    let mut record = key.clone();
                    record.extend_from_slice(&(*child as u32).to_be_bytes());
                    (key.clone(), record)
                })
                .collect();
            let groups = Self::group(&entries, node_size);
            level_keys = Vec::new();
            level_nodes = Vec::new();
            let group_count = groups.len();
            for (index, group) in groups.iter().enumerate() {
                let number = nodes.len();
                let records_in_node: Vec<Vec<u8>> =
                    group.iter().map(|(_, record)| record.clone()).collect();
                let previous = if index > 0 { number - 1 } else { 0 };
                let next = if index + 1 < group_count { number + 1 } else { 0 };
                nodes.push(Self::node(0, height, &records_in_node, node_size, previous, next));
                level_keys.push(group[0].0.clone());
                level_nodes.push(number);
            }
        }
        header.tree_depth = if records.is_empty() { 0 } else { u16::from(height) };
        header.root_node = level_nodes.first().copied().unwrap_or(0) as u32;
        if nodes.len() > total_nodes {
            return Err(HFSPlusError::corrupt(format!(
                "B-tree needs {} nodes, given {total_nodes}",
                nodes.len()
            )));
        }
        header.total_nodes = total_nodes as u32;
        header.free_nodes = (total_nodes - nodes.len()) as u32;
        nodes[0] = Self::header_node(&header, nodes.len(), node_size);

        let mut bytes = vec![0u8; total_nodes * node_size];
        for (number, node) in nodes.iter().enumerate() {
            bytes[number * node_size..(number + 1) * node_size].copy_from_slice(node);
        }
        Ok(bytes)
    }

    fn packed_sizes(record_sizes: &[usize], node_size: usize) -> Vec<usize> {
        let mut groups = Vec::new();
        let mut used = Self::DESCRIPTOR_SIZE + 2;
        let mut count = 0usize;
        for &size in record_sizes {
            if count > 0 && used + size + 2 > node_size {
                groups.push(count);
                used = Self::DESCRIPTOR_SIZE + 2;
                count = 0;
            }
            used += size + 2;
            count += 1;
        }
        if count > 0 {
            groups.push(count);
        }
        groups
    }

    fn pack_first_keys(keys: &[Vec<u8>], sizes: &[usize]) -> Vec<Vec<u8>> {
        let mut result = Vec::new();
        let mut index = 0usize;
        for &size in sizes {
            result.push(keys[index].clone());
            index += size;
        }
        result
    }

    fn group(
        items: &[(Vec<u8>, Vec<u8>)],
        node_size: usize,
    ) -> Vec<Vec<(Vec<u8>, Vec<u8>)>> {
        let sizes: Vec<usize> = items.iter().map(|(_, record)| record.len()).collect();
        let groups_sizes = Self::packed_sizes(&sizes, node_size);
        let mut groups = Vec::new();
        let mut index = 0usize;
        for size in groups_sizes {
            groups.push(items[index..index + size].to_vec());
            index += size;
        }
        groups
    }

    fn node(
        kind: i8,
        height: u8,
        records: &[Vec<u8>],
        node_size: usize,
        previous: usize,
        next: usize,
    ) -> Vec<u8> {
        let mut bytes = vec![0u8; node_size];
        put_be32(&mut bytes, 0, next as u32);
        put_be32(&mut bytes, 4, previous as u32);
        bytes[8] = kind as u8;
        bytes[9] = height;
        put_be16(&mut bytes, 10, records.len() as u16);
        let mut offset = Self::DESCRIPTOR_SIZE;
        for (index, record) in records.iter().enumerate() {
            bytes[offset..offset + record.len()].copy_from_slice(record);
            put_be16(&mut bytes, node_size - 2 * (index + 1), offset as u16);
            offset += record.len();
        }
        put_be16(&mut bytes, node_size - 2 * (records.len() + 1), offset as u16);
        bytes
    }

    fn header_node(header: &BTreeHeader, used_nodes: usize, node_size: usize) -> Vec<u8> {
        let mut bytes = vec![0u8; node_size];
        bytes[8] = 1; // kBTHeaderNode
        put_be16(&mut bytes, 10, 3);
        put_be16(&mut bytes, 14, header.tree_depth);
        put_be32(&mut bytes, 16, header.root_node);
        put_be32(&mut bytes, 20, header.leaf_records);
        put_be32(&mut bytes, 24, header.first_leaf_node);
        put_be32(&mut bytes, 28, header.last_leaf_node);
        put_be16(&mut bytes, 32, header.node_size);
        put_be16(&mut bytes, 34, header.max_key_length);
        put_be32(&mut bytes, 36, header.total_nodes);
        put_be32(&mut bytes, 40, header.free_nodes);
        put_be32(&mut bytes, 46, header.clump_size);
        bytes[50] = header.btree_type;
        bytes[51] = header.key_compare_type;
        put_be32(&mut bytes, 52, header.attributes);
        for used in 0..used_nodes {
            bytes[248 + used / 8] |= 0x80 >> (used % 8) as u8;
        }
        put_be16(&mut bytes, node_size - 2, 14);
        put_be16(&mut bytes, node_size - 4, 120);
        put_be16(&mut bytes, node_size - 6, 248);
        put_be16(&mut bytes, node_size - 8, (node_size - 8) as u16);
        bytes
    }
}

/// Where a fork's new contents come from.
#[derive(Debug, Clone)]
pub enum HFSPlusForkContent {
    SourceFork {
        fork: HFSPlusForkData,
        file_id: u32,
        fork_type: u8,
    },
    Bytes(Vec<u8>),
    File { path: PathBuf, length: u64 },
}

impl HFSPlusForkContent {
    pub fn length(&self) -> u64 {
        match self {
            Self::SourceFork { fork, .. } => fork.logical_size,
            Self::Bytes(bytes) => bytes.len() as u64,
            Self::File { length, .. } => *length,
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct ForkContents {
    pub data: Option<HFSPlusForkContent>,
    pub resource: Option<HFSPlusForkContent>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Progress {
    pub bytes_written: u64,
    pub total_bytes: u64,
}

fn io_error(error: std::io::Error) -> HFSPlusError {
    HFSPlusError::corrupt(format!("volume write failed: {error}"))
}

fn mark_used(bitmap: &mut [u8], start: u64, count: u64) {
    for block in start..start + count {
        bitmap[(block / 8) as usize] |= 0x80 >> (block % 8) as u8;
    }
}

fn allocate(next: &mut u64, bitmap: &mut [u8], count: u64) -> u64 {
    let start = *next;
    mark_used(bitmap, start, count);
    *next += count;
    start
}

fn pop_count_bits(bytes: &[u8], bits: usize) -> usize {
    let mut count = 0usize;
    for index in 0..bits / 8 {
        count += bytes[index].count_ones() as usize;
    }
    let remainder = bits % 8;
    if remainder > 0 {
        let byte = bytes[bits / 8];
        for bit in 0..remainder {
            if byte & (0x80 >> bit as u8) != 0 {
                count += 1;
            }
        }
    }
    count
}

fn write_at(file: &mut File, bytes: &[u8], at: u64) -> Result<(), HFSPlusError> {
    file.seek(SeekFrom::Start(at)).map_err(io_error)?;
    file.write_all(bytes).map_err(io_error)
}

/// Writes a new HFSX volume: catalog and attributes rebuilt from the given
/// records, every fork packed contiguously, `free_space` bytes left free.
pub struct HFSPlusVolumeWriter<'a> {
    source_volume: &'a mut HFSPlusVolume,
    block_size: usize,
}

impl<'a> HFSPlusVolumeWriter<'a> {
    const JOURNAL_IN_FILE_SYSTEM: u32 = 1 << 0;
    const JOURNAL_NEEDS_INITIALIZING: u32 = 1 << 2;

    pub fn new(source_volume: &'a mut HFSPlusVolume) -> Self {
        let block_size = source_volume.block_size;
        Self {
            source_volume,
            block_size,
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn write(
        &mut self,
        mut catalog: Vec<HFSPlusCatalogRecord>,
        attributes: &[crate::hfs_volume::HFSPlusAttributeRecord],
        content: &HashMap<u32, ForkContents>,
        next_catalog_id: u32,
        free_space: u64,
        maximum_volume_bytes: Option<u64>,
        journal_files: Option<(u32, u32)>,
        to: &Path,
        mut progress: impl FnMut(Progress),
    ) -> Result<(), HFSPlusError> {
        let source = self.source_volume.header.clone();
        let bs = self.block_size as u64;
        let blocks = |bytes: u64| -> u64 { (bytes + bs - 1) / bs };

        let catalog_fork = source.catalog_file();
        let catalog_template = self
            .source_volume
            .btree_header(&catalog_fork, 4)?
            .ok_or_else(|| HFSPlusError::corrupt("missing catalog or extents B-tree"))?;
        let extents_fork = source.extents_file();
        let extents_template = self
            .source_volume
            .btree_header(&extents_fork, 3)?
            .ok_or_else(|| HFSPlusError::corrupt("missing catalog or extents B-tree"))?;
        let attributes_fork = source.attributes_file();
        let attributes_template = self
            .source_volume
            .btree_header(&attributes_fork, 8)?
            .unwrap_or_else(|| {
                BTreeHeader::new(
                    8192,
                    266,
                    (self.block_size as u32) * 256,
                    0,
                    0,
                    0x6,
                )
            });

        let catalog_node_size = usize::from(catalog_template.node_size);
        let catalog_btree_records: Vec<BTreeRecord> = catalog
            .iter()
            .map(|record| BTreeRecord {
                key: record.key(),
                data: record.data.clone(),
            })
            .collect();
        let catalog_used =
            BTreeBuilder::nodes_needed(&catalog_btree_records, catalog_node_size);
        let catalog_nodes = (catalog_used + (catalog_used / 4).max(1024))
            .min(BTreeBuilder::map_capacity(catalog_node_size));
        let attribute_records: Vec<BTreeRecord> = attributes
            .iter()
            .map(|record| BTreeRecord {
                key: record.key(),
                data: record.data.clone(),
            })
            .collect();
        let attributes_node_size = usize::from(attributes_template.node_size);
        let attributes_used =
            BTreeBuilder::nodes_needed(&attribute_records, attributes_node_size);
        let attributes_nodes = (attributes_used + (attributes_used / 4).max(256))
            .min(BTreeBuilder::map_capacity(attributes_node_size));
        let extents_node_size = usize::from(extents_template.node_size);
        let extents_nodes = 128usize;

        let extents_blocks = blocks((extents_nodes * extents_node_size) as u64);
        let catalog_blocks = blocks((catalog_nodes * catalog_node_size) as u64);
        let attributes_blocks = blocks((attributes_nodes * attributes_node_size) as u64);
        let mut fork_blocks: u64 = 0;
        for record in &catalog {
            if record.is_file() {
                let forks = content.get(&record.catalog_node_id());
                fork_blocks += blocks(
                    forks
                        .and_then(|forks| forks.data.as_ref())
                        .map(|content| content.length())
                        .unwrap_or(0),
                ) + blocks(
                    forks
                        .and_then(|forks| forks.resource.as_ref())
                        .map(|content| content.length())
                        .unwrap_or(0),
                );
            }
        }
        let primary_header_blocks =
            blocks(HFSPlusVolumeHeader::OFFSET + HFSPlusVolumeHeader::BYTE_COUNT as u64);
        let alternate_header_blocks = blocks(1024);
        let occupied_blocks = primary_header_blocks
            + extents_blocks
            + catalog_blocks
            + attributes_blocks
            + fork_blocks
            + alternate_header_blocks;
        let minimum_fixed_blocks = occupied_blocks + blocks(free_space);
        let mut minimum_allocation_blocks: u64 = 1;
        while blocks((minimum_fixed_blocks + minimum_allocation_blocks + 7) / 8)
            > minimum_allocation_blocks
        {
            minimum_allocation_blocks += 1;
        }
        let minimum_total_blocks = minimum_fixed_blocks + minimum_allocation_blocks;
        let (total_blocks, allocation_blocks) = if let Some(maximum_volume_bytes) =
            maximum_volume_bytes
        {
            let capacity_blocks = maximum_volume_bytes / bs;
            if capacity_blocks < minimum_total_blocks {
                return Err(HFSPlusError::unsupported(
                    "the rebuilt volume exceeds its maximum capacity",
                ));
            }
            let bitmap_bytes = (capacity_blocks + 7) / 8;
            let allocation_blocks = (bitmap_bytes + bs - 1) / bs;
            let actual_free_blocks = capacity_blocks
                .saturating_sub(occupied_blocks)
                .saturating_sub(allocation_blocks);
            if actual_free_blocks < blocks(free_space) {
                return Err(HFSPlusError::unsupported(
                    "the rebuilt volume cannot retain the requested free space",
                ));
            }
            (capacity_blocks, allocation_blocks)
        } else {
            (minimum_total_blocks, minimum_allocation_blocks)
        };
        if total_blocks > u64::from(u32::MAX) || allocation_blocks > u64::from(u32::MAX) {
            return Err(HFSPlusError::unsupported("volume too large"));
        }

        let mut bitmap = vec![0u8; (allocation_blocks * bs) as usize];
        for block in 0..primary_header_blocks {
            mark_used(&mut bitmap, block, 1);
        }
        let mut next = primary_header_blocks;
        let allocation_start = allocate(&mut next, &mut bitmap, allocation_blocks);
        let extents_start = allocate(&mut next, &mut bitmap, extents_blocks);
        let catalog_start = allocate(&mut next, &mut bitmap, catalog_blocks);
        let attributes_start = allocate(&mut next, &mut bitmap, attributes_blocks);
        let mut placements: Vec<(u64, HFSPlusForkContent)> = Vec::new();
        let mut data_starts: HashMap<u32, (u64, u64)> = HashMap::new();
        let mut file_count: u32 = 0;
        let mut folder_count: u32 = 0;
        for index in 0..catalog.len() {
            if catalog[index].is_folder()
                && catalog[index].catalog_node_id() != ROOT_FOLDER_ID
            {
                folder_count += 1;
            }
            if !catalog[index].is_file() {
                continue;
            }
            file_count += 1;
            let catalog_node_id = catalog[index].catalog_node_id();
            let forks = content.get(&catalog_node_id);
            for fork_type in [0u8, 0xFFu8] {
                let fork_content = if fork_type == 0 {
                    forks.and_then(|forks| forks.data.as_ref())
                } else {
                    forks.and_then(|forks| forks.resource.as_ref())
                };
                let length = fork_content.map(|content| content.length()).unwrap_or(0);
                let count = blocks(length);
                let start = if count > 0 {
                    allocate(&mut next, &mut bitmap, count)
                } else {
                    0
                };
                let fork = HFSPlusForkData::contiguous(
                    length,
                    start as u32,
                    count as u32,
                    0,
                );
                if fork_type == 0 {
                    catalog[index].set_data_fork(&fork);
                    data_starts.insert(catalog_node_id, (start, length));
                } else {
                    catalog[index].set_resource_fork(&fork);
                }
                if let Some(fork_content) = fork_content {
                    if count > 0 {
                        placements.push((start, fork_content.clone()));
                    }
                }
            }
        }
        let next_allocation = next;
        for block in (total_blocks - alternate_header_blocks)..total_blocks {
            mark_used(&mut bitmap, block, 1);
        }

        let catalog_btree_records: Vec<BTreeRecord> = catalog
            .iter()
            .map(|record| BTreeRecord {
                key: record.key(),
                data: record.data.clone(),
            })
            .collect();
        let catalog_bytes =
            BTreeBuilder::build(&catalog_btree_records, &catalog_template, catalog_nodes)?;
        let attributes_bytes =
            BTreeBuilder::build(&attribute_records, &attributes_template, attributes_nodes)?;
        let extents_bytes = BTreeBuilder::build(&[], &extents_template, extents_nodes)?;

        let mut header = source.bytes.clone();
        put_be32(
            &mut header,
            4,
            (source.attributes()
                & !(HFSPlusVolumeHeader::JOURNALED_ATTRIBUTE
                    | HFSPlusVolumeHeader::INCONSISTENT_ATTRIBUTE))
                | HFSPlusVolumeHeader::UNMOUNTED_ATTRIBUTE,
        );
        put_be32(&mut header, 8, 0x3130_2E30); // lastMountedVersion "10.0"
        put_be32(&mut header, 12, 0);

        if let Some((info_block, journal)) = journal_files {
            if let (Some(&(info_start, info_length)), Some(&(journal_start, journal_length))) =
                (data_starts.get(&info_block), data_starts.get(&journal))
            {
                if info_length >= bs && journal_length > 0 {
                    let mut info = vec![0u8; info_length as usize];
                    put_be32(
                        &mut info,
                        0,
                        Self::JOURNAL_IN_FILE_SYSTEM | Self::JOURNAL_NEEDS_INITIALIZING,
                    );
                    put_be64(&mut info, 36, journal_start * bs);
                    put_be64(&mut info, 44, journal_length);
                    if let Some(position) =
                        placements.iter().position(|(start, _)| *start == info_start)
                    {
                        placements[position].1 = HFSPlusForkContent::Bytes(info);
                    }
                    let attributes = be32(&header, 4) | HFSPlusVolumeHeader::JOURNALED_ATTRIBUTE;
                    put_be32(&mut header, 4, attributes);
                    put_be32(&mut header, 8, 0x4846_534A); // "HFSJ"
                    put_be32(&mut header, 12, info_start as u32);
                }
            }
        }
        put_be32(&mut header, 32, file_count);
        put_be32(&mut header, 36, folder_count);
        put_be32(&mut header, 44, total_blocks as u32);
        let used_bits = pop_count_bits(&bitmap, total_blocks as usize);
        put_be32(
            &mut header,
            48,
            (total_blocks - used_bits as u64) as u32,
        );
        put_be32(&mut header, 52, next_allocation as u32);
        put_be32(&mut header, 64, next_catalog_id);
        put_be32(
            &mut header,
            68,
            be32(&source.bytes, 68).wrapping_add(1),
        );
        let clump = self.block_size as u32;
        HFSPlusForkData::contiguous(
            allocation_blocks * bs,
            allocation_start as u32,
            allocation_blocks as u32,
            clump,
        )
        .write(&mut header, 112);
        HFSPlusForkData::contiguous(
            extents_bytes.len() as u64,
            extents_start as u32,
            extents_blocks as u32,
            extents_template.clump_size,
        )
        .write(&mut header, 192);
        HFSPlusForkData::contiguous(
            catalog_bytes.len() as u64,
            catalog_start as u32,
            catalog_blocks as u32,
            catalog_template.clump_size,
        )
        .write(&mut header, 272);
        HFSPlusForkData::contiguous(
            attributes_bytes.len() as u64,
            attributes_start as u32,
            attributes_blocks as u32,
            attributes_template.clump_size,
        )
        .write(&mut header, 352);
        HFSPlusForkData::default().write(&mut header, 432);

        let volume_size = total_blocks * bs;
        let mut file = File::create(to).map_err(io_error)?;
        file.set_len(volume_size).map_err(io_error)?;
        write_at(&mut file, &header, HFSPlusVolumeHeader::OFFSET)?;
        write_at(&mut file, &header, volume_size - 1024)?;
        write_at(&mut file, &bitmap, allocation_start * bs)?;
        write_at(&mut file, &extents_bytes, extents_start * bs)?;
        write_at(&mut file, &catalog_bytes, catalog_start * bs)?;
        write_at(&mut file, &attributes_bytes, attributes_start * bs)?;

        let total_fork_bytes: u64 = placements
            .iter()
            .map(|(_, content)| content.length())
            .sum();
        let mut written: u64 = 0;
        let mut last_reported: u64 = 0;
        for (start, content) in placements {
            file.seek(SeekFrom::Start(start * bs)).map_err(io_error)?;
            match content {
                HFSPlusForkContent::Bytes(bytes) => {
                    file.write_all(&bytes).map_err(io_error)?;
                    written += bytes.len() as u64;
                }
                HFSPlusForkContent::SourceFork {
                    fork,
                    file_id,
                    fork_type,
                } => {
                    self.source_volume.read_fork(
                        &fork,
                        file_id,
                        fork_type,
                        256,
                        |chunk| {
                            file.write_all(chunk).map_err(io_error)?;
                            written += chunk.len() as u64;
                            if written - last_reported >= 8 << 20 {
                                last_reported = written;
                                progress(Progress {
                                    bytes_written: written,
                                    total_bytes: total_fork_bytes,
                                });
                            }
                            Ok(())
                        },
                    )?;
                }
                HFSPlusForkContent::File { path, length } => {
                    let mut source_file = File::open(&path).map_err(io_error)?;
                    let mut remaining = length;
                    while remaining > 0 {
                        let requested = remaining.min(1 << 20) as usize;
                        let mut chunk = vec![0u8; requested];
                        let count = source_file.read(&mut chunk).map_err(io_error)?;
                        if count == 0 {
                            return Err(HFSPlusError::corrupt(format!(
                                "file {} ended early",
                                path.display()
                            )));
                        }
                        file.write_all(&chunk[..count]).map_err(io_error)?;
                        remaining -= count as u64;
                        written += count as u64;
                        if written - last_reported >= 8 << 20 {
                            last_reported = written;
                            progress(Progress {
                                bytes_written: written,
                                total_bytes: total_fork_bytes,
                            });
                        }
                    }
                }
            }
        }
        progress(Progress {
            bytes_written: written,
            total_bytes: total_fork_bytes,
        });
        file.sync_all().map_err(io_error)?;
        Ok(())
    }
}
