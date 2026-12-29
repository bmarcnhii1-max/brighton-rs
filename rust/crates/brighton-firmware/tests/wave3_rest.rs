use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use brighton_firmware::application_registration;
use brighton_firmware::apps;
use brighton_firmware::apt_methods;
use brighton_firmware::ctl_bootstrap;
use brighton_firmware::cydia_bootstrap;
use brighton_firmware::decmpfs::ATTRIBUTE_NAME;
use brighton_firmware::disk_editor;
use brighton_firmware::disk_editor::{BrightonDiskEditor, DiskEditorError, Failure, Kind};
use brighton_firmware::disk_options;
use brighton_firmware::firmware::{Firmware, GuestServices};
use brighton_firmware::hfs::{
    put_be16, put_be32, HFSPlusError, HFSPlusForkData, VolumeByteSource,
};
use brighton_firmware::hfs_volume::{HFSPlusAttributeRecord, HFSPlusCatalogRecord, HFSPlusVolume};
use brighton_firmware::inflate;
use brighton_firmware::ios5_network;
use brighton_firmware::ios_preparation::{self, PrepareError};
use brighton_firmware::ipa_installer::{self, InstallError};
use brighton_firmware::keys::DeviceKind;
use brighton_firmware::keys_bootstrap;
use brighton_firmware::plist::{self, PlistFormat, PlistValue};
use brighton_firmware::rootfs::RootFilesystemBuilder;
use brighton_firmware::ssh_bootstrap;
use brighton_firmware::time_zone;
use brighton_firmware::uikit_artwork;
struct Bytes {
    bytes: Vec<u8>,
}

impl VolumeByteSource for Bytes {
    fn read_bytes(&mut self, count: usize, at: u64) -> Result<Vec<u8>, HFSPlusError> {
        if at > self.bytes.len() as u64 || count as u64 > self.bytes.len() as u64 - at {
            return Err(HFSPlusError::corrupt("fixture read"));
        }
        Ok(self.bytes[at as usize..at as usize + count].to_vec())
    }
}

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_path(label: &str) -> PathBuf {
    let mut path = std::env::temp_dir();
    path.push(format!(
        "brighton-rootfs-{label}-{}-{}.tmp",
        std::process::id(),
        TEMP_COUNTER.fetch_add(1, Ordering::Relaxed)
    ));
    path
}

#[derive(Clone)]
struct SpecEntry {
    path: String,
    folder: bool,
    contents: Vec<u8>,
    resource: Vec<u8>,
    owner: u32,
    group: u32,
    mode: u16,
    file_type: u32,
    file_creator: u32,
    compressed_header: Option<Vec<u8>>,
}

#[allow(dead_code)]
impl SpecEntry {
    fn folder(path: &str) -> Self {
        Self {
            path: path.to_owned(),
            folder: true,
            contents: Vec::new(),
            resource: Vec::new(),
            owner: 0,
            group: 0,
            mode: 0o755,
            file_type: 0,
            file_creator: 0,
            compressed_header: None,
        }
    }

    fn file(path: &str, contents: &[u8]) -> Self {
        Self {
            path: path.to_owned(),
            folder: false,
            contents: contents.to_vec(),
            resource: Vec::new(),
            owner: 0,
            group: 0,
            mode: 0o644,
            file_type: 0,
            file_creator: 0,
            compressed_header: None,
        }
    }

    fn owner(mut self, owner: u32, group: u32, mode: u16) -> Self {
        self.owner = owner;
        self.group = group;
        self.mode = mode;
        self
    }

    fn resource(mut self, resource: &[u8]) -> Self {
        self.resource = resource.to_vec();
        self
    }

    fn compressed(mut self, header: &[u8], resource: &[u8]) -> Self {
        self.compressed_header = Some(header.to_vec());
        self.resource = resource.to_vec();
        self
    }
}

struct Node {
    name: Vec<u16>,
    id: u32,
    parent_id: u32,
    folder: bool,
    contents: Vec<u8>,
    resource: Vec<u8>,
    owner: u32,
    group: u32,
    mode: u16,
    file_type: u32,
    file_creator: u32,
    compressed_header: Option<Vec<u8>>,
}

fn base_spec() -> Vec<SpecEntry> {
    vec![
        SpecEntry::folder("/private"),
        SpecEntry::folder("/private/etc"),
        SpecEntry::file("/private/etc/fstab", b"old fstab\n"),
        SpecEntry::folder("/usr"),
        SpecEntry::folder("/usr/libexec"),
        SpecEntry::file("/usr/libexec/keybagd", b"keybagd"),
    ]
}

fn normalize(path: &str) -> String {
    let trimmed = path.trim_matches('/');
    if trimmed.is_empty() {
        "/".to_owned()
    } else {
        format!("/{trimmed}")
    }
}

fn group_indices(sizes: &[usize], node_size: usize) -> Vec<Vec<usize>> {
    let mut groups = Vec::new();
    let mut current: Vec<usize> = Vec::new();
    let mut total = 0usize;
    for (index, &size) in sizes.iter().enumerate() {
        let count = current.len() + 1;
        if !current.is_empty() && 14 + total + size + 2 * (count + 1) > node_size {
            groups.push(std::mem::take(&mut current));
            total = 0;
        }
        total += size;
        current.push(index);
    }
    if !current.is_empty() {
        groups.push(current);
    }
    groups
}

fn build_btree_bytes(records: &[(Vec<u8>, Vec<u8>)], node_size: usize) -> Vec<u8> {
    let sizes: Vec<usize> = records.iter().map(|(key, data)| key.len() + data.len()).collect();
    let groups = group_indices(&sizes, node_size);
    let leaf_count = groups.len();
    let total_nodes = 1 + leaf_count;
    let mut out = vec![0u8; total_nodes * node_size];
    {
        let header = &mut out[..node_size];
        header[8] = 1;
        put_be16(header, 10, 3);
        put_be16(header, 14, if leaf_count > 0 { 1 } else { 0 });
        put_be32(header, 16, if leaf_count > 0 { 1 } else { 0 });
        put_be32(header, 20, records.len() as u32);
        put_be32(header, 24, if leaf_count > 0 { 1 } else { 0 });
        put_be32(header, 28, leaf_count as u32);
        put_be16(header, 32, node_size as u16);
        put_be16(header, 34, 516);
        put_be32(header, 36, total_nodes as u32);
        put_be32(header, 40, 0);
        put_be32(header, 46, node_size as u32);
        header[50] = 0;
        header[51] = 0xCF;
        put_be32(header, 52, 0);
    }
    for (group_index, group) in groups.iter().enumerate() {
        let number = group_index + 1;
        let start = number * node_size;
        let node = &mut out[start..start + node_size];
        let next = if number < leaf_count {
            (number + 1) as u32
        } else {
            0
        };
        let previous = if number > 1 { (number - 1) as u32 } else { 0 };
        put_be32(node, 0, next);
        put_be32(node, 4, previous);
        node[8] = 0xFF;
        node[9] = 1;
        put_be16(node, 10, group.len() as u16);
        let mut offset = 14usize;
        for (record_index, &index) in group.iter().enumerate() {
            let (key, data) = &records[index];
            let full_len = key.len() + data.len();
            node[offset..offset + key.len()].copy_from_slice(key);
            node[offset + key.len()..offset + full_len].copy_from_slice(data);
            put_be16(node, node_size - 2 * (record_index + 1), offset as u16);
            offset += full_len;
        }
        put_be16(node, node_size - 2 * (group.len() + 1), offset as u16);
    }
    out
}

fn inline_attribute_data(payload: &[u8]) -> Vec<u8> {
    let mut data = vec![0u8; 16 + payload.len()];
    put_be32(&mut data, 0, HFSPlusAttributeRecord::INLINE_DATA_TYPE);
    put_be32(&mut data, 12, payload.len() as u32);
    data[16..].copy_from_slice(payload);
    data
}

