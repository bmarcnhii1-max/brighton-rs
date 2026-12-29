//! Root filesystem editing and preparation (port of `RootFilesystemBuilder.swift`).
//!
//! Edits an HFS+ volume's catalog in memory, removing items, replacing file
//! contents and adding files, then writes the result as a new, packed volume
//! with `HFSPlusVolumeWriter`.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};

use crate::boot_logo;
use crate::code_directory;
use crate::decmpfs::{self, ATTRIBUTE_NAME};
use crate::hfs::{be16, put_be16, put_be32, HFSPlusError};
use crate::hfs_volume::{
    HFSPlusAttributeRecord, HFSPlusCatalogRecord, HFSPlusVolume, ROOT_FOLDER_ID,
};
use crate::hfs_writer::{ForkContents, HFSPlusForkContent, HFSPlusVolumeWriter, Progress};
use crate::plist::{self, PlistValue};
use crate::resources::brighton_ios3_resources;

/// Edits an HFS+ volume's catalog in memory, removing items, replacing
/// file contents, adding files, then writes the result as a new, packed
/// volume with `HFSPlusVolumeWriter`.
///
/// Records are kept byte for byte (ownership, modes, dates, hard-link
/// chains, flags), so everything not edited comes through unchanged; only
/// where each fork lives is new.
pub struct RootFilesystemBuilder {
    volume: HFSPlusVolume,
    records: Vec<HFSPlusCatalogRecord>,
    removed: HashSet<usize>,
    index_by_id: HashMap<u32, usize>,
    children_by_parent: HashMap<u32, Vec<usize>>,
    cached_attributes: Option<Vec<HFSPlusAttributeRecord>>,
    replaced_content: HashMap<u32, Vec<u8>>,
    replaced_file_content: HashMap<u32, (PathBuf, u64)>,
    /// Compressed files whose contents were replaced: their decmpfs
    /// attribute and resource fork are dropped.
    decompressed: HashSet<u32>,
    next_catalog_id: u32,
    /// The journal's files, when the volume is written journaled.
    journal_files: Option<(u32, u32)>,
}

struct ClosedVolumeSource;

impl crate::hfs::VolumeByteSource for ClosedVolumeSource {
    fn read_bytes(&mut self, _count: usize, _at: u64) -> Result<Vec<u8>, HFSPlusError> {
        Err(HFSPlusError::corrupt("volume source closed"))
    }
}

impl RootFilesystemBuilder {
    pub fn new(mut volume: HFSPlusVolume) -> Result<Self, HFSPlusError> {
        let records = volume.catalog_records()?;
        let next_catalog_id = volume.header.next_catalog_id();
        let mut index_by_id = HashMap::new();
        let mut children_by_parent: HashMap<u32, Vec<usize>> = HashMap::new();
        for (index, record) in records.iter().enumerate() {
            if record.is_folder() || record.is_file() {
                index_by_id.insert(record.catalog_node_id(), index);
                children_by_parent
                    .entry(record.parent_id)
                    .or_default()
                    .push(index);
            }
        }
        if !index_by_id.contains_key(&ROOT_FOLDER_ID) {
            return Err(HFSPlusError::corrupt("no root folder"));
        }
        Ok(Self {
            volume,
            records,
            removed: HashSet::new(),
            index_by_id,
            children_by_parent,
            cached_attributes: None,
            replaced_content: HashMap::new(),
            replaced_file_content: HashMap::new(),
            decompressed: HashSet::new(),
            next_catalog_id,
            journal_files: None,
        })
    }

    /// Access to the underlying source volume.
    pub fn volume(&self) -> &HFSPlusVolume {
        &self.volume
    }

    /// Drops the underlying host file handle so the disk can be replaced on
    /// Windows while keeping the in-memory catalog state.
    pub fn release_volume_source(&mut self) {
        self.volume.source = Box::new(ClosedVolumeSource);
    }

    pub fn file_count(&self) -> usize {
        self.records
            .iter()
            .enumerate()
            .filter(|(index, record)| !self.removed.contains(index) && record.is_file())
            .count()
    }

    pub fn volume_free_bytes(&self) -> u64 {
        u64::from(self.volume.header.free_blocks()) * self.volume.block_size as u64
    }

    pub fn volume_bytes(&self) -> u64 {
        u64::from(self.volume.header.total_blocks()) * self.volume.block_size as u64
    }

    pub fn volume_used_bytes(&self) -> u64 {
        self.volume_bytes().saturating_sub(self.volume_free_bytes())
    }

    fn attributes(&mut self) -> Result<Vec<HFSPlusAttributeRecord>, HFSPlusError> {
        if self.cached_attributes.is_none() {
            // the ios 5 pre-boot check reads ordinary files without touching the attributes tree
            let records = self.volume.attribute_records()?;
            self.cached_attributes = Some(records);
        }
        Ok(self.cached_attributes.clone().unwrap_or_default())
    }

    pub fn components(path: &str) -> Vec<Vec<u16>> {
        path.split('/')
            .filter(|component| !component.is_empty())
            .map(|component| component.encode_utf16().collect())
            .collect()
    }

    pub fn index_of(&self, path: &str) -> Option<usize> {
        let mut current = ROOT_FOLDER_ID;
        let mut found = self.index_by_id.get(&current).copied();
        for component in Self::components(path) {
            let match_index = self
                .children_by_parent
                .get(&current)
                .and_then(|children| {
                    children.iter().copied().find(|&index| {
                        !self.removed.contains(&index) && self.records[index].name == component
                    })
                });
            match match_index {
                Some(index) => {
                    found = Some(index);
                    current = self.records[index].catalog_node_id();
                }
                None => return None,
            }
        }
        found
    }

    pub fn children(&self, path: &str) -> Result<Vec<(String, usize)>, HFSPlusError> {
        let folder = match self.index_of(path) {
            Some(index) if self.records[index].is_folder() => index,
            _ => return Err(HFSPlusError::MissingPath(path.to_owned())),
        };
        let folder_id = self.records[folder].catalog_node_id();
        Ok(self
            .children_by_parent
            .get(&folder_id)
            .map(|children| {
                children
                    .iter()
                    .copied()
                    .filter(|index| !self.removed.contains(index))
                    .map(|index| {
                        (
                            String::from_utf16_lossy(&self.records[index].name),
                            index,
                        )
                    })
                    .collect()
            })
            .unwrap_or_default())
    }

    pub fn contains(&self, path: &str) -> bool {
        self.index_of(path).is_some()
    }

    pub fn is_folder(&self, path: &str) -> bool {
        self.index_of(path)
            .map(|index| self.records[index].is_folder())
            .unwrap_or(false)
    }

    pub fn is_symbolic_link(&self, path: &str) -> bool {
        self.index_of(path)
            .map(|index| self.records[index].is_symbolic_link())
            .unwrap_or(false)
    }

    /// Resolves existing symlink components without allowing a path to walk
    /// above the ios root. Package archives are untrusted and must not be
    /// able to redirect writes outside their ios-visible destination.
    pub fn resolved_path(&mut self, path: &str) -> Result<String, HFSPlusError> {
        self.resolved_path_with_final(path, true)
    }

    pub fn resolved_path_with_final(
        &mut self,
        path: &str,
        resolving_final_component: bool,
    ) -> Result<String, HFSPlusError> {
        if !path.starts_with('/') || path.chars().any(|character| character == '\0') {
            return Err(HFSPlusError::unsupported(
                "ios path must be absolute and contain no NUL",
            ));
        }
        let mut pending: Vec<String> = path.split('/').map(str::to_owned).collect();
        let mut resolved: Vec<String> = Vec::new();
        let mut symlink_hops = 0usize;
        while !pending.is_empty() {
            let component = pending.remove(0);
            if component.is_empty() || component == "." {
                continue;
            }
            if component == ".." {
                if resolved.is_empty() {
                    return Err(HFSPlusError::unsupported(format!(
                        "ios path escapes the root: {path}"
                    )));
                }
                resolved.pop();
                continue;
            }
            let mut candidate_parts = resolved.clone();
            candidate_parts.push(component.clone());
            let candidate = format!("/{}", candidate_parts.join("/"));
            let is_symlink = self
                .index_of(&candidate)
                .map(|index| self.records[index].is_symbolic_link())
                .unwrap_or(false);
            if is_symlink && (resolving_final_component || !pending.is_empty()) {
                symlink_hops += 1;
                if symlink_hops > 40 {
                    return Err(HFSPlusError::unsupported(format!(
                        "symbolic-link loop at {candidate}"
                    )));
                }
                let bytes = self.contents(&candidate)?;
                let target = String::from_utf8_lossy(&bytes).into_owned();
                if target.is_empty() || target.chars().any(|character| character == '\0') {
                    return Err(HFSPlusError::unsupported(format!(
                        "invalid symbolic link at {candidate}"
                    )));
                }
                let remainder = pending;
                if target.starts_with('/') {
                    resolved.clear();
                }
                let mut next_pending: Vec<String> =
                    target.split('/').map(str::to_owned).collect();
                next_pending.extend(remainder);
                pending = next_pending;
            } else {
                resolved.push(component);
            }
        }
        if resolved.is_empty() {
            Ok("/".to_owned())
        } else {
            Ok(format!("/{}", resolved.join("/")))
        }
    }

    pub fn install_file_from(
        &mut self,
        path: &str,
        source: &Path,
        length: u64,
        owner: u32,
        group: u32,
        mode: u16,
    ) -> Result<(), HFSPlusError> {
        if let Some(existing) = self.index_of(path) {
            if self.records[existing].is_folder() {
                return Err(HFSPlusError::unsupported(format!(
                    "package file conflicts with directory {path}"
                )));
            }
            self.remove_index(existing)?;
        }
        self.add_file_from(path, source, length, owner, group, mode)
    }

    pub fn install_symbolic_link(
        &mut self,
        path: &str,
        target: &str,
        owner: u32,
        group: u32,
    ) -> Result<(), HFSPlusError> {
        if let Some(existing) = self.index_of(path) {
            if self.records[existing].is_folder() {
                return Err(HFSPlusError::unsupported(format!(
                    "package symlink conflicts with directory {path}"
                )));
            }
            self.remove_index(existing)?;
        }
        self.add_symbolic_link(path, target, owner, group, "/private/etc/fstab")
    }

    pub fn install_file(
        &mut self,
        path: &str,
        contents: &[u8],
        owner: u32,
        group: u32,
        mode: u16,
    ) -> Result<(), HFSPlusError> {
        if let Some(existing) = self.index_of(path) {
            if self.records[existing].is_folder() {
                return Err(HFSPlusError::unsupported(format!(
                    "package file conflicts with directory {path}"
                )));
            }
            self.remove_index(existing)?;
        }
        self.add_file_with_owner(
            path,
            contents,
            owner,
            group,
            mode,
            "/private/etc/fstab",
        )
    }

    pub fn add_file_from(
        &mut self,
        path: &str,
        source: &Path,
        length: u64,
        owner: u32,
        group: u32,
        mode: u16,
    ) -> Result<(), HFSPlusError> {
        self.add_file_from_with_template(
            path,
            source,
            length,
            owner,
            group,
            mode,
            "/private/etc/fstab",
        )
    }

