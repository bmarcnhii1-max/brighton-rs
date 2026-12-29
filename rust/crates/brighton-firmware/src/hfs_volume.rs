//! HFS+/HFSX volume reading (port of the lower half of `HFSPlusVolume.swift`).

use std::collections::HashMap;

use crate::hfs::{
    be16, be32, put_be16, put_be32, HFSPlusError, HFSPlusExtent, HFSPlusForkData,
    HFSPlusVolumeHeader, VolumeByteSource,
};
use crate::hfs_journal::HFSPlusJournal;

pub const ROOT_FOLDER_ID: u32 = 2;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BTreeHeader {
    pub tree_depth: u16,
    pub root_node: u32,
    pub leaf_records: u32,
    pub first_leaf_node: u32,
    pub last_leaf_node: u32,
    pub node_size: u16,
    pub max_key_length: u16,
    pub total_nodes: u32,
    pub free_nodes: u32,
    pub clump_size: u32,
    pub btree_type: u8,
    pub key_compare_type: u8,
    pub attributes: u32,
}

impl BTreeHeader {
    pub fn from_node(node: &[u8]) -> Option<Self> {
        let o = 14usize;
        if node.len() < o + 42 {
            return None;
        }
        Some(Self {
            tree_depth: be16(node, o),
            root_node: be32(node, o + 2),
            leaf_records: be32(node, o + 6),
            first_leaf_node: be32(node, o + 10),
            last_leaf_node: be32(node, o + 14),
            node_size: be16(node, o + 18),
            max_key_length: be16(node, o + 20),
            total_nodes: be32(node, o + 22),
            free_nodes: be32(node, o + 26),
            clump_size: be32(node, o + 32),
            btree_type: node[o + 36],
            key_compare_type: node[o + 37],
            attributes: be32(node, o + 38),
        })
    }

    pub fn new(
        node_size: u16,
        max_key_length: u16,
        clump_size: u32,
        btree_type: u8,
        key_compare_type: u8,
        attributes: u32,
    ) -> Self {
        Self {
            tree_depth: 0,
            root_node: 0,
            leaf_records: 0,
            first_leaf_node: 0,
            last_leaf_node: 0,
            node_size,
            max_key_length,
            total_nodes: 0,
            free_nodes: 0,
            clump_size,
            btree_type,
            key_compare_type,
            attributes,
        }
    }

    pub fn write(&self, node: &mut [u8]) {
        let o = 14usize;
        put_be16(node, o, self.tree_depth);
        put_be32(node, o + 2, self.root_node);
        put_be32(node, o + 6, self.leaf_records);
        put_be32(node, o + 10, self.first_leaf_node);
        put_be32(node, o + 14, self.last_leaf_node);
        put_be16(node, o + 18, self.node_size);
        put_be16(node, o + 20, self.max_key_length);
        put_be32(node, o + 22, self.total_nodes);
        put_be32(node, o + 26, self.free_nodes);
        put_be32(node, o + 32, self.clump_size);
        node[o + 36] = self.btree_type;
        node[o + 37] = self.key_compare_type;
        put_be32(node, o + 38, self.attributes);
    }
}

/// One leaf record of a B-tree: its key bytes (including the 2-byte key length)
/// and its data bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BTreeRecord {
    pub key: Vec<u8>,
    pub data: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HFSPlusCatalogRecord {
    pub parent_id: u32,
    pub name: Vec<u16>,
    pub data: Vec<u8>,
}

impl HFSPlusCatalogRecord {
    pub const FOLDER_TYPE: u16 = 1;
    pub const FILE_TYPE: u16 = 2;
    pub const FOLDER_THREAD_TYPE: u16 = 3;
    pub const FILE_THREAD_TYPE: u16 = 4;
    pub const HAS_ATTRIBUTES_FLAG: u16 = 0x0004;
    pub const HAS_FOLDER_COUNT_FLAG: u16 = 0x0010;
    pub const COMPRESSED_OWNER_FLAG: u8 = 0x20;

