use brighton_display::frame::{next_deadline, rgba, FrameCache};

#[test]
fn next_deadline_advances_and_saturates() {
    assert_eq!(next_deadline(100, 90, 16), 100);
    assert_eq!(next_deadline(100, 100, 16), 116);
    assert_eq!(next_deadline(100, 115, 16), 116);
    assert_eq!(next_deadline(100, 132, 16), 148);
    assert_eq!(next_deadline(u64::MAX - 5, u64::MAX - 1, 16), u64::MAX);
    // A zero period leaves the deadline untouched even when it has passed.
    assert_eq!(next_deadline(100, 200, 0), 100);
    // Already at u64::MAX saturates.
    assert_eq!(next_deadline(u64::MAX, u64::MAX, 16), u64::MAX);
}

#[test]
fn frame_cache_detects_changes_and_commits_presented_frames() {
    let mut current = [0u8; 16];
    let mut cache = FrameCache::from_pixels(vec![0u8; 16], false);
    assert_eq!(cache.capacity(), 16);
    assert!(!cache.is_valid());

    // Invalid cache always reports a change.
    assert_eq!(cache.changed(&current), Ok(true));
    assert!(cache.commit(&current).is_ok());
    assert!(cache.is_valid());
    assert_eq!(cache.changed(&current), Ok(false));

    current[15] = 1;
    assert_eq!(cache.changed(&current), Ok(true));
    // Merely observing a change does not update the cache.
    assert_eq!(cache.changed(&current), Ok(true));
    assert!(cache.commit(&current).is_ok());
    assert_eq!(cache.changed(&current), Ok(false));

    // Invalidating (e.g. after a surface change) forces a change.
    cache.invalidate();
    assert!(!cache.valid);
    assert_eq!(cache.changed(&current), Ok(true));

    // Capacity mismatch is rejected and leaves the cache untouched.
    assert!(cache.commit(&current[..15]).is_err());
    assert!(!cache.valid);
    assert_eq!(cache.pixels(), &current);
    assert!(cache.changed(&current[..15]).is_err());
}

#[test]
fn frame_cache_matches_c_null_and_empty_conditions() {
    let mut empty = FrameCache::new(0);
    assert_eq!(empty.changed(&[]), Err(brighton_display::frame::FrameError::Invalid));
    assert_eq!(empty.changed(&[1]), Err(brighton_display::frame::FrameError::Invalid));
    assert!(empty.commit(&[]).is_err());

    let mut cache = FrameCache::new(4);
    assert!(cache.changed(&[]).is_err());
    assert!(cache.commit(&[]).is_err());
    // Failed commits do not mark the cache valid.
    assert!(!cache.is_valid());
    assert!(cache.commit(&[1, 2, 3, 4]).is_ok());
    assert_eq!(cache.pixels(), &[1, 2, 3, 4]);
}

#[test]
fn rgba_converts_bgra_to_opaque_rgba_with_stride_padding() {
    let source = [
        1u8, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16,
    ];
    let mut destination = [0xABu8; 24];
    rgba(&source, &mut destination, 2, 2, 3).expect("convert");
    let expected = [
        3, 2, 1, 255, 7, 6, 5, 255, 0xAB, 0xAB, 0xAB, 0xAB, 11, 10, 9, 255, 15, 14, 13, 255,
        0xAB, 0xAB, 0xAB, 0xAB,
    ];
    assert_eq!(destination, expected);
}

#[test]
fn rgba_rejects_invalid_dimensions_buffers_and_overflow() {
    let source = [0u8; 16];
    let mut destination = [0xABu8; 24];

    assert!(rgba(&source[..15], &mut destination, 2, 2, 3).is_err());
    assert!(rgba(&source, &mut destination[..23], 2, 2, 3).is_err());
    assert!(rgba(&source, &mut destination, 2, 2, 1).is_err());
    assert!(rgba(&source, &mut destination, 1, 2, usize::MAX).is_err());
    assert!(rgba(&source, &mut destination, usize::MAX, 2, usize::MAX).is_err());
    assert!(rgba(&source, &mut destination, 0, 2, 3).is_err());
    assert!(rgba(&source, &mut destination, 2, 0, 3).is_err());
    assert!(rgba(&[], &mut destination, 2, 2, 3).is_err());

    // Failed conversions leave the destination untouched.
    assert!(destination.iter().all(|byte| *byte == 0xAB));
}