    pub fn add_file_from_with_template(
        &mut self,
        path: &str,
        source: &Path,
        length: u64,
        owner: u32,
        group: u32,
        mode: u16,
        template: &str,
    ) -> Result<(), HFSPlusError> {
        if self.index_of(path).is_some() {
            return Err(HFSPlusError::unsupported(format!(
                "file already exists: {path}"
            )));
        }
        let mut parts = Self::components(path);
        let name = parts
            .pop()
            .ok_or_else(|| HFSPlusError::MissingPath(path.to_owned()))?;
        let parent_path = format!(
            "/{}",
            parts
                .iter()
                .map(|component| String::from_utf16_lossy(component))
                .collect::<Vec<_>>()
                .join("/")
        );
        let parent = match self.index_of(&parent_path) {
            Some(index) if self.records[index].is_folder() => index,
            _ => return Err(HFSPlusError::MissingPath(parent_path)),
        };
        let template_index = match self.index_of(template) {
            Some(index)
                if self.records[index].is_file() && !self.records[index].is_hard_link() =>
            {
                index
            }
            _ => return Err(HFSPlusError::MissingPath(template.to_owned())),
        };
        let id = self.next_catalog_id;
        self.next_catalog_id = self.next_catalog_id.wrapping_add(1);
        let mut data = self.records[template_index].data.clone();
        if data.len() < 80 {
            return Err(HFSPlusError::corrupt("short catalog record"));
        }
        put_be16(&mut data, 2, 0x0002);
        put_be32(&mut data, 8, id);
        data[40] = 0;
        data[41] = 0;
        let permission = (be16(&data, 42) & 0xF000) | (mode & 0x0FFF);
        put_be16(&mut data, 42, permission);
        put_be32(&mut data, 44, 0);
        for offset in 48..80 {
            data[offset] = 0;
        }
        let parent_id = self.records[parent].catalog_node_id();
        self.insert(
            HFSPlusCatalogRecord {
                parent_id,
                name,
                data,
            },
            parent,
        );
        let new_index = self.records.len() - 1;
        self.set_ownership(new_index, owner, group, mode);
        self.replaced_file_content.insert(id, (source.to_path_buf(), length));
        Ok(())
    }

    pub fn contents(&mut self, path: &str) -> Result<Vec<u8>, HFSPlusError> {
        self.contents_with_limit(path, usize::MAX)
    }

    pub fn contents_with_limit(
        &mut self,
        path: &str,
        maximum_bytes: usize,
    ) -> Result<Vec<u8>, HFSPlusError> {
        let index = match self.index_of(path) {
            Some(index) if self.records[index].is_file() => index,
            _ => return Err(HFSPlusError::MissingPath(path.to_owned())),
        };
        let record = self.records[index].clone();
        let id = record.catalog_node_id();
        let maximum_bytes = maximum_bytes as u64;
        if let Some(replaced) = self.replaced_content.get(&id) {
            if replaced.len() as u64 > maximum_bytes {
                return Err(HFSPlusError::unsupported(format!(
                    "file exceeds read limit: {path}"
                )));
            }
            return Ok(replaced.clone());
        }
        if let Some((source, length)) = self.replaced_file_content.get(&id).cloned() {
            if length > maximum_bytes {
                return Err(HFSPlusError::unsupported(format!(
                    "staged file exceeds read limit: {path}"
                )));
            }
            let mut input = File::open(&source).map_err(|error| {
                HFSPlusError::corrupt(format!(
                    "staged file {} can't be opened: {error}",
                    source.display()
                ))
            })?;
            let mut bytes: Vec<u8> = Vec::new();
            while (bytes.len() as u64) < length {
                let count = (length - bytes.len() as u64).min(65536) as usize;
                let mut chunk = vec![0u8; count];
                let read = input.read(&mut chunk).map_err(|error| {
                    HFSPlusError::corrupt(format!("staged file read failed: {error}"))
                })?;
                if read == 0 {
                    return Err(HFSPlusError::corrupt(format!(
                        "staged file truncated: {path}"
                    )));
                }
                bytes.extend_from_slice(&chunk[..read]);
            }
            let mut extra = [0u8; 1];
            let read = input.read(&mut extra).map_err(|error| {
                HFSPlusError::corrupt(format!("staged file read failed: {error}"))
            })?;
            if read != 0 {
                return Err(HFSPlusError::corrupt(format!(
                    "staged file grew: {path}"
                )));
            }
            return Ok(bytes);
        }
        if record.is_compressed() {
            if let Some(header) = self.decmpfs_attribute(id)? {
                if header.len() < 16 {
                    return Err(HFSPlusError::corrupt("short decmpfs header"));
                }
                let length = u64::from_le_bytes([
                    header[8], header[9], header[10], header[11], header[12], header[13],
                    header[14], header[15],
                ]);
                if length > maximum_bytes {
                    return Err(HFSPlusError::unsupported(format!(
                        "compressed file exceeds read limit: {path}"
                    )));
                }
                let encoded_limit = maximum_bytes
                    .saturating_add(maximum_bytes / 8)
                    .saturating_add(65536);
                if record.resource_fork().logical_size > encoded_limit {
                    return Err(HFSPlusError::unsupported(format!(
                        "compressed fork exceeds read limit: {path}"
                    )));
                }
                let resource_fork = record.resource_fork();
                let volume = &mut self.volume;
                return decmpfs::decompress(&header, || {
                    volume.read_whole_fork(&resource_fork, id, 0xFF)
                });
            }
        }
        if record.data_fork().logical_size > maximum_bytes {
            return Err(HFSPlusError::unsupported(format!(
                "file exceeds read limit: {path}"
            )));
        }
        self.volume
            .read_whole_fork(&record.data_fork(), id, 0)
    }

    fn decmpfs_attribute(&mut self, file_id: u32) -> Result<Option<Vec<u8>>, HFSPlusError> {
        let name: Vec<u16> = ATTRIBUTE_NAME.encode_utf16().collect();
        let attributes = self.attributes()?;
        Ok(attributes
            .iter()
            .find(|attribute| attribute.file_id == file_id && attribute.name == name)
            .and_then(|attribute| attribute.inline_data()))
    }

    /// Removes an item (a folder with everything in it). Missing paths
    /// are ignored, as `rm -rf` would.
    pub fn remove(&mut self, path: &str) -> Result<(), HFSPlusError> {
        if let Some(index) = self.index_of(path) {
            self.remove_index(index)?;
        }
        Ok(())
    }

    /// Replaces a file's contents, stored uncompressed.
    /// Stores a compressed file's contents plainly. Hard links and files
    /// that aren't compressed (or aren't there) are left as they are.
    pub fn store_uncompressed(&mut self, path: &str) -> Result<(), HFSPlusError> {
        let Some(index) = self.index_of(path) else {
            return Ok(());
        };
        let record = &self.records[index];
        if !(record.is_file() && record.is_compressed() && !record.is_hard_link()) {
            return Ok(());
        }
        let bytes = self.contents(path)?;
        self.replace_contents(path, &bytes)
    }

    pub fn replace_contents(&mut self, path: &str, bytes: &[u8]) -> Result<(), HFSPlusError> {
        let index = match self.index_of(path) {
            Some(index)
                if self.records[index].is_file() && !self.records[index].is_hard_link() =>
            {
                index
            }
            _ => return Err(HFSPlusError::MissingPath(path.to_owned())),
        };
        let id = self.records[index].catalog_node_id();
        if self.records[index].is_compressed() {
            self.records[index].set_compressed(false);
            self.decompressed.insert(id);
            let decmpfs_name: Vec<u16> = ATTRIBUTE_NAME.encode_utf16().collect();
            let has_other_attributes = self
                .attributes()?
                .iter()
                .any(|attribute| attribute.file_id == id && attribute.name != decmpfs_name);
            if !has_other_attributes {
                let flags =
                    self.records[index].flags() & !HFSPlusCatalogRecord::HAS_ATTRIBUTES_FLAG;
                self.records[index].set_flags(flags);
            }
        }
        self.replaced_file_content.remove(&id);
        self.replaced_content.insert(id, bytes.to_vec());
        Ok(())
    }

    /// Rewrites a property list file, keeping its format (binary or XML).
    pub fn edit_property_list(
        &mut self,
        path: &str,
        edit: impl FnOnce(&mut PlistValue),
    ) -> Result<(), HFSPlusError> {
        let original = self.contents(path)?;
        let (mut value, format) = plist::parse(&original)
            .map_err(|error| HFSPlusError::corrupt(format!("{path}: {error}")))?;
        if !matches!(value, PlistValue::Dictionary(_)) {
            return Err(HFSPlusError::corrupt(format!(
                "{path} isn't a dictionary property list"
            )));
        }
        edit(&mut value);
        if !matches!(value, PlistValue::Dictionary(_)) {
            return Err(HFSPlusError::corrupt(format!(
                "{path} isn't a dictionary property list"
            )));
        }
        let data = plist::serialize_with_format(&value, format)
            .map_err(|error| HFSPlusError::corrupt(format!("{path}: {error}")))?;
        self.replace_contents(path, &data)
    }

    /// Adds (or replaces) a file, copying ownership, mode and dates from
    /// `template`, an existing file, unless `mode` overrides the
    /// permission bits.
    pub fn add_file(
        &mut self,
        path: &str,
        contents: &[u8],
        template: &str,
        mode: Option<u16>,
    ) -> Result<(), HFSPlusError> {
        if self.index_of(path).is_some() {
            return self.replace_contents(path, contents);
        }
        let mut parts = Self::components(path);
        let name = parts
            .pop()
            .ok_or_else(|| HFSPlusError::MissingPath(path.to_owned()))?;
        let parent_path = format!(
            "/{}",
            parts
                .iter()
                .map(|component| String::from_utf16_lossy(component))
                .collect::<Vec<_>>()
                .join("/")
        );
        let parent = match self.index_of(&parent_path) {
            Some(index) if self.records[index].is_folder() => index,
            _ => return Err(HFSPlusError::MissingPath(parent_path)),
        };
        let template_index = match self.index_of(template) {
            Some(index)
                if self.records[index].is_file() && !self.records[index].is_hard_link() =>
            {
                index
            }
            _ => return Err(HFSPlusError::MissingPath(template.to_owned())),
        };
        let id = self.next_catalog_id;
        self.next_catalog_id = self.next_catalog_id.wrapping_add(1);
        let mut data = self.records[template_index].data.clone();
        if data.len() < 80 {
            return Err(HFSPlusError::corrupt("short catalog record"));
        }
        // thread record exists; no attributes, no link chain
        put_be16(&mut data, 2, 0x0002);
        put_be32(&mut data, 8, id);
        data[40] = 0; // adminFlags
        data[41] = 0; // ownerFlags: not compressed
        if let Some(mode) = mode {
            let permission = (be16(&data, 42) & 0xF000) | (mode & 0x0FFF);
            put_be16(&mut data, 42, permission);
        }
        put_be32(&mut data, 44, 0); // bsdInfo.special
        for offset in 48..80 {
            data[offset] = 0; // Finder info
        }
        let parent_id = self.records[parent].catalog_node_id();
        self.insert(
            HFSPlusCatalogRecord {
                parent_id,
                name,
                data,
            },
            parent,
        );
        let new_index = self.records.len() - 1;
        let id = self.records[new_index].catalog_node_id();
        self.replaced_content.insert(id, contents.to_vec());
        Ok(())
    }

