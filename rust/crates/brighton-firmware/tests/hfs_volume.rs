use brighton_firmware::hfs::{
    put_be16, put_be32, put_be64, HFSPlusError, VolumeByteSource,
};
use brighton_firmware::hfs_volume::{HFSPlusCatalogRecord, HFSPlusVolume};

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

fn utf16_units(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

fn build_volume() -> Vec<u8> {
    let block_size = 4096usize;
    let total_blocks = 8usize;
    let mut image = vec![0u8; block_size * total_blocks];
    // volume header
    put_be16(&mut image, 1024, 0x482B);
    put_be32(&mut image, 1024 + 40, block_size as u32);
    put_be32(&mut image, 1024 + 44, total_blocks as u32);
    // catalog file at header + 272: 2 blocks starting at block 1
    let catalog = 1024 + 272;
    put_be64(&mut image, catalog, 2 * block_size as u64);
    put_be32(&mut image, catalog + 12, 2);
    put_be32(&mut image, catalog + 16, 1);
    put_be32(&mut image, catalog + 20, 2);
    // B-tree header node at block 1
    let header_node = block_size;
    put_be16(&mut image, header_node + 14, 1);
    put_be32(&mut image, header_node + 20, 1);
    put_be32(&mut image, header_node + 24, 1);
    put_be32(&mut image, header_node + 28, 1);
    put_be16(&mut image, header_node + 32, block_size as u16);
    put_be16(&mut image, header_node + 34, 516);
    put_be32(&mut image, header_node + 36, 2);
    // B-tree leaf node at block 2
    let leaf = block_size * 2;
    image[leaf + 8] = 0xFF;
    put_be16(&mut image, leaf + 10, 1);
    let name = utf16_units("hello.txt");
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
    // file contents at block 4
    image[block_size * 4..block_size * 4 + 5].copy_from_slice(b"hello");
    image
}

#[test]
fn opens_a_volume_and_reads_the_catalog_and_a_file_fork() {
    let image = build_volume();
    let mut volume = HFSPlusVolume::open(Box::new(Bytes { bytes: image })).unwrap();
    assert_eq!(volume.block_size, 4096);
    let records = volume.catalog_records().unwrap();
    assert_eq!(records.len(), 1);
    let record = &records[0];
    assert_eq!(record.parent_id, 2);
    assert_eq!(record.name, utf16_units("hello.txt"));
    assert!(record.is_file());
    assert_eq!(record.catalog_node_id(), 16);
    assert_eq!(record.data_fork().logical_size, 5);
    let data = volume.read_whole_fork(&record.data_fork(), 16, 0).unwrap();
    assert_eq!(data, b"hello");
    assert!(volume.attribute_records().unwrap().is_empty());
}

#[test]
fn rejects_non_hfs_data() {
    let err = HFSPlusVolume::open(Box::new(Bytes {
        bytes: vec![0u8; 4096],
    }))
    .err();
    assert_eq!(err, Some(HFSPlusError::NotHFSPlus));
}

#[test]
fn catalog_order_and_thread_records() {
    let a = HFSPlusCatalogRecord {
        parent_id: 2,
        name: utf16_units("a"),
        data: {
            let mut data = vec![0u8; 88];
            put_be16(&mut data, 0, HFSPlusCatalogRecord::FILE_TYPE);
            put_be32(&mut data, 8, 20);
            data
        },
    };
    let b = HFSPlusCatalogRecord {
        parent_id: 3,
        name: utf16_units("b"),
        data: {
            let mut data = vec![0u8; 88];
            put_be16(&mut data, 0, HFSPlusCatalogRecord::FOLDER_TYPE);
            put_be32(&mut data, 8, 21);
            data
        },
    };
    assert!(HFSPlusCatalogRecord::are_in_increasing_order(&a, &b));
    let thread = HFSPlusCatalogRecord::thread_for(&a);
    assert_eq!(thread.parent_id, 20);
    assert!(thread.is_thread());
    assert_eq!(thread.thread_parent_id(), 2);
    assert_eq!(thread.record_type(), HFSPlusCatalogRecord::FILE_THREAD_TYPE);
    let key = a.key();
    assert_eq!(u16::from_be_bytes([key[0], key[1]]) as usize, key.len() - 2);
}
