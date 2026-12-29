use brighton_firmware::code_directory::{update_page_hashes, CodeDirectoryError};
use brighton_firmware::decmpfs;
use brighton_firmware::hfs::{put_be16, put_be32, put_be64, HFSPlusError, VolumeByteSource};
use brighton_firmware::hfs_journal::HFSPlusJournal;

#[derive(Clone)]
struct Bytes {
    bytes: Vec<u8>,
}

impl VolumeByteSource for Bytes {
    fn read_bytes(&mut self, count: usize, at: u64) -> Result<Vec<u8>, HFSPlusError> {
        if at > self.bytes.len() as u64
            || count as u64 > self.bytes.len() as u64 - at
        {
            return Err(HFSPlusError::corrupt("fixture read"));
        }
        Ok(self.bytes[at as usize..at as usize + count].to_vec())
    }
}

fn fixture(little: bool, wrapped: bool, repeated: bool) -> Bytes {
    let mut bytes = vec![0u8; 65536];
    put_be16(&mut bytes, 1024, 0x482B);
    put_be32(&mut bytes, 1028, 1 << 13);
    put_be32(&mut bytes, 1036, 3);
    put_be32(&mut bytes, 1064, 512);
    put_be32(&mut bytes, 1068, 128);
    put_be32(&mut bytes, 1536, 1);
    put_be64(&mut bytes, 1572, 4096);
    put_be64(&mut bytes, 1580, 8192);
    let put = |bytes: &mut Vec<u8>, value: u64, offset: usize, length: usize| {
        for index in 0..length {
            let byte = (value >> (index * 8)) as u8;
            let position = offset + if little { index } else { length - index - 1 };
            bytes[position] = byte;
        }
    };
    let start: usize = if wrapped { 7680 } else { 512 };
    let end: usize = if wrapped {
        1024
    } else if repeated {
        2560
    } else {
        1536
    };
    put(&mut bytes, 0x4A4E_4C78, 4096, 4);
    put(&mut bytes, 0x1234_5678, 4100, 4);
    put(&mut bytes, start as u64, 4104, 8);
    put(&mut bytes, end as u64, 4112, 8);
    put(&mut bytes, 8192, 4120, 8);
    put(&mut bytes, 512, 4128, 4);
    put(&mut bytes, 512, 4136, 4);
    let checksum = HFSPlusJournal::checksum(&bytes[4096..4140]);
    put(&mut bytes, u64::from(checksum), 4132, 4);
    for index in 0..(if repeated { 2 } else { 1 }) {
        let list = 4096 + start + index * 1024;
        let payload = if wrapped { 4608 } else { list + 512 };
        let value = (0x41 + index) as u8;
        bytes[payload..payload + 512].fill(value);
        put(&mut bytes, 31, list, 2);
        put(&mut bytes, 2, list + 2, 2);
        put(&mut bytes, 1024, list + 4, 4);
        put(&mut bytes, 3, list + 12, 4);
        put(&mut bytes, (index + 1) as u64, list + 28, 4);
        put(&mut bytes, 40, list + 32, 8);
        put(&mut bytes, 512, list + 40, 4);
        let block_checksum = HFSPlusJournal::checksum(&bytes[payload..payload + 512]);
        put(&mut bytes, u64::from(block_checksum), list + 44, 4);
        let list_checksum = HFSPlusJournal::checksum(&bytes[list..list + 32]);
        put(&mut bytes, u64::from(list_checksum), list + 8, 4);
    }
    Bytes { bytes }
}

#[test]
fn committed_blocks_overlay_the_original_without_changing_it() {
    for little in [true, false] {
        for wrapped in [true, false] {
            let mut original = fixture(little, wrapped, false);
            let mut recovered =
                HFSPlusJournal::recovered(Box::new(fixture(little, wrapped, false))).unwrap();
            assert_eq!(
                recovered.read_bytes(512, 40 * 512).unwrap(),
                vec![0x41u8; 512]
            );
            assert_eq!(
                recovered.read_bytes(4, 40 * 512 - 2).unwrap(),
                vec![0, 0, 0x41, 0x41]
            );
            assert_eq!(
                recovered.read_bytes(4, 41 * 512 - 2).unwrap(),
                vec![0x41, 0x41, 0, 0]
            );
            assert_eq!(
                original.read_bytes(512, 40 * 512).unwrap(),
                vec![0u8; 512]
            );
        }
    }
    let mut recovered =
        HFSPlusJournal::recovered(Box::new(fixture(true, false, true))).unwrap();
    assert_eq!(
        recovered.read_bytes(512, 40 * 512).unwrap(),
        vec![0x42u8; 512]
    );
}

#[test]
fn corrupt_headers_blocks_and_ranges_are_rejected() {
    for offset in [4100, 4104, 4128, 4136, 4608, 4610, 4612, 4640, 4648, 5120] {
        let mut source = fixture(true, false, false);
        source.bytes[offset] ^= 0xFF;
        assert!(
            HFSPlusJournal::recovered(Box::new(source)).is_err(),
            "offset {offset}"
        );
    }
    let mut source = fixture(true, false, false);
    put_be64(&mut source.bytes, 1572, u64::MAX);
    assert!(HFSPlusJournal::recovered(Box::new(source)).is_err());
    let mut source = fixture(true, false, false);
    put_be64(&mut source.bytes, 1580, 129 << 20);
    assert!(HFSPlusJournal::recovered(Box::new(source)).is_err());
}