fn build_volume_with_free(extra: &[SpecEntry], free_blocks: usize) -> Vec<u8> {
    let block_size = 4096usize;
    let node_size = 4096usize;
    let mut entries = base_spec();
    entries.extend(extra.iter().cloned());

    let mut nodes: Vec<Node> = vec![Node {
        name: "root".encode_utf16().collect(),
        id: 2,
        parent_id: 1,
        folder: true,
        contents: Vec::new(),
        resource: Vec::new(),
        owner: 0,
        group: 0,
        mode: 0o755,
        file_type: 0,
        file_creator: 0,
        compressed_header: None,
    }];
    let mut by_path: HashMap<String, usize> = HashMap::new();
    by_path.insert("/".to_owned(), 0);
    let mut next_id = 3u32;
    for entry in entries {
        let path = normalize(&entry.path);
        if path == "/" {
            continue;
        }
        let components: Vec<&str> = path
            .split('/')
            .filter(|component| !component.is_empty())
            .collect();
        let mut parent_path = String::new();
        let mut parent_id = 2u32;
        for (index, component) in components.iter().enumerate() {
            let current_path = format!("{parent_path}/{component}");
            let last = index + 1 == components.len();
            let node_index = if let Some(&existing) = by_path.get(&current_path) {
                existing
            } else {
                let id = next_id;
                next_id += 1;
                nodes.push(Node {
                    name: component.encode_utf16().collect(),
                    id,
                    parent_id,
                    folder: true,
                    contents: Vec::new(),
                    resource: Vec::new(),
                    owner: 0,
                    group: 0,
                    mode: 0o755,
                    file_type: 0,
                    file_creator: 0,
                    compressed_header: None,
                });
                let new_index = nodes.len() - 1;
                by_path.insert(current_path.clone(), new_index);
                new_index
            };
            if last {
                let node = &mut nodes[node_index];
                node.folder = entry.folder;
                node.owner = entry.owner;
                node.group = entry.group;
                node.mode = entry.mode;
                if entry.folder {
                    node.contents.clear();
                    node.resource.clear();
                    node.compressed_header = None;
                } else {
                    node.contents = entry.contents.clone();
                    node.resource = entry.resource.clone();
                    node.file_type = entry.file_type;
                    node.file_creator = entry.file_creator;
                    node.compressed_header = entry.compressed_header.clone();
                }
            }
            parent_path = current_path;
            parent_id = nodes[node_index].id;
        }
    }

    let catalog_sizes: Vec<usize> = nodes
        .iter()
        .map(|node| {
            let key = HFSPlusCatalogRecord::key_for(node.parent_id, &node.name);
            key.len() + 248
        })
        .collect();
    let catalog_blocks = 1 + group_indices(&catalog_sizes, node_size).len();

    let attribute_records: Vec<HFSPlusAttributeRecord> = nodes
        .iter()
        .filter_map(|node| {
            node.compressed_header.as_ref().map(|header| HFSPlusAttributeRecord {
                file_id: node.id,
                start_block: 0,
                name: ATTRIBUTE_NAME.encode_utf16().collect(),
                data: inline_attribute_data(header),
            })
        })
        .collect();
    let attribute_btree_records: Vec<(Vec<u8>, Vec<u8>)> = attribute_records
        .iter()
        .map(|record| (record.key(), record.data.clone()))
        .collect();
    let attributes_blocks = if attribute_btree_records.is_empty() {
        0
    } else {
        1 + group_indices(
            &attribute_btree_records
                .iter()
                .map(|(key, data)| key.len() + data.len())
                .collect::<Vec<_>>(),
            node_size,
        )
        .len()
    };
    let attributes_start = 2 + catalog_blocks;
    let mut next_block = attributes_start + attributes_blocks;

    let mut data_forks: Vec<Option<HFSPlusForkData>> = vec![None; nodes.len()];
    let mut resource_forks: Vec<Option<HFSPlusForkData>> = vec![None; nodes.len()];
    for (index, node) in nodes.iter().enumerate() {
        if node.folder {
            continue;
        }
        let allocated = |contents: &[u8], next_block: &mut usize| -> HFSPlusForkData {
            if contents.is_empty() {
                HFSPlusForkData::default()
            } else {
                let count = (contents.len() + block_size - 1) / block_size;
                let start = *next_block;
                *next_block += count;
                HFSPlusForkData::contiguous(
                    contents.len() as u64,
                    start as u32,
                    count as u32,
                    block_size as u32,
                )
            }
        };
        data_forks[index] = Some(allocated(&node.contents, &mut next_block));
        resource_forks[index] = Some(allocated(&node.resource, &mut next_block));
    }
    let used_blocks = next_block;
    let total_blocks = used_blocks + free_blocks;
    let free_blocks = total_blocks - used_blocks;
    let mut image = vec![0u8; total_blocks * block_size];

    let mut catalog_records: Vec<(Vec<u8>, Vec<u8>)> = Vec::new();
    for (index, node) in nodes.iter().enumerate() {
        let mut data = vec![0u8; 248];
        let children: Vec<usize> = nodes
            .iter()
            .enumerate()
            .filter(|(_, child)| child.parent_id == node.id)
            .map(|(i, _)| i)
            .collect();
        if node.folder {
            put_be16(&mut data, 0, HFSPlusCatalogRecord::FOLDER_TYPE);
            let flags = if node.id == 2 {
                HFSPlusCatalogRecord::HAS_FOLDER_COUNT_FLAG
            } else {
                HFSPlusCatalogRecord::HAS_FOLDER_COUNT_FLAG
            };
            put_be16(&mut data, 2, flags);
            put_be32(&mut data, 4, children.len() as u32);
            put_be32(&mut data, 8, node.id);
            put_be32(&mut data, 32, node.owner);
            put_be32(&mut data, 36, node.group);
            put_be16(
                &mut data,
                42,
                0o040000 | (node.mode & 0o7777),
            );
            put_be32(
                &mut data,
                84,
                children
                    .iter()
                    .filter(|&&child| nodes[child].folder)
                    .count() as u32,
            );
        } else {
            put_be16(&mut data, 0, HFSPlusCatalogRecord::FILE_TYPE);
            if node.compressed_header.is_some() {
                put_be16(
                    &mut data,
                    2,
                    HFSPlusCatalogRecord::HAS_ATTRIBUTES_FLAG,
                );
            }
            put_be32(&mut data, 8, node.id);
            put_be32(&mut data, 32, node.owner);
            put_be32(&mut data, 36, node.group);
            let type_bits = if node.mode & 0o170000 != 0 {
                node.mode & 0o170000
            } else {
                0o100000
            };
            put_be16(&mut data, 42, type_bits | (node.mode & 0o7777));
            put_be32(&mut data, 48, node.file_type);
            put_be32(&mut data, 52, node.file_creator);
            if node.compressed_header.is_some() {
                data[41] |= HFSPlusCatalogRecord::COMPRESSED_OWNER_FLAG;
            }
            data_forks[index]
                .as_ref()
                .unwrap()
                .write(&mut data, 88);
            resource_forks[index]
                .as_ref()
                .unwrap()
                .write(&mut data, 168);
        }
        let key = HFSPlusCatalogRecord::key_for(node.parent_id, &node.name);
        catalog_records.push((key, data));
    }
    catalog_records.sort_by(|a, b| a.0.cmp(&b.0));
    let catalog_bytes = build_btree_bytes(&catalog_records, node_size);
    let extents_bytes = build_btree_bytes(&[], node_size);
    let attributes_bytes = if attributes_blocks > 0 {
        build_btree_bytes(&attribute_btree_records, node_size)
    } else {
        Vec::new()
    };

    put_be16(&mut image, 1024, 0x482B);
    put_be32(&mut image, 1024 + 40, block_size as u32);
    put_be32(&mut image, 1024 + 44, total_blocks as u32);
    put_be32(&mut image, 1024 + 48, free_blocks as u32);
    put_be32(&mut image, 1024 + 64, next_id);
    HFSPlusForkData::contiguous(block_size as u64, 1, 1, block_size as u32)
        .write(&mut image, 1024 + 192);
    HFSPlusForkData::contiguous(
        catalog_bytes.len() as u64,
        2,
        catalog_blocks as u32,
        block_size as u32,
    )
    .write(&mut image, 1024 + 272);
    if attributes_blocks > 0 {
        HFSPlusForkData::contiguous(
            attributes_bytes.len() as u64,
            attributes_start as u32,
            attributes_blocks as u32,
            block_size as u32,
        )
        .write(&mut image, 1024 + 352);
    }
    image[block_size..block_size + extents_bytes.len()].copy_from_slice(&extents_bytes);
    image[2 * block_size..2 * block_size + catalog_bytes.len()].copy_from_slice(&catalog_bytes);
    if attributes_blocks > 0 {
        let start = attributes_start * block_size;
        image[start..start + attributes_bytes.len()].copy_from_slice(&attributes_bytes);
    }
    for (index, node) in nodes.iter().enumerate() {
        if node.folder {
            continue;
        }
        if !node.contents.is_empty() {
            let fork = data_forks[index].as_ref().unwrap();
            let start = fork.extents[0].start_block as usize * block_size;
            image[start..start + node.contents.len()].copy_from_slice(&node.contents);
        }
        if !node.resource.is_empty() {
            let fork = resource_forks[index].as_ref().unwrap();
            let start = fork.extents[0].start_block as usize * block_size;
            image[start..start + node.resource.len()].copy_from_slice(&node.resource);
        }
    }
    image
}

