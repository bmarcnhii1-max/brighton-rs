use brighton_firmware::boot_logo::{
    decode_iboot_image, decode_img3, screen, BootLogoError,
};
use brighton_firmware::decryption::{aes256_cbc_decrypt, DecryptionError};
use brighton_firmware::img3::{Img3Container, Img3Error};
use brighton_firmware::keys::{keys, ComponentKey, DeviceKind};

fn append_reversed_tag(tag: &str, data: &mut Vec<u8>) {
    data.extend(tag.as_bytes().iter().rev().copied());
}

fn append_le32(value: u32, data: &mut Vec<u8>) {
    data.extend_from_slice(&value.to_le_bytes());
}

fn make_img3(
    ident: &str,
    payload: &[u8],
    include_kbag: bool,
    declared_override: Option<u32>,
) -> Vec<u8> {
    let mut tags = Vec::new();
    let mut type_tag = Vec::new();
    append_reversed_tag("TYPE", &mut type_tag);
    append_le32(32, &mut type_tag);
    append_le32(4, &mut type_tag);
    append_reversed_tag(ident, &mut type_tag);
    type_tag.resize(32, 0);
    tags.extend_from_slice(&type_tag);
    if include_kbag {
        let mut kbag = Vec::new();
        append_reversed_tag("KBAG", &mut kbag);
        append_le32(12, &mut kbag);
        append_le32(0, &mut kbag);
        tags.extend_from_slice(&kbag);
    }
    let mut data_tag = Vec::new();
    append_reversed_tag("DATA", &mut data_tag);
    append_le32(12 + payload.len() as u32, &mut data_tag);
    append_le32(
        declared_override.unwrap_or(payload.len() as u32),
        &mut data_tag,
    );
    data_tag.extend_from_slice(payload);
    tags.extend_from_slice(&data_tag);

    let mut header = Vec::new();
    append_reversed_tag("Img3", &mut header);
    append_le32(20 + tags.len() as u32, &mut header);
    append_le32(tags.len() as u32, &mut header);
    append_le32(tags.len() as u32, &mut header);
    append_reversed_tag(ident, &mut header);
    header.extend_from_slice(&tags);
    header
}

#[test]
fn parses_identifier_and_unencrypted_payload() {
    let payload = b"hello";
    let file = make_img3("krnl", payload, false, None);
    let container = Img3Container::parse(&file).unwrap();
    assert_eq!(container.identifier, "krnl");
    assert!(!container.is_encrypted);
    assert_eq!(container.payload, payload);
}

#[test]
fn detects_kbag_as_encrypted() {
    let payload = [0xABu8; 16];
    let file = make_img3("krnl", &payload, true, None);
    let container = Img3Container::parse(&file).unwrap();
    assert!(container.is_encrypted);
}

#[test]
fn payload_length_uses_total_length_minus_tag_header_not_declared_data_length() {
    let payload = [0xCDu8; 32];
    let file = make_img3("krnl", &payload, false, Some(4));
    let container = Img3Container::parse(&file).unwrap();
    assert_eq!(container.payload, payload);
}

#[test]
fn exposes_declared_data_length_separately_from_payload() {
    let payload = [0xEFu8; 32];
    let file = make_img3("dtre", &payload, false, Some(28));
    let container = Img3Container::parse(&file).unwrap();
    assert_eq!(container.payload, payload);
    assert_eq!(container.declared_data_length, 28);
}

#[test]
fn rejects_non_img3_data() {
    assert_eq!(
        Img3Container::parse(&[0u8; 64]),
        Err(Img3Error::NotImg3)
    );
}

#[test]
fn truncated_data_throws() {
    assert_eq!(
        Img3Container::parse(&[0u8; 10]),
        Err(Img3Error::Truncated)
    );
}

#[test]
fn firmware_decryption_round_trips() {
    let key: Vec<u8> = (0..32u8).collect();
    let iv: Vec<u8> = (0..16u8).map(|index| 255 - index).collect();
    let mut plaintext = b"Brighton test payload".to_vec();
    plaintext.resize(32, 0x2A);
    let ciphertext =
        brighton_crypto::aes_crypt_vec(&plaintext, &key, &iv, true, true).unwrap();
    let decrypted = aes256_cbc_decrypt(&ciphertext, &key, &iv).unwrap();
    assert_eq!(decrypted, plaintext);
}