#[test]
fn new_journal_and_unjournaled_volumes_have_no_overlay() {
    let mut source = fixture(true, false, false);
    put_be32(&mut source.bytes, 1536, 5);
    let mut recovered = HFSPlusJournal::recovered(Box::new(source)).unwrap();
    assert_eq!(recovered.read_bytes(1, 40 * 512).unwrap(), vec![0]);
    let mut source = fixture(true, false, false);
    put_be32(&mut source.bytes, 1028, 0);
    let mut recovered = HFSPlusJournal::recovered(Box::new(source)).unwrap();
    assert_eq!(recovered.read_bytes(1, 40 * 512).unwrap(), vec![0]);
}

fn hex_decode(hex: &str) -> Vec<u8> {
    (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
        .collect()
}

fn decmpfs_attribute(compression_type: u32, size: u32, content: &[u8]) -> Vec<u8> {
    let mut attribute = Vec::new();
    attribute.extend_from_slice(&0x636D_7066u32.to_le_bytes());
    attribute.extend_from_slice(&compression_type.to_le_bytes());
    attribute.extend_from_slice(&size.to_le_bytes());
    attribute.extend_from_slice(&0u32.to_le_bytes());
    attribute.extend_from_slice(content);
    attribute
}

#[test]
fn decmpfs_stored_and_zlib_and_resource_fork() {
    let stored = decmpfs_attribute(1, 5, b"hello world");
    assert_eq!(
        decmpfs::decompress(&stored, || Err(HFSPlusError::corrupt("unused"))).unwrap(),
        b"hello"
    );

    let mut zlib = vec![0x78, 0x9c];
    zlib.extend_from_slice(&hex_decode("cb48cdc9c957c8402701"));
    let compressed = decmpfs_attribute(3, 23, &zlib);
    assert_eq!(
        decmpfs::decompress(&compressed, || Err(HFSPlusError::corrupt("unused"))).unwrap(),
        b"hello hello hello hello"
    );

    let mut fork = vec![0u8; 0x400];
    fork[..4].copy_from_slice(&0x100u32.to_be_bytes());
    let data_start = 0x104usize;
    fork[data_start..data_start + 4].copy_from_slice(&1u32.to_le_bytes());
    let entry = data_start + 4;
    let block_offset = 0x20u32;
    fork[entry..entry + 4].copy_from_slice(&block_offset.to_le_bytes());
    fork[entry + 4..entry + 8].copy_from_slice(&(zlib.len() as u32).to_le_bytes());
    let payload = data_start + block_offset as usize;
    fork[payload..payload + zlib.len()].copy_from_slice(&zlib);
    let resource = decmpfs_attribute(4, 23, &[]);
    let out = decmpfs::decompress(&resource, || Ok(fork)).unwrap();
    assert_eq!(out, b"hello hello hello hello");

    assert!(decmpfs::decompress(&[0u8; 16], || Ok(Vec::new())).is_err());
}

#[test]
fn code_directory_recomputes_page_hashes() {
    let mut binary = vec![0u8; 5000];
    binary[0..4].copy_from_slice(&0xFEED_FACEu32.to_le_bytes());
    binary[16..20].copy_from_slice(&1u32.to_le_bytes()); // ncmds
    binary[28..32].copy_from_slice(&0x1Du32.to_le_bytes()); // LC_CODE_SIGNATURE
    binary[32..36].copy_from_slice(&16u32.to_le_bytes()); // cmdsize
    binary[36..40].copy_from_slice(&4096u32.to_le_bytes()); // dataoff
    let superblob = 4096usize;
    binary[superblob..superblob + 4].copy_from_slice(&0xFADE_0CC0u32.to_be_bytes());
    binary[superblob + 8..superblob + 12].copy_from_slice(&1u32.to_be_bytes());
    binary[superblob + 12..superblob + 16].copy_from_slice(&0u32.to_be_bytes());
    binary[superblob + 16..superblob + 20].copy_from_slice(&0x60u32.to_be_bytes());
    let directory = superblob + 0x60;
    binary[directory..directory + 4].copy_from_slice(&0xFADE_0C02u32.to_be_bytes());
    binary[directory + 16..directory + 20].copy_from_slice(&0x100u32.to_be_bytes());
    binary[directory + 28..directory + 32].copy_from_slice(&1u32.to_be_bytes());
    binary[directory + 32..directory + 36].copy_from_slice(&4096u32.to_be_bytes());
    binary[directory + 36] = 20;
    binary[directory + 37] = 1;
    binary[directory + 39] = 12;
    let slot = directory + 0x100;
    let expected = brighton_crypto::sha1(&binary[..4096]).unwrap();
    update_page_hashes(&mut binary).unwrap();
    assert_eq!(&binary[slot..slot + 20], &expected);

    binary[28..32].copy_from_slice(&0u32.to_le_bytes());
    assert_eq!(update_page_hashes(&mut binary), Err(CodeDirectoryError::Unsigned));
}
