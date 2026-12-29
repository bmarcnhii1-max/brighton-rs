use brighton_display::gl::{fingerprint, BrightonSurfaceHash};

fn sample(count: usize) -> Vec<u8> {
    let mut state: u32 = 0x1234_5678;
    (0..count)
        .map(|_| {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (state >> 24) as u8
        })
        .collect()
}

fn hash(bytes: &[u8], runs: &[usize]) -> u64 {
    let mut hasher = BrightonSurfaceHash::new(bytes.len());
    let mut offset = 0usize;
    let mut index = 0usize;
    while offset < bytes.len() {
        let run = runs[index % runs.len()].min(bytes.len() - offset);
        hasher.update(&bytes[offset..offset + run]);
        offset += run;
        index += 1;
    }
    hasher.value()
}

#[test]
fn value_does_not_depend_on_the_runs_the_bytes_arrive_in() {
    for count in [
        0usize, 1, 7, 31, 32, 33, 63, 64, 4095, 4096, 4097, 9000, 100_003,
    ] {
        let bytes = sample(count);
        let whole = hash(&bytes, &[count.max(1)]);
        for runs in [
            vec![1usize],
            vec![3],
            vec![31],
            vec![32],
            vec![33],
            vec![4096],
            vec![4000, 96],
            vec![1, 31, 32, 4096],
            vec![4093, 4096, 7],
        ] {
            assert_eq!(
                hash(&bytes, &runs),
                whole,
                "count {count} runs {runs:?}"
            );
        }
    }
}

#[test]
fn every_byte_changes_the_value() {
    let bytes = sample(4096 + 21);
    let original = hash(&bytes, &[4096]);
    for position in [
        0usize, 1, 7, 8, 15, 16, 23, 24, 31, 32, 2048, 4095, 4096, 4100, 4096 + 20,
    ] {
        let mut changed = bytes.clone();
        changed[position] ^= 0x01;
        assert_ne!(hash(&changed, &[4096]), original, "byte {position}");
    }
}

#[test]
fn length_is_part_of_the_value() {
    let zeros = vec![0u8; 64];
    assert_ne!(hash(&zeros[..32], &[32]), hash(&zeros, &[32]));
    assert_ne!(hash(&zeros[..5], &[5]), hash(&zeros[..6], &[6]));
}

#[test]
fn driver_fingerprint_of_an_array_matches_the_run_hash() {
    let small = sample(70_000);
    assert_eq!(fingerprint(&small), hash(&small, &[4096]));
    for count in [(4usize << 20) - 1, 4 << 20, (4 << 20) + 4096, 8 << 20] {
        let large = sample(count);
        let original = fingerprint(&large);
        assert_eq!(original, hash(&large, &[4096]));
        for position in [0usize, 100, count / 2 + 17, count - 1] {
            let mut changed = large.clone();
            changed[position] ^= 0xFF;
            assert_ne!(
                fingerprint(&changed),
                original,
                "byte {position}, length {count}"
            );
        }
    }
}