    /// Adds a folder (or updates an existing one's ownership and mode),
    /// its record modeled on its parent's.
    pub fn add_folder(
        &mut self,
        path: &str,
        owner: u32,
        group: u32,
        mode: u16,
    ) -> Result<(), HFSPlusError> {
        if let Some(existing) = self.index_of(path) {
            if !self.records[existing].is_folder() {
                return Err(HFSPlusError::unsupported(format!(
                    "{path} exists and isn't a folder"
                )));
            }
            self.set_ownership(existing, owner, group, mode);
            return Ok(());
        }
        let (parent, name) = self.parent_and_name(path)?;
        let id = self.next_catalog_id;
        self.next_catalog_id = self.next_catalog_id.wrapping_add(1);
        let mut data = self.records[parent].data.clone();
        if data.len() < 88 {
            return Err(HFSPlusError::corrupt("short catalog record"));
        }
        put_be32(&mut data, 4, 0); // valence
        put_be32(&mut data, 8, id);
        put_be32(&mut data, 84, 0); // folderCount
        let flags = be16(&data, 2) & HFSPlusCatalogRecord::HAS_FOLDER_COUNT_FLAG;
        put_be16(&mut data, 2, flags);
        for offset in 48..80 {
            data[offset] = 0; // Finder info
        }
        let parent_id = self.records[parent].catalog_node_id();
        self.insert(
            HFSPlusCatalogRecord {
                parent_id,
                name,
                data,
            },
            parent,
        );
        let new_index = self.records.len() - 1;
        self.set_ownership(new_index, owner, group, mode);
        Ok(())
    }

    /// Adds (or replaces) a file with explicit ownership and mode.
    pub fn add_file_with_owner(
        &mut self,
        path: &str,
        contents: &[u8],
        owner: u32,
        group: u32,
        mode: u16,
        template: &str,
    ) -> Result<(), HFSPlusError> {
        self.add_file(path, contents, template, None)?;
        let index = self
            .index_of(path)
            .ok_or_else(|| HFSPlusError::MissingPath(path.to_owned()))?;
        self.set_ownership(index, owner, group, mode);
        Ok(())
    }

    /// Adds a symbolic link: an HFS+ file of type 'slnk'/'rhap' whose data
    /// fork is the target path.
    pub fn add_symbolic_link(
        &mut self,
        path: &str,
        target: &str,
        owner: u32,
        group: u32,
        template: &str,
    ) -> Result<(), HFSPlusError> {
        self.add_file(path, target.as_bytes(), template, None)?;
        let index = self
            .index_of(path)
            .ok_or_else(|| HFSPlusError::MissingPath(path.to_owned()))?;
        if self.records[index].data.len() < 56 {
            return Err(HFSPlusError::corrupt("short catalog record"));
        }
        put_be32(&mut self.records[index].data, 48, 0x736C_6E6B); // 'slnk'
        put_be32(&mut self.records[index].data, 52, 0x7268_6170); // 'rhap'
        self.set_ownership(index, owner, group, 0o120755);
        Ok(())
    }

    fn set_ownership(&mut self, index: usize, owner: u32, group: u32, mode: u16) {
        let is_folder = self.records[index].is_folder();
        let data = &mut self.records[index].data;
        put_be32(data, 32, owner);
        put_be32(data, 36, group);
        let file_type = if is_folder {
            0o040000u16
        } else if mode & 0o170000 != 0 {
            mode & 0o170000
        } else {
            0o100000u16
        };
        put_be16(data, 42, file_type | (mode & 0o7777));
    }

    fn parent_and_name(&self, path: &str) -> Result<(usize, Vec<u16>), HFSPlusError> {
        let mut parts = Self::components(path);
        let name = parts
            .pop()
            .ok_or_else(|| HFSPlusError::MissingPath(path.to_owned()))?;
        let parent_path = format!(
            "/{}",
            parts
                .iter()
                .map(|component| String::from_utf16_lossy(component))
                .collect::<Vec<_>>()
                .join("/")
        );
        match self.index_of(&parent_path) {
            Some(parent) if self.records[parent].is_folder() => Ok((parent, name)),
            _ => Err(HFSPlusError::MissingPath(parent_path)),
        }
    }

    fn insert(&mut self, record: HFSPlusCatalogRecord, parent: usize) {
        let new_index = self.records.len();
        let id = record.catalog_node_id();
        let parent_id = record.parent_id;
        let is_folder = record.is_folder();
        self.records.push(record);
        self.index_by_id.insert(id, new_index);
        self.children_by_parent
            .entry(parent_id)
            .or_default()
            .push(new_index);
        let valence = self.records[parent].valence().saturating_add(1);
        self.records[parent].set_valence(valence);
        if is_folder
            && self.records[parent].flags() & HFSPlusCatalogRecord::HAS_FOLDER_COUNT_FLAG != 0
        {
            let folder_count = self.records[parent].folder_count().saturating_add(1);
            self.records[parent].set_folder_count(folder_count);
        }
    }

    fn remove_index(&mut self, index: usize) -> Result<(), HFSPlusError> {
        let record = self.records[index].clone();
        if record.catalog_node_id() == ROOT_FOLDER_ID {
            return Err(HFSPlusError::unsupported("removing the root folder"));
        }
        if record.is_hard_link() {
            return Err(HFSPlusError::unsupported(format!(
                "removing hard link {}",
                String::from_utf16_lossy(&record.name)
            )));
        }
        self.remove_subtree(index);
        if let Some(parent) = self.index_by_id.get(&record.parent_id).copied() {
            let valence = self.records[parent].valence().saturating_sub(1);
            self.records[parent].set_valence(valence);
            if record.is_folder()
                && self.records[parent].flags() & HFSPlusCatalogRecord::HAS_FOLDER_COUNT_FLAG != 0
            {
                let folder_count = self.records[parent].folder_count().saturating_sub(1);
                self.records[parent].set_folder_count(folder_count);
            }
        }
        Ok(())
    }

    fn remove_subtree(&mut self, index: usize) {
        self.removed.insert(index);
        let id = self.records[index].catalog_node_id();
        if self.records[index].is_folder() {
            let children = self
                .children_by_parent
                .get(&id)
                .cloned()
                .unwrap_or_default();
            for child in children {
                if !self.removed.contains(&child) {
                    self.remove_subtree(child);
                }
            }
        }
    }

    /// Writes the volume journaled, with a `size`-byte journal in its own
    /// `/.journal` (and `/.journal_info_block`), made if they aren't there:
    /// after a sudden power-off the kernel replays the journal, rather
    /// than fsck checking the whole volume.
    pub fn journal(&mut self, size: u64) -> Result<(), HFSPlusError> {
        let files = [
            ("/.journal_info_block", self.volume.block_size as u64),
            ("/.journal", size),
        ];
        let mut ids: Vec<u32> = Vec::new();
        for (path, length) in files {
            let count = usize::try_from(length)
                .map_err(|_| HFSPlusError::unsupported("journal too large"))?;
            let zeros = vec![0u8; count];
            if self.index_of(path).is_some() {
                self.replace_contents(path, &zeros)?;
            } else {
                self.add_file_with_owner(path, &zeros, 0, 0, 0o400, "/private/etc/fstab")?;
            }
            let index = self
                .index_of(path)
                .ok_or_else(|| HFSPlusError::MissingPath(path.to_owned()))?;
            ids.push(self.records[index].catalog_node_id());
        }
        self.journal_files = Some((ids[0], ids[1]));
        Ok(())
    }

    /// Writes the edited volume with `free_space` bytes free (journaled
    /// after `journal`).
    pub fn write(
        &mut self,
        to: &Path,
        free_space: u64,
        maximum_volume_bytes: Option<u64>,
        progress: impl FnMut(Progress),
    ) -> Result<(), HFSPlusError> {
        let mut removed_ids: HashSet<u32> = HashSet::new();
        let mut catalog: Vec<HFSPlusCatalogRecord> = Vec::new();
        let mut content: HashMap<u32, ForkContents> = HashMap::new();
        for index in 0..self.records.len() {
            if self.records[index].is_thread() {
                continue;
            }
            if self.removed.contains(&index) {
                removed_ids.insert(self.records[index].catalog_node_id());
                continue;
            }
            let record = self.records[index].clone();
            catalog.push(record.clone());
            catalog.push(HFSPlusCatalogRecord::thread_for(&record));
            if !record.is_file() {
                continue;
            }
            let id = record.catalog_node_id();
            let data = if let Some((path, length)) = self.replaced_file_content.get(&id) {
                Some(HFSPlusForkContent::File {
                    path: path.clone(),
                    length: *length,
                })
            } else if let Some(bytes) = self.replaced_content.get(&id) {
                Some(HFSPlusForkContent::Bytes(bytes.clone()))
            } else if record.data_fork().logical_size > 0 {
                Some(HFSPlusForkContent::SourceFork {
                    fork: record.data_fork(),
                    file_id: id,
                    fork_type: 0,
                })
            } else {
                None
            };
            let resource = if record.resource_fork().logical_size > 0
                && !self.decompressed.contains(&id)
            {
                Some(HFSPlusForkContent::SourceFork {
                    fork: record.resource_fork(),
                    file_id: id,
                    fork_type: 0xFF,
                })
            } else {
                None
            };
            content.insert(id, ForkContents { data, resource });
        }
        catalog.sort_by(|a, b| {
            a.parent_id
                .cmp(&b.parent_id)
                .then_with(|| a.name.cmp(&b.name))
        });
        let decmpfs_name: Vec<u16> = ATTRIBUTE_NAME.encode_utf16().collect();
        let attributes_snapshot = self.attributes()?;
        let mut kept_attributes: Vec<HFSPlusAttributeRecord> = attributes_snapshot
            .into_iter()
            .filter(|attribute| {
                !removed_ids.contains(&attribute.file_id)
                    && !(self.decompressed.contains(&attribute.file_id)
                        && attribute.name == decmpfs_name)
            })
            .collect();
        if let Some(external) = kept_attributes
            .iter()
            .find(|attribute| attribute.record_type() != HFSPlusAttributeRecord::INLINE_DATA_TYPE)
        {
            return Err(HFSPlusError::unsupported(format!(
                "extended attribute stored out of line (type 0x{:x}) on file {}",
                external.record_type(),
                external.file_id
            )));
        }
        kept_attributes.sort_by(|a, b| {
            a.file_id
                .cmp(&b.file_id)
                .then_with(|| a.name.cmp(&b.name))
                .then_with(|| a.start_block.cmp(&b.start_block))
        });
        let next_catalog_id = self.next_catalog_id;
        let journal_files = self.journal_files;
        let mut writer = HFSPlusVolumeWriter::new(&mut self.volume);
        writer.write(
            catalog,
            &kept_attributes,
            &content,
            next_catalog_id,
            free_space,
            maximum_volume_bytes,
            journal_files,
            to,
            progress,
        )
    }
}