fn build_volume(extra: &[SpecEntry]) -> Vec<u8> {
    build_volume_with_free(extra, 8)
}

fn open_builder(image: Vec<u8>) -> RootFilesystemBuilder {
    let volume = HFSPlusVolume::open(Box::new(Bytes { bytes: image })).unwrap();
    RootFilesystemBuilder::new(volume).unwrap()
}

fn from_hex(text: &str) -> Vec<u8> {
    (0..text.len())
        .step_by(2)
        .map(|index| u8::from_str_radix(&text[index..index + 2], 16).unwrap())
        .collect()
}

fn plist_dict(entries: Vec<(&str, PlistValue)>) -> PlistValue {
    PlistValue::Dictionary(
        entries
            .into_iter()
            .map(|(key, value)| (key.to_owned(), value))
            .collect(),
    )
}

fn binary_plist(entries: Vec<(&str, PlistValue)>) -> Vec<u8> {
    plist::serialize_with_format(&plist_dict(entries), PlistFormat::Binary).unwrap()
}

fn common_extra() -> Vec<SpecEntry> {
    vec![
        SpecEntry::folder("/System/Library/LaunchDaemons"),
        SpecEntry::folder("/usr/sbin"),
        SpecEntry::folder("/usr/bin"),
        SpecEntry::folder("/usr/lib"),
        SpecEntry::folder("/Applications"),
        SpecEntry::folder("/System/Library/CoreServices"),
    ]
}

fn tzif(offset_seconds: i32) -> Vec<u8> {
    let mut bytes = vec![0u8; 55];
    bytes[..4].copy_from_slice(b"TZif");
    bytes[4] = b'2';
    bytes[32..36].copy_from_slice(&1u32.to_be_bytes());
    bytes[36..40].copy_from_slice(&1u32.to_be_bytes());
    bytes[40..44].copy_from_slice(&0u32.to_be_bytes());
    bytes[44..48].copy_from_slice(&0i32.to_be_bytes());
    bytes[48] = 0;
    bytes[49..53].copy_from_slice(&offset_seconds.to_be_bytes());
    bytes[53] = 0;
    bytes[54] = 0;
    bytes
}

fn png_with_width(width: u32) -> Vec<u8> {
    let mut bytes = vec![0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A];
    bytes.extend_from_slice(&0u32.to_be_bytes());
    bytes.extend_from_slice(b"CgBI");
    bytes.extend_from_slice(&[0u8; 4]);
    bytes.extend_from_slice(&13u32.to_be_bytes());
    bytes.extend_from_slice(b"IHDR");
    bytes.extend_from_slice(&width.to_be_bytes());
    bytes.extend_from_slice(&[0u8; 9]);
    bytes.extend_from_slice(&[0u8; 4]);
    bytes
}

fn ios5_tool(library: bool) -> Vec<u8> {
    let put = |bytes: &mut Vec<u8>, value: u32| bytes.extend_from_slice(&value.to_le_bytes());
    let mut bytes = vec![0u8; 128];
    let set = |bytes: &mut [u8], offset: usize, value: u32| {
        bytes[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
    };
    set(&mut bytes, 0, 0xFEED_FACE);
    set(&mut bytes, 4, 12);
    set(&mut bytes, 8, 9);
    set(&mut bytes, 12, if library { 6 } else { 2 });
    set(&mut bytes, 16, 3);
    set(&mut bytes, 20, 40);
    let mut offset = 28usize;
    set(&mut bytes, offset, 5);
    set(&mut bytes, offset + 4, 8);
    offset += 8;
    set(&mut bytes, offset, 0x25);
    set(&mut bytes, offset + 4, 16);
    set(&mut bytes, offset + 8, 0x0005_0000);
    set(&mut bytes, offset + 12, 0);
    offset += 16;
    set(&mut bytes, offset, 0x1D);
    set(&mut bytes, offset + 4, 16);
    set(&mut bytes, offset + 8, 68);
    set(&mut bytes, offset + 12, 12);
    offset += 16;
    assert_eq!(offset, 68);
    let _ = put;
    bytes
}

struct ZipTestEntry {
    name: &'static str,
    data: Vec<u8>,
    mode: u16,
}

fn zip_file(name: &'static str, data: &[u8], mode: u16) -> ZipTestEntry {
    ZipTestEntry {
        name,
        data: data.to_vec(),
        mode,
    }
}

fn zip_dir(name: &'static str) -> ZipTestEntry {
    ZipTestEntry {
        name,
        data: Vec::new(),
        mode: 0o040755,
    }
}

fn zip_symlink(name: &'static str, target: &[u8]) -> ZipTestEntry {
    ZipTestEntry {
        name,
        data: target.to_vec(),
        mode: 0o120777,
    }
}

fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &byte in data {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            crc = if crc & 1 != 0 {
                (crc >> 1) ^ 0xEDB8_8320
            } else {
                crc >> 1
            };
        }
    }
    crc ^ 0xFFFF_FFFF
}

fn build_zip(entries: &[ZipTestEntry]) -> Vec<u8> {
    fn append_u16(out: &mut Vec<u8>, value: u16) {
        out.extend_from_slice(&value.to_le_bytes());
    }
    fn append_u32(out: &mut Vec<u8>, value: u32) {
        out.extend_from_slice(&value.to_le_bytes());
    }
    let mut output = Vec::new();
    let mut central = Vec::new();
    for entry in entries {
        let name = entry.name.as_bytes();
        let crc = crc32(&entry.data);
        let offset = output.len() as u32;
        output.extend_from_slice(&0x0403_4B50u32.to_le_bytes());
        append_u16(&mut output, 20);
        append_u16(&mut output, 0);
        append_u16(&mut output, 0);
        append_u16(&mut output, 0);
        append_u16(&mut output, 0);
        append_u32(&mut output, crc);
        append_u32(&mut output, entry.data.len() as u32);
        append_u32(&mut output, entry.data.len() as u32);
        append_u16(&mut output, name.len() as u16);
        append_u16(&mut output, 0);
        output.extend_from_slice(name);
        output.extend_from_slice(&entry.data);
        central.push((
            name.to_vec(),
            crc,
            entry.data.len() as u32,
            entry.mode,
            offset,
        ));
    }
    let central_start = output.len() as u32;
    for (name, crc, size, mode, offset) in &central {
        output.extend_from_slice(&0x0201_4B50u32.to_le_bytes());
        append_u16(&mut output, 0x0314);
        append_u16(&mut output, 20);
        append_u16(&mut output, 0);
        append_u16(&mut output, 0);
        append_u16(&mut output, 0);
        append_u16(&mut output, 0);
        append_u32(&mut output, *crc);
        append_u32(&mut output, *size);
        append_u32(&mut output, *size);
        append_u16(&mut output, name.len() as u16);
        append_u16(&mut output, 0);
        append_u16(&mut output, 0);
        append_u16(&mut output, 0);
        append_u16(&mut output, 0);
        append_u32(&mut output, u32::from(*mode) << 16);
        append_u32(&mut output, *offset);
        output.extend_from_slice(name);
    }
    let central_size = output.len() as u32 - central_start;
    output.extend_from_slice(&0x0605_4B50u32.to_le_bytes());
    append_u16(&mut output, 0);
    append_u16(&mut output, 0);
    append_u16(&mut output, central.len() as u16);
    append_u16(&mut output, central.len() as u16);
    append_u32(&mut output, central_size);
    append_u32(&mut output, central_start);
    append_u16(&mut output, 0);
    output
}

