//! Synthetic kernelcache `__PRELINK_INFO` patch test.

use brighton_boot::{skip_backlight_search, KernelcachePatcher};

const PERSONALITY: &[u8] = b"<key>AppleCLCD-8930X</key><dict><key>IOClass</key><string>AppleCLCD</string><key>BacklightMatching</key>";

#[test]
fn renames_backlight_matching_same_length_at_first_site() {
    let mut data = b"prefix".to_vec();
    data.extend_from_slice(PERSONALITY);
    data.extend_from_slice(b"suffix");
    // A second occurrence is left untouched, like Data.range(of:).
    data.extend_from_slice(PERSONALITY);
    let original_len = data.len();

    KernelcachePatcher::skip_backlight_search(&mut data);

    assert_eq!(data.len(), original_len, "kernelcache patches keep lengths");
    let expected_first =
        b"prefix<key>AppleCLCD-8930X</key><dict><key>IOClass</key><string>AppleCLCD</string><key>NoBacklightSearch</key>suffix";
    let first_len = expected_first.len();
    assert_eq!(&data[..first_len], expected_first);
    // The second occurrence still says BacklightMatching.
    assert!(data[first_len..]
        .windows(b"BacklightMatching".len())
        .any(|window| window == b"BacklightMatching"));
    assert!(!data[first_len..]
        .windows(b"NoBacklightSearch".len())
        .any(|window| window == b"NoBacklightSearch"));
}

#[test]
fn leaves_data_without_the_clcd_personality_unchanged() {
    let original = b"<key>SomethingElse</key><key>BacklightMatching</key>";
    let mut data = original.to_vec();
    skip_backlight_search(&mut data);
    assert_eq!(data, original);
    let empty: &mut [u8] = &mut [];
    skip_backlight_search(empty);
}