// ---------------------------------------------------------------------------
// Patch sites and recipe helpers
// ---------------------------------------------------------------------------

/// A byte patch: `original` bytes at `offset` replaced by `patched` bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PatchSite {
    pub offset: usize,
    pub original: &'static [u8],
    pub patched: &'static [u8],
}

pub const LOCKDOWND_SHOULD_HACTIVATE: PatchSite = PatchSite {
    offset: 0x1_BD40,
    original: &[0x00, 0xF0, 0xE8, 0xF8, 0x02, 0x46, 0x49, 0xF6],
    patched: &[0x00, 0xF0, 0xE8, 0xF8, 0x01, 0x22, 0x49, 0xF6],
};

pub const LOCKDOWND_IOS5_ACTIVATION: PatchSite = PatchSite {
    offset: 0xB932,
    original: &[0xFF, 0xF7, 0x33, 0xFE, 0x68, 0xB1, 0x4F, 0xF6],
    patched: &[0xFF, 0xF7, 0x33, 0xFE, 0x00, 0xBF, 0x4F, 0xF6],
};

pub const LOCKDOWND_IOS3_ACTIVATION: PatchSite = PatchSite {
    offset: 0x6568,
    original: &[0x00, 0x2C, 0x32, 0xD0, 0x66, 0x48, 0x6E, 0x49],
    patched: &[0x00, 0x2C, 0x00, 0xBF, 0x66, 0x48, 0x6E, 0x49],
};

pub const SPRING_BOARD_OPERATOR_NAME: PatchSite = PatchSite {
    offset: 0x5_401E,
    original: &[
        0x40, 0xF2, 0x3A, 0x20, 0xC0, 0xF2, 0x1C, 0x00, 0x78, 0x44, 0x00, 0x68, 0x00, 0x68,
        0xBE, 0xF1, 0xF6, 0xEC,
    ],
    patched: &[
        0x00, 0x20, 0x4E, 0xF6, 0xCC, 0x71, 0xC0, 0xF2, 0x1B, 0x01, 0x79, 0x44, 0x00, 0x22,
        0xBE, 0xF1, 0xC2, 0xEF,
    ],
};

pub const SPRING_BOARD_OPERATOR_STRING: PatchSite = PatchSite {
    offset: 0x21_2FF8,
    original: &[0; 8],
    patched: &[b's', b'q', b'm', b'r', b'a', b'k', 0, 0],
};

pub const SPRING_BOARD_OPERATOR_NAME_IOS5: PatchSite = PatchSite {
    offset: 0x5_0498,
    original: &[
        0x4D, 0xF2, 0xE4, 0x60, 0xC0, 0xF2, 0x1B, 0x00, 0x78, 0x44, 0x00, 0x68, 0x00, 0x68,
        0xBB, 0xF1, 0xDE, 0xE9,
    ],
    patched: &[
        0x00, 0x20, 0x42, 0xF6, 0x3E, 0x01, 0xCF, 0xF6, 0xFB, 0x71, 0x79, 0x44, 0x00, 0x22,
        0xBB, 0xF1, 0x2C, 0xE8,
    ],
};

pub const SPRING_BOARD_OPERATOR_STRING_IOS5: PatchSite = PatchSite {
    offset: 0x2CE4,
    original: &[0; 9],
    patched: &[b'B', b'r', b'i', b'g', b'h', b't', b'o', b'n', 0],
};

pub const SPRING_BOARD_DESKTOP_OPERATOR_NAME: PatchSite = PatchSite {
    offset: SPRING_BOARD_OPERATOR_NAME.offset,
    original: SPRING_BOARD_OPERATOR_NAME.original,
    patched: &[
        0x00, 0x20, 0x4E, 0xF6, 0xB8, 0x41, 0xCF, 0xF6, 0xFA, 0x71, 0x79, 0x44, 0x00, 0x22,
        0xBE, 0xF1, 0xC2, 0xEF,
    ],
};

pub const SPRING_BOARD_DESKTOP_OPERATOR_STRING: PatchSite = PatchSite {
    offset: 0x2CE4,
    original: &[0; 9],
    patched: &[b'B', b'r', b'i', b'g', b'h', b't', b'o', b'n', 0],
};

const DEFAULT_STATUS_BAR_NAME: &str = "Brighton";

const DISK_EDITOR_SPRINGBOARD_PREFERENCES: &str =
    "/private/var/mobile/Library/Preferences/com.apple.springboard.plist";
const DISK_EDITOR_CARRIER_KEY: &str = "SBFakeCarrier";

const IOS5_NETWORK_DAEMON_PATH: &str = "/usr/libexec/brighton_netd";
const IOS5_NETWORK_DRIVER_PATH: &str = "/usr/lib/libbrighton_wifi.dylib";
const IOS5_NETWORK_JOB_PATH: &str = "/System/Library/LaunchDaemons/dev.brighton.netd.plist";

const APPLICATION_REGISTRATION_PATH: &str =
    "/private/var/mobile/Library/Caches/com.apple.mobile.installation.plist";

fn plist_dictionary(entries: Vec<(&str, PlistValue)>) -> PlistValue {
    let map = entries
        .into_iter()
        .map(|(key, value)| (key.to_owned(), value))
        .collect::<BTreeMap<_, _>>();
    PlistValue::Dictionary(map)
}

fn binary_plist(entries: Vec<(&str, PlistValue)>) -> Result<Vec<u8>, HFSPlusError> {
    plist::serialize(&plist_dictionary(entries))
        .map_err(|error| HFSPlusError::corrupt(format!("property list: {error}")))
}

fn update_page_hashes(binary: &mut [u8]) -> Result<(), HFSPlusError> {
    code_directory::update_page_hashes(binary)
        .map_err(|error| HFSPlusError::unsupported(format!("code signature: {error}")))
}

fn parse_property_list(bytes: &[u8], what: &str) -> Result<PlistValue, HFSPlusError> {
    plist::parse(bytes)
        .map(|(value, _)| value)
        .map_err(|error| HFSPlusError::corrupt(format!("{what}: {error}")))
}

// --- BrightonIOS5Network ----------------------------------------------------

fn ios5_network_word(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes([
        bytes[offset],
        bytes[offset + 1],
        bytes[offset + 2],
        bytes[offset + 3],
    ])
}

fn validate_ios5_network_tool(bytes: &[u8], library: bool) -> Result<(), HFSPlusError> {
    if !(128..=1_048_576).contains(&bytes.len()) {
        return Err(HFSPlusError::corrupt("ios 5 network tool size"));
    }
    let word = |offset: usize| ios5_network_word(bytes, offset);
    if word(0) != 0xFEED_FACE
        || word(4) != 12
        || word(8) & 0x00FF_FFFF != 9
        || word(12) != if library { 6 } else { 2 }
        || word(16) > 128
        || word(20) > u32::try_from(bytes.len() - 28).unwrap_or(u32::MAX)
    {
        return Err(HFSPlusError::corrupt(
            "ios 5 network tool architecture",
        ));
    }
    let end = 28usize + word(20) as usize;
    let mut offset = 28usize;
    let mut entry = library;
    let mut deployment = false;
    let mut signed = false;
    for _ in 0..word(16) {
        if end < 8 || offset > end - 8 {
            return Err(HFSPlusError::corrupt("ios 5 network load command"));
        }
        let command = word(offset);
        let size = word(offset + 4) as usize;
        if size < 8 || size % 4 != 0 || size > end - offset {
            return Err(HFSPlusError::corrupt(
                "ios 5 network load command size",
            ));
        }
        if command == 0x8000_0028 {
            return Err(HFSPlusError::unsupported("ios 5 dyld cannot read LC_MAIN"));
        }
        if command == 5 {
            entry = true;
        }
        if command == 0x25 {
            if size < 16 || word(offset + 8) < 0x0005_0000 || word(offset + 8) > 0x0005_0100 {
                return Err(HFSPlusError::unsupported(
                    "network tool requires a newer ios",
                ));
            }
            deployment = true;
        }
        if command == 0x1D {
            let dataoff = word(offset + 8);
            let datasize = word(offset + 12);
            let length = u32::try_from(bytes.len()).unwrap_or(u32::MAX);
            if size < 16
                || dataoff > length
                || datasize > length - dataoff
                || datasize < 12
            {
                return Err(HFSPlusError::corrupt(
                    "ios 5 network signature bounds",
                ));
            }
            signed = true;
        }
        offset += size;
    }
    if offset != end || !entry || !deployment || !signed {
        return Err(HFSPlusError::corrupt("ios 5 network tool metadata"));
    }
    Ok(())
}

fn install_ios5_network(
    builder: &mut RootFilesystemBuilder,
    network_daemon: &[u8],
    wifi_driver: &[u8],
) -> Result<(), HFSPlusError> {
    validate_ios5_network_tool(network_daemon, false)?;
    validate_ios5_network_tool(wifi_driver, true)?;
    builder.install_file(
        IOS5_NETWORK_DAEMON_PATH,
        network_daemon,
        0,
        0,
        0o755,
    )?;
    builder.install_file(
        IOS5_NETWORK_DRIVER_PATH,
        wifi_driver,
        0,
        0,
        0o755,
    )?;
    let job = binary_plist(vec![
        (
            "Label",
            PlistValue::String("dev.brighton.netd".to_owned()),
        ),
        (
            "ProgramArguments",
            PlistValue::Array(vec![PlistValue::String(
                IOS5_NETWORK_DAEMON_PATH.to_owned(),
            )]),
        ),
        ("RunAtLoad", PlistValue::Bool(true)),
        ("KeepAlive", PlistValue::Bool(true)),
        (
            "StandardErrorPath",
            PlistValue::String("/var/log/brighton-netd.log".to_owned()),
        ),
    ])?;
    builder.install_file(IOS5_NETWORK_JOB_PATH, &job, 0, 0, 0o644)
}

// --- BrightonApplicationRegistration ---------------------------------------

