use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};

use brighton_firmware::hfs::{
    put_be16, put_be32, put_be64, FileVolumeSource, HFSPlusError, VolumeByteSource,
};
use brighton_firmware::hfs_volume::{BTreeHeader, BTreeRecord, HFSPlusCatalogRecord, HFSPlusVolume};
use brighton_firmware::hfs_writer::{
    BTreeBuilder, ForkContents, HFSPlusForkContent, HFSPlusVolumeWriter, Progress,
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

#[test]
fn btree_builder_packs_leaves_and_index_levels() {
    let template = BTreeHeader::new(512, 255, 512, 0, 0, 0);
    let record = BTreeRecord {
        key: vec![0, 0, 1],
        data: vec![0xAA; 50],
    };
    assert_eq!(BTreeBuilder::nodes_needed(&[record.clone()], 512), 2);
    let bytes = BTreeBuilder::build(&[record.clone()], &template, 2).unwrap();
    assert_eq!(bytes.len(), 1024);
    assert_eq!(bytes[8], 1);
    assert_eq!(u16::from_be_bytes([bytes[32], bytes[33]]), 512);
    assert_eq!(u32::from_be_bytes([bytes[36], bytes[37], bytes[38], bytes[39]]), 2);
    assert_eq!(u32::from_be_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]), 1);
    assert_eq!(u32::from_be_bytes([bytes[24], bytes[25], bytes[26], bytes[27]]), 1);
    assert_eq!(u32::from_be_bytes([bytes[28], bytes[29], bytes[30], bytes[31]]), 1);
    assert_eq!(u16::from_be_bytes([bytes[14], bytes[15]]), 1);
    assert_eq!(u32::from_be_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]), 1);
    let leaf = &bytes[512..1024];
    assert_eq!(leaf[8], 0xFF);
    assert_eq!(leaf[9], 1);
    assert_eq!(u16::from_be_bytes([leaf[10], leaf[11]]), 1);
    assert_eq!(u16::from_be_bytes([leaf[510], leaf[511]]), 14);
    assert_eq!(u16::from_be_bytes([leaf[508], leaf[509]]), 67);
    assert_eq!(&leaf[14..17], &[0, 0, 1]);
    assert_eq!(&leaf[17..67], &[0xAA; 50]);

    let big_records: Vec<BTreeRecord> = (0..4)
        .map(|index| BTreeRecord {
            key: vec![0, 0, index, 1],
            data: vec![index; 300],
        })
        .collect();
    assert_eq!(BTreeBuilder::nodes_needed(&big_records, 512), 6);
    let built = BTreeBuilder::build(&big_records, &template, 6).unwrap();
    assert_eq!(built.len(), 6 * 512);
    assert_eq!(u16::from_be_bytes([built[14], built[15]]), 2); // tree depth
    assert_eq!(u32::from_be_bytes([built[16], built[17], built[18], built[19]]), 5);
    assert_eq!(u32::from_be_bytes([built[24], built[25], built[26], built[27]]), 1);
    assert_eq!(u32::from_be_bytes([built[28], built[29], built[30], built[31]]), 4);
    // variable index keys attribute set once there is an index level
    let attributes = u32::from_be_bytes([built[52], built[53], built[54], built[55]]);
    assert_ne!(attributes & BTreeBuilder::VARIABLE_INDEX_KEYS_ATTRIBUTE, 0);
}

