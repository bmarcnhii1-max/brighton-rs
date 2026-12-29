use std::collections::{HashMap, HashSet};

use brighton_cpu_dbt::rust_block_translator::RustBlockTranslator;
use brighton_cpu_dbt::translated_block::TranslationSettings;
use brighton_cpu_dbt_x64::X64Compiler;

fn settings() -> TranslationSettings {
    TranslationSettings::new(
        HashSet::new(),
        HashMap::new(),
        0x100,
        0x140,
        0x180,
        0x1c0,
        vec![0x200, 0x260, 0x2c0],
    )
}

#[test]
fn compiles_arm_blocks_through_the_x64_backend() {
    let mut bytes = vec![0u8; 4096];
    bytes[0..4].copy_from_slice(&0xE3A0_0001u32.to_le_bytes()); // mov r0, #1
    bytes[4..8].copy_from_slice(&0xE080_0000u32.to_le_bytes()); // add r0, r0, r0
    bytes[8..12].copy_from_slice(&0xEAFF_FFFEu32.to_le_bytes()); // b .
    let mut translator = RustBlockTranslator::with_backend(false, Some(Box::new(X64Compiler)));
    let block = translator
        .translate(0x40001000, false, &bytes, &settings())
        .expect("compiled");
    assert!(block.rust);
    assert!(block.native_x64);
    assert_eq!(block.instructions, 3);
    assert!(!block.words.is_empty());
    assert!(!block.link_slots.is_empty());
    assert!(block.relocations.iter().any(|relocation| {
        matches!(relocation, brighton_cpu_dbt::block_emitter::Relocation::Branch { .. })
    }));
    assert!(block.relocations.iter().any(|relocation| {
        matches!(relocation, brighton_cpu_dbt::block_emitter::Relocation::Slot { .. })
    }));
}

#[test]
fn compiles_thumb_blocks_and_places_x64_relocations() {
    let mut bytes = vec![0u8; 4096];
    bytes[0..2].copy_from_slice(&0x2005u16.to_le_bytes()); // movs r0, #5
    bytes[2..4].copy_from_slice(&0x0040u16.to_le_bytes()); // adds r0, r0, r0
    bytes[4..6].copy_from_slice(&0xE7FEu16.to_le_bytes()); // b .
    let mut translator = RustBlockTranslator::with_backend(true, Some(Box::new(X64Compiler)));
    let block = translator
        .translate(0x40001000, true, &bytes, &settings())
        .expect("compiled");
    assert!(block.native_x64);
    assert_eq!(block.instructions, 3);
    // placing at word offset 100 puts the block at byte 400: the slot
    // relocation names region byte 400 + local, the branch relocation is a
    // rel32 to the runtime target
    let placed = block.placed(100);
    let bytes: Vec<u8> = placed.iter().flat_map(|word| word.to_le_bytes()).collect();
    for relocation in &block.relocations {
        match *relocation {
            brighton_cpu_dbt::block_emitter::Relocation::Slot { index, local } => {
                let value = u32::from_le_bytes([
                    bytes[index],
                    bytes[index + 1],
                    bytes[index + 2],
                    bytes[index + 3],
                ]);
                assert_eq!(value, 400 + local as u32);
            }
            brighton_cpu_dbt::block_emitter::Relocation::Branch { index, target } => {
                let relative = i32::from_le_bytes([
                    bytes[index],
                    bytes[index + 1],
                    bytes[index + 2],
                    bytes[index + 3],
                ]);
                let landed = (400 + index + 4) as i64 + i64::from(relative);
                assert_eq!(landed, target as i64);
            }
        }
    }
}

#[test]
fn tiny_page_is_refused_and_backend_requires_rust_blocks() {
    let page = vec![0u8; 100];
    let mut translator = RustBlockTranslator::with_backend(true, Some(Box::new(X64Compiler)));
    assert!(translator.translate(0, false, &page, &settings()).is_none());
    let backend = RustBlockTranslator::with_backend(true, Some(Box::new(X64Compiler)));
    assert!(backend.requires_rust_blocks());
    assert!(!RustBlockTranslator::new(true).requires_rust_blocks());
}