fn application_registration_update(
    builder: &mut RootFilesystemBuilder,
) -> Result<bool, HFSPlusError> {
    let mut cache: BTreeMap<String, PlistValue> = BTreeMap::new();
    if builder.contains(APPLICATION_REGISTRATION_PATH) {
        let bytes = builder
            .contents_with_limit(APPLICATION_REGISTRATION_PATH, 16 << 20)?;
        let value = parse_property_list(&bytes, "mobile installation cache")?;
        cache = match value {
            PlistValue::Dictionary(values) => values,
            _ => return Err(HFSPlusError::corrupt("mobile installation cache")),
        };
    }
    let previous = cache.clone();
    if cache
        .get("System")
        .map_or(false, |value| !matches!(value, PlistValue::Dictionary(_)))
        || cache
            .get("User")
            .map_or(false, |value| !matches!(value, PlistValue::Dictionary(_)))
    {
        return Err(HFSPlusError::corrupt(
            "mobile installation cache sections",
        ));
    }
    let mut system = match cache.get("System") {
        Some(PlistValue::Dictionary(values)) => values.clone(),
        _ => BTreeMap::new(),
    };
    let mut installed: HashSet<String> = HashSet::new();
    let applications = builder.children("/Applications")?;
    if applications.len() > 4096 {
        return Err(HFSPlusError::unsupported("too many application bundles"));
    }
    for (name, _) in &applications {
        if !name.ends_with(".app") {
            continue;
        }
        let bundle = format!("/Applications/{name}");
        let info_path = format!("{bundle}/Info.plist");
        if !builder.contains(&info_path) {
            continue;
        }
        let info_bytes = builder.contents_with_limit(&info_path, 4 << 20)?;
        let info = match plist::parse(&info_bytes) {
            Ok((PlistValue::Dictionary(values), _)) => values,
            _ => {
                return Err(HFSPlusError::corrupt(format!(
                    "application Info.plist: {bundle}"
                )))
            }
        };
        let identifier = match info.get("CFBundleIdentifier") {
            Some(PlistValue::String(identifier))
                if !identifier.is_empty() && identifier.len() <= 255 =>
            {
                identifier.clone()
            }
            _ => {
                return Err(HFSPlusError::corrupt(format!(
                    "application Info.plist: {bundle}"
                )))
            }
        };
        if !installed.insert(identifier.clone()) {
            return Err(HFSPlusError::corrupt(format!(
                "duplicate application identifier: {identifier}"
            )));
        }
        let mut entry = match system.get(&identifier) {
            Some(PlistValue::Dictionary(values)) => values.clone(),
            _ => BTreeMap::new(),
        };
        for (key, value) in info {
            entry.insert(key, value);
        }
        entry.insert("Path".to_owned(), PlistValue::String(bundle));
        entry.insert(
            "ApplicationType".to_owned(),
            PlistValue::String("System".to_owned()),
        );
        system.insert(identifier, PlistValue::Dictionary(entry));
    }
    let identifiers: Vec<String> = system.keys().cloned().collect();
    for identifier in identifiers {
        let remove = match system.get(&identifier) {
            Some(PlistValue::Dictionary(entry)) => match entry.get("Path") {
                Some(PlistValue::String(bundle)) if bundle.starts_with("/Applications/") => {
                    let rest = &bundle[14..];
                    let count = rest
                        .split('/')
                        .filter(|component| !component.is_empty())
                        .count();
                    count == 1 && !installed.contains(&identifier)
                }
                _ => false,
            },
            _ => false,
        };
        if remove {
            system.remove(&identifier);
        }
    }
    cache.insert("System".to_owned(), PlistValue::Dictionary(system));
    if !cache.contains_key("User") {
        cache.insert(
            "User".to_owned(),
            PlistValue::Dictionary(BTreeMap::new()),
        );
    }
    if !cache.contains_key("Metadata") {
        let version_path = "/System/Library/CoreServices/SystemVersion.plist";
        let bytes = builder.contents(version_path)?;
        let value = parse_property_list(&bytes, version_path)?;
        cache.insert("Metadata".to_owned(), value);
    }
    if cache == previous {
        return Ok(false);
    }
    let data = plist::serialize(&PlistValue::Dictionary(cache))
        .map_err(|error| HFSPlusError::corrupt(format!("installation cache: {error}")))?;
    builder.add_folder(
        "/private/var/mobile/Library/Caches",
        501,
        501,
        0o755,
    )?;
    builder.install_file(
        APPLICATION_REGISTRATION_PATH,
        &data,
        501,
        501,
        0o644,
    )?;
    Ok(true)
}

// --- UIKitArtwork -----------------------------------------------------------

fn uikit_word(bytes: &[u8], offset: usize) -> usize {
    u32::from_le_bytes([
        bytes[offset],
        bytes[offset + 1],
        bytes[offset + 2],
        bytes[offset + 3],
    ]) as usize
}

fn uikit_half(bytes: &[u8], offset: usize) -> usize {
    u16::from_le_bytes([bytes[offset], bytes[offset + 1]]) as usize
}

fn uikit_put(bytes: &mut [u8], offset: usize, value: usize, size: usize) {
    for index in 0..size {
        bytes[offset + index] = (value >> (8 * index)) as u8;
    }
}

fn uikit_tile(
    image_name: &str,
    path: &str,
    width: usize,
    height: usize,
    builder: &mut RootFilesystemBuilder,
) -> Result<(), HFSPlusError> {
    let mut bytes = builder.contents(path)?;
    if bytes.len() < 8 {
        return Err(HFSPlusError::corrupt(format!("malformed artwork: {path}")));
    }
    let count = uikit_word(&bytes, 0);
    let descriptors = uikit_word(&bytes, 4);
    let names_end = 8usize
        .checked_add(count.checked_mul(4).ok_or_else(|| {
            HFSPlusError::corrupt(format!("malformed artwork: {path}"))
        })?)
        .ok_or_else(|| HFSPlusError::corrupt(format!("malformed artwork: {path}")))?;
    let descriptors_end = descriptors
        .checked_add(count.checked_mul(12).ok_or_else(|| {
            HFSPlusError::corrupt(format!("malformed artwork: {path}"))
        })?)
        .ok_or_else(|| HFSPlusError::corrupt(format!("malformed artwork: {path}")))?;
    if count == 0 || names_end > bytes.len() || descriptors_end > bytes.len() {
        return Err(HFSPlusError::corrupt(format!("malformed artwork: {path}")));
    }
    let mut wanted = image_name.as_bytes().to_vec();
    wanted.push(0);
    for index in 0..count {
        let name_offset = uikit_word(&bytes, 8 + 4 * index);
        let name_end = match name_offset.checked_add(wanted.len()) {
            Some(end) if end <= bytes.len() => end,
            _ => continue,
        };
        if bytes[name_offset..name_end] != wanted {
            continue;
        }
        let descriptor = descriptors + 12 * index;
        let tile_width = uikit_half(&bytes, descriptor + 4);
        let tile_height = uikit_half(&bytes, descriptor + 6);
        let pixels = uikit_word(&bytes, descriptor + 8);
        let tile_bytes = tile_width.checked_mul(tile_height).and_then(|v| v.checked_mul(4));
        let pixels_end = tile_bytes.and_then(|v| pixels.checked_add(v));
        if tile_width == 0
            || tile_height == 0
            || width % tile_width != 0
            || height % tile_height != 0
            || width > 0xFFFF
            || height > 0xFFFF
            || pixels_end.map_or(true, |end| end > bytes.len())
        {
            return Err(HFSPlusError::corrupt(format!(
                "malformed artwork image: {image_name}"
            )));
        }
        let output_len = width
            .checked_mul(height)
            .and_then(|v| v.checked_mul(4))
            .ok_or_else(|| HFSPlusError::corrupt("artwork size"))?;
        let mut tiled = vec![0u8; output_len];
        for y in 0..height {
            for x in 0..width {
                let from = pixels + ((y % tile_height) * tile_width + x % tile_width) * 4;
                let to = (y * width + x) * 4;
                tiled[to..to + 4].copy_from_slice(&bytes[from..from + 4]);
            }
        }
        while bytes.len() % 16 != 0 {
            bytes.push(0);
        }
        let moved = bytes.len();
        bytes.extend_from_slice(&tiled);
        uikit_put(&mut bytes, descriptor + 4, width, 2);
        uikit_put(&mut bytes, descriptor + 6, height, 2);
        uikit_put(&mut bytes, descriptor + 8, moved, 4);
        builder.replace_contents(path, &bytes)?;
        return Ok(());
    }
    Err(HFSPlusError::corrupt(format!(
        "missing artwork image: {image_name}"
    )))
}

// --- status bar patch helpers ----------------------------------------------

fn slice_equals(board: &[u8], offset: usize, expected: &[u8]) -> bool {
    offset
        .checked_add(expected.len())
        .map_or(false, |end| end <= board.len())
        && board[offset..offset + expected.len()] == *expected
}

fn valid_status_bar_slot(bytes: &[u8]) -> bool {
    let Some(terminator) = bytes.iter().position(|&byte| byte == 0) else {
        return false;
    };
    if terminator == 0 {
        return false;
    }
    bytes[..terminator]
        .iter()
        .all(|&byte| (0x20..=0x7E).contains(&byte))
        && bytes[terminator..].iter().all(|&byte| byte == 0)
}

fn status_bar_sites(spring_board: &[u8]) -> Option<[PatchSite; 2]> {
    let pairs = [
        [SPRING_BOARD_OPERATOR_NAME, SPRING_BOARD_OPERATOR_STRING],
        [
            SPRING_BOARD_OPERATOR_NAME_IOS5,
            SPRING_BOARD_OPERATOR_STRING_IOS5,
        ],
        [
            SPRING_BOARD_DESKTOP_OPERATOR_NAME,
            SPRING_BOARD_DESKTOP_OPERATOR_STRING,
        ],
    ];
    for sites in pairs {
        let originals = sites
            .iter()
            .all(|site| slice_equals(spring_board, site.offset, site.original));
        let code = sites[0];
        let text = sites[1];
        let code_end = code.offset + code.patched.len();
        let text_end = text.offset + text.patched.len();
        let patched = spring_board.len() >= code_end.max(text_end)
            && slice_equals(spring_board, code.offset, code.patched)
            && slice_equals(spring_board, text.offset, text.patched)
            && valid_status_bar_slot(&spring_board[text.offset..text_end]);
        if originals || patched {
            return Some(sites);
        }
    }
    None
}

fn write_patch(
    spring_board: &mut [u8],
    offset: usize,
    bytes: &[u8],
) -> Result<(), HFSPlusError> {
    let end = offset
        .checked_add(bytes.len())
        .ok_or_else(|| HFSPlusError::corrupt("SpringBoard status bar sites"))?;
    let target = spring_board
        .get_mut(offset..end)
        .ok_or_else(|| HFSPlusError::corrupt("SpringBoard status bar sites"))?;
    target.copy_from_slice(bytes);
    Ok(())
}

