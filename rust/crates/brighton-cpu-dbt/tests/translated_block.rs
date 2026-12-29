use std::collections::{HashMap, HashSet};

use brighton_cpu_dbt::block_emitter::Relocation;
use brighton_cpu_dbt::dbt_engine::DBTEngine;
use brighton_cpu_dbt::translated_block::TranslationSettings;

mod common;
use common::arm_page;

fn settings(refill: bool) -> TranslationSettings {
    TranslationSettings::new(
        HashSet::new(),
        HashMap::new(),
        40,
        90,
        140,
        170,
        if refill {
            (0..24).map(|index| 200 + index * 60).collect()
        } else {
            Vec::new()
        },
    )
}

/// Blocks are made without a place in the code region and placed afterwards:
/// the placed words must be what a block made at that place would have been,
/// whichever place it is.
#[test]
fn placing_moves_only_the_branches_out_and_the_slot_numbers() {
    let page = arm_page(&[
        0xE3A0_0001, // mov r0, #1
        0xE080_1000, // add r1, r0, r0
        0xE591_2000, // ldr r2, [r1]
        0xE581_2004, // str r2, [r1, #4]
        0xE353_0000, // cmp r3, #0
        0x1A00_0001, // bne +12, a branch on the page and so a link slot
        0xE592_3008, // ldr r3, [r2, #8]
        0xE12F_FF1E, // bx lr
        0xEAFF_FFF8, // b to the start
    ]);
    for refill in [false, true] {
        let settings = settings(refill);
        let block = DBTEngine::make_block(0x8000_0000, false, &page, &settings, None, None)
            .expect("block translates");
        assert!(!block.link_slots.is_empty());
        let near = block.placed(100);
        let far = block.placed(70_000);
        assert_eq!(near.len(), block.words.len());
        let mut touched = HashSet::new();
        for relocation in &block.relocations {
            match *relocation {
                Relocation::Branch { index, .. } => {
                    touched.insert(index);
                }
                Relocation::Slot { index, .. } => {
                    touched.insert(index);
                    touched.insert(index + 1);
                }
            }
        }
        for index in 0..near.len() {
            if !touched.contains(&index) {
                assert_eq!(near[index], far[index], "word {index} does not depend on the place");
                assert_eq!(near[index], block.words[index]);
            }
        }
        for relocation in &block.relocations {
            match *relocation {
                Relocation::Branch { index, target } => {
                    for (start, words) in [(100isize, &near), (70_000isize, &far)] {
                        let raw = (words[index] & 0x03FF_FFFF) << 6;
                        let delta = (raw as i32) >> 6;
                        assert_eq!(
                            start + index as isize + delta as isize,
                            target as isize
                        );
                        assert_eq!(
                            words[index] & 0xFC00_0000,
                            block.words[index] & 0xFC00_0000
                        );
                    }
                }
                Relocation::Slot { index, local } => {
                    for (start, words) in [(100isize, &near), (70_000isize, &far)] {
                        let value = (words[index] >> 5) & 0xFFFF
                            | (((words[index + 1] >> 5) & 0xFFFF) << 16);
                        assert_eq!(value as isize, start + local as isize);
                    }
                }
            }
        }
    }
}