    pub fn record_type(&self) -> u16 {
        be16(&self.data, 0)
    }
    pub fn is_folder(&self) -> bool {
        self.record_type() == Self::FOLDER_TYPE
    }
    pub fn is_file(&self) -> bool {
        self.record_type() == Self::FILE_TYPE
    }
    pub fn is_thread(&self) -> bool {
        self.record_type() == Self::FOLDER_THREAD_TYPE
            || self.record_type() == Self::FILE_THREAD_TYPE
    }
    pub fn catalog_node_id(&self) -> u32 {
        be32(&self.data, 8)
    }
    pub fn thread_parent_id(&self) -> u32 {
        be32(&self.data, 4)
    }
    pub fn flags(&self) -> u16 {
        be16(&self.data, 2)
    }
    pub fn set_flags(&mut self, value: u16) {
        put_be16(&mut self.data, 2, value);
    }
    pub fn valence(&self) -> u32 {
        be32(&self.data, 4)
    }
    pub fn set_valence(&mut self, value: u32) {
        put_be32(&mut self.data, 4, value);
    }
    pub fn folder_count(&self) -> u32 {
        be32(&self.data, 84)
    }
    pub fn set_folder_count(&mut self, value: u32) {
        put_be32(&mut self.data, 84, value);
    }
    pub fn file_mode(&self) -> u16 {
        be16(&self.data, 42)
    }
    pub fn is_compressed(&self) -> bool {
        self.is_file() && self.data[41] & Self::COMPRESSED_OWNER_FLAG != 0
    }
    pub fn set_compressed(&mut self, compressed: bool) {
        if compressed {
            self.data[41] |= Self::COMPRESSED_OWNER_FLAG;
        } else {
            self.data[41] &= !Self::COMPRESSED_OWNER_FLAG;
        }
    }
    pub fn file_type(&self) -> u32 {
        be32(&self.data, 48)
    }
    pub fn file_creator(&self) -> u32 {
        be32(&self.data, 52)
    }
    pub fn data_fork(&self) -> HFSPlusForkData {
        HFSPlusForkData::from_bytes(&self.data, 88)
    }
    pub fn set_data_fork(&mut self, fork: &HFSPlusForkData) {
        fork.write(&mut self.data, 88);
    }
    pub fn resource_fork(&self) -> HFSPlusForkData {
        HFSPlusForkData::from_bytes(&self.data, 168)
    }
    pub fn set_resource_fork(&mut self, fork: &HFSPlusForkData) {
        fork.write(&mut self.data, 168);
    }
    pub fn is_hard_link(&self) -> bool {
        self.is_file() && self.file_type() == 0x686C_6E6B && self.file_creator() == 0x6866_732B
    }
    pub fn is_symbolic_link(&self) -> bool {
        self.is_file() && self.file_type() == 0x736C_6E6B && self.file_creator() == 0x7268_6170
    }
    pub fn key(&self) -> Vec<u8> {
        Self::key_for(self.parent_id, &self.name)
    }

    pub fn key_for(parent_id: u32, name: &[u16]) -> Vec<u8> {
        let mut key = Vec::with_capacity(8 + name.len() * 2);
        key.extend_from_slice(&((6 + name.len() * 2) as u16).to_be_bytes());
        key.extend_from_slice(&parent_id.to_be_bytes());
        key.extend_from_slice(&(name.len() as u16).to_be_bytes());
        for unit in name {
            key.extend_from_slice(&unit.to_be_bytes());
        }
        key
    }

    /// HFSX binary ordering: parent ID, then UTF-16 code units as unsigned.
    pub fn are_in_increasing_order(a: &Self, b: &Self) -> bool {
        if a.parent_id != b.parent_id {
            return a.parent_id < b.parent_id;
        }
        a.name < b.name
    }