#[test]
fn inflate_raw_decodes_and_rejects_bad_sizes() {
    let compressed = from_hex("cb48cdc9c957c8402701");
    assert_eq!(
        inflate::raw(&compressed, 23).unwrap(),
        b"hello hello hello hello"
    );
    assert!(matches!(
        inflate::raw(&compressed, 0),
        Err(HFSPlusError::Corrupt(_))
    ));
    assert!(matches!(
        inflate::raw(&compressed, (128 << 20) + 1),
        Err(HFSPlusError::Corrupt(_))
    ));
    assert!(matches!(
        inflate::raw(b"not a deflate stream", 5),
        Err(HFSPlusError::Corrupt(_))
    ));
}

#[test]
fn disk_options_validate_and_round_trip() {
    let mut builder = open_builder(build_volume(&[]));
    assert_eq!(disk_options::BrightonDiskOptions::flags(&mut builder).unwrap(), disk_options::ALL);
    assert_eq!(disk_options::BrightonDiskOptions::time_zone(&mut builder), "");

    let options = disk_options::BrightonDiskOptions::new(
        1 << 30,
        disk_options::ALL | 64 | 128,
        "GMT+03:00".to_owned(),
        Some(3 * 3600),
    )
    .unwrap();
    assert_eq!(options.flags, disk_options::ALL);
    assert!(options.enabled(disk_options::CYDIA));
    assert_eq!(options.utc_offset, Some(10800));

    assert!(disk_options::BrightonDiskOptions::new(1 << 29, 0, String::new(), None).is_err());
    assert!(disk_options::BrightonDiskOptions::new(1 << 30, 1 << 9, String::new(), None).is_err());
    assert!(disk_options::BrightonDiskOptions::new(1 << 30, 0, "../etc".to_owned(), None).is_err());

    disk_options::BrightonDiskOptions::write(
        disk_options::CYDIA | disk_options::NETWORK,
        "GMT+03:00",
        &mut builder,
    )
    .unwrap();
    assert_eq!(
        disk_options::BrightonDiskOptions::flags(&mut builder).unwrap(),
        disk_options::CYDIA | disk_options::NETWORK
    );
    assert_eq!(
        disk_options::BrightonDiskOptions::time_zone(&mut builder),
        "GMT+03:00"
    );

    // An explicit network preference is preserved when flags are rewritten.
    let mut parsed = match plist::parse(&builder.contents(disk_options::PATH).unwrap()) {
        Ok((PlistValue::Dictionary(values), _)) => values,
        other => panic!("bad options plist: {other:?}"),
    };
    parsed.insert("network".to_owned(), PlistValue::Bool(false));
    let bytes = plist::serialize_with_format(
        &PlistValue::Dictionary(parsed),
        PlistFormat::Binary,
    )
    .unwrap();
    builder.replace_contents(disk_options::PATH, &bytes).unwrap();
    disk_options::BrightonDiskOptions::write(
        disk_options::FAST_BOOT,
        "Europe/Moscow",
        &mut builder,
    )
    .unwrap();
    let (value, _) = plist::parse(&builder.contents(disk_options::PATH).unwrap()).unwrap();
    let map = value.as_dictionary().unwrap();
    assert_eq!(map["network"], PlistValue::Bool(false));
    assert_eq!(map["version"], PlistValue::Integer(1));
    assert_eq!(map["flags"], PlistValue::Integer(8));
    assert_eq!(map["timeZone"], PlistValue::String("Europe/Moscow".to_owned()));
    assert_eq!(
        disk_options::BrightonDiskOptions::flags(&mut builder).unwrap(),
        disk_options::FAST_BOOT
    );

    // A malformed version is rejected.
    let bad = binary_plist(vec![
        ("version", PlistValue::Integer(2)),
        ("flags", PlistValue::Integer(0)),
        ("timeZone", PlistValue::String(String::new())),
    ]);
    builder.replace_contents(disk_options::PATH, &bad).unwrap();
    assert!(matches!(
        disk_options::BrightonDiskOptions::flags(&mut builder),
        Err(HFSPlusError::Corrupt(_))
    ));
    assert!(disk_options::BrightonDiskResize::resize(Path::new("absent.hfs"), 123).is_err());
    assert!(disk_options::BrightonDiskResize::resize(Path::new("absent.hfs"), 1 << 30).is_err());
}

#[test]
fn time_zone_candidates_choose_and_install() {
    let image = build_volume(&[
        SpecEntry::folder("/private/var/db/timezone"),
        SpecEntry::file("/usr/share/zoneinfo/Etc/GMT-3", &tzif(3 * 3600)),
        SpecEntry::file("/usr/share/zoneinfo/Etc/GMT-4", b"placeholder"),
        SpecEntry::file("/usr/share/zoneinfo/Europe/Moscow", &tzif(3 * 3600)),
    ]);
    let mut builder = open_builder(image);
    let candidates = time_zone::candidates("GMT+03:00");
    assert_eq!(candidates[0], "GMT+03:00");
    assert_eq!(candidates[1], "Etc/GMT+03:00");
    assert_eq!(candidates[2], "Etc/GMT-3");
    assert!(time_zone::candidates("").is_empty());
    assert!(time_zone::candidates("/etc/localtime").is_empty());
    assert!(time_zone::candidates("../GMT").is_empty());

    assert_eq!(
        time_zone::ios_offset("Europe/Moscow", 1_800_000_000, &mut builder).unwrap(),
        Some(3 * 3600)
    );
    assert_eq!(
        time_zone::choose_at(
            "GMT+03:00",
            Some(3 * 3600),
            1_800_000_000,
            &mut builder
        )
        .unwrap(),
        "Etc/GMT-3"
    );
    assert_eq!(
        time_zone::choose_at(
            "GMT+03:00",
            Some(4 * 3600),
            1_800_000_000,
            &mut builder
        )
        .unwrap(),
        "Etc/GMT-4"
    );
    assert_eq!(
        time_zone::choose_at(
            "GMT+03:00",
            Some(3 * 3600 + 60),
            1_800_000_000,
            &mut builder
        )
        .unwrap(),
        "Etc/GMT-3"
    );
    assert!(time_zone::choose_at("Nowhere/Nope", None, 0, &mut builder).is_err());

    time_zone::install_at("GMT+03:00", Some(3 * 3600), 1_800_000_000, &mut builder).unwrap();
    assert!(builder.is_symbolic_link(time_zone::LINK));
    assert_eq!(
        builder.contents(time_zone::LINK).unwrap(),
        b"/usr/share/zoneinfo/Etc/GMT-3"
    );
}