fn build_source_volume() -> Vec<u8> {
    let block_size = 4096usize;
    let total_blocks = 8usize;
    let mut image = vec![0u8; block_size * total_blocks];
    put_be16(&mut image, 1024, 0x482B);
    put_be32(&mut image, 1024 + 40, block_size as u32);
    put_be32(&mut image, 1024 + 44, total_blocks as u32);
    // extents file: header node only at block 5
    let extents = 1024 + 192;
    put_be64(&mut image, extents, block_size as u64);
    put_be32(&mut image, extents + 12, 1);
    put_be32(&mut image, extents + 16, 5);
    put_be32(&mut image, extents + 20, 1);
    let extents_node = block_size * 5;
    image[extents_node + 8] = 1;
    put_be16(&mut image, extents_node + 32, block_size as u16);
    put_be32(&mut image, extents_node + 36, 1);
    // catalog file: blocks 1..3
    let catalog = 1024 + 272;
    put_be64(&mut image, catalog, 2 * block_size as u64);
    put_be32(&mut image, catalog + 12, 2);
    put_be32(&mut image, catalog + 16, 1);
    put_be32(&mut image, catalog + 20, 2);
    let header_node = block_size;
    put_be16(&mut image, header_node + 14, 1);
    put_be32(&mut image, header_node + 20, 1);
    put_be32(&mut image, header_node + 24, 1);
    put_be32(&mut image, header_node + 28, 1);
    put_be16(&mut image, header_node + 32, block_size as u16);
    put_be16(&mut image, header_node + 34, 516);
    put_be32(&mut image, header_node + 36, 2);
    let leaf = block_size * 2;
    image[leaf + 8] = 0xFF;
    put_be16(&mut image, leaf + 10, 1);
    let name: Vec<u16> = "hello.txt".encode_utf16().collect();
    let key = HFSPlusCatalogRecord::key_for(2, &name);
    let mut data = vec![0u8; 248];
    put_be16(&mut data, 0, HFSPlusCatalogRecord::FILE_TYPE);
    put_be32(&mut data, 8, 16);
    put_be64(&mut data, 88, 5);
    put_be32(&mut data, 88 + 12, 1);
    put_be32(&mut data, 88 + 16, 4);
    put_be32(&mut data, 88 + 20, 1);
    let record_start = 14usize;
    image[leaf + record_start..leaf + record_start + key.len()].copy_from_slice(&key);
    let data_start = record_start + key.len();
    image[leaf + data_start..leaf + data_start + data.len()].copy_from_slice(&data);
    let record_end = data_start + data.len();
    put_be16(&mut image, leaf + block_size - 2, record_start as u16);
    put_be16(&mut image, leaf + block_size - 4, record_end as u16);
    image[block_size * 4..block_size * 4 + 5].copy_from_slice(b"hello");
    image
}

#[test]
fn writer_rebuilds_a_volume_that_reads_back() {
    let mut volume = HFSPlusVolume::open(Box::new(Bytes {
        bytes: build_source_volume(),
    }))
    .unwrap();
    let catalog = volume.catalog_records().unwrap();
    let mut content = HashMap::new();
    content.insert(
        16u32,
        ForkContents {
            data: Some(HFSPlusForkContent::Bytes(b"hello".to_vec())),
            resource: None,
        },
    );
    let written = Rc::new(RefCell::new(Vec::<Progress>::new()));
    let progress_sink = written.clone();
    let mut path = std::env::temp_dir();
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    path.push(format!(
        "brighton-writer-test-{}-{}.hfs",
        std::process::id(),
        COUNTER.fetch_add(1, Ordering::Relaxed)
    ));
    {
        let mut writer = HFSPlusVolumeWriter::new(&mut volume);
        writer
            .write(
                catalog,
                &[],
                &content,
                17,
                0,
                None,
                None,
                &path,
                |progress| progress_sink.borrow_mut().push(progress),
            )
            .unwrap();
    }
    let progress = written.borrow().last().copied().unwrap();
    assert_eq!(progress.bytes_written, 5);
    assert_eq!(progress.total_bytes, 5);

    let source = FileVolumeSource::open(&path).unwrap();
    let mut rebuilt = HFSPlusVolume::open(Box::new(source)).unwrap();
    assert_ne!(
        rebuilt.header.attributes() & brighton_firmware::hfs::HFSPlusVolumeHeader::UNMOUNTED_ATTRIBUTE,
        0
    );
    assert_eq!(
        rebuilt.header.attributes() & brighton_firmware::hfs::HFSPlusVolumeHeader::JOURNALED_ATTRIBUTE,
        0
    );
    assert_eq!(u32::from_be_bytes([
        rebuilt.header.bytes[68],
        rebuilt.header.bytes[69],
        rebuilt.header.bytes[70],
        rebuilt.header.bytes[71]
    ]), 1);
    let records = rebuilt.catalog_records().unwrap();
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].name, "hello.txt".encode_utf16().collect::<Vec<u16>>());
    assert_eq!(records[0].data_fork().logical_size, 5);
    let data = rebuilt
        .read_whole_fork(&records[0].data_fork(), 16, 0)
        .unwrap();
    assert_eq!(data, b"hello");
    std::fs::remove_file(path).ok();
}