    pub fn thread_for(item: &Self) -> Self {
        let mut data = Vec::new();
        let thread_type = if item.is_folder() {
            Self::FOLDER_THREAD_TYPE
        } else {
            Self::FILE_THREAD_TYPE
        };
        data.extend_from_slice(&thread_type.to_be_bytes());
        data.extend_from_slice(&0u16.to_be_bytes());
        data.extend_from_slice(&item.parent_id.to_be_bytes());
        data.extend_from_slice(&(item.name.len() as u16).to_be_bytes());
        for unit in &item.name {
            data.extend_from_slice(&unit.to_be_bytes());
        }
        Self {
            parent_id: item.catalog_node_id(),
            name: Vec::new(),
            data,
        }
    }
}

/// An extended attribute record (attributes B-tree leaf).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HFSPlusAttributeRecord {
    pub file_id: u32,
    pub start_block: u32,
    pub name: Vec<u16>,
    pub data: Vec<u8>,
}

impl HFSPlusAttributeRecord {
    pub const INLINE_DATA_TYPE: u32 = 0x10;

    pub fn record_type(&self) -> u32 {
        be32(&self.data, 0)
    }

    pub fn inline_data(&self) -> Option<Vec<u8>> {
        if self.record_type() != Self::INLINE_DATA_TYPE || self.data.len() < 16 {
            return None;
        }
        let size = be32(&self.data, 12) as usize;
        if self.data.len() >= 16 + size {
            Some(self.data[16..16 + size].to_vec())
        } else {
            None
        }
    }

    pub fn key(&self) -> Vec<u8> {
        let mut key = Vec::new();
        key.extend_from_slice(&((12 + self.name.len() * 2) as u16).to_be_bytes());
        key.extend_from_slice(&0u16.to_be_bytes());
        key.extend_from_slice(&self.file_id.to_be_bytes());
        key.extend_from_slice(&self.start_block.to_be_bytes());
        key.extend_from_slice(&(self.name.len() as u16).to_be_bytes());
        for unit in &self.name {
            key.extend_from_slice(&unit.to_be_bytes());
        }
        key
    }

    pub fn are_in_increasing_order(a: &Self, b: &Self) -> bool {
        if a.file_id != b.file_id {
            return a.file_id < b.file_id;
        }
        if a.name != b.name {
            return a.name < b.name;
        }
        a.start_block < b.start_block
    }
}

/// Reads an HFS+/HFSX volume: its header, catalog and attributes, and file
/// contents.
pub struct HFSPlusVolume {
    pub source: Box<dyn VolumeByteSource>,
    pub header: HFSPlusVolumeHeader,
    pub block_size: usize,
    overflow_extents: HashMap<u64, Vec<HFSPlusExtent>>,
}

impl HFSPlusVolume {
    pub fn open(source: Box<dyn VolumeByteSource>) -> Result<Self, HFSPlusError> {
        let mut source = HFSPlusJournal::recovered(source)?;
        let header = HFSPlusVolumeHeader::new(
            source.read_bytes(HFSPlusVolumeHeader::BYTE_COUNT, HFSPlusVolumeHeader::OFFSET)?,
        );
        let signature = header.signature();
        if signature != HFSPlusVolumeHeader::SIGNATURE_HFS_PLUS
            && signature != HFSPlusVolumeHeader::SIGNATURE_HFSX
        {
            return Err(HFSPlusError::NotHFSPlus);
        }
        let block_size = header.block_size() as usize;
        if block_size < 512 || block_size & (block_size - 1) != 0 {
            return Err(HFSPlusError::corrupt(format!("block size {block_size}")));
        }
        let mut volume = Self {
            source,
            header,
            block_size,
            overflow_extents: HashMap::new(),
        };
        let extents_fork = volume.header.extents_file();
        let records = volume.leaf_records(&extents_fork, 3)?;
        for record in records {
            if record.key.len() < 8 || record.data.len() < 64 {
                continue;
            }
            let fork_type = u64::from(record.key[2]);
            let file_id = u64::from(be32(&record.key, 4));
            let mut extents = Vec::new();
            for index in 0..8 {
                let extent = HFSPlusExtent {
                    start_block: be32(&record.data, index * 8),
                    block_count: be32(&record.data, index * 8 + 4),
                };
                if extent.block_count > 0 {
                    extents.push(extent);
                }
            }
            volume
                .overflow_extents
                .entry((file_id << 8) | fork_type)
                .or_default()
                .extend(extents);
        }
        Ok(volume)
    }