#[test]
fn apps_list_icons_and_removable_paths() {
    let demo_info = binary_plist(vec![
        ("CFBundleIdentifier", PlistValue::String("com.example.demo".to_owned())),
        ("CFBundleName", PlistValue::String("Demo".to_owned())),
        ("CFBundleShortVersionString", PlistValue::String("1.2".to_owned())),
        (
            "CFBundleIconFiles",
            PlistValue::Array(vec![PlistValue::String("Icon".to_owned())]),
        ),
    ]);
    let system_info = binary_plist(vec![("CFBundleIdentifier", PlistValue::String("com.apple.system".to_owned()))]);
    let user_info = binary_plist(vec![
        ("CFBundleIdentifier", PlistValue::String("com.example.user".to_owned())),
        ("CFBundleDisplayName", PlistValue::String("User Game".to_owned())),
        ("CFBundleVersion", PlistValue::String("7".to_owned())),
    ]);
    let icon = png_with_width(256);
    let image = build_volume(&[
        SpecEntry::file("/Applications/Demo.app/Info.plist", &demo_info),
        SpecEntry::file("/Applications/Demo.app/Icon.png", &icon),
        SpecEntry::file("/Applications/System.app/Info.plist", &system_info),
        SpecEntry::file(
            "/private/var/mobile/Applications/11111111-2222-3333-4444-555555555555/User.app/Info.plist",
            &user_info,
        ),
    ]);
    let mut builder = open_builder(image);
    let listed = apps::list(&mut builder, true).unwrap();
    let names: Vec<&str> = listed.iter().map(|app| app.name.as_str()).collect();
    assert_eq!(names, vec!["Demo", "User Game"]);
    let demo = &listed[0];
    assert_eq!(demo.folder, "Demo");
    assert_eq!(demo.bundle_identifier, "com.example.demo");
    assert_eq!(demo.version, "1.2");
    assert_eq!(demo.icon.as_deref(), Some(icon.as_slice()));
    assert!(!demo.is_protected);
    let user = &listed[1];
    assert_eq!(user.folder, "User");
    assert_eq!(user.bundle_identifier, "com.example.user");
    assert_eq!(user.version, "7");
    assert_eq!(user.icon, None);

    assert_eq!(
        apps::removable_path("User", &mut builder).unwrap().as_deref(),
        Some("/private/var/mobile/Applications/11111111-2222-3333-4444-555555555555")
    );
    assert_eq!(
        apps::removable_path("Demo", &mut builder).unwrap().as_deref(),
        Some("/Applications/Demo.app")
    );
    assert!(apps::removable_path("Missing", &mut builder).unwrap().is_none());
    assert_eq!(apps::png_width(&icon), Some(256));
    assert_eq!(apps::png_width(b"short"), None);
}

#[test]
fn application_registration_updates_installation_cache() {
    let info = binary_plist(vec![
        ("CFBundleIdentifier", PlistValue::String("com.example.app".to_owned())),
        ("CFBundleName", PlistValue::String("App".to_owned())),
    ]);
    let version = binary_plist(vec![
        ("ProductBuildVersion", PlistValue::String("9B206".to_owned())),
        ("ProductVersion", PlistValue::String("5.1.1".to_owned())),
    ]);
    let image = build_volume(&[
        SpecEntry::folder("/Applications"),
        SpecEntry::folder("/private/var/mobile/Library"),
        SpecEntry::file("/Applications/App.app/Info.plist", &info),
        SpecEntry::file(
            "/System/Library/CoreServices/SystemVersion.plist",
            &version,
        ),
    ]);
    let mut builder = open_builder(image);
    assert!(application_registration::update(&mut builder).unwrap());
    assert!(builder.contains(application_registration::PATH));
    let (value, _) = plist::parse(&builder.contents(application_registration::PATH).unwrap()).unwrap();
    let cache = value.as_dictionary().unwrap();
    assert!(cache.contains_key("User"));
    assert!(cache.contains_key("Metadata"));
    let system = cache["System"].as_dictionary().unwrap();
    let entry = system["com.example.app"].as_dictionary().unwrap();
    assert_eq!(entry["Path"], PlistValue::String("/Applications/App.app".to_owned()));
    assert_eq!(entry["ApplicationType"], PlistValue::String("System".to_owned()));
    assert_eq!(entry["CFBundleName"], PlistValue::String("App".to_owned()));
    assert!(!application_registration::update(&mut builder).unwrap());
}

#[test]
fn uikit_artwork_tiles_an_image() {
    let mut artwork = vec![0u8; 64];
    artwork[0..4].copy_from_slice(&1u32.to_le_bytes());
    artwork[4..8].copy_from_slice(&16u32.to_le_bytes());
    artwork[8..12].copy_from_slice(&32u32.to_le_bytes());
    artwork[20..22].copy_from_slice(&2u16.to_le_bytes());
    artwork[22..24].copy_from_slice(&2u16.to_le_bytes());
    artwork[24..28].copy_from_slice(&48u32.to_le_bytes());
    artwork[32..41].copy_from_slice(b"Tile.png\0");
    let pixels: [[u8; 4]; 4] = [
        [1, 2, 3, 4],
        [5, 6, 7, 8],
        [9, 10, 11, 12],
        [13, 14, 15, 16],
    ];
    for (index, pixel) in pixels.iter().enumerate() {
        artwork[48 + index * 4..52 + index * 4].copy_from_slice(pixel);
    }
    let mut builder = open_builder(build_volume(&[
        SpecEntry::file("/artwork", &artwork),
        SpecEntry::file("/bad-artwork", b"tiny"),
    ]));
    uikit_artwork::tile("Tile.png", "/artwork", 4, 2, &mut builder).unwrap();
    let output = builder.contents("/artwork").unwrap();
    assert_eq!(output.len(), 96);
    assert_eq!(u16::from_le_bytes([output[20], output[21]]), 4);
    assert_eq!(u16::from_le_bytes([output[22], output[23]]), 2);
    assert_eq!(u32::from_le_bytes([output[24], output[25], output[26], output[27]]), 64);
    let mut expected = Vec::new();
    for (y, row) in [0usize, 1].iter().enumerate() {
        for x in 0..4 {
            let index = (y % 2) * 2 + (x % 2);
            let _ = row;
            expected.extend_from_slice(&pixels[index]);
        }
    }
    assert_eq!(&output[64..96], expected.as_slice());
    assert!(matches!(
        uikit_artwork::tile("None.png", "/artwork", 4, 2, &mut builder),
        Err(uikit_artwork::ArtworkError::MissingImage(ref name)) if name == "None.png"
    ));
    assert!(matches!(
        uikit_artwork::tile("Tile.png", "/bad-artwork", 4, 2, &mut builder),
        Err(uikit_artwork::ArtworkError::Malformed(_))
    ));
}

#[test]
fn ctl_keys_and_ssh_bootstraps_install_and_verify() {
    for firmware in [Firmware::Ios3, Firmware::Ios5, Firmware::Ios6] {
        let mut builder = open_builder(build_volume(&common_extra()));
        ctl_bootstrap::install(&mut builder, firmware).unwrap();
        assert!(ctl_bootstrap::is_installed(&mut builder, firmware).unwrap());
        builder
            .replace_contents(ctl_bootstrap::PATH, b"stale")
            .unwrap();
        assert!(!ctl_bootstrap::is_installed(&mut builder, firmware).unwrap());
    }
    let mut builder = open_builder(build_volume(&common_extra()));
    keys_bootstrap::install(&mut builder).unwrap();
    assert!(keys_bootstrap::is_installed(&mut builder).unwrap());
    let job = keys_bootstrap::job().unwrap();
    let (parsed, _) = plist::parse(&job).unwrap();
    assert_eq!(
        parsed.get("Label").and_then(PlistValue::as_str),
        Some("dev.brighton.keys")
    );
    assert!(keys_bootstrap::is_installed(&mut builder).unwrap());
    builder
        .replace_contents(keys_bootstrap::JOB_PATH, b"bad")
        .unwrap();
    assert!(!keys_bootstrap::is_installed(&mut builder).unwrap());

    for firmware in [Firmware::Ios3, Firmware::Ios5, Firmware::Ios6] {
        let mut builder = open_builder(build_volume(&common_extra()));
        ssh_bootstrap::install(&mut builder, firmware).unwrap();
        assert!(ssh_bootstrap::is_installed(&mut builder, firmware).unwrap());
        assert!(builder.is_folder(ssh_bootstrap::HOST_KEY_FOLDER));
        assert!(builder.contains(ssh_bootstrap::DROPBEAR_PATH));
        assert!(builder.contains(ssh_bootstrap::SCP_PATH));
        builder.remove(ssh_bootstrap::SCP_PATH).unwrap();
        assert!(!ssh_bootstrap::is_installed(&mut builder, firmware).unwrap());
    }
}