fn apply_desktop_status_bar_name_binary(
    builder: &mut RootFilesystemBuilder,
    original: &[u8],
) -> Result<bool, HFSPlusError> {
    let mut binary = original.to_vec();
    let code = SPRING_BOARD_DESKTOP_OPERATOR_NAME;
    let text = SPRING_BOARD_DESKTOP_OPERATOR_STRING;
    let code_range = code.offset..code.offset + code.patched.len();
    let text_range = text.offset..text.offset + text.patched.len();
    let old = SPRING_BOARD_OPERATOR_STRING;
    let old_range = old.offset..old.offset + old.patched.len();
    let required = old_range
        .end
        .max(code_range.end)
        .max(text_range.end);
    if binary.len() < required {
        return Err(HFSPlusError::corrupt("SpringBoard status bar sites"));
    }
    if binary[code_range.clone()] == *code.patched {
        if binary[text_range.clone()] == *text.patched {
            return Ok(false);
        }
        if !valid_status_bar_slot(&binary[text_range.clone()]) {
            return Err(HFSPlusError::corrupt("SpringBoard status bar string"));
        }
    } else {
        let valid = binary[text_range.clone()] == *text.original
            && ((binary[code_range.clone()] == *code.original
                && binary[old_range.clone()] == *old.original)
                || (binary[code_range.clone()] == *SPRING_BOARD_OPERATOR_NAME.patched
                    && valid_status_bar_slot(&binary[old_range.clone()])));
        if !valid {
            return Err(HFSPlusError::corrupt(
                "SpringBoard does not match the 10B500 status bar sites",
            ));
        }
        binary[old_range].copy_from_slice(old.original);
    }
    binary[code_range].copy_from_slice(code.patched);
    binary[text_range].copy_from_slice(text.patched);
    update_page_hashes(&mut binary)?;
    builder.replace_contents(RootFilesystemRecipe::SPRING_BOARD_PATH, &binary)?;
    Ok(true)
}

fn install_boot_logo(
    logo: &[u8],
    builder: &mut RootFilesystemBuilder,
) -> Result<(), HFSPlusError> {
    for path in ["/usr/standalone", "/usr/standalone/firmware"] {
        if builder.index_of(path).is_none() {
            builder.add_folder(path, 0, 0, 0o755)?;
        }
    }
    builder.add_file_with_owner(
        boot_logo::PATH,
        logo,
        0,
        0,
        0o644,
        "/private/etc/fstab",
    )
}

/// The changes Brighton makes to iOS 6.1.6's root filesystem so it can boot
/// from a RAM disk in the emulator, the same set `prepare_rootfs.sh`
/// applies on a Mac.
pub struct RootFilesystemRecipe;

impl RootFilesystemRecipe {
    /// A stock 9B206 root fills a 1 GiB disk and leaves 53 MiB, less than
    /// Cydia takes. The three Shogakukan Japanese dictionaries and their
    /// thesaurus hold 81 MiB that nothing outside the Dictionary lookup uses.
    pub const IPAD_SPARE_DICTIONARIES: [&'static str; 3] = [
        "Shogakukan Daijisen.dictionary",
        "Shogakukan Ruigo Reikai Jiten.dictionary",
        "Shogakukan Progressive English-Japanese Japanese-English Dictionary.dictionary",
    ];

    /// Cydia's staged files (22 MiB), the packages dpkg unpacks on the first
    /// boot (30 MiB) and the 64 MiB `freeSpace` the ios writes into.
    pub const CYDIA_IOS5_ROOM: u64 = 128 << 20;

    /// Frees the room the ipad's Cydia needs on a disk of `capacity` bytes.
    /// Returns false when the disk has the room already, or when the
    /// dictionaries are gone.
    pub fn make_room_for_cydia_ios5(
        builder: &mut RootFilesystemBuilder,
        capacity: u64,
    ) -> Result<bool, HFSPlusError> {
        if capacity >= builder.volume_used_bytes().saturating_add(Self::CYDIA_IOS5_ROOM) {
            return Ok(false);
        }
        let mut removed = false;
        for name in Self::IPAD_SPARE_DICTIONARIES {
            let path = format!("/Library/Dictionaries/{name}");
            if !builder.contains(&path) {
                continue;
            }
            builder.remove(&path)?;
            removed = true;
        }
        Ok(removed)
    }

    /// Bumped whenever the edits change, so prepared images are rebuilt.
    pub const VERSION: u32 = 21;
    pub const BACKBOARD_PATH: &'static str =
        "/System/Library/LaunchDaemons/com.apple.backboardd.plist";
    /// Room left for the ios to write into (logs, caches, preferences).
    pub const FREE_SPACE: u64 = 64 << 20;

