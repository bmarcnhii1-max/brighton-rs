use std::collections::{HashMap, HashSet};

use brighton_cpu_dbt::dbt_engine::DBTEngine;
use brighton_cpu_dbt::translated_block::TranslationSettings;

struct Sequence {
    state: u64,
}

impl Sequence {
    fn next(&mut self) -> u32 {
        self.state ^= self.state << 13;
        self.state ^= self.state >> 7;
        self.state ^= self.state << 17;
        (self.state >> 16) as u32
    }
}

struct Class {
    name: &'static str,
    value: u32,
    mask: u32,
    thumb: bool,
}

fn page_for(word: u32, thumb: bool) -> Vec<u8> {
    let mut bytes = vec![0u8; 4096];
    if thumb {
        bytes[0..2].copy_from_slice(&((word >> 16) as u16).to_le_bytes());
        bytes[2..4].copy_from_slice(&(word as u16).to_le_bytes());
        bytes[4..6].copy_from_slice(&0xE7FEu16.to_le_bytes());
    } else {
        bytes[0..4].copy_from_slice(&word.to_le_bytes());
        bytes[4..8].copy_from_slice(&0xEAFF_FFFEu32.to_le_bytes());
    }
    bytes
}

/// returns true when the first instruction was translated natively (its
/// host words do not start with the in-place interpreter call)
fn block_is_native(word: u32, thumb: bool) -> bool {
    let bytes = page_for(word, thumb);
    let settings = TranslationSettings::new(
        HashSet::new(),
        HashMap::new(),
        0x10,
        0x20,
        0x30,
        0x40,
        Vec::new(),
    );
    let block = match DBTEngine::make_block(0, thumb, &bytes, &settings, None, None) {
        Some(block) => block,
        None => return false,
    };
    let starts_with_interpret_call = block.words.len() >= 4
        && block.words[0] == 0x5280_0009
        && block.words[2] == 0x5280_000F
        && (block.words[1] == 0x5280_0081 || block.words[1] == 0x5280_0041)
        && block.words[3] == 0x9400_0000;
    !starts_with_interpret_call
}

#[test]
fn saturating_add_and_subtract_translate_natively() {
    for (word, thumb) in [
        (0xF201_0012u32, false),
        (0xF312_0254, false),
        (0xFF22_0054, true),
        (0xEF11_0212, true),
    ] {
        assert!(block_is_native(word, thumb), "{word:08x} thumb={thumb}");
    }
}

fn check_classes(classes: &[Class], seed: u64, samples: usize) {
    for (index, class) in classes.iter().enumerate() {
        let mut sequence = Sequence {
            state: (seed.wrapping_add((index as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15))) | 1,
        };
        let mut native = 0usize;
        let mut total = 0usize;
        for sample in 0..samples {
            let mut word = (sequence.next() & !class.mask) | class.value;
            if !class.thumb && word >> 28 != 0xF {
                word = (word & 0x0FFF_FFFF) | 0xE000_0000;
            }
            if class.thumb {
                let _ = sample;
            }
            total += 1;
            if block_is_native(word, class.thumb) {
                native += 1;
            }
        }
        assert!(
            native > 0,
            "{}: no native translations among {total} samples",
            class.name
        );
    }
}

#[test]
fn arm_vector_classes_translate_some_members() {
    check_classes(
        &[
            Class { name: "vfp data processing", value: 0x0E00_0A00, mask: 0x0F00_0E10, thumb: false },
            Class { name: "vfp register transfer", value: 0x0E00_0A10, mask: 0x0F00_0E10, thumb: false },
            Class { name: "vldr and vstr", value: 0x0D00_0A00, mask: 0x0F20_0E00, thumb: false },
            Class { name: "vldm and vstm", value: 0x0C00_0A00, mask: 0x0E00_0E00, thumb: false },
            Class { name: "neon data processing", value: 0xF200_0000, mask: 0xFE00_0000, thumb: false },
            Class { name: "neon by scalar", value: 0xF280_0040, mask: 0xFE80_0050, thumb: false },
            Class { name: "neon load and store", value: 0xF400_0000, mask: 0xFF10_0000, thumb: false },
        ],
        0x6A09_E667_F3BC_C908,
        120,
    );
}

#[test]
fn thumb_vector_classes_translate_some_members() {
    check_classes(
        &[
            Class { name: "vfp data processing", value: 0xEE00_0A00, mask: 0xFF00_0E10, thumb: true },
            Class { name: "vldr and vstr", value: 0xED00_0A00, mask: 0xFF20_0E00, thumb: true },
            Class { name: "neon data processing", value: 0xEF00_0000, mask: 0xEF00_0000, thumb: true },
            Class { name: "neon by scalar", value: 0xEF80_0040, mask: 0xEF80_0050, thumb: true },
            Class { name: "neon load and store", value: 0xF900_0000, mask: 0xFF10_0000, thumb: true },
        ],
        0xBB67_AE85_84CA_A73B,
        120,
    );
}