#[test]
fn apt_methods_install_and_verify() {
    for firmware in [Firmware::Ios3, Firmware::Ios5, Firmware::Ios6] {
        let mut builder = open_builder(build_volume(&common_extra()));
        assert!(!apt_methods::is_installed(&mut builder, firmware).unwrap());
        apt_methods::install(&mut builder, firmware).unwrap();
        assert!(apt_methods::is_installed(&mut builder, firmware).unwrap());
        for name in apt_methods::WRAPPED {
            let path = format!("{}/{name}", apt_methods::FOLDER);
            assert_eq!(
                builder.contents(&path).unwrap(),
                apt_methods::wrapper_bytes(firmware)
            );
        }
        for name in apt_methods::LINKED {
            let path = format!("{}/{name}", apt_methods::FOLDER);
            assert!(builder.is_symbolic_link(&path));
            assert_eq!(
                builder.contents(&path).unwrap(),
                format!("{}/{name}", apt_methods::STOCK_FOLDER).into_bytes()
            );
        }
        let first_linked = format!("{}/{}", apt_methods::FOLDER, apt_methods::LINKED[0]);
        builder.remove(&first_linked).unwrap();
        assert!(!apt_methods::is_installed(&mut builder, firmware).unwrap());
    }
}

#[test]
fn ios5_network_validates_installs_and_verifies() {
    let daemon = ios5_tool(false);
    let driver = ios5_tool(true);
    ios5_network::validate(&daemon, false).unwrap();
    ios5_network::validate(&driver, true).unwrap();
    assert!(matches!(
        ios5_network::validate(&daemon, true),
        Err(HFSPlusError::Corrupt(_))
    ));
    assert!(matches!(
        ios5_network::validate(&[0u8; 64], false),
        Err(HFSPlusError::Corrupt(_))
    ));
    let mut main_command = daemon.clone();
    main_command[28..32].copy_from_slice(&0x8000_0028u32.to_le_bytes());
    assert!(matches!(
        ios5_network::validate(&main_command, false),
        Err(HFSPlusError::Unsupported(_))
    ));

    let mut builder = open_builder(build_volume(&common_extra()));
    assert!(!ios5_network::is_installed(&daemon, &driver, &mut builder).unwrap());
    ios5_network::install(&daemon, &driver, &mut builder).unwrap();
    assert!(ios5_network::is_installed(&daemon, &driver, &mut builder).unwrap());
    assert_eq!(builder.contents(ios5_network::DAEMON_PATH).unwrap(), daemon);
    assert_eq!(builder.contents(ios5_network::DRIVER_PATH).unwrap(), driver);
    builder
        .replace_contents(ios5_network::DRIVER_PATH, b"changed")
        .unwrap();
    assert!(!ios5_network::is_installed(&daemon, &driver, &mut builder).unwrap());
}

#[test]
fn ipa_installer_installs_replaces_and_rejects_bad_archives() {
    let info = binary_plist(vec![
        ("CFBundleIdentifier", PlistValue::String("com.example.demo".to_owned())),
        ("CFBundleName", PlistValue::String("Demo".to_owned())),
        ("CFBundleShortVersionString", PlistValue::String("1.0".to_owned())),
        ("CFBundleExecutable", PlistValue::String("Demo".to_owned())),
    ]);
    let executable = b"#!/bin/sh\necho demo\n";
    let resource = b"resource bytes";
    let zip_bytes = build_zip(&[
        zip_dir("Payload/"),
        zip_dir("Payload/Demo.app/"),
        zip_file("Payload/Demo.app/Info.plist", &info, 0o100644),
        zip_file("Payload/Demo.app/Demo", executable, 0o100755),
        zip_file("Payload/Demo.app/Resource.txt", resource, 0o100644),
        zip_symlink("Payload/Demo.app/Resources/Link", b"../Resource.txt"),
    ]);
    let zip_path = temp_path("demo.ipa");
    std::fs::write(&zip_path, &zip_bytes).unwrap();
    let staging = temp_path("ipa-staging");
    let mut builder = open_builder(build_volume_with_free(&common_extra(), 4096));
    let installed = ipa_installer::install(&[zip_path.clone()], &mut builder, &staging).unwrap();
    assert_eq!(installed.len(), 1);
    assert_eq!(installed[0].name, "Demo.app");
    assert_eq!(installed[0].bundle_identifier, "com.example.demo");
    assert_eq!(
        installed[0].payload_bytes,
        (info.len() + executable.len() + resource.len()) as u64
    );
    let bundles = apps::installed_bundles(&mut builder).unwrap();
    let bundle = bundles
        .iter()
        .find(|bundle| bundle.identifier == "com.example.demo")
        .unwrap();
    let container = bundle.container.clone().unwrap();
    assert_eq!(bundle.bundle, format!("{container}/Demo.app"));
    assert!(builder.contains(&format!("{container}/Documents")));
    assert!(builder.contains(&format!("{container}/Library/Preferences")));
    assert!(builder.contains(&format!("{container}/tmp")));
    assert_eq!(
        builder.contents(&format!("{container}/Demo.app/Demo")).unwrap(),
        executable
    );
    assert_eq!(
        builder.contents(&format!("{container}/Demo.app/Info.plist")).unwrap(),
        info
    );
    assert!(builder.is_symbolic_link(&format!("{container}/Demo.app/Resources/Link")));
    assert_eq!(
        builder.contents(&format!("{container}/Demo.app/Resources/Link")).unwrap(),
        b"../Resource.txt"
    );
    let listed = apps::list(&mut builder, true).unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].folder, "Demo");
    assert_eq!(listed[0].name, "Demo");
    assert_eq!(listed[0].version, "1.0");

    // Reinstalling the same identifier keeps the container and its data.
    builder
        .install_file(
            &format!("{container}/Documents/keep.txt"),
            b"kept",
            501,
            501,
            0o644,
        )
        .unwrap();
    let info2 = binary_plist(vec![
        ("CFBundleIdentifier", PlistValue::String("com.example.demo".to_owned())),
        ("CFBundleName", PlistValue::String("Demo".to_owned())),
        ("CFBundleShortVersionString", PlistValue::String("2.0".to_owned())),
        ("CFBundleExecutable", PlistValue::String("Demo".to_owned())),
    ]);
    let executable2 = b"#!/bin/sh\necho v2\n";
    let zip2 = build_zip(&[
        zip_dir("Payload/"),
        zip_dir("Payload/Demo.app/"),
        zip_file("Payload/Demo.app/Info.plist", &info2, 0o100644),
        zip_file("Payload/Demo.app/Demo", executable2, 0o100755),
    ]);
    let zip2_path = temp_path("demo2.ipa");
    std::fs::write(&zip2_path, &zip2).unwrap();
    let staging2 = temp_path("ipa-staging2");
    let installed2 = ipa_installer::install(&[zip2_path.clone()], &mut builder, &staging2).unwrap();
    assert_eq!(installed2[0].bundle_identifier, "com.example.demo");
    let bundles = apps::installed_bundles(&mut builder).unwrap();
    let bundle = bundles
        .iter()
        .find(|bundle| bundle.identifier == "com.example.demo")
        .unwrap();
    assert_eq!(bundle.container.as_deref(), Some(container.as_str()));
    assert_eq!(
        builder.contents(&format!("{container}/Demo.app/Demo")).unwrap(),
        executable2
    );
    assert_eq!(
        builder.contents(&format!("{container}/Documents/keep.txt")).unwrap(),
        b"kept"
    );
    assert!(!builder.contains(&format!("{container}/Demo.app/Resource.txt")));

    // Two archives with the same identifier in one batch are refused.
    let duplicate = ipa_installer::install(
        &[zip2_path.clone(), zip_path.clone()],
        &mut builder,
        &temp_path("ipa-staging3"),
    );
    assert!(matches!(duplicate, Err(InstallError::AlreadyInstalled(_))));

    // Unsafe paths are refused before the volume changes.
    let unsafe_zip = build_zip(&[
        zip_dir("Payload/"),
        zip_dir("Payload/Demo.app/"),
        zip_file("Payload/Demo.app/Info.plist", &info, 0o100644),
        zip_file("Payload/Demo.app/../evil", b"x", 0o100644),
    ]);
    let unsafe_path = temp_path("unsafe.ipa");
    std::fs::write(&unsafe_path, &unsafe_zip).unwrap();
    let unsafe_result = ipa_installer::install(
        &[unsafe_path.clone()],
        &mut builder,
        &temp_path("ipa-staging4"),
    );
    assert!(matches!(unsafe_result, Err(InstallError::UnsafePath(_))));

    let _ = std::fs::remove_dir_all(&staging);
    let _ = std::fs::remove_dir_all(&staging2);
    let _ = std::fs::remove_file(&zip_path);
    let _ = std::fs::remove_file(&zip2_path);
    let _ = std::fs::remove_file(&unsafe_path);
}

