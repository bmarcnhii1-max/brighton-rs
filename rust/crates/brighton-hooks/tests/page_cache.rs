mod common;

use brighton_hooks::{Access, IOSPageCache};
use common::TestMemory;

#[test]
fn aligned_word_access_and_code_page_write_refusal() {
    let memory = TestMemory::new(0x10000, 0x4000);
    memory.write_word32(0xDEAD_BEEF, 0x10010);
    let mut cache = IOSPageCache::new();
    let mut backing = memory.clone();
    assert_eq!(cache.read32(&mut backing, 0x10010), Some(0xDEAD_BEEF));
    assert_eq!(cache.read32(&mut backing, 0x10011), None);
    assert!(cache.write32(&mut backing, 0x1234_5678, 0x10014));
    assert_eq!(memory.read_word32(0x10014), 0x1234_5678);

    memory.mark_code_page(0x12000);
    memory.write_word32(0x1111_1111, 0x12000);
    assert!(!cache.write32(&mut backing, 0x2222_2222, 0x12000));
    assert_eq!(memory.read_word32(0x12000), 0x1111_1111);

    // begin forgets cached pages so a later mapping change is observed.
    cache.begin();
    assert_eq!(cache.read32(&mut backing, 0x10010), Some(0xDEAD_BEEF));
}

#[test]
fn spans_stay_on_one_page_and_contiguous_spans_cross_pages() {
    let memory = TestMemory::new(0x10000, 0x4000);
    let mut backing = memory.clone();
    let mut cache = IOSPageCache::new();
    assert_eq!(cache.span(&mut backing, 0x10000, 0x1000, Access::Read), Some(0x10000));
    assert_eq!(cache.span(&mut backing, 0x10000, 0x1001, Access::Read), None);
    assert_eq!(cache.span(&mut backing, 0x10FF0, 0x20, Access::Read), None);

    assert_eq!(
        cache.contiguous_span(&mut backing, 0x10FF0, 0x20, Access::Write),
        Some(0x10FF0)
    );
    assert_eq!(
        cache.span(&mut backing, 0x10FF0, 0x10, Access::Write),
        Some(0x10FF0)
    );
}

#[test]
fn bytes_copy_and_foreach_run_cross_pages() {
    let memory = TestMemory::new(0x10000, 0x4000);
    memory.write_bytes(0x10FF8, &[1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16]);
    let mut backing = memory.clone();
    let mut cache = IOSPageCache::new();
    let bytes = cache
        .bytes(&mut backing, 0x10FFF, 4, Access::Read)
        .unwrap();
    assert_eq!(bytes, vec![8, 9, 10, 11]);

    let mut destination = [0u8; 10];
    assert!(cache.copy(&mut backing, 0x10FF8, 10, &mut destination));
    assert_eq!(destination, [1, 2, 3, 4, 5, 6, 7, 8, 9, 10]);

    let mut runs = Vec::new();
    let mut lengths = Vec::new();
    assert!(cache.for_each_run(&mut backing, 0x10FF8, 12, &mut |run| {
        lengths.push(run.len());
        run[0] = 0xAA;
        runs.push(run.to_vec());
    }));
    assert_eq!(lengths, vec![8, 4]);
    assert_eq!(memory.read_bytes(0x10FF8, 1), vec![0xAA]);
    assert_eq!(memory.read_bytes(0x11000, 1), vec![0xAA]);

    // Unmapped pages fail cleanly.
    assert!(cache
        .bytes(&mut backing, 0x15000, 4, Access::Read)
        .is_none());
    assert!(!cache.copy(&mut backing, 0x15000, 4, &mut destination));
    assert!(!cache.for_each_run(&mut backing, 0x15000, 4, &mut |_| {}));
}