    pub fn install_ios3_services(
        builder: &mut RootFilesystemBuilder,
        network_daemon: Option<&[u8]>,
    ) -> Result<bool, HFSPlusError> {
        let mut files: Vec<(String, Vec<u8>, u16)> = vec![
            (
                "/usr/libexec/brighton_syncd".to_owned(),
                brighton_ios3_resources::syncd().to_vec(),
                0o755,
            ),
            (
                "/System/Library/LaunchDaemons/com.brighton.syncd.plist".to_owned(),
                binary_plist(vec![
                    (
                        "Label",
                        PlistValue::String("com.brighton.syncd".to_owned()),
                    ),
                    (
                        "ProgramArguments",
                        PlistValue::Array(vec![PlistValue::String(
                            "/usr/libexec/brighton_syncd".to_owned(),
                        )]),
                    ),
                    ("RunAtLoad", PlistValue::Bool(true)),
                    ("KeepAlive", PlistValue::Bool(true)),
                ])?,
                0o644,
            ),
        ];
        if let Some(network_daemon) = network_daemon {
            files.push((
                IOS5_NETWORK_DAEMON_PATH.to_owned(),
                network_daemon.to_vec(),
                0o755,
            ));
            files.push((
                IOS5_NETWORK_JOB_PATH.to_owned(),
                binary_plist(vec![
                    (
                        "Label",
                        PlistValue::String("dev.brighton.netd".to_owned()),
                    ),
                    (
                        "ProgramArguments",
                        PlistValue::Array(vec![PlistValue::String(
                            IOS5_NETWORK_DAEMON_PATH.to_owned(),
                        )]),
                    ),
                    ("RunAtLoad", PlistValue::Bool(true)),
                    ("KeepAlive", PlistValue::Bool(true)),
                    (
                        "StandardErrorPath",
                        PlistValue::String("/var/log/brighton-netd.log".to_owned()),
                    ),
                ])?,
                0o644,
            ));
        }
        let mut changed = false;
        for (path, contents, mode) in files {
            if builder.contains(&path) {
                let previous = builder.contents(&path)?;
                if previous == contents {
                    continue;
                }
                if path.ends_with(".plist") {
                    let saved = plist::parse(&previous).ok().map(|(value, _)| value);
                    let expected = plist::parse(&contents).ok().map(|(value, _)| value);
                    if let (Some(saved), Some(expected)) = (saved, expected) {
                        if saved == expected {
                            continue;
                        }
                    }
                }
            }
            builder.install_file(&path, &contents, 0, 0, mode)?;
            changed = true;
        }
        Ok(changed)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn apply_ios3(
        builder: &mut RootFilesystemBuilder,
        boot_logo: &[u8],
        network_daemon: Option<&[u8]>,
        boot_read_files: &[String],
        interface_artwork: bool,
        status_bar_name: bool,
    ) -> Result<(), HFSPlusError> {
        // 7C145 has no journal implementation, a journaled root fails its writable remount
        for path in ["/.journal", "/.journal_info_block"] {
            if builder.contains(path) {
                builder.remove(path)?;
            }
        }
        builder.replace_contents(
            "/private/etc/fstab",
            b"/dev/md0 / hfs rw 0 1\n",
        )?;
        // a fresh IPSW has no earlier user databases for DataMigrator to upgrade
        let preferences = "/private/var/mobile/Library/Preferences/";
        let mut spring_board_preferences = vec![(
            "SBLastSystemVersion",
            PlistValue::String("7C145".to_owned()),
        )];
        if status_bar_name {
            spring_board_preferences.push((
                DISK_EDITOR_CARRIER_KEY,
                PlistValue::String(DEFAULT_STATUS_BAR_NAME.to_owned()),
            ));
        }
        builder.add_file(
            DISK_EDITOR_SPRINGBOARD_PREFERENCES,
            &binary_plist(spring_board_preferences)?,
            &format!("{preferences}.GlobalPreferences.plist"),
            None,
        )?;
        Self::apply_hactivation_with_site(builder, LOCKDOWND_IOS3_ACTIVATION, "7C145")?;
        Self::install_ios3_services(builder, network_daemon)?;
        Self::set_hardware_graphics(builder)?;
        install_boot_logo(boot_logo, builder)?;
        if interface_artwork {
            // 7C145 stores its artwork plainly but inflates localized resources when opening lists
            for bundle in [
                "/Applications/Preferences.app",
                "/System/Library/Frameworks/UIKit.framework",
                "/System/Library/PrivateFrameworks/Preferences.framework",
            ] {
                for (locale, _) in builder.children(bundle)? {
                    if !locale.ends_with(".lproj") {
                        continue;
                    }
                    let directory = format!("{bundle}/{locale}");
                    for (name, _) in builder.children(&directory)? {
                        if name.ends_with(".strings") || name.ends_with(".plist") {
                            builder.store_uncompressed(&format!("{directory}/{name}"))?;
                        }
                    }
                }
            }
        }
        // 7C145 inflates every compressed file it reads, the boot reads some of them
        for path in boot_read_files {
            if builder.contains(path) {
                builder.store_uncompressed(path)?;
            }
        }
        Ok(())
    }

    /// iOS 5.1.1 (9B206) on the iPad: root on the RAM disk, and the system keybag a restore would have made.
    #[allow(clippy::too_many_arguments)]
    pub fn apply_ios5(
        builder: &mut RootFilesystemBuilder,
        keybag_bootstrap: &[u8],
        boot_logo: Option<&[u8]>,
        diagnostics: Option<&[u8]>,
        network_daemon: Option<&[u8]>,
        wifi_driver: Option<&[u8]>,
        boot_read_files: &[String],
        interface_artwork: bool,
        status_bar_name: bool,
    ) -> Result<(), HFSPlusError> {
        builder.journal(8 << 20)?;
        builder.replace_contents(
            "/private/etc/fstab",
            b"/dev/md0 / hfs rw 0 1\n",
        )?;
        // SpringBoard compares SBLastSystemVersion with the build...
        let preferences = "/private/var/mobile/Library/Preferences/";
        let template = format!("{preferences}.GlobalPreferences.plist");
        builder.add_file(
            &format!("{preferences}com.apple.springboard.plist"),
            &binary_plist(vec![(
                "SBLastSystemVersion",
                PlistValue::String("9B206".to_owned()),
            )])?,
            &template,
            None,
        )?;
        let setup_done = binary_plist(vec![
            ("SetupDone", PlistValue::Bool(true)),
            ("SetupFinishedAllSteps", PlistValue::Bool(true)),
            ("SetupVersion", PlistValue::Integer(3)),
        ])?;
        builder.add_file(
            &format!("{preferences}com.apple.purplebuddy.plist"),
            &setup_done,
            &template,
            None,
        )?;
        // Preferences.framework checks the current-host copy before showing Setup on iOS 5
        builder.add_folder(
            &format!("{preferences}ByHost"),
            501,
            501,
            0o755,
        )?;
        builder.add_file(
            &format!("{preferences}ByHost/com.apple.purplebuddy.plist"),
            &setup_done,
            &template,
            None,
        )?;
        builder.add_file(
            &format!("{preferences}com.apple.keyboard.plist"),
            &binary_plist(vec![("BuddySetupDone", PlistValue::Bool(true))])?,
            &template,
            None,
        )?;
        // the ios 5 image has no shell, so the probe records process and thread state
        if let Some(diagnostics) = diagnostics {
            builder.add_file(
                "/usr/libexec/brighton_diag",
                diagnostics,
                "/usr/libexec/keybagd",
                Some(0o755),
            )?;
            builder.add_file(
                "/System/Library/LaunchDaemons/dev.brighton.diag.plist",
                &binary_plist(vec![
                    ("Label", PlistValue::String("dev.brighton.diag".to_owned())),
                    (
                        "ProgramArguments",
                        PlistValue::Array(vec![PlistValue::String(
                            "/usr/libexec/brighton_diag".to_owned(),
                        )]),
                    ),
                    ("RunAtLoad", PlistValue::Bool(true)),
                    ("KeepAlive", PlistValue::Bool(true)),
                ])?,
                "/System/Library/LaunchDaemons/com.apple.mobile.keybagd.plist",
                None,
            )?;
        }
        // SpringBoard owns the iOS 5 render server, its GL calls use the host driver
        builder.edit_property_list(
            "/System/Library/LaunchDaemons/com.apple.SpringBoard.plist",
            |plist| {
                let mut environment = plist
                    .get("EnvironmentVariables")
                    .and_then(|value| value.as_dictionary())
                    .cloned()
                    .unwrap_or_default();
                environment.insert(
                    "CA_NO_ACCEL".to_owned(),
                    PlistValue::String("1".to_owned()),
                );
                environment.insert(
                    "CA_ENABLE_OGL".to_owned(),
                    PlistValue::String("1".to_owned()),
                );
                if let Some(dictionary) = plist.as_dictionary_mut() {
                    dictionary.insert(
                        "EnvironmentVariables".to_owned(),
                        PlistValue::Dictionary(environment),
                    );
                }
            },
        )?;
        if let (Some(network_daemon), Some(wifi_driver)) =
            (network_daemon, wifi_driver)
        {
            install_ios5_network(builder, network_daemon, wifi_driver)?;
        }
        if interface_artwork {
            // ios 5 artwork has no indexed header, remove HFS compression without changing its pixels
            for name in ["Shared.artwork", "Shared~ipad.artwork"] {
                builder.store_uncompressed(&format!(
                    "/System/Library/Frameworks/UIKit.framework/{name}"
                ))?;
            }
        }
        if status_bar_name {
            Self::apply_status_bar_name(builder)?;
        }
        // ios 6 keychains and application caches do not belong to the ios 5 disk and NOR pair
        for path in boot_read_files {
            if builder.contains(path) {
                builder.store_uncompressed(path)?;
            }
        }
        application_registration_update(builder)?;
        if let Some(boot_logo) = boot_logo {
            install_boot_logo(boot_logo, builder)?;
        }
        Self::apply_hactivation_with_site(builder, LOCKDOWND_IOS5_ACTIVATION, "9B206")?;
        // keybagd reboots without a system keybag, as on iOS 6.1.6
        builder.add_file(
            "/usr/libexec/keybag_bootstrap",
            keybag_bootstrap,
            "/usr/libexec/keybagd",
            Some(0o755),
        )?;
        builder.edit_property_list(
            "/System/Library/LaunchDaemons/com.apple.mobile.keybagd.plist",
            |plist| {
                if let Some(dictionary) = plist.as_dictionary_mut() {
                    dictionary.insert(
                        "ProgramArguments".to_owned(),
                        PlistValue::Array(vec![
                            PlistValue::String("/usr/libexec/keybag_bootstrap".to_owned()),
                            PlistValue::String("/usr/libexec/keybagd".to_owned()),
                            PlistValue::String("-t".to_owned()),
                            PlistValue::String("15".to_owned()),
                        ]),
                    );
                }
            },
        )?;
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    pub fn apply(
        builder: &mut RootFilesystemBuilder,
        keybag_bootstrap: &[u8],
        sync_daemon: Option<&[u8]>,
        network_daemon: Option<&[u8]>,
        boot_logo: Option<&[u8]>,
        first_boot_state: Option<&[u8]>,
        boot_read_files: &[String],
        interface_artwork: bool,
        status_bar_name: bool,
    ) -> Result<(), HFSPlusError> {
        builder.journal(8 << 20)?;
        // Root on the RAM disk, read-write.
        builder.replace_contents(
            "/private/etc/fstab",
            b"/dev/md0 / hfs rw 0 1\n",
        )?;
        // There's no SGX GPU: let the host GL driver answer CoreAnimation's context requests.
        builder.edit_property_list(Self::BACKBOARD_PATH, |plist| {
            let mut environment = plist
                .get("EnvironmentVariables")
                .and_then(|value| value.as_dictionary())
                .cloned()
                .unwrap_or_default();
            environment.insert(
                "CA_NO_ACCEL".to_owned(),
                PlistValue::String("1".to_owned()),
            );
            environment.insert(
                "CA_ENABLE_OGL".to_owned(),
                PlistValue::String("1".to_owned()),
            );
            if let Some(dictionary) = plist.as_dictionary_mut() {
                dictionary.insert(
                    "EnvironmentVariables".to_owned(),
                    PlistValue::Dictionary(environment),
                );
            }
        })?;
        // keybagd reboots into recovery without a system keybag...
        builder.add_file(
            "/usr/libexec/keybag_bootstrap",
            keybag_bootstrap,
            "/usr/libexec/keybagd",
            Some(0o755),
        )?;
        builder.edit_property_list(
            "/System/Library/LaunchDaemons/com.apple.mobile.keybagd.plist",
            |plist| {
                if let Some(dictionary) = plist.as_dictionary_mut() {
                    dictionary.insert(
                        "ProgramArguments".to_owned(),
                        PlistValue::Array(vec![
                            PlistValue::String("/usr/libexec/keybag_bootstrap".to_owned()),
                            PlistValue::String("/usr/libexec/keybagd".to_owned()),
                            PlistValue::String("-t".to_owned()),
                            PlistValue::String("15".to_owned()),
                        ]),
                    );
                }
            },
        )?;
        if let Some(sync_daemon) = sync_daemon {
            // brighton_syncd flushes the ios cache to the volume every few seconds
            builder.add_file(
                "/usr/libexec/brighton_syncd",
                sync_daemon,
                "/usr/libexec/keybagd",
                Some(0o755),
            )?;
            builder.add_file(
                "/System/Library/LaunchDaemons/com.brighton.syncd.plist",
                &binary_plist(vec![
                    (
                        "Label",
                        PlistValue::String("com.brighton.syncd".to_owned()),
                    ),
                    (
                        "ProgramArguments",
                        PlistValue::Array(vec![PlistValue::String(
                            "/usr/libexec/brighton_syncd".to_owned(),
                        )]),
                    ),
                    ("RunAtLoad", PlistValue::Bool(true)),
                    ("KeepAlive", PlistValue::Bool(true)),
                ])?,
                "/System/Library/LaunchDaemons/com.apple.mobile.keybagd.plist",
                None,
            )?;
        }
        // brighton_netd carries the ios ipv4 over uart2 to the host
        if let Some(network_daemon) = network_daemon {
            builder.add_file(
                "/usr/libexec/brighton_netd",
                network_daemon,
                "/usr/libexec/keybagd",
                Some(0o755),
            )?;
            builder.add_file(
                "/System/Library/LaunchDaemons/dev.brighton.netd.plist",
                &binary_plist(vec![
                    (
                        "Label",
                        PlistValue::String("dev.brighton.netd".to_owned()),
                    ),
                    (
                        "ProgramArguments",
                        PlistValue::Array(vec![PlistValue::String(
                            "/usr/libexec/brighton_netd".to_owned(),
                        )]),
                    ),
                    ("RunAtLoad", PlistValue::Bool(true)),
                    ("KeepAlive", PlistValue::Bool(true)),
                ])?,
                "/System/Library/LaunchDaemons/com.apple.mobile.keybagd.plist",
                None,
            )?;
        }
        // the firmware's own encrypted boot logo, for the boot screen iBoot would draw
        if let Some(boot_logo) = boot_logo {
            install_boot_logo(boot_logo, builder)?;
        }
        // first-boot state a restored device already has: data migration done and Setup Assistant finished
        let preferences = "/private/var/mobile/Library/Preferences/";
        let template = format!("{preferences}.GlobalPreferences.plist");
        builder.add_file(
            &format!("{preferences}com.apple.backboardd.plist"),
            &binary_plist(vec![(
                "BKDataMigratorLastSystemVersion",
                PlistValue::String("10B500".to_owned()),
            )])?,
            &template,
            None,
        )?;
        let setup_done = binary_plist(vec![
            ("SetupDone", PlistValue::Bool(true)),
            ("SetupFinishedAllSteps", PlistValue::Bool(true)),
            ("SetupVersion", PlistValue::Integer(3)),
        ])?;
        builder.add_file(
            &format!("{preferences}com.apple.purplebuddy.plist"),
            &setup_done,
            &template,
            None,
        )?;
        builder.add_folder(
            &format!("{preferences}ByHost"),
            501,
            501,
            0o755,
        )?;
        builder.add_file(
            &format!("{preferences}ByHost/com.apple.purplebuddy.plist"),
            &setup_done,
            &template,
            None,
        )?;
        builder.add_file(
            &format!("{preferences}com.apple.keyboard.plist"),
            &binary_plist(vec![("BuddySetupDone", PlistValue::Bool(true))])?,
            &template,
            None,
        )?;
        Self::apply_hactivation(builder)?;
        if status_bar_name {
            Self::apply_status_bar_name(builder)?;
        }
        if let Some(first_boot_state) = first_boot_state {
            Self::apply_first_boot_state(first_boot_state, builder)?;
        }
        // Grouped table views fill their background with UITableViewTexture.png...
        if interface_artwork {
            uikit_tile(
                "UITableViewTexture.png",
                "/System/Library/Frameworks/UIKit.framework/Shared@2x.artwork",
                640,
                960,
                builder,
            )?;
        }
        // the files the ios reads while it boots, stored uncompressed
        for path in boot_read_files {
            builder.store_uncompressed(path)?;
        }
        Ok(())
    }

    /// Applies one-time first-boot state: a binary property list array of
    /// `path`, `kind` (folder, file, symlink), `mode`, `uid`, `gid`, and
    /// `data` or `target`, parents before children.
    pub fn apply_first_boot_state(
        plist_bytes: &[u8],
        builder: &mut RootFilesystemBuilder,
    ) -> Result<(), HFSPlusError> {
        let value = parse_property_list(plist_bytes, "first-boot state")?;
        let entries = match value {
            PlistValue::Array(entries) => entries,
            _ => {
                return Err(HFSPlusError::corrupt(
                    "first-boot state isn't an array of entries",
                ))
            }
        };
        let template = "/private/var/mobile/Library/Preferences/.GlobalPreferences.plist";
        for entry in entries {
            let PlistValue::Dictionary(entry) = entry else {
                continue;
            };
            let path = match entry.get("path") {
                Some(PlistValue::String(path)) => path,
                _ => continue,
            };
            let kind = match entry.get("kind") {
                Some(PlistValue::String(kind)) => kind,
                _ => continue,
            };
            let mode = match entry.get("mode") {
                Some(PlistValue::Integer(mode)) => *mode,
                _ => continue,
            };
            let uid = match entry.get("uid") {
                Some(PlistValue::Integer(uid)) => *uid,
                _ => continue,
            };
            let gid = match entry.get("gid") {
                Some(PlistValue::Integer(gid)) => *gid,
                _ => continue,
            };
            let mode = u16::try_from(mode)
                .map_err(|_| HFSPlusError::corrupt("first-boot state file mode"))?;
            let uid = u32::try_from(uid)
                .map_err(|_| HFSPlusError::corrupt("first-boot state uid"))?;
            let gid = u32::try_from(gid)
                .map_err(|_| HFSPlusError::corrupt("first-boot state gid"))?;
            match kind.as_str() {
                "folder" => builder.add_folder(path, uid, gid, mode)?,
                "file" => {
                    let data: &[u8] = entry
                        .get("data")
                        .and_then(|value| value.as_data())
                        .unwrap_or(&[]);
                    builder.add_file_with_owner(path, data, uid, gid, mode, template)?;
                }
                "symlink" => {
                    let target = entry
                        .get("target")
                        .and_then(|value| value.as_str())
                        .unwrap_or("");
                    builder.add_symbolic_link(path, target, uid, gid, template)?;
                }
                _ => continue,
            }
        }
        Ok(())
    }

    /// Returns false when the image already carries the patch.
    pub fn apply_hactivation(
        builder: &mut RootFilesystemBuilder,
    ) -> Result<bool, HFSPlusError> {
        Self::apply_hactivation_with_site(builder, LOCKDOWND_SHOULD_HACTIVATE, "10B500")
    }

    pub fn apply_hactivation_with_site(
        builder: &mut RootFilesystemBuilder,
        site: PatchSite,
        build: &str,
    ) -> Result<bool, HFSPlusError> {
        let path = "/usr/libexec/lockdownd";
        let mut lockdownd = builder.contents(path)?;
        let end = site
            .offset
            .checked_add(site.original.len())
            .ok_or_else(|| HFSPlusError::corrupt("lockdownd patch site"))?;
        if lockdownd.len() <= end {
            return Err(HFSPlusError::corrupt(format!(
                "lockdownd isn't the {build} build this expects"
            )));
        }
        let current = &lockdownd[site.offset..end];
        if current == site.patched {
            return Ok(false);
        }
        if current != site.original {
            return Err(HFSPlusError::corrupt(format!(
                "lockdownd isn't the {build} build this expects"
            )));
        }
        lockdownd[site.offset..end].copy_from_slice(site.patched);
        update_page_hashes(&mut lockdownd)?;
        builder.replace_contents(path, &lockdownd)?;
        Ok(true)
    }

    pub fn graphics_daemon(
        builder: &mut RootFilesystemBuilder,
    ) -> Result<Option<String>, HFSPlusError> {
        if builder.contains(Self::BACKBOARD_PATH) {
            return Ok(Some(Self::BACKBOARD_PATH.to_owned()));
        }
        let version_path = "/System/Library/CoreServices/SystemVersion.plist";
        let spring_board_job = "/System/Library/LaunchDaemons/com.apple.SpringBoard.plist";
        if !builder.contains(version_path) || !builder.contains(spring_board_job) {
            return Ok(None);
        }
        let bytes = builder.contents(version_path)?;
        let version = parse_property_list(&bytes, version_path)?;
        let build = match version.get("ProductBuildVersion") {
            Some(PlistValue::String(build)) => build.clone(),
            _ => return Ok(None),
        };
        if build == "7C145" || build == "9B206" {
            Ok(Some(spring_board_job.to_owned()))
        } else {
            Ok(None)
        }
    }

    pub fn hardware_graphics(
        builder: &mut RootFilesystemBuilder,
    ) -> Result<bool, HFSPlusError> {
        let Some(path) = Self::graphics_daemon(builder)? else {
            return Ok(true);
        };
        let bytes = builder.contents(&path)?;
        let plist = parse_property_list(&bytes, &path)?;
        let environment = plist
            .get("EnvironmentVariables")
            .and_then(|value| value.as_dictionary());
        let enabled = |key: &str| {
            environment
                .and_then(|values| values.get(key))
                .and_then(|value| value.as_str())
                == Some("1")
        };
        Ok(enabled("CA_ENABLE_OGL") && enabled("CA_NO_ACCEL"))
    }

    // older prepared disks predate the matching host compositor driver
    pub fn set_hardware_graphics(
        builder: &mut RootFilesystemBuilder,
    ) -> Result<(), HFSPlusError> {
        let Some(path) = Self::graphics_daemon(builder)? else {
            return Ok(());
        };
        builder.edit_property_list(&path, |plist| {
            let mut environment = plist
                .get("EnvironmentVariables")
                .and_then(|value| value.as_dictionary())
                .cloned()
                .unwrap_or_default();
            environment.insert(
                "CA_ENABLE_OGL".to_owned(),
                PlistValue::String("1".to_owned()),
            );
            environment.insert(
                "CA_NO_ACCEL".to_owned(),
                PlistValue::String("1".to_owned()),
            );
            if let Some(dictionary) = plist.as_dictionary_mut() {
                dictionary.insert(
                    "EnvironmentVariables".to_owned(),
                    PlistValue::Dictionary(environment),
                );
            }
        })
    }

    pub const SPRING_BOARD_PATH: &'static str =
        "/System/Library/CoreServices/SpringBoard.app/SpringBoard";

    /// Replaces SpringBoard's operator-name instruction and its inline string.
    pub fn set_status_bar_name(
        name: &str,
        spring_board: &mut Vec<u8>,
    ) -> Result<(), HFSPlusError> {
        let sites = status_bar_sites(spring_board)
            .ok_or_else(|| HFSPlusError::corrupt("SpringBoard status bar sites"))?;
        let bytes = name.as_bytes();
        let code = sites[0];
        let text = sites[1];
        if bytes.is_empty()
            || bytes.len() > 7
            || bytes.len() >= text.patched.len()
            || !bytes.iter().all(|&byte| (0x20..=0x7E).contains(&byte))
        {
            return Err(HFSPlusError::unsupported(
                "the status bar name needs 1 to 7 printable ASCII characters",
            ));
        }
        write_patch(spring_board, code.offset, code.patched)?;
        let text_end = text.offset + text.patched.len();
        if text_end > spring_board.len() {
            return Err(HFSPlusError::corrupt("SpringBoard status bar sites"));
        }
        let slot = &mut spring_board[text.offset..text_end];
        slot.fill(0);
        slot[..bytes.len()].copy_from_slice(bytes);
        Ok(())
    }

    /// Returns `Some(true)` when the SpringBoard's status bar name is patched,
    /// `Some(false)` when it matches a known original, and `None` when the
    /// patch sites are not recognized.
    pub fn status_bar_name(spring_board: &[u8]) -> Option<bool> {
        let sites = status_bar_sites(spring_board)?;
        let site = sites.first()?;
        Some(slice_equals(spring_board, site.offset, site.patched))
    }

    /// Returns false when the image already shows Brighton.
    pub fn apply_status_bar_name(
        builder: &mut RootFilesystemBuilder,
    ) -> Result<bool, HFSPlusError> {
        let spring_board = builder.contents(Self::SPRING_BOARD_PATH)?;
        let sites = status_bar_sites(&spring_board).ok_or_else(|| {
            HFSPlusError::corrupt("SpringBoard does not match 10B500 or 9B206")
        })?;
        if sites[0].offset == SPRING_BOARD_OPERATOR_NAME.offset {
            return apply_desktop_status_bar_name_binary(builder, &spring_board);
        }
        if sites.iter().all(|site| {
            slice_equals(&spring_board, site.offset, site.patched)
        }) {
            return Ok(false);
        }
        let mut spring_board = spring_board;
        for site in sites {
            write_patch(&mut spring_board, site.offset, site.patched)?;
        }
        update_page_hashes(&mut spring_board)?;
        builder.replace_contents(Self::SPRING_BOARD_PATH, &spring_board)?;
        Ok(true)
    }

    pub fn apply_desktop_status_bar_name(
        builder: &mut RootFilesystemBuilder,
    ) -> Result<bool, HFSPlusError> {
        let spring_board = builder.contents(Self::SPRING_BOARD_PATH)?;
        apply_desktop_status_bar_name_binary(builder, &spring_board)
    }

    pub fn apply_ios3_status_bar_name(
        builder: &mut RootFilesystemBuilder,
    ) -> Result<bool, HFSPlusError> {
        let path = DISK_EDITOR_SPRINGBOARD_PREFERENCES;
        if builder.contains(path) {
            let bytes = builder.contents(path)?;
            let plist = parse_property_list(&bytes, path)?;
            if plist
                .get(DISK_EDITOR_CARRIER_KEY)
                .and_then(|value| value.as_str())
                == Some(DEFAULT_STATUS_BAR_NAME)
            {
                return Ok(false);
            }
            builder.edit_property_list(path, |plist| {
                if let Some(dictionary) = plist.as_dictionary_mut() {
                    dictionary.insert(
                        DISK_EDITOR_CARRIER_KEY.to_owned(),
                        PlistValue::String(DEFAULT_STATUS_BAR_NAME.to_owned()),
                    );
                }
            })?;
        } else {
            builder.install_file(
                path,
                &binary_plist(vec![(
                    DISK_EDITOR_CARRIER_KEY,
                    PlistValue::String(DEFAULT_STATUS_BAR_NAME.to_owned()),
                )])?,
                501,
                501,
                0o600,
            )?;
        }
        Ok(true)
    }

    /// Puts SpringBoard's original bytes back, false when the image does not
    /// carry the patch.
    pub fn revert_status_bar_name(
        builder: &mut RootFilesystemBuilder,
    ) -> Result<bool, HFSPlusError> {
        let mut spring_board = builder.contents(Self::SPRING_BOARD_PATH)?;
        let patched = Self::status_bar_name(&spring_board);
        let sites = status_bar_sites(&spring_board).ok_or_else(|| {
            HFSPlusError::corrupt("SpringBoard does not match 10B500 or 9B206")
        })?;
        let Some(patched) = patched else {
            return Err(HFSPlusError::corrupt(
                "SpringBoard does not match 10B500 or 9B206",
            ));
        };
        if !patched {
            return Ok(false);
        }
        for site in sites {
            write_patch(&mut spring_board, site.offset, site.original)?;
        }
        update_page_hashes(&mut spring_board)?;
        builder.replace_contents(Self::SPRING_BOARD_PATH, &spring_board)?;
        Ok(true)
    }

    /// A file list resource: one path per line; `#` starts a comment.
    pub fn file_list(text: &str) -> Vec<String> {
        text.split('\n')
            .filter(|line| !line.is_empty() && !line.starts_with('#'))
            .map(str::to_owned)
            .collect()
    }
}