#[test]
fn disk_editor_edits_media_options_and_commits() {
    let source = temp_path("upload.txt");
    std::fs::write(&source, b"hello media").unwrap();
    let extra: Vec<SpecEntry> = common_extra()
        .into_iter()
        .chain(vec![
            SpecEntry::folder("/private/var/db/timezone"),
            SpecEntry::file("/private/etc/remove-me", b"remove"),
            SpecEntry::file("/usr/share/zoneinfo/Etc/GMT-3", &tzif(3 * 3600)),
            SpecEntry::file("/usr/share/zoneinfo/Etc/GMT-4", b"placeholder"),
        ])
        .collect();
    let disk = temp_path("disk.hfs");
    std::fs::write(&disk, build_volume_with_free(&extra, 4096)).unwrap();

    let mut editor = BrightonDiskEditor::new(&disk).unwrap();
    assert!(editor.exists("/private/etc/fstab"));
    assert_eq!(editor.read("/private/etc/fstab").unwrap(), b"old fstab\n");
    assert!(editor.children("/").unwrap().contains(&"private".to_owned()));
    assert!(editor.free_bytes() > (8 << 20));
    assert!(BrightonDiskEditor::is_plain_name("photo.jpg"));
    assert!(!BrightonDiskEditor::is_plain_name(".."));
    assert!(!BrightonDiskEditor::is_plain_name("a/b"));
    assert!(!BrightonDiskEditor::is_plain_name(".hidden"));

    editor.put(&source, Kind::Inbox, "hello.txt").unwrap();
    assert_eq!(
        editor
            .read(&format!("{}/hello.txt", disk_editor::INBOX_FOLDER))
            .unwrap(),
        b"hello media"
    );
    editor.put(&source, Kind::Photo, "photo.png").unwrap();
    editor.put(&source, Kind::Photo, "second.jpg").unwrap();
    assert!(editor.exists(&format!("{}/IMG_0001.PNG", disk_editor::PHOTO_FOLDER)));
    assert!(editor.exists(&format!("{}/IMG_0002.JPG", disk_editor::PHOTO_FOLDER)));
    assert!(matches!(
        editor.put(&source, Kind::File, "bad/name"),
        Err(DiskEditorError::Failure(Failure::BadName(_)))
    ));
    editor.remove("hello.txt", Kind::Inbox).unwrap();
    assert!(!editor.exists(&format!("{}/hello.txt", disk_editor::INBOX_FOLDER)));
    assert!(matches!(
        editor.remove_app("Missing"),
        Err(DiskEditorError::Failure(Failure::UnknownApp(_)))
    ));
    editor.remove_item("/private/etc/remove-me").unwrap();
    assert!(!editor.exists("/private/etc/remove-me"));

    editor.set_time_zone("GMT+03:00", Some(3 * 3600)).unwrap();
    assert!(editor.exists(time_zone::LINK));
    let options_bytes = editor.read(disk_options::PATH).unwrap();
    let (options_value, _) = plist::parse(&options_bytes).unwrap();
    let options_map = options_value.as_dictionary().unwrap();
    assert_eq!(
        options_map["timeZone"],
        PlistValue::String("GMT+03:00".to_owned())
    );
    assert_eq!(options_map["flags"], PlistValue::Integer(63));

    assert!(editor.commit().unwrap());
    assert!(!editor.commit().unwrap());
    drop(editor);

    let mut reopened = BrightonDiskEditor::new(&disk).unwrap();
    assert!(!reopened.exists("/private/etc/remove-me"));
    assert!(reopened.exists("/private/etc/fstab"));
    assert!(reopened.exists(&format!("{}/IMG_0001.PNG", disk_editor::PHOTO_FOLDER)));
    assert!(reopened.exists(time_zone::LINK));
    assert_eq!(
        reopened.read(time_zone::LINK).unwrap(),
        b"/usr/share/zoneinfo/Etc/GMT-3"
    );
    let _ = std::fs::remove_file(&source);
    let _ = std::fs::remove_file(&disk);
}

