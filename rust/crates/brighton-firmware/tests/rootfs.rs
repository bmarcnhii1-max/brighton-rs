use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use brighton_firmware::code_directory;
use brighton_firmware::decmpfs::ATTRIBUTE_NAME;
use brighton_firmware::hfs::{
    be32, put_be16, put_be32, FileVolumeSource, HFSPlusError, HFSPlusForkData,
    HFSPlusVolumeHeader, VolumeByteSource,
};
use brighton_firmware::hfs_volume::{
    HFSPlusAttributeRecord, HFSPlusCatalogRecord, HFSPlusVolume,
};
use brighton_firmware::hfs_writer::Progress;
use brighton_firmware::plist::{self, PlistFormat, PlistValue};
use brighton_firmware::rootfs::{
    RootFilesystemBuilder, RootFilesystemRecipe, LOCKDOWND_IOS3_ACTIVATION,
    LOCKDOWND_SHOULD_HACTIVATE, SPRING_BOARD_OPERATOR_NAME,
};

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

fn build_volume(extra: &[SpecEntry]) -> Vec<u8> {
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
    let total_blocks = used_blocks + 8;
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

fn open_builder(image: Vec<u8>) -> RootFilesystemBuilder {
    let volume = HFSPlusVolume::open(Box::new(Bytes { bytes: image })).unwrap();
    RootFilesystemBuilder::new(volume).unwrap()
}

fn reopen_builder(path: &PathBuf) -> (HFSPlusVolume, RootFilesystemBuilder) {
    let volume = HFSPlusVolume::open(Box::new(FileVolumeSource::open(path).unwrap())).unwrap();
    let builder = RootFilesystemBuilder::new(volume).unwrap();
    (HFSPlusVolume::open(Box::new(FileVolumeSource::open(path).unwrap())).unwrap(), builder)
}

fn find_record(volume: &mut HFSPlusVolume, name: &str) -> HFSPlusCatalogRecord {
    let wanted: Vec<u16> = name.encode_utf16().collect();
    volume
        .catalog_records()
        .unwrap()
        .into_iter()
        .find(|record| record.name == wanted)
        .unwrap_or_else(|| panic!("missing catalog record {name}"))
}

fn decmpfs_header(payload: &[u8]) -> Vec<u8> {
    let mut header = Vec::new();
    header.extend_from_slice(&0x636D_7066u32.to_le_bytes());
    header.extend_from_slice(&1u32.to_le_bytes());
    header.extend_from_slice(&(payload.len() as u64).to_le_bytes());
    header.extend_from_slice(payload);
    header
}

fn make_macho(len: usize, signature_offset: usize, code_limit: usize) -> Vec<u8> {
    let mut bytes = vec![0u8; len];
    bytes[0..4].copy_from_slice(&0xFEED_FACEu32.to_le_bytes());
    bytes[16..20].copy_from_slice(&1u32.to_le_bytes());
    bytes[20..24].copy_from_slice(&16u32.to_le_bytes());
    bytes[28..32].copy_from_slice(&0x1Du32.to_le_bytes());
    bytes[32..36].copy_from_slice(&16u32.to_le_bytes());
    bytes[36..40].copy_from_slice(&(signature_offset as u32).to_le_bytes());
    bytes[40..44].copy_from_slice(&0x1000u32.to_le_bytes());
    put_be32(&mut bytes, signature_offset, 0xFADE_0CC0);
    put_be32(&mut bytes, signature_offset + 8, 1);
    put_be32(&mut bytes, signature_offset + 12, 0);
    put_be32(&mut bytes, signature_offset + 16, 20);
    let directory = signature_offset + 20;
    put_be32(&mut bytes, directory, 0xFADE_0C02);
    put_be32(&mut bytes, directory + 16, 44);
    let page_size = 4096usize;
    let slots = (code_limit + page_size - 1) / page_size;
    put_be32(&mut bytes, directory + 28, slots as u32);
    put_be32(&mut bytes, directory + 32, code_limit as u32);
    bytes[directory + 36] = 20;
    bytes[directory + 37] = 1;
    bytes[directory + 39] = 12;
    let length = 20 + 44 + slots * 20;
    put_be32(&mut bytes, signature_offset + 4, length as u32);
    bytes
}

fn patched_macho(site_offset: usize, original: &[u8]) -> Vec<u8> {
    let mut bytes = make_macho(0x64000, 0x60000, 0x60000);
    bytes[site_offset..site_offset + original.len()].copy_from_slice(original);
    code_directory::update_page_hashes(&mut bytes).unwrap();
    bytes
}

fn spring_board_original() -> Vec<u8> {
    let site = SPRING_BOARD_OPERATOR_NAME;
    let mut bytes = make_macho(0x64000, 0x60000, 0x60000);
    bytes[site.offset..site.offset + site.original.len()].copy_from_slice(site.original);
    code_directory::update_page_hashes(&mut bytes).unwrap();
    bytes
}

fn dictionary(entries: Vec<(&str, PlistValue)>) -> PlistValue {
    PlistValue::Dictionary(
        entries
            .into_iter()
            .map(|(key, value)| (key.to_owned(), value))
            .collect(),
    )
}

#[test]
fn builder_adds_replaces_removes_and_writes_a_readable_volume() {
    let image = build_volume(&[
        SpecEntry::folder("/private/var"),
        SpecEntry::folder("/Applications"),
    ]);
    let mut builder = open_builder(image);
    assert_eq!(builder.file_count(), 2);
    assert!(builder.contains("/private/etc/fstab"));
    assert!(builder.is_folder("/private"));
    assert!(!builder.is_folder("/private/etc/fstab"));
    assert_eq!(builder.contents("/private/etc/fstab").unwrap(), b"old fstab\n");
    let root_children: Vec<String> = builder
        .children("/")
        .unwrap()
        .into_iter()
        .map(|(name, _)| name)
        .collect();
    assert!(root_children.contains(&"private".to_owned()));
    assert!(root_children.contains(&"Applications".to_owned()));
    assert!(builder.children("/private/etc/fstab").is_err());

    builder.add_folder("/private/var/hello", 501, 501, 0o700).unwrap();
    assert!(builder.is_folder("/private/var/hello"));
    builder
        .add_file(
            "/private/var/hello/new.txt",
            b"hello bytes",
            "/private/etc/fstab",
            None,
        )
        .unwrap();
    assert_eq!(builder.contents("/private/var/hello/new.txt").unwrap(), b"hello bytes");
    assert_eq!(builder.file_count(), 3);

    // Explicit ownership/mode variant replaces contents of an existing file too.
    builder
        .add_file_with_owner(
            "/private/var/hello/new.txt",
            b"replaced",
            501,
            501,
            0o600,
            "/private/etc/fstab",
        )
        .unwrap();
    assert_eq!(builder.contents("/private/var/hello/new.txt").unwrap(), b"replaced");

    builder
        .install_file("/private/var/owned.bin", b"installed", 501, 501, 0o640)
        .unwrap();
    assert_eq!(builder.contents("/private/var/owned.bin").unwrap(), b"installed");

    // Staged host file.
    let staged_source = temp_path("staged-source");
    let staged_contents = b"file from host";
    std::fs::write(&staged_source, staged_contents).unwrap();
    builder
        .install_file_from(
            "/private/var/staged.bin",
            &staged_source,
            staged_contents.len() as u64,
            0,
            0,
            0o644,
        )
        .unwrap();
    assert_eq!(
        builder.contents("/private/var/staged.bin").unwrap(),
        staged_contents
    );
    assert!(matches!(
        builder.contents_with_limit("/private/var/staged.bin", 4),
        Err(HFSPlusError::Unsupported(_))
    ));
    // Installing over a directory is refused.
    assert!(matches!(
        builder.install_file("/private/var/hello", b"x", 0, 0, 0o644),
        Err(HFSPlusError::Unsupported(_))
    ));

    builder.remove("/private/var/hello/new.txt").unwrap();
    assert!(!builder.contains("/private/var/hello/new.txt"));
    assert!(matches!(
        builder.contents("/private/var/hello/new.txt"),
        Err(HFSPlusError::MissingPath(_))
    ));
    builder.remove("/does/not/exist").unwrap();
    assert!(matches!(
        builder.remove("/"),
        Err(HFSPlusError::Unsupported(_))
    ));
    assert_eq!(builder.file_count(), 4);

    let output = temp_path("builder-output");
    let progress_log = std::rc::Rc::new(std::cell::RefCell::new(Vec::<Progress>::new()));
    let sink = progress_log.clone();
    builder
        .write(&output, 64 * 4096, None, |progress| sink.borrow_mut().push(progress))
        .unwrap();
    let last_progress = progress_log.borrow().last().copied().unwrap();
    assert_eq!(last_progress.bytes_written, last_progress.total_bytes);
    assert!(last_progress.bytes_written > 0);
    assert_eq!(builder.file_count(), 1 + 3);

    let mut volume = HFSPlusVolume::open(Box::new(
        FileVolumeSource::open(&output).unwrap(),
    ))
    .unwrap();
    let mut reopened = RootFilesystemBuilder::new(
        HFSPlusVolume::open(Box::new(FileVolumeSource::open(&output).unwrap())).unwrap(),
    )
    .unwrap();
    assert_eq!(reopened.file_count(), 4);
    assert!(reopened.is_folder("/private/var/hello"));
    assert!(!reopened.contains("/private/var/hello/new.txt"));
    assert!(matches!(
        reopened.contents("/private/var/hello/new.txt"),
        Err(HFSPlusError::MissingPath(_))
    ));
    assert_eq!(reopened.contents("/private/var/owned.bin").unwrap(), b"installed");
    assert_eq!(
        reopened.contents("/private/var/staged.bin").unwrap(),
        staged_contents
    );
    assert_eq!(reopened.contents("/private/etc/fstab").unwrap(), b"old fstab\n");
    assert_eq!(reopened.contents("/usr/libexec/keybagd").unwrap(), b"keybagd");
    assert!(!reopened.contains("/private/var/hello/new.txt.missing"));
    let owned = find_record(&mut volume, "owned.bin");
    assert_eq!(owned.file_mode() & 0o7777, 0o640);
    assert_eq!(be32(&owned.data, 32), 501);

    std::fs::remove_file(staged_source).ok();
    std::fs::remove_file(output).ok();
}

#[test]
fn symbolic_links_install_resolve_and_survive_rebuild() {
    let image = build_volume(&[SpecEntry::folder("/bin"), SpecEntry::folder("/etc-target")]);
    let mut builder = open_builder(image);
    builder
        .install_symbolic_link("/bin/sh", "/private/etc/fstab", 0, 0)
        .unwrap();
    builder
        .add_symbolic_link("/private/link", "etc/fstab", 0, 0, "/private/etc/fstab")
        .unwrap();
    builder
        .add_symbolic_link("/etc", "/private/etc", 0, 0, "/private/etc/fstab")
        .unwrap();
    builder
        .add_symbolic_link("/loop-a", "/loop-b", 0, 0, "/private/etc/fstab")
        .unwrap();
    builder
        .add_symbolic_link("/loop-b", "/loop-a", 0, 0, "/private/etc/fstab")
        .unwrap();
    builder
        .add_symbolic_link("/escape", "/../outside", 0, 0, "/private/etc/fstab")
        .unwrap();

    assert!(builder.is_symbolic_link("/bin/sh"));
    assert_eq!(builder.contents("/bin/sh").unwrap(), b"/private/etc/fstab");
    assert_eq!(builder.contents("/private/link").unwrap(), b"etc/fstab");
    assert_eq!(builder.resolved_path("/bin/sh").unwrap(), "/private/etc/fstab");
    assert_eq!(
        builder.resolved_path_with_final("/bin/sh", false).unwrap(),
        "/bin/sh"
    );
    assert_eq!(
        builder.resolved_path("/etc/./fstab").unwrap(),
        "/private/etc/fstab"
    );
    assert_eq!(
        builder.resolved_path("/private/etc/../etc/fstab").unwrap(),
        "/private/etc/fstab"
    );
    assert_eq!(
        builder.resolved_path("/private/link").unwrap(),
        "/private/etc/fstab"
    );
    assert_eq!(builder.resolved_path("/").unwrap(), "/");
    assert!(matches!(
        builder.resolved_path("/loop-a"),
        Err(HFSPlusError::Unsupported(_))
    ));
    assert!(matches!(
        builder.resolved_path("/escape"),
        Err(HFSPlusError::Unsupported(_))
    ));
    assert!(matches!(
        builder.resolved_path("relative/path"),
        Err(HFSPlusError::Unsupported(_))
    ));
    assert!(matches!(
        builder.resolved_path("/bad\0path"),
        Err(HFSPlusError::Unsupported(_))
    ));

    let output = temp_path("symlink-output");
    builder.write(&output, 32 * 4096, None, |_| {}).unwrap();
    let mut reopened = RootFilesystemBuilder::new(
        HFSPlusVolume::open(Box::new(FileVolumeSource::open(&output).unwrap())).unwrap(),
    )
    .unwrap();
    assert!(reopened.is_symbolic_link("/bin/sh"));
    assert!(reopened.is_symbolic_link("/private/link"));
    assert_eq!(reopened.contents("/bin/sh").unwrap(), b"/private/etc/fstab");
    assert_eq!(
        reopened.resolved_path("/etc/fstab").unwrap(),
        "/private/etc/fstab"
    );
    assert_eq!(
        reopened.resolved_path("/bin/sh").unwrap(),
        "/private/etc/fstab"
    );
    assert_eq!(reopened.contents("/private/etc/fstab").unwrap(), b"old fstab\n");
    std::fs::remove_file(output).ok();
}

#[test]
fn compressed_files_decompress_and_store_uncompressed() {
    let payload = b"compressed payload that lives in the decmpfs attribute";
    let header = decmpfs_header(payload);
    let image = build_volume(&[
        SpecEntry::file("/compressed.txt", b"").compressed(&header, b"resource fork bytes"),
        SpecEntry::file("/plain.txt", b"plain contents"),
    ]);
    let mut builder = open_builder(image);
    assert_eq!(builder.contents("/compressed.txt").unwrap(), payload);
    assert!(matches!(
        builder.contents_with_limit("/compressed.txt", 5),
        Err(HFSPlusError::Unsupported(_))
    ));
    assert!(matches!(
        builder.contents_with_limit("/plain.txt", 5),
        Err(HFSPlusError::Unsupported(_))
    ));
    assert_eq!(
        builder.contents_with_limit("/plain.txt", 14).unwrap(),
        b"plain contents"
    );
    builder.store_uncompressed("/plain.txt").unwrap();
    builder.store_uncompressed("/missing.txt").unwrap();
    builder.store_uncompressed("/compressed.txt").unwrap();
    assert_eq!(builder.contents("/compressed.txt").unwrap(), payload);
    let output = temp_path("compressed-output");
    builder.write(&output, 64 * 4096, None, |_| {}).unwrap();
    let mut volume =
        HFSPlusVolume::open(Box::new(FileVolumeSource::open(&output).unwrap())).unwrap();
    let record = find_record(&mut volume, "compressed.txt");
    assert!(!record.is_compressed());
    assert_eq!(
        record.flags() & HFSPlusCatalogRecord::HAS_ATTRIBUTES_FLAG,
        0
    );
    assert_eq!(record.data_fork().logical_size, payload.len() as u64);
    assert_eq!(record.resource_fork().logical_size, 0);
    let fork = record.data_fork();
    let data = volume
        .read_whole_fork(&fork, record.catalog_node_id(), 0)
        .unwrap();
    assert_eq!(data, payload);
    std::fs::remove_file(output).ok();
}

fn from_hex(text: &str) -> Vec<u8> {
    (0..text.len())
        .step_by(2)
        .map(|index| u8::from_str_radix(&text[index..index + 2], 16).unwrap())
        .collect()
}