    /// Every extent of a fork, in file order, including the extents overflow.
    pub fn extents(&self, fork: &HFSPlusForkData, file_id: u32, fork_type: u8) -> Vec<HFSPlusExtent> {
        let mut extents: Vec<HFSPlusExtent> = fork
            .extents
            .iter()
            .copied()
            .filter(|extent| extent.block_count > 0)
            .collect();
        let inline: u32 = extents.iter().map(|extent| extent.block_count).sum();
        if inline < fork.total_blocks {
            let key = (u64::from(file_id) << 8) | u64::from(fork_type);
            if let Some(overflow) = self.overflow_extents.get(&key) {
                extents.extend(overflow.iter().copied());
            }
        }
        extents
    }

    /// Streams a fork's contents, `logical_size` bytes, in pieces of at most
    /// `chunk_blocks` blocks.
    pub fn read_fork(
        &mut self,
        fork: &HFSPlusForkData,
        file_id: u32,
        fork_type: u8,
        chunk_blocks: usize,
        mut body: impl FnMut(&[u8]) -> Result<(), HFSPlusError>,
    ) -> Result<(), HFSPlusError> {
        let mut remaining = fork.logical_size;
        let block_size = self.block_size as u64;
        for extent in self.extents(fork, file_id, fork_type) {
            let mut block = u64::from(extent.start_block);
            let mut left = u64::from(extent.block_count);
            while left > 0 && remaining > 0 {
                let blocks = left.min(chunk_blocks as u64);
                let bytes = (blocks * block_size).min(remaining);
                let data = self.source.read_bytes(bytes as usize, block * block_size)?;
                body(&data)?;
                remaining -= bytes;
                block += blocks;
                left -= blocks;
            }
        }
        if remaining != 0 {
            return Err(HFSPlusError::corrupt(format!(
                "fork of file {file_id} is shorter than its logical size"
            )));
        }
        Ok(())
    }

    pub fn read_whole_fork(
        &mut self,
        fork: &HFSPlusForkData,
        file_id: u32,
        fork_type: u8,
    ) -> Result<Vec<u8>, HFSPlusError> {
        let mut out = Vec::with_capacity(fork.logical_size as usize);
        self.read_fork(fork, file_id, fork_type, 256, |chunk| {
            out.extend_from_slice(chunk);
            Ok(())
        })?;
        Ok(out)
    }

    pub fn btree_header(
        &mut self,
        fork: &HFSPlusForkData,
        file_id: u32,
    ) -> Result<Option<BTreeHeader>, HFSPlusError> {
        if fork.logical_size == 0 {
            return Ok(None);
        }
        let first = self.read_fork_range(fork, file_id, 0, 512)?;
        let node_size = usize::from(be16(&first, 14 + 18));
        let header_node = self.read_fork_range(fork, file_id, 0, node_size)?;
        Ok(BTreeHeader::from_node(&header_node))
    }