#[test]
fn cydia_bootstrap_installs_ios5_snapshot_and_repairs_sources() {
    let bootstrap = b"#!/bin/bash\nexport PATH=/usr/bin:/bin:/usr/sbin:/sbin\nexec /bin/bash /usr/libexec/brighton-cydia/bootstrap\n";
    let stage = temp_path("cydia-stage");
    std::fs::create_dir_all(&stage).unwrap();
    std::fs::write(stage.join("blob-0"), bootstrap).unwrap();
    let manifest = format!(
        r#"[{{"path":"/usr/libexec/brighton-cydia","kind":"directory","mode":493,"owner":0,"group":0}},{{"path":"/usr/libexec/brighton-cydia/bootstrap","kind":"file","source":"blob-0","size":{},"mode":493,"owner":0,"group":0}},{{"path":"/var/lib/cydia/example","kind":"symlink","target":"/private/etc/fstab","mode":511,"owner":501,"group":501}}]"#,
        bootstrap.len()
    );
    std::fs::write(stage.join("manifest.json"), manifest).unwrap();

    let dead_key = cydia_bootstrap::DEAD_SOURCE_KEYS[0];
    let live_key = "deb:http://example.com/:stable";
    let mut sources = BTreeMap::new();
    for key in [dead_key, live_key] {
        let mut source = BTreeMap::new();
        source.insert("Type".to_owned(), PlistValue::String("deb".to_owned()));
        source.insert("URI".to_owned(), PlistValue::String("http://example.com/".to_owned()));
        source.insert("Distribution".to_owned(), PlistValue::String("stable".to_owned()));
        source.insert(
            "Sections".to_owned(),
            PlistValue::Array(vec![PlistValue::String("main".to_owned())]),
        );
        sources.insert(key.to_owned(), PlistValue::Dictionary(source));
    }
    let preferences = binary_plist(vec![("CydiaSources", PlistValue::Dictionary(sources))]);
    let profile = binary_plist(vec![(
        "capabilities",
        plist_dict(vec![
            ("aps-gated", PlistValue::Integer(2)),
            ("sms-capable", PlistValue::Bool(true)),
        ]),
    )]);
    let image = build_volume(&[
        SpecEntry::folder("/System/Library/LaunchDaemons"),
        SpecEntry::folder("/private/var/mobile/Library/Preferences"),
        SpecEntry::folder("/usr/libexec"),
        SpecEntry::file(
            cydia_bootstrap::CYDIA_PREFERENCES_PATH,
            &preferences,
        ),
        SpecEntry::file(
            "/System/Library/CoreServices/SpringBoard.app/K48AP.plist",
            &profile,
        ),
    ]);
    let mut builder = open_builder(image);
    assert!(cydia_bootstrap::sources_need_repair(&mut builder).unwrap());
    cydia_bootstrap::install(&stage, &mut builder, false, Firmware::Ios5).unwrap();
    assert!(builder.contains("/.cydia_no_stash"));
    assert_eq!(
        builder
            .contents(cydia_bootstrap::APT_CONFIGURATION_PATH)
            .unwrap(),
        cydia_bootstrap::APT_CONFIGURATION
    );
    assert!(apt_methods::is_installed(&mut builder, Firmware::Ios5).unwrap());
    assert!(builder.contains("/System/Library/LaunchDaemons/dev.brighton.cydia-bootstrap.plist"));
    assert!(builder.is_symbolic_link("/var/lib/cydia/example"));
    assert_eq!(
        builder.contents("/var/lib/cydia/example").unwrap(),
        b"/private/etc/fstab"
    );
    let wrapper = builder
        .contents("/usr/libexec/brighton-cydia/ios5/gssc")
        .unwrap();
    let wrapper_text = String::from_utf8(wrapper).unwrap();
    assert!(wrapper_text.contains("    aps-gated = 2;"));
    assert!(wrapper_text.contains("    sms-capable = 1;"));
    assert_eq!(
        builder.contents("/usr/libexec/brighton-cydia/bootstrap").unwrap(),
        b"#!/bin/bash\nexport PATH=/usr/libexec/brighton-cydia/ios5:/usr/bin:/bin:/usr/sbin:/sbin\nexec /bin/bash /usr/libexec/brighton-cydia/bootstrap\n"
    );
    assert!(!cydia_bootstrap::sources_need_repair(&mut builder).unwrap());
    let (prefs_value, _) = plist::parse(
        &builder
            .contents(cydia_bootstrap::CYDIA_PREFERENCES_PATH)
            .unwrap(),
    )
    .unwrap();
    let prefs_map = prefs_value.as_dictionary().unwrap();
    let repaired_sources = prefs_map["CydiaSources"].as_dictionary().unwrap();
    assert!(!repaired_sources.contains_key(dead_key));
    assert!(repaired_sources.contains_key(live_key));
    assert!(!cydia_bootstrap::install_ios5_capability_snapshot(&mut builder).unwrap());

    // iOS 3 move.sh wrapper and dpkg diversions.
    let mut ios3 = open_builder(build_volume(&[
        SpecEntry::file("/usr/libexec/cydia/move.sh", b"#!/bin/sh\nold\n"),
        SpecEntry::file("/private/var/lib/dpkg/diversions", b""),
    ]));
    assert!(cydia_bootstrap::prevent_ios3_package_stashing(&mut ios3).unwrap());
    assert_eq!(
        ios3.contents("/usr/libexec/cydia/move.brighton-original.sh")
            .unwrap(),
        b"#!/bin/sh\nold\n"
    );
    assert!(ios3
        .contents("/usr/libexec/cydia/move.sh")
        .unwrap()
        .starts_with(b"#!/bin/bash\nset -euo pipefail\n"));
    assert_eq!(
        String::from_utf8(
            ios3.contents("/private/var/lib/dpkg/diversions").unwrap()
        )
        .unwrap(),
        "/usr/libexec/cydia/move.sh\n/usr/libexec/cydia/move.brighton-original.sh\n:\n"
    );
    assert!(!cydia_bootstrap::prevent_ios3_package_stashing(&mut ios3).unwrap());
    let _ = std::fs::remove_dir_all(&stage);
}

#[test]
fn cydia_repair_if_needed_repairs_and_is_idempotent() {
    let disk = temp_path("repair-disk.hfs");
    std::fs::write(
        &disk,
        build_volume_with_free(
            &[
                SpecEntry::folder("/System/Library/LaunchDaemons"),
                SpecEntry::folder("/Applications"),
            ],
            4096,
        ),
    )
    .unwrap();
    assert!(cydia_bootstrap::repair_if_needed(&disk, DeviceKind::IPodTouch4).unwrap());
    assert!(!cydia_bootstrap::repair_if_needed(&disk, DeviceKind::IPodTouch4).unwrap());
    let reopened = BrightonDiskEditor::new(&disk).unwrap();
    assert!(reopened.exists("/usr/libexec/brighton_trust"));
    assert!(reopened.exists("/System/Library/LaunchDaemons/dev.brighton.trust.plist"));
    assert!(reopened.exists("/private/etc/fstab"));

    let raw = temp_path("repair-raw.img");
    std::fs::write(&raw, vec![0u8; 2048]).unwrap();
    assert!(!cydia_bootstrap::repair_if_needed(&raw, DeviceKind::IPodTouch4).unwrap());
    let tiny = temp_path("repair-tiny.img");
    std::fs::write(&tiny, vec![0u8; 512]).unwrap();
    assert!(!cydia_bootstrap::repair_if_needed(&tiny, DeviceKind::IPodTouch4).unwrap());
    let _ = std::fs::remove_file(&disk);
    let _ = std::fs::remove_file(&raw);
    let _ = std::fs::remove_file(&tiny);
}

#[test]
fn firmware_services_and_ios_preparation_paths() {
    assert_eq!(DeviceKind::IPodTouch4.firmware(), Firmware::Ios6);
    assert_eq!(DeviceKind::IPad1.firmware(), Firmware::Ios5);
    assert_eq!(DeviceKind::IPodTouch3.firmware(), Firmware::Ios3);
    assert_eq!(DeviceKind::IPodTouch4.identifier(), "iPod4,1");
    assert_eq!(DeviceKind::IPad1.identifier(), "iPad1,1");
    assert_eq!(DeviceKind::IPodTouch3.identifier(), "iPod3,1");

    let services = GuestServices::new(Firmware::Ios6);
    assert_eq!(services.supported_options(), disk_options::ALL);
    assert!(services.validate(disk_options::ALL).is_ok());
    assert!(matches!(services.validate(1 << 8), Err(HFSPlusError::Unsupported(_))));

    let mut builder = open_builder(build_volume(&common_extra()));
    let options = disk_options::BrightonDiskOptions::new(
        1 << 30,
        disk_options::CERTIFICATES,
        String::new(),
        None,
    )
    .unwrap();
    services
        .install_additions(&mut builder, Path::new("/missing-cydia-stage"), Some(&options))
        .unwrap();
    assert!(builder.contains("/usr/libexec/brighton_trust"));
    assert!(builder.contains("/System/Library/LaunchDaemons/dev.brighton.trust.plist"));
    assert!(!builder.contains(ssh_bootstrap::DROPBEAR_PATH));

    let components = temp_path("missing-components");
    let resources = temp_path("missing-resources");
    let cydia = temp_path("missing-cydia");
    let output = temp_path("prepare-output");
    std::fs::create_dir_all(&output).unwrap();
    let existing = ios_preparation::prepare(
        &components,
        &resources,
        &output,
        &cydia,
        None,
        DeviceKind::IPodTouch4,
    );
    assert!(matches!(existing, Err(PrepareError::OutputExists(_))));
    std::fs::remove_dir_all(&output).unwrap();
    let missing = ios_preparation::prepare(
        &components,
        &resources,
        &output,
        &cydia,
        None,
        DeviceKind::IPodTouch4,
    );
    assert!(matches!(missing, Err(PrepareError::Io(_))));
    let _ = std::fs::remove_dir_all(&output);
}