#[test]
fn firmware_decryption_rejects_wrong_key_length() {
    assert_eq!(
        aes256_cbc_decrypt(&[0u8; 16], &[0u8; 16], &[0u8; 16]),
        Err(DecryptionError::InvalidKeyOrIvLength)
    );
}

fn logo_fixture() -> Vec<u8> {
    let mut bytes = vec![0u8; 64];
    bytes[..8].copy_from_slice(b"iBootIm\0");
    bytes[12..16].copy_from_slice(b"sszl");
    bytes[16..20].copy_from_slice(b"yerg");
    bytes[20] = 2;
    bytes[22] = 2;
    bytes.extend_from_slice(&[0xFF, 200, 0, 255, 255, 100, 127, 60, 0]);
    let checksum = brighton_firmware::adler32(&bytes[12..]);
    bytes[8..12].copy_from_slice(&checksum.to_le_bytes());
    bytes
}

#[test]
fn literal_image_and_centered_screen() {
    let image = decode_iboot_image(&logo_fixture()).unwrap();
    assert_eq!(image.width, 2);
    assert_eq!(image.height, 2);
    assert_eq!(image.pixels, vec![200, 0, 255, 255, 100, 127, 60, 0]);
    let pixels = screen(&image, 6, 4);
    assert_eq!(pixels.len(), 24);
    assert_eq!(pixels[8], 0xFFC8_C8C8);
    assert_eq!(pixels[9], 0xFF00_0000);
    assert_eq!(pixels[14], 0xFF32_3232);
    assert_eq!(pixels[15], 0xFF3C_3C3C);
    for (index, value) in pixels.iter().enumerate() {
        if ![8, 14, 15].contains(&index) {
            assert_eq!(*value, 0xFF00_0000);
        }
    }
}

#[test]
fn checksum_rejects_changed_payload() {
    let mut bytes = logo_fixture();
    bytes[65] ^= 1;
    assert_eq!(decode_iboot_image(&bytes), Err(BootLogoError::ChecksumMismatch));
}

#[test]
fn truncated_header_and_bitstream() {
    assert!(decode_iboot_image(&[]).is_err());
    assert!(decode_iboot_image(&logo_fixture()[..24]).is_err());
    let mut bytes = logo_fixture();
    bytes.pop();
    let checksum = brighton_firmware::adler32(&bytes[12..]);
    bytes[8..12].copy_from_slice(&checksum.to_le_bytes());
    assert!(decode_iboot_image(&bytes).is_err());
}

#[test]
fn decodes_encrypted_img3_logo_container() {
    let image_bytes = logo_fixture();
    let key = [0x11u8; 32];
    let iv = [0x22u8; 16];
    let mut padded = image_bytes.clone();
    while padded.len() % 16 != 0 {
        padded.push(0);
    }
    let ciphertext = brighton_crypto::aes_crypt_vec(&padded, &key, &iv, true, true).unwrap();
    let file = make_img3("logo", &ciphertext, true, Some(image_bytes.len() as u32));
    let component = ComponentKey {
        key: key.to_vec(),
        iv: iv.to_vec(),
    };
    let image = decode_img3(&file, &component).unwrap();
    assert_eq!(image.width, 2);
    assert_eq!(image.pixels, vec![200, 0, 255, 255, 100, 127, 60, 0]);
}

#[test]
fn reference_key_sets_have_expected_shapes() {
    for device in [DeviceKind::IPodTouch4, DeviceKind::IPad1, DeviceKind::IPodTouch3] {
        let set = keys(device);
        assert_eq!(set.kernelcache.key.len(), 32);
        assert_eq!(set.kernelcache.iv.len(), 16);
        assert_eq!(set.device_tree.key.len(), 32);
        assert_eq!(set.apple_logo.key.len(), 32);
        assert_eq!(set.root_filesystem.len(), 36);
    }
    assert_eq!(
        keys(DeviceKind::IPodTouch4).kernelcache.key[0],
        0x9a
    );
}
