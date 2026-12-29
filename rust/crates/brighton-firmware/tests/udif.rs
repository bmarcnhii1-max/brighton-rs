use std::cell::RefCell;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};

use brighton_firmware::hfs::put_be32;
use brighton_firmware::hfs::put_be64;
use brighton_firmware::udif::{
    DecryptError, DiskImageError, EncryptedDiskImageDecryptor, UdifDiskImage,
};
use brighton_firmware::hfs::VolumeByteSource;

fn base64_encode(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let b0 = u32::from(chunk[0]);
        let b1 = if chunk.len() > 1 { u32::from(chunk[1]) } else { 0 };
        let b2 = if chunk.len() > 2 { u32::from(chunk[2]) } else { 0 };
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(ALPHABET[((triple >> 18) & 0x3F) as usize] as char);
        out.push(ALPHABET[((triple >> 12) & 0x3F) as usize] as char);
        if chunk.len() > 1 {
            out.push(ALPHABET[((triple >> 6) & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(ALPHABET[(triple & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

fn temp_file(name: &str, data: &[u8]) -> std::path::PathBuf {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let mut path = std::env::temp_dir();
    path.push(format!(
        "brighton-udif-test-{}-{}-{}",
        std::process::id(),
        COUNTER.fetch_add(1, Ordering::Relaxed),
        name
    ));
    std::fs::write(&path, data).unwrap();
    path
}

fn build_udif(partition_name: &str) -> Vec<u8> {
    let zlib_payload = [0x78u8, 0x9c, 0x8b, 0x8a, 0x1a, 0x05, 0x23, 0x19, 0x00, 0x00];
    let mut mish = vec![0u8; 204];
    mish[..4].copy_from_slice(b"mish");
    put_be64(&mut mish, 16, 2); // partition sectors
    put_be64(&mut mish, 24, 0); // chunk data offset
    put_be32(&mut mish, 200, 2); // chunk count
    let mut zero = [0u8; 40];
    put_be64(&mut zero, 8, 0);
    put_be64(&mut zero, 16, 1);
    mish.extend_from_slice(&zero);
    let mut zlib_entry = [0u8; 40];
    zlib_entry[..4].copy_from_slice(&UdifDiskImage::ZLIB_CHUNK.to_be_bytes());
    put_be64(&mut zlib_entry, 8, 1);
    put_be64(&mut zlib_entry, 16, 1);
    put_be64(&mut zlib_entry, 24, 0);
    put_be64(&mut zlib_entry, 32, zlib_payload.len() as u64);
    mish.extend_from_slice(&zlib_entry);

    let xml = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<plist version=\"1.0\"><dict><key>resource-fork</key><dict><key>blkx</key><array><dict><key>Name</key><string>{partition_name}</string><key>Data</key><data>{}</data></dict></array></dict></dict></plist>",
        base64_encode(&mish)
    );
    let mut file = Vec::new();
    file.extend_from_slice(&zlib_payload);
    let xml_offset = file.len() as u64;
    file.extend_from_slice(xml.as_bytes());
    let xml_length = xml.len() as u64;
    let mut trailer = vec![0u8; 512];
    trailer[..4].copy_from_slice(b"koly");
    put_be64(&mut trailer, 24, 0); // data fork offset
    put_be64(&mut trailer, 0xD8, xml_offset);
    put_be64(&mut trailer, 0xE0, xml_length);
    file.extend_from_slice(&trailer);
    file
}

#[test]
fn udif_reads_zero_and_zlib_chunks() {
    let file = build_udif("Apple_HFS");
    let path = temp_file("ok.dmg", &file);
    let mut image = UdifDiskImage::open(&path, "Apple_HFS").unwrap();
    assert_eq!(image.partition_name, "Apple_HFS");
    assert_eq!(image.length, 1024);
    let bytes = image.read_bytes(1024, 0).unwrap();
    assert_eq!(&bytes[..512], vec![0u8; 512].as_slice());
    assert_eq!(&bytes[512..], vec![b'Z'; 512].as_slice());
    assert_eq!(image.read_bytes(4, 510).unwrap(), vec![0, 0, b'Z', b'Z']);
    assert!(matches!(
        image.read_bytes(1, 1024),
        Err(DiskImageError::Corrupt(_))
    ));
    let _ = image.read_bytes(10, 0); // exercise cache hit path
    std::fs::remove_file(path).ok();
}

#[test]
fn udif_rejects_non_udif_and_missing_partition() {
    let short = temp_file("short.dmg", &[0u8; 100]);
    assert_eq!(
        UdifDiskImage::open(&short, "Apple_HFS").err(),
        Some(DiskImageError::NotUdif)
    );
    let zeros = temp_file("zeros.dmg", &[0u8; 1024]);
    assert_eq!(
        UdifDiskImage::open(&zeros, "Apple_HFS").err(),
        Some(DiskImageError::NotUdif)
    );
    let file = build_udif("Apple_HFS");
    let path = temp_file("nopart.dmg", &file);
    assert_eq!(
        UdifDiskImage::open(&path, "Apple_Boot").err(),
        Some(DiskImageError::NoHfsPartition)
    );
    std::fs::remove_file(short).ok();
    std::fs::remove_file(zeros).ok();
    std::fs::remove_file(path).ok();
}

#[test]
fn encrypted_disk_image_decryptor_round_trips() {
    let aes_key: Vec<u8> = (0..16u8).collect();
    let hmac_key: Vec<u8> = (16..36u8).collect();
    let key: Vec<u8> = (0..36u8).collect();
    let plaintext: Vec<u8> = (0..32u8).map(|index| index ^ 0x5A).collect();
    let mut ciphertext = Vec::new();
    for block in 0..2u32 {
        let mac = brighton_crypto::hmac_sha1(&block.to_be_bytes(), &hmac_key).unwrap();
        let iv = &mac[..16];
        let chunk = brighton_crypto::aes_crypt_vec(
            &plaintext[block as usize * 16..block as usize * 16 + 16],
            &aes_key,
            iv,
            true,
            true,
        )
        .unwrap();
        ciphertext.extend_from_slice(&chunk);
    }
    let mut header = vec![0u8; 72];
    header[..8].copy_from_slice(b"encrcdsa");
    put_be32(&mut header, 8, 2);
    put_be32(&mut header, 52, 16);
    put_be64(&mut header, 56, 32);
    put_be64(&mut header, 64, 72);
    let mut stream = header;
    stream.extend_from_slice(&ciphertext);

    let output = Rc::new(RefCell::new(Vec::new()));
    let sink = output.clone();
    let mut decryptor = EncryptedDiskImageDecryptor::new(&key, move |bytes: &[u8]| {
        sink.borrow_mut().extend_from_slice(bytes);
        Ok(())
    })
    .unwrap();
    for chunk in stream.chunks(7) {
        decryptor.feed(chunk).unwrap();
    }
    assert!(decryptor.is_complete());
    assert_eq!(*output.borrow(), plaintext);
}

#[test]
fn encrypted_disk_image_rejects_bad_key_and_non_encrypted_data() {
    assert!(matches!(
        EncryptedDiskImageDecryptor::new(&[0u8; 35], |_: &[u8]| Ok(())),
        Err(DecryptError::BadKey)
    ));
    let mut decryptor = EncryptedDiskImageDecryptor::new(&[0u8; 36], |_: &[u8]| Ok(())).unwrap();
    assert_eq!(
        decryptor.feed(&[0u8; 72]),
        Err(DecryptError::NotEncrypted)
    );
    // silence unused import warning for the trait in this test crate
    let _ = std::mem::size_of::<Box<dyn VolumeByteSource>>();
}
