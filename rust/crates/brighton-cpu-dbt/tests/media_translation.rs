use std::collections::{HashMap, HashSet};

use brighton_cpu_dbt::block_emitter::Relocation;
use brighton_cpu_dbt::dbt_engine::DBTEngine;
use brighton_cpu_dbt::translated_block::TranslationSettings;

fn check(word: u32, thumb: bool, it: bool) {
    let page = if thumb {
        let mut halfwords = Vec::new();
        if it {
            halfwords.push(0xBF08u16);
        }
        halfwords.push((word >> 16) as u16);
        halfwords.push(word as u16);
        halfwords.push(0xE7FE);
        let mut bytes = vec![0u8; 4096];
        for (index, halfword) in halfwords.iter().enumerate() {
            bytes[index * 2..index * 2 + 2].copy_from_slice(&halfword.to_le_bytes());
        }
        bytes
    } else {
        let mut bytes = vec![0u8; 4096];
        bytes[0..4].copy_from_slice(&word.to_le_bytes());
        bytes[4..8].copy_from_slice(&0xEAFF_FFFEu32.to_le_bytes());
        bytes
    };
    let settings = TranslationSettings::new(
        HashSet::new(),
        HashMap::new(),
        0x10,
        0x20,
        0x30,
        0x40,
        Vec::new(),
    );
    let block = DBTEngine::make_block(0, thumb, &page, &settings, None, None)
        .unwrap_or_else(|| panic!("{word:08x} thumb={thumb} it={it} did not translate"));
    let interpreted = block.relocations.iter().any(|relocation| {
        matches!(relocation, Relocation::Branch { target, .. } if *target == settings.interpret_word)
    });
    assert!(
        !interpreted,
        "{word:08x} thumb={thumb} it={it} left media instruction to the interpreter"
    );
}

#[test]
fn halfword_multiplies_conditions_and_aliases() {
    for operation in [0x0100_0080u32, 0x0120_0080, 0x0120_00A0, 0x0140_0080, 0x0160_0080] {
        for halves in [0u32, 0x40] {
            for condition in [0u32, 1, 14] {
                for destination in [0u32, 1, 2, 3] {
                    let no_accumulator = operation == 0x0120_00A0 || operation == 0x0160_0080;
                    let accumulator: u32 = if no_accumulator {
                        0
                    } else if destination == 3 {
                        4
                    } else {
                        3
                    };
                    let word = condition << 28
                        | operation
                        | halves
                        | destination << 16
                        | accumulator << 12
                        | 2 << 8
                        | 1;
                    check(word, false, false);
                }
            }
        }
    }
    // nTop picks the high half only in the 16 by 16 forms
    for operation in [0x0100_0080u32, 0x0140_0080, 0x0160_0080] {
        let word = 0xE000_0000
            | operation
            | 0x20
            | 2 << 8
            | 1
            | if operation == 0x0160_0080 { 0 } else { 3 << 12 };
        check(word, false, false);
    }
}

#[test]
fn saturation_widths_shifts_conditions_and_q() {
    for signed in [false, true] {
        for &bits in if signed { &[1usize, 8, 16, 32][..] } else { &[0, 8, 16, 31][..] } {
            for shift in [0u32, 1, 10, 31] {
                for arithmetic in [0u32, 0x40] {
                    for condition in [0u32, 1, 14] {
                        let word = condition << 28
                            | if signed { 0x06A0_0010 } else { 0x06E0_0010 }
                            | (if signed { bits - 1 } else { bits } as u32) << 16
                            | shift << 7
                            | arithmetic
                            | 1;
                        check(word, false, false);
                    }
                }
            }
        }
        for &bits in if signed { &[1usize, 8, 16][..] } else { &[0, 8, 15][..] } {
            let word = 0xE000_0000
                | if signed { 0x06A0_0030 } else { 0x06E0_0030 }
                | (if signed { bits - 1 } else { bits } as u32) << 16
                | 1;
            check(word, false, false);
        }
    }
}

#[test]
fn thumb_media_and_it_conditions() {
    for word in [
        0xFB31_F002u32,
        0xFB31_F012,
        0xFB31_3002,
        0xFB31_3012,
        0xFB11_3002,
        0xFB11_F032,
        0xFBC1_0382,
        0xF301_000F,
        0xF321_208F,
        0xF381_0000,
        0xF321_0007,
        0xF3A1_0007,
    ] {
        check(word, true, false);
        check(word, true, true);
    }
}