    /// Every leaf record of a B-tree stored in a special file, in key order
    /// (following the leaf chain from `first_leaf_node`).
    pub fn leaf_records(
        &mut self,
        fork: &HFSPlusForkData,
        file_id: u32,
    ) -> Result<Vec<BTreeRecord>, HFSPlusError> {
        let Some(header) = self.btree_header(fork, file_id)? else {
            return Ok(Vec::new());
        };
        if header.first_leaf_node == 0 {
            return Ok(Vec::new());
        }
        let node_size = usize::from(header.node_size);
        let mut records = Vec::new();
        let mut node_number = header.first_leaf_node;
        let mut visited = 0u32;
        while node_number != 0 {
            visited += 1;
            if visited > header.total_nodes {
                return Err(HFSPlusError::corrupt("leaf chain loops"));
            }
            let node = self.read_fork_range(
                fork,
                file_id,
                u64::from(node_number) * node_size as u64,
                node_size,
            )?;
            if node.len() <= 10 || node[8] as i8 != -1 {
                return Err(HFSPlusError::corrupt(format!(
                    "node {node_number} in the leaf chain isn't a leaf"
                )));
            }
            let count = usize::from(be16(&node, 10));
            for index in 0..count {
                if node_size < 2 * (index + 2) {
                    return Err(HFSPlusError::corrupt(format!(
                        "record offsets in node {node_number}"
                    )));
                }
                let start = usize::from(be16(&node, node_size - 2 * (index + 1)));
                let end = usize::from(be16(&node, node_size - 2 * (index + 2)));
                if start >= end || end > node_size - 2 * (count + 1) || end > node.len() {
                    return Err(HFSPlusError::corrupt(format!(
                        "record offsets in node {node_number}"
                    )));
                }
                let key_length = usize::from(be16(&node, start)) + 2;
                let key_end = start + key_length;
                if key_end > end {
                    return Err(HFSPlusError::corrupt(format!(
                        "key overruns its record in node {node_number}"
                    )));
                }
                records.push(BTreeRecord {
                    key: node[start..key_end].to_vec(),
                    data: node[key_end..end].to_vec(),
                });
            }
            node_number = be32(&node, 0);
        }
        Ok(records)
    }

    fn read_fork_range(
        &mut self,
        fork: &HFSPlusForkData,
        file_id: u32,
        offset: u64,
        count: usize,
    ) -> Result<Vec<u8>, HFSPlusError> {
        let mut out: Vec<u8> = Vec::with_capacity(count);
        let mut logical: u64 = 0;
        let block_bytes = self.block_size as u64;
        for extent in self.extents(fork, file_id, 0) {
            let length = u64::from(extent.block_count) * block_bytes;
            let want_start = offset + out.len() as u64;
            if want_start < logical + length && out.len() < count {
                let within = want_start - logical;
                let take = ((count - out.len()) as u64).min(length - within);
                let data = self.source.read_bytes(
                    take as usize,
                    u64::from(extent.start_block) * block_bytes + within,
                )?;
                out.extend_from_slice(&data);
            }
            logical += length;
            if out.len() == count {
                break;
            }
        }
        if out.len() != count {
            return Err(HFSPlusError::corrupt(format!(
                "read past the end of special file {file_id}"
            )));
        }
        Ok(out)
    }

    pub fn catalog_records(&mut self) -> Result<Vec<HFSPlusCatalogRecord>, HFSPlusError> {
        let fork = self.header.catalog_file();
        let leaf = self.leaf_records(&fork, 4)?;
        let mut records = Vec::with_capacity(leaf.len());
        for record in leaf {
            if record.key.len() < 8 {
                return Err(HFSPlusError::corrupt("catalog key too short"));
            }
            let name_length = usize::from(be16(&record.key, 6));
            if record.key.len() < 8 + name_length * 2 {
                return Err(HFSPlusError::corrupt("catalog key name too short"));
            }
            let name = (0..name_length)
                .map(|index| be16(&record.key, 8 + index * 2))
                .collect();
            records.push(HFSPlusCatalogRecord {
                parent_id: be32(&record.key, 2),
                name,
                data: record.data,
            });
        }
        Ok(records)
    }

    pub fn attribute_records(&mut self) -> Result<Vec<HFSPlusAttributeRecord>, HFSPlusError> {
        let fork = self.header.attributes_file();
        let leaf = self.leaf_records(&fork, 8)?;
        let mut records = Vec::with_capacity(leaf.len());
        for record in leaf {
            if record.key.len() < 14 {
                return Err(HFSPlusError::corrupt("attribute key too short"));
            }
            let name_length = usize::from(be16(&record.key, 12));
            if record.key.len() < 14 + name_length * 2 {
                return Err(HFSPlusError::corrupt("attribute key name too short"));
            }
            let name = (0..name_length)
                .map(|index| be16(&record.key, 14 + index * 2))
                .collect();
            records.push(HFSPlusAttributeRecord {
                file_id: be32(&record.key, 4),
                start_block: be32(&record.key, 8),
                name,
                data: record.data,
            });
        }
        Ok(records)
    }
}
